//! M2 迷你窗口相关 IPC 命令：bootstrap、图钉、隐藏、展开管理窗口与 `use_sticker`。

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use rusqlite::Connection;

use crate::core::pool;
use crate::db::queries;
use crate::error::AppError;
use crate::mini::{self, MiniBootstrap, MiniState};
use crate::platform;
use crate::settings;
use crate::state::AppState;

/// `use_sticker` 的返回值，字段与 DESIGN 的 IPC 契约一致（camelCase）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UseStickerResult {
    /// 实际写入剪贴板的格式：`file_drop` 或 `bitmap`。
    pub clipboard_mode: String,
    /// 是否已恢复前台目标窗口并成功注入 Ctrl+V。
    pub auto_pasted: bool,
    /// 自动粘贴不可用时的降级提示：“已复制到剪贴板，请手动 Ctrl+V”。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

fn current_time_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// 解析库内原图的绝对路径并确认文件存在；缺文件时不写剪贴板、不隐藏窗口。
fn resolve_sticker_file_path(data_root: &Path, file_path: &str) -> Result<PathBuf, AppError> {
    if file_path.trim().is_empty() {
        return Err(AppError::coded("sticker_file_missing", "该表情缺少原图路径"));
    }
    let stored = Path::new(file_path);
    let absolute = if stored.is_absolute() {
        stored.to_path_buf()
    } else {
        data_root.join(stored)
    };
    if !absolute.is_file() {
        return Err(AppError::coded(
            "sticker_file_missing",
            format!("表情原图不存在：{}", absolute.display()),
        ));
    }
    Ok(absolute)
}

/// 前端初始化需要的状态（不暴露 M3 的通用设置接口）。
#[tauri::command]
pub fn get_mini_bootstrap(app: AppHandle) -> Result<MiniBootstrap, AppError> {
    mini::bootstrap(&app)
}

/// 迷你窗设置弹层：校验并立即应用窗口逻辑尺寸；返回含实际有效尺寸的新 bootstrap。
#[tauri::command]
pub fn apply_mini_window_size(app: AppHandle, width: i64, height: i64) -> Result<MiniBootstrap, AppError> {
    mini::apply_mini_window_size(&app, width, height)?;
    mini::bootstrap(&app)
}

/// 前端即将直接隐藏原生窗口时先落盘尺寸（与后端 hide_mini/CloseRequested/tray-quit 的 flush 对称）。
#[tauri::command]
pub fn flush_mini_window_size(app: AppHandle) {
    mini::flush_pending_window_size(&app);
}

/// 轻量库数据版本（含标签/分类/使用计数变更）；前端据此跳过未变更的重复 COUNT/查询与重新解码。
#[tauri::command]
pub fn get_library_revision(state: State<AppState>) -> Result<String, AppError> {
    let db = state.lock_db();
    queries::library_revision(&db)
}

/// 读取迷你窗/主窗各自的浏览位置；两个作用域对应独立的 settings 键。
#[tauri::command]
pub fn get_browse_state(state: State<AppState>, scope: String) -> Result<Option<String>, AppError> {
    let db = state.lock_db();
    settings::read_browse_state(&db, &scope)
}

/// 持久化浏览位置；前端负责 300–500ms 防抖，隐藏/关闭前直接调用本命令 flush。
#[tauri::command]
pub fn save_browse_state(state: State<AppState>, scope: String, raw: String) -> Result<(), AppError> {
    let db = state.lock_db();
    settings::write_browse_state(&db, &scope, &raw)
}

/// 迷你窗设置弹层：局部更新持久化设置并立即返回最新 bootstrap。
#[tauri::command]
pub fn update_mini_settings(
    app: AppHandle,
    state: State<AppState>,
    patch: settings::MiniSettingsPatch,
) -> Result<MiniBootstrap, AppError> {
    {
        let db = state.lock_db();
        settings::write_mini_settings(&db, &patch)?;
    }
    // 设置写盘成功后唤醒后台轮询线程立刻重读；不阻塞当前设置弹层的保存。
    crate::sync::auto_sync::notify_watch_config_changed();
    mini::refresh_tray_tooltip(&app);
    mini::bootstrap(&app)
}

/// 设置/取消图钉。图钉只影响失焦自动隐藏，由前端保存状态；Rust 侧记录以便下次 bootstrap。
#[tauri::command]
pub fn toggle_mini_pin(mini: State<MiniState>, pinned: bool) -> Result<(), AppError> {
    mini.set_pinned(pinned);
    Ok(())
}

/// 收起迷你窗口（Esc / 快捷键 / 图钉按钮等触发路径可复用）。
#[tauri::command]
pub fn hide_mini(app: AppHandle) -> Result<(), AppError> {
    mini::hide_mini(&app)
}

/// 从迷你窗口展开管理界面（只显示并聚焦既有主窗口，不创建新窗口）。
#[tauri::command]
pub fn show_main_window(app: AppHandle) {
    crate::show_main_window(&app);
}

/// 使用一张表情：
/// 1. 在数据库中校验表情存在且未进回收站，解析原图路径；
/// 2. 在同一 SQLite 事务里把 `use_count + 1`、更新 `last_used_at`/`updated_at`，并写入剪贴板；
///    写剪贴板失败则事务回滚，不会出现“计数涨了却没发出去”；
/// 3. 提交后隐藏迷你窗口；需要自动粘贴时恢复呼出前记录的目标窗口焦点，等待设置延迟后 SendInput Ctrl+V；
/// 4. 焦点恢复失败或被 UIPI 拦截时返回 `warning`（剪贴板内容仍有效），由前端提示手动 Ctrl+V。
///
/// 注意：为了让“隐藏 → 恢复焦点 → 等待 → 注入”在 UI 线程上顺序确定，这里刻意使用同步命令；
/// 唯一阻塞的等待最多 300ms，且发生在迷你窗口已隐藏之后。
#[tauri::command]
pub fn use_sticker(
    app: AppHandle,
    state: State<AppState>,
    mini: State<MiniState>,
    id: i64,
    auto_paste: Option<bool>,
) -> Result<UseStickerResult, AppError> {
    // 持有共享操作锁直到命令结束：避免发送过程中数据目录被迁移。
    let _operation = state.begin_shared_operation();
    let data_root = state.data_root();

    let (file_path, settings, prev_hwnd) = {
        let db = state.lock_db();
        let sticker = queries::find_by_id(&db, id)?
            .ok_or_else(|| AppError::coded("sticker_not_found", format!("表情不存在（id={id}）")))?;
        if sticker.is_trashed {
            return Err(AppError::coded("sticker_trashed", "该表情已移入回收站，无法发送"));
        }
        let resolved = resolve_sticker_file_path(&data_root, &sticker.file_path)?;
        let settings = settings::read_mini_settings(&db)?;
        (resolved, settings, mini.prev_hwnd())
    };

    let clipboard_mode = platform::resolve_clipboard_mode(&settings.clipboard_mode);
    let should_auto_paste = auto_paste.unwrap_or(settings.auto_paste);

    {
        let mut db = state.lock_db();
        let tx = db.transaction()?;
        let now_ms = current_time_ms();
        if !queries::record_sticker_use(&tx, id, now_ms)? {
            return Err(AppError::coded(
                "sticker_not_found",
                format!("表情不存在或已移入回收站（id={id}）"),
            ));
        }
        platform::write_sticker_clipboard(&file_path, clipboard_mode)
            .map_err(|err| AppError::coded("clipboard_error", format!("写入剪贴板失败：{err}")))?;
        // 只有数据库更新与剪贴板写入都成功才提交；上面任何 `?` 提前返回都会自动回滚事务。
        tx.commit()?;
    }

    let clipboard_mode_name = clipboard_mode.as_str().to_string();
    // 右上角图钉是本次运行临时强制 stay_open 的覆盖开关，优先于持久化的显隐模式。
    let keep_open = mini.pinned() || settings.mini_visibility_mode != "click_hide";
    // auto_paste=false 时无需交还焦点；被固定或处于 stay_open / blur_hide 时发送后保留窗口，其余 click_hide 才自动收起。
    if keep_open && !should_auto_paste {
        return Ok(UseStickerResult {
            clipboard_mode: clipboard_mode_name,
            auto_pasted: false,
            warning: None,
        });
    }
    // 在隐藏/交还焦点/注入/恢复整个过渡期置位，drop 时自动清除。
    let _paste_guard = if should_auto_paste {
        Some(mini.try_begin_paste().ok_or_else(|| AppError::coded("paste_in_progress", "上一次自动粘贴尚未结束，请稍候再试"))?)
    } else {
        None
    };
    let mini_window = app.get_webview_window(mini::MINI_LABEL);
    if !keep_open {
        // click_hide：发送后本来就要收起；先 flush 尺寸，再由统一隐藏路径通知前端保留已渲染页。
        let _ = mini_window;
        if let Err(err) = crate::mini::hide_mini(&app) {
            eprintln!("[MemeDock] 隐藏迷你窗口失败：{err}");
        }
    }
    if !should_auto_paste {
        return Ok(UseStickerResult {
            clipboard_mode: clipboard_mode_name,
            auto_pasted: false,
            warning: None,
        });
    }

    // stay_open / blur_hide / 图钉：不再先 SW_HIDE 再 SW_SHOWNOACTIVATE 重弹。
    // 保持迷你窗真实可见，直接 SetForegroundWindow(prev) 后校验前台再 SendInput(Ctrl+V)。
    // 可见未聚焦状态由 toggle_mini 的真实 IsWindowVisible 判定支持，且 blur_hide 在过渡期被原子标志屏蔽。
    let outcome = platform::restore_focus_and_paste(prev_hwnd, settings.auto_paste_delay_ms);
    if !outcome.is_pasted() {
        eprintln!("[MemeDock] 自动粘贴未执行（{outcome:?}），已降级为手动粘贴提示");
    }
    Ok(UseStickerResult {
        clipboard_mode: clipboard_mode_name,
        auto_pasted: outcome.is_pasted(),
        warning: outcome.manual_warning().map(str::to_string),
    })
}

/// 发送淘金池原图前的只读准备结果：原路径（原样，不复制、不规范化）与当前设置。
#[derive(Debug, Clone, PartialEq, Eq)]
struct PreparedPoolDelivery {
    original_path: PathBuf,
    settings: settings::MiniSettings,
}

/// 发送淘金池原图后的窗口/粘贴策略（纯逻辑，便于单测，不触碰剪贴板或数据库）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PoolDeliveryPlan {
    clipboard_mode: platform::ClipboardMode,
    /// 发送后保留迷你窗（临时图钉或非 click_hide 模式）。
    keep_open: bool,
    /// 本次是否尝试自动粘贴。
    should_auto_paste: bool,
}

/// 解析待发送的淘金池条目：只按池 id 取 `original_path` 原样校验 `is_file`，成功时不写任何表；
/// 条目不存在 → `pool_item_not_found`；原路径为空/不是文件 → 尽力标 `missing`（不覆盖 promoted）并返回 `pool_file_missing`。
fn prepare_pool_delivery(conn: &Connection, id: i64) -> Result<PreparedPoolDelivery, AppError> {
    let original_path = pool::pool_original_path(conn, id)?
        .ok_or_else(|| AppError::coded("pool_item_not_found", format!("淘金池中不存在该条目（id={id}）")))?;
    let path = Path::new(&original_path);
    if original_path.trim().is_empty() || !path.is_file() {
        // 原文件已失效：尽力标 missing，但标记失败绝不掩盖 pool_file_missing，也绝不触碰剪贴板。
        if let Err(err) = pool::mark_pool_item_missing(conn, id) {
            eprintln!("[MemeDock] 标记淘金池条目失效失败（id={id}）：{err}");
        }
        return Err(AppError::coded(
            "pool_file_missing",
            "该缓存原图已失效（可能已被 QQ 清理），无法发送",
        ));
    }
    let settings = settings::read_mini_settings(conn)?;
    Ok(PreparedPoolDelivery { original_path: path.to_path_buf(), settings })
}

/// 计算剪贴板格式、是否保留迷你窗与是否自动粘贴；规则与 `use_sticker` 完全一致。
fn plan_pool_delivery(settings: &settings::MiniSettings, pinned: bool, auto_paste: Option<bool>) -> PoolDeliveryPlan {
    PoolDeliveryPlan {
        clipboard_mode: platform::resolve_clipboard_mode(&settings.clipboard_mode),
        // 右上角图钉是本次运行临时强制 stay_open 的覆盖开关，优先于持久化的显隐模式。
        keep_open: pinned || settings.mini_visibility_mode != "click_hide",
        should_auto_paste: auto_paste.unwrap_or(settings.auto_paste),
    }
}

/// 使用淘金池中的缓存原图（零拷贝发送，不收入精选主库）：
/// 1. 持有共享操作锁，只按池 id 读取 `cache_pool_items.original_path` 并原样校验文件存在；
/// 2. 直接以缓存原图路径投递剪贴板（smart/file_drop → CF_HDROP 保留动画，bitmap 按既有实现）；
///    绝不写 `stickers`、不调用 `record_sticker_use`、不 promote/import、不改池状态/收藏/分类/时间戳，
///    也绝不写/改/移动/删除源文件；仅原图失效时尽力把 pending/ignored 标为 missing；
/// 3. 隐藏/自动粘贴/降级 warning 规则与 `use_sticker` 相同。
#[tauri::command]
pub fn use_pool_item(
    app: AppHandle,
    state: State<AppState>,
    mini: State<MiniState>,
    id: i64,
    auto_paste: Option<bool>,
) -> Result<UseStickerResult, AppError> {
    // 持有共享操作锁直到命令结束：避免发送过程中数据目录被迁移。
    let _operation = state.begin_shared_operation();

    let (prepared, prev_hwnd) = {
        let db = state.lock_db();
        let prepared = prepare_pool_delivery(&db, id)?;
        (prepared, mini.prev_hwnd())
    };
    let PreparedPoolDelivery { original_path, settings } = prepared;
    let plan = plan_pool_delivery(&settings, mini.pinned(), auto_paste);
    platform::write_sticker_clipboard(&original_path, plan.clipboard_mode)
        .map_err(|err| AppError::coded("clipboard_error", format!("写入剪贴板失败：{err}")))?;

    let clipboard_mode_name = plan.clipboard_mode.as_str().to_string();
    // auto_paste=false 时无需交还焦点；被固定或处于 stay_open / blur_hide 时发送后保留窗口，其余 click_hide 才自动收起。
    if plan.keep_open && !plan.should_auto_paste {
        return Ok(UseStickerResult {
            clipboard_mode: clipboard_mode_name,
            auto_pasted: false,
            warning: None,
        });
    }
    // 在隐藏/交还焦点/注入/恢复整个过渡期置位，drop 时自动清除。
    let _paste_guard = if plan.should_auto_paste {
        Some(mini.try_begin_paste().ok_or_else(|| AppError::coded("paste_in_progress", "上一次自动粘贴尚未结束，请稍候再试"))?)
    } else {
        None
    };
    if !plan.keep_open {
        // click_hide：发送后本来就要收起；沿用统一隐藏路径，失败只记日志。
        if let Err(err) = crate::mini::hide_mini(&app) {
            eprintln!("[MemeDock] 隐藏迷你窗口失败：{err}");
        }
    }
    if !plan.should_auto_paste {
        return Ok(UseStickerResult {
            clipboard_mode: clipboard_mode_name,
            auto_pasted: false,
            warning: None,
        });
    }

    let outcome = platform::restore_focus_and_paste(prev_hwnd, settings.auto_paste_delay_ms);
    if !outcome.is_pasted() {
        eprintln!("[MemeDock] 自动粘贴未执行（{outcome:?}），已降级为手动粘贴提示");
    }
    Ok(UseStickerResult {
        clipboard_mode: clipboard_mode_name,
        auto_pasted: outcome.is_pasted(),
        warning: outcome.manual_warning().map(str::to_string),
    })
}

/// blur_hide 的跨窗口失焦判定：SW_SHOWNOACTIVATE 后 WebView 不聚焦，不能依赖 DOM blur。
/// 仅在三个条件同时成立时收起：设置为 blur_hide、未临时图钉、前台句柄有效且既非迷你窗也非 prev_hwnd。
pub fn blur_hide_should_close(
    mode: &str,
    pinned: bool,
    sending_paste: bool,
    foreground: Option<isize>,
    mini_hwnd: isize,
    previous_target: Option<isize>,
) -> bool {
    if mode != "blur_hide" || pinned || sending_paste || mini_hwnd == 0 {
        return false;
    }
    let Some(fg) = foreground.filter(|handle| *handle != 0) else {
        return false;
    };
    fg != mini_hwnd && Some(fg) != previous_target
}

/// 前端仅在自己可见时低频调用；读取实时设置与前台句柄，收起后返回 true。
/// 前台句柄为 0（切换/锁屏瞬间）时保守不收起；若 prev_hwnd 已关闭，用户切去第三个有效窗口才会收起。
#[tauri::command]
pub fn check_mini_blur_hide(
    app: AppHandle,
    state: State<AppState>,
    mini: State<MiniState>,
) -> Result<bool, AppError> {
    let Some(window) = app.get_webview_window(mini::MINI_LABEL) else {
        return Ok(false);
    };
    if mini.is_sending_paste() {
        return Ok(false);
    }
    let mini_hwnd = window.hwnd().map(|handle| handle.0 as isize).unwrap_or(0);
    if !platform::is_window_visible(mini_hwnd) {
        return Ok(false);
    }
    let mode = settings::read_mini_settings(&state.lock_db())?.mini_visibility_mode;
    if mode != "blur_hide" || mini.pinned() {
        return Ok(false);
    }
    let foreground = platform::foreground_window_handle();
    let should_close = blur_hide_should_close(
        &mode,
        mini.pinned(),
        mini.is_sending_paste(),
        foreground,
        mini_hwnd,
        mini.prev_hwnd(),
    );
    if should_close {
        mini::hide_mini(&app)?;
    }
    Ok(should_close)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn resolves_relative_and_absolute_sticker_paths() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        let nested = root.join("library").join("ab");
        fs::create_dir_all(&nested).unwrap();
        let file = nested.join("dance.gif");
        fs::write(&file, b"GIF89a").unwrap();

        assert_eq!(
            resolve_sticker_file_path(root, "library/ab/dance.gif").unwrap(),
            file
        );
        let absolute_text = file.to_string_lossy().into_owned();
        assert_eq!(
            resolve_sticker_file_path(root, &absolute_text).unwrap(),
            file
        );
    }

    #[test]
    fn rejects_missing_empty_or_directory_paths_with_stable_error_code() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        fs::create_dir_all(root.join("library")).unwrap();
        for bad in ["", "   ", "library/not-there.gif", "library"] {
            let err = resolve_sticker_file_path(root, bad).expect_err("必须拒绝无效原图");
            assert_eq!(err.code(), "sticker_file_missing", "path={bad:?}");
        }
    }

    #[test]
    fn current_time_is_a_positive_millisecond_timestamp() {
        // 2020-09-13 之后的毫秒时间戳；确保不是秒或零值。
        assert!(current_time_ms() > 1_600_000_000_000);
    }

    #[test]
    fn blur_hide_only_closes_on_third_party_foreground_window() {
        // 迷你窗自身、粘贴目标窗口以及读取失败/切换瞬间均不得误收起。
        assert!(!blur_hide_should_close("blur_hide", false, false, Some(20), 10, Some(20)));
        assert!(!blur_hide_should_close("blur_hide", false, false, Some(10), 10, Some(20)));
        assert!(!blur_hide_should_close("blur_hide", false, false, None, 10, Some(20)));
        assert!(!blur_hide_should_close("blur_hide", false, false, Some(0), 10, Some(20)));
        // 第三个有效前台窗口触发收起；临时图钉或其它模式完全忽略焦点。
        assert!(blur_hide_should_close("blur_hide", false, false, Some(30), 10, Some(20)));
        assert!(!blur_hide_should_close("blur_hide", true, false, Some(30), 10, Some(20)));
        assert!(!blur_hide_should_close("stay_open", false, false, Some(30), 10, Some(20)));
        assert!(!blur_hide_should_close("click_hide", false, false, Some(30), 10, Some(20)));
        // 自动粘贴过渡期间即使前台暂时是第三窗口也不允许误收起。
        assert!(!blur_hide_should_close("blur_hide", false, true, Some(30), 10, Some(20)));
    }

    #[test]
    fn paste_transition_flag_is_guarded_and_released_on_drop() {
        let mini = MiniState::new();
        let guard = mini.try_begin_paste().expect("first transition allowed");
        assert!(mini.is_sending_paste());
        assert!(mini.try_begin_paste().is_none(), "concurrent send must not enter transition");
        drop(guard);
        assert!(!mini.is_sending_paste());
        assert!(mini.try_begin_paste().is_some());
    }

    #[test]
    fn pool_delivery_plan_matches_use_sticker_rules_for_clipboard_visibility_and_autopaste() {
        // 剪贴板格式：smart / file_drop 都走 CF_HDROP（保留 GIF/动态 WebP），bitmap 才降级为位图。
        let mut settings = settings::MiniSettings::default();
        assert_eq!(settings.clipboard_mode, "smart");
        let plan = plan_pool_delivery(&settings, false, None);
        assert_eq!(plan.clipboard_mode, platform::ClipboardMode::FileDrop);
        assert_eq!(plan.clipboard_mode.as_str(), "file_drop");
        assert!(!plan.keep_open, "默认 click_hide 不保留迷你窗");
        assert!(plan.should_auto_paste, "默认跟随 settings.auto_paste=true");

        settings.clipboard_mode = "file_drop".to_string();
        assert_eq!(plan_pool_delivery(&settings, false, None).clipboard_mode, platform::ClipboardMode::FileDrop);
        settings.clipboard_mode = "bitmap".to_string();
        let bitmap_plan = plan_pool_delivery(&settings, false, None);
        assert_eq!(bitmap_plan.clipboard_mode, platform::ClipboardMode::Bitmap);
        assert_eq!(bitmap_plan.clipboard_mode.as_str(), "bitmap");
        settings.clipboard_mode = "smart".to_string();

        // 临时图钉优先于 click_hide；点击发送（auto_paste=false）时不再自动收起。
        let pinned_manual = plan_pool_delivery(&settings, true, Some(false));
        assert!(pinned_manual.keep_open);
        assert!(!pinned_manual.should_auto_paste);
        let pinned_auto = plan_pool_delivery(&settings, true, None);
        assert!(pinned_auto.keep_open && pinned_auto.should_auto_paste);

        // click_hide 且不自动粘贴：应当收起且不进入粘贴过渡。
        let click_hide_manual = plan_pool_delivery(&settings, false, Some(false));
        assert!(!click_hide_manual.keep_open);
        assert!(!click_hide_manual.should_auto_paste);

        // stay_open / blur_hide：发送后始终保留迷你窗，但仅在需要时自动粘贴。
        for mode in ["stay_open", "blur_hide"] {
            settings.mini_visibility_mode = mode.to_string();
            let manual = plan_pool_delivery(&settings, false, Some(false));
            assert!(manual.keep_open, "mode={mode} 必须保留窗口");
            assert!(!manual.should_auto_paste);
            let auto = plan_pool_delivery(&settings, false, None);
            assert!(auto.keep_open);
            assert!(auto.should_auto_paste, "mode={mode} 默认自动粘贴");
        }

        // auto_paste 参数覆盖设置；设置本身为 false 时默认不自动粘贴。
        let mut overwrite = settings::MiniSettings::default();
        overwrite.mini_visibility_mode = "stay_open".to_string();
        overwrite.auto_paste = false;
        let keep_without_paste = plan_pool_delivery(&overwrite, false, None);
        assert!(keep_without_paste.keep_open);
        assert!(!keep_without_paste.should_auto_paste);
        overwrite.auto_paste = true;
        let forced_off = plan_pool_delivery(&overwrite, false, Some(false));
        assert!(!forced_off.should_auto_paste);
        overwrite.auto_paste = false;
        let forced_on = plan_pool_delivery(&overwrite, false, Some(true));
        assert!(forced_on.should_auto_paste);
    }

    fn pool_test_db() -> (tempfile::TempDir, Connection) {
        let dir = tempdir().expect("tempdir");
        let data = dir.path().join("data");
        fs::create_dir_all(&data).unwrap();
        let conn = crate::db::open(&data.join("library.db")).expect("open temp db");
        (dir, conn)
    }

    fn insert_pool_row(conn: &Connection, original_path: &str, status: &str, promoted_sticker_id: Option<i64>) -> i64 {
        conn.execute(
            "INSERT INTO cache_pool_items(source_id, bucket_kind, original_path, file_size, mtime_ms, format, is_animated, width, height, thumb_rel_path, status, promoted_sticker_id, last_seen_at, created_at) \
             VALUES(NULL, 'emoji_recv', ?1, 4, 1700000000123, 'png', 0, 96, 96, 'thumbs/pool-fixture.png', ?2, ?3, 1700000000456, 1700000000789)",
            rusqlite::params![original_path, status, promoted_sticker_id],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn insert_sticker_row(conn: &Connection, sha256: &str) -> i64 {
        conn.execute(
            "INSERT INTO stickers(sha256, file_path, format, use_count, is_pinned, is_favorite, is_trashed, last_used_at, created_at, updated_at) \
             VALUES(?1, 'library/existing-send-fixture.gif', 'gif', 7, 1, 1, 0, 1700000000100, 100, 200)",
            rusqlite::params![sha256],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    /// 把池行所有列拼成快照字符串，用于断言发送准备过程完全不改池行。
    fn pool_row_snapshot(conn: &Connection, id: i64, include_status: bool) -> String {
        let mut columns = vec![
            "quote(id)", "quote(source_id)", "quote(bucket_kind)", "quote(original_path)",
            "quote(file_size)", "quote(mtime_ms)", "quote(format)", "quote(is_animated)",
            "quote(width)", "quote(height)", "quote(thumb_rel_path)",
        ];
        if include_status {
            columns.push("quote(status)");
        }
        columns.extend(["quote(promoted_sticker_id)", "quote(last_seen_at)", "quote(created_at)"]);
        let sql = format!(
            "SELECT {} FROM cache_pool_items WHERE id = ?1",
            columns.join(" || '|' || ")
        );
        conn.query_row(&sql, [id], |row| row.get(0)).unwrap()
    }

    fn stickers_snapshot(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare(
                "SELECT quote(id) || '|' || quote(sha256) || '|' || quote(use_count) || '|' || quote(last_used_at) || '|' || quote(updated_at) || '|' || quote(file_path) || '|' || quote(is_favorite) || '|' || quote(is_pinned) || '|' || quote(is_trashed) FROM stickers ORDER BY id",
            )
            .unwrap();
        let rows = stmt.query_map([], |row| row.get::<_, String>(0)).unwrap();
        rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
    }

    fn library_revision(conn: &Connection) -> i64 {
        conn.query_row("SELECT revision FROM library_revision WHERE id = 1", [], |row| row.get(0)).unwrap()
    }

    fn pool_status(conn: &Connection, id: i64) -> String {
        conn.query_row("SELECT status FROM cache_pool_items WHERE id = ?1", [id], |row| row.get(0)).unwrap()
    }

    fn dir_entry_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn pending_pool_item_resolves_original_path_without_touching_pool_or_library() {
        let (dir, conn) = pool_test_db();
        // 源文件、主库、缩略图都只存在于本次测试的临时目录里。
        let cache_dir = dir.path().join("QQ-cache").join("emoji-recv");
        fs::create_dir_all(&cache_dir).unwrap();
        let source = cache_dir.join("dance-original.gif");
        fs::write(&source, b"GIF89a-original-pool-bytes").unwrap();
        let original_text = source.to_string_lossy().into_owned();
        let pool_id = insert_pool_row(&conn, &original_text, "pending", None);
        let _sticker_id = insert_sticker_row(&conn, "existing-sticker-sha");

        let pool_before = pool_row_snapshot(&conn, pool_id, true);
        let stickers_before = stickers_snapshot(&conn);
        let revision_before = library_revision(&conn);

        let prepared = prepare_pool_delivery(&conn, pool_id).expect("pending 缓存原图存在时必须可发送");
        assert_eq!(prepared.original_path.as_path(), source.as_path(), "必须解析到池行 original_path 原路径");
        assert_eq!(prepared.settings.clipboard_mode, "smart");
        assert!(prepared.settings.auto_paste);
        assert_eq!(prepared.settings.mini_visibility_mode, "click_hide");

        // 发送策略：smart → CF_HDROP 原路径；click_hide 默认自动粘贴。
        let plan = plan_pool_delivery(&prepared.settings, false, None);
        assert_eq!(plan.clipboard_mode, platform::ClipboardMode::FileDrop);
        assert!(!plan.keep_open);
        assert!(plan.should_auto_paste);

        // 重复准备/规划（模拟重复发送）全程不写库：池行 pending 不变、主库 use_count 不增、revision 不推进。
        let again = prepare_pool_delivery(&conn, pool_id).expect("再次准备仍应成功");
        assert_eq!(again.original_path.as_path(), source.as_path());
        let _ = plan_pool_delivery(&again.settings, false, Some(false));

        assert_eq!(pool_row_snapshot(&conn, pool_id, true), pool_before, "成功准备后池行任何字段都不得改变");
        assert_eq!(pool_status(&conn, pool_id), "pending");
        assert_eq!(stickers_snapshot(&conn), stickers_before, "发送不得写 stickers 表或累加使用计数");
        assert_eq!(library_revision(&conn), revision_before, "不得触发主库 revision 变化");
        let sticker_count: i64 = conn.query_row("SELECT COUNT(*) FROM stickers", [], |row| row.get(0)).unwrap();
        assert_eq!(sticker_count, 1, "不得新增/复制表情入库");
        let use_count: i64 = conn.query_row("SELECT use_count FROM stickers WHERE sha256 = 'existing-sticker-sha'", [], |row| row.get(0)).unwrap();
        assert_eq!(use_count, 7);
    }

    #[test]
    fn missing_pool_source_marks_pending_and_ignored_missing_but_keeps_promoted() {
        let (_dir, conn) = pool_test_db();
        let cache_dir = _dir.path().join("cache");
        fs::create_dir_all(&cache_dir).unwrap();
        let sticker_id = insert_sticker_row(&conn, "promoted-sticker-sha");

        let rows = [
            ("pending.gif", "pending", None),
            ("ignored.gif", "ignored", None),
            ("promoted.gif", "promoted", Some(sticker_id)),
            ("already-missing.gif", "missing", None),
        ];
        let mut ids = Vec::new();
        for (name, status, promoted_sticker_id) in rows {
            let source = cache_dir.join(name);
            // 先真实落盘临时源文件，再由下面的模拟清理删除，确保缺失场景真实。
            fs::write(&source, b"GIF89a-temp-fixture").unwrap();
            let original_text = source.to_string_lossy().into_owned();
            let id = insert_pool_row(&conn, &original_text, status, promoted_sticker_id);
            ids.push(id);
        }
        let before_full: Vec<String> = ids.iter().map(|id| pool_row_snapshot(&conn, *id, true)).collect();
        let before_without_status: Vec<String> = ids.iter().map(|id| pool_row_snapshot(&conn, *id, false)).collect();
        let stickers_before = stickers_snapshot(&conn);
        let revision_before = library_revision(&conn);

        // 模拟 QQ 清理缓存：临时源文件全部被删，只剩索引行。
        for name in ["pending.gif", "ignored.gif", "promoted.gif", "already-missing.gif"] {
            fs::remove_file(cache_dir.join(name)).unwrap();
        }

        for &id in &ids {
            let err = prepare_pool_delivery(&conn, id).expect_err("原文件缺失必须报错；只有 pending 源存在才可发送");
            assert_eq!(err.code(), "pool_file_missing");
            assert_eq!(err.to_string(), "该缓存原图已失效（可能已被 QQ 清理），无法发送");
        }

        // pending / ignored 尽力标 missing，且只改 status；promoted 与已 missing 的整行快照完全不动。
        let expected_status = ["missing", "missing", "promoted", "missing"];
        // 仅第 0/1 行（pending、ignored）应发生 pending/ignored → missing；第 2/3 行整行必须原封不动。
        let expect_full_row_unchanged = [false, false, true, true];
        for (index, &expected) in expected_status.iter().enumerate() {
            let id = ids[index];
            assert_eq!(pool_status(&conn, id), expected, "row index={index}");
            assert_eq!(pool_row_snapshot(&conn, id, false), before_without_status[index], "除 status 外池行字段不得变");
            if expect_full_row_unchanged[index] {
                assert_eq!(pool_row_snapshot(&conn, id, true), before_full[index], "promoted/已 missing 行不得被覆盖");
            }
        }
        // 明确验证 promoted 行即使被直接要求标记也返回未改动，且不推进主库。
        assert!(!pool::mark_pool_item_missing(&conn, ids[2]).unwrap());
        assert_eq!(pool_row_snapshot(&conn, ids[2], true), before_full[2]);
        assert_eq!(stickers_snapshot(&conn), stickers_before);
        assert_eq!(library_revision(&conn), revision_before);
    }

    #[test]
    fn unknown_pool_id_returns_pool_item_not_found_without_any_writes() {
        let (dir, conn) = pool_test_db();
        let cache_dir = dir.path().join("cache");
        fs::create_dir_all(&cache_dir).unwrap();
        let source = cache_dir.join("still-here.gif");
        fs::write(&source, b"GIF89a-still-here").unwrap();
        let original_text = source.to_string_lossy().into_owned();
        let existing_id = insert_pool_row(&conn, &original_text, "pending", None);
        let _sticker_id = insert_sticker_row(&conn, "existing-for-unknown-id");
        let pool_before = pool_row_snapshot(&conn, existing_id, true);
        let stickers_before = stickers_snapshot(&conn);
        let revision_before = library_revision(&conn);

        let err = prepare_pool_delivery(&conn, 987_654_321).expect_err("不存在的池 id 必须报错");
        assert_eq!(err.code(), "pool_item_not_found");
        assert_eq!(err.to_string(), "淘金池中不存在该条目（id=987654321）");
        let negative = prepare_pool_delivery(&conn, -7).expect_err("负数 id 也必须报 pool_item_not_found");
        assert_eq!(negative.code(), "pool_item_not_found");
        assert_eq!(negative.to_string(), "淘金池中不存在该条目（id=-7）");

        // 不能把别的合法条目误标 missing，也不能影响主库/源文件。
        assert_eq!(pool_row_snapshot(&conn, existing_id, true), pool_before);
        assert_eq!(pool_status(&conn, existing_id), "pending");
        assert_eq!(stickers_snapshot(&conn), stickers_before);
        assert_eq!(library_revision(&conn), revision_before);
        assert_eq!(fs::read(&source).unwrap(), b"GIF89a-still-here");
    }

    #[test]
    fn blank_directory_or_non_file_pool_paths_return_pool_file_missing_and_mark_missing() {
        let (dir, conn) = pool_test_db();
        let cache_dir = dir.path().join("cache");
        fs::create_dir_all(&cache_dir).unwrap();
        let directory_text = cache_dir.to_string_lossy().into_owned();

        let mut ids = vec![insert_pool_row(&conn, &directory_text, "pending", None)];
        for (raw_path, status) in [("", "pending"), ("   ", "ignored"), ("\t\n", "pending")] {
            ids.push(insert_pool_row(&conn, raw_path, status, None));
        }
        let before_without_status: Vec<String> = ids.iter().map(|id| pool_row_snapshot(&conn, *id, false)).collect();

        for (index, &id) in ids.iter().enumerate() {
            let err = prepare_pool_delivery(&conn, id).expect_err("空白串、纯空白与目录都不是可发送原图");
            assert_eq!(err.code(), "pool_file_missing", "row index={index}");
            assert_eq!(err.to_string(), "该缓存原图已失效（可能已被 QQ 清理），无法发送");
            assert_eq!(pool_status(&conn, id), "missing", "row index={index} 应被标记 missing");
            assert_eq!(pool_row_snapshot(&conn, id, false), before_without_status[index], "原路径等字段保持原样");
        }
        // 目录不能因为“存在”而被当成文件；目录本身不被改动，也没有入库记录。
        assert!(cache_dir.is_dir());
        let sticker_count: i64 = conn.query_row("SELECT COUNT(*) FROM stickers", [], |row| row.get(0)).unwrap();
        assert_eq!(sticker_count, 0);
    }

    #[test]
    fn pool_delivery_preparation_never_touches_source_file_bytes_len_or_mtime() {
        let (dir, conn) = pool_test_db();
        let cache_dir = dir.path().join("QQ-cache").join("emoji-recv");
        fs::create_dir_all(&cache_dir).unwrap();
        let source = cache_dir.join("keep-original-animation.webp");
        let original_bytes: &[u8] = b"RIFF-original-animated-webp-bytes-0123456789";
        fs::write(&source, original_bytes).unwrap();
        let original_text = source.to_string_lossy().into_owned();
        let metadata_before = fs::metadata(&source).unwrap();
        let len_before = metadata_before.len();
        let mtime_before = metadata_before.modified().expect("filesystem should expose mtime");
        let dir_entries_before = dir_entry_names(&cache_dir);
        let pool_id = insert_pool_row(&conn, &original_text, "pending", None);
        let pool_before = pool_row_snapshot(&conn, pool_id, true);
        let stickers_before = stickers_snapshot(&conn);
        let revision_before = library_revision(&conn);

        // 多次准备 + 解析剪贴板格式（与命令里的调用一致）；全程只读源文件。
        for _ in 0..3 {
            let prepared = prepare_pool_delivery(&conn, pool_id).expect("源文件应持续可解析");
            assert_eq!(prepared.original_path.as_path(), source.as_path());
            let mode = platform::resolve_clipboard_mode(&prepared.settings.clipboard_mode);
            assert_eq!(mode, platform::ClipboardMode::FileDrop, "smart 必须指向原文件路径投递 CF_HDROP");
        }

        let metadata_after = fs::metadata(&source).unwrap();
        assert_eq!(fs::read(&source).unwrap(), original_bytes, "源文件字节内容严格不变");
        assert_eq!(metadata_after.len(), len_before, "源文件字节数严格不变");
        assert_eq!(metadata_after.modified().unwrap(), mtime_before, "源文件 mtime 严格不变");
        assert_eq!(dir_entry_names(&cache_dir), dir_entries_before, "缓存目录内不得新增/改名/删除任何文件");
        assert_eq!(pool_row_snapshot(&conn, pool_id, true), pool_before);
        assert_eq!(stickers_snapshot(&conn), stickers_before);
        assert_eq!(library_revision(&conn), revision_before);
        // 没有任何拷贝进主库的行为：临时 data 目录下只有测试库文件，没有新建 library 目录。
        assert!(!dir.path().join("data").join("library").exists());
        assert!(!dir.path().join("library").exists());
    }
}
