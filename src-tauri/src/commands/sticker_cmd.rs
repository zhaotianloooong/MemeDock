use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::core::importer::{self, ImportOptions, ImportReport};
use crate::core::drop_import::{self, DropImportReport, DropImportTarget};
use crate::core::pool;
use crate::core::slim;
use crate::db::queries::{
    self, BatchUpdateInput, CategoryDto, DeleteCategoryMode, DeleteStickersResult, LibraryStats, SearchFilter, SearchResult, StickerDto,
    TagDto, UpdateStickerInput, UpsertCategoryInput, UpsertTagInput,
};
use crate::error::AppError;
use crate::platform::{self, ClipboardMode};
use crate::state::AppState;
use crate::sync::{
    self, auto_sync::AutoSyncOutcome, qq_probe::QqProbeResult, QqSyncInput, QqSyncResult, SyncLogDto,
    SyncSourceDto, SyncSourcePatch,
};

fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn new_operation_id(prefix: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    format!("{prefix}-{}-{}", now_millis(), COUNTER.fetch_add(1, Ordering::Relaxed))
}

fn notify_library_changed(app: &AppHandle) {
    if let Err(err) = app.emit("library://changed", ()) {
        eprintln!("[MemeDock] 发送 library://changed 失败：{err}");
    }
}

/// 只读放行淘金池需要的两条明确路径：data_root/pool_thumbs 与「已登记且启用」的缓存桶来源目录。
/// 绝不放行整个盘符，也绝不为未登记的任意目录开权限；放行失败只记录日志，不影响同步/入库。
pub(crate) fn allow_pool_asset_directories(app: &AppHandle, data_root: &Path) {
    let scope = app.asset_protocol_scope();
    let pool_thumbs = data_root.join(pool::POOL_THUMBS_DIR);
    if let Err(err) = std::fs::create_dir_all(&pool_thumbs) {
        eprintln!("[MemeDock] 创建 pool_thumbs 目录失败：{err}");
    }
    if let Err(err) = scope.allow_directory(&pool_thumbs, true) {
        eprintln!("[MemeDock] 放行 pool_thumbs 资源目录失败：{err}");
    }
    let cache_roots: Vec<String> = {
        let state = app.state::<AppState>();
        let db = state.lock_db();
        let mut stmt = match db.prepare("SELECT path FROM sync_sources WHERE source_type = 'qq_scan' AND enabled = 1") {
            Ok(stmt) => stmt,
            Err(err) => {
                eprintln!("[MemeDock] 读取已启用 QQ 来源失败：{err}");
                return;
            }
        };
        let rows = stmt.query_map([], |row| row.get::<_, String>(0));
        match rows {
            Ok(rows) => rows.filter_map(|row| row.ok()).filter(|path| pool::pool_bucket_for_directory(path).is_some()).collect(),
            Err(err) => {
                eprintln!("[MemeDock] 枚举已启用 QQ 来源失败：{err}");
                Vec::new()
            }
        }
    };
    for root in cache_roots {
        let path = Path::new(&root);
        if path.is_dir() {
            if let Err(err) = scope.allow_directory(path, true) {
                eprintln!("[MemeDock] 放行缓存目录 {root} 失败：{err}");
            }
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PinyinPreview {
    pub full: String,
    pub abbr: String,
}

/// 统一导入入口。图像解码与文件复制可能较慢，放到阻塞线程池，避免卡住 IPC。
#[tauri::command]
pub async fn import_files(
    app: AppHandle,
    paths: Vec<String>,
    category_id: Option<i64>,
    source_type: Option<String>,
) -> Result<ImportReport, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        // 与数据目录切换互斥：迁移数据期间不允许有导入继续写旧目录。
        let _operation = state.begin_shared_operation();
        let data_root = state.data_root();
        let report = importer::import_files(
            &state.db,
            &data_root,
            &paths,
            category_id,
            source_type.as_deref().unwrap_or("manual"),
        );
        if !report.imported.is_empty() { notify_library_changed(&app); }
        Ok::<ImportReport, AppError>(report)
    })
    .await
    .map_err(|err| AppError::internal(format!("导入任务执行异常：{err}")))?
}

/// 递归导入整个文件夹：遍历、魔数、过滤与入库全在 Rust 后端完成，实时推送 import://progress。
/// 外部拖入专用入口：沿用相同的去重入库管线，并按本次拖放目标追加分类 / 标签 / 收藏。
/// 同步、淘金池与普通导入继续使用 import_files，不受这里的补挂语义影响。
#[tauri::command]
pub async fn import_dropped_files(app: AppHandle, paths: Vec<String>, target: DropImportTarget) -> Result<DropImportReport, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state.begin_shared_operation();
        let data_root = state.data_root();
        let report = drop_import::import_dropped_files(&state.db, &data_root, &paths, target)?;
        if !report.import.imported.is_empty() || report.existing_supplemented > 0 {
            notify_library_changed(&app);
        }
        Ok::<DropImportReport, AppError>(report)
    })
    .await
    .map_err(|err| AppError::internal(format!("拖入导入任务执行异常：{err}")))?
}

#[tauri::command]
pub async fn import_folder(
    app: AppHandle,
    path: String,
    category_id: Option<i64>,
    min_size_kb: Option<u64>,
    min_dim_px: Option<u32>,
    operation_id: Option<String>,
) -> Result<ImportReport, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state.begin_shared_operation();
        let data_root = state.data_root();
        let options = ImportOptions::folder_defaults(min_size_kb, min_dim_px);
        let op_id = operation_id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| new_operation_id("folder"));
        let mut last_emit = 0usize;
        let report = importer::import_folder_with_progress(
            &state.db, &data_root, &path, category_id, "manual", options, &op_id,
            &mut |progress| {
                // importer 已做节流；这里在 done 时强制发送，确保前端一定收到最终汇总。
                if progress.phase == "done" || progress.scanned != last_emit {
                    last_emit = progress.scanned;
                    if let Err(err) = app.emit("import://progress", &progress) {
                        eprintln!("[MemeDock] 发送 import://progress 失败：{err}");
                    }
                }
            },
        );
        if !report.imported.is_empty() { notify_library_changed(&app); }
        Ok::<ImportReport, AppError>(report)
    })
    .await
    .map_err(|err| AppError::internal(format!("文件夹导入任务执行异常：{err}")))?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub fn search_stickers(
    state: State<'_, AppState>,
    query: Option<String>,
    smart_view: Option<String>,
    category_id: Option<i64>,
    uncategorized_only: Option<bool>,
    tag_ids: Option<Vec<i64>>,
    animated_only: Option<bool>,
    format: Option<String>,
    sort: Option<String>,
    include_hidden: Option<bool>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<SearchResult, AppError> {
    // 隐私隐藏分类属于后续里程碑；M3 先保留参数不改变现有可见性。
    let _ = include_hidden;
    let filter = SearchFilter {
        query,
        smart_view,
        category_id,
        uncategorized_only: uncategorized_only.unwrap_or(false),
        tag_ids: tag_ids.unwrap_or_default(),
        animated_only: animated_only.unwrap_or(false),
        format: format.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()),
        sort,
        limit: limit.unwrap_or(48),
        offset: offset.unwrap_or(0),
    };
    let db = state.lock_db();
    // 先取 DB 锁再读 data_root，确保切换目录后读到的路径与连接一致。
    let data_root = state.data_root();
    queries::search(&db, &filter, &data_root)
}

#[tauri::command]
pub fn get_library_stats(state: State<'_, AppState>) -> Result<LibraryStats, AppError> {
    let db = state.lock_db();
    let data_root = state.data_root();
    queries::library_stats(&db, &data_root)
}

#[tauri::command]
pub fn list_categories(state: State<'_, AppState>) -> Result<Vec<CategoryDto>, AppError> {
    let db = state.lock_db();
    queries::list_categories(&db)
}

#[tauri::command]
pub fn upsert_category(app: AppHandle, state: State<'_, AppState>, input: UpsertCategoryInput) -> Result<CategoryDto, AppError> {
    let result = { let db = state.lock_db(); queries::upsert_category(&db, &input, now_millis())? };
    notify_library_changed(&app);
    Ok(result)
}

/// v7：删除任意分类（含历史 id=1），非空分类必须由前端让用户选择去向：
/// mode = "migrate"（迁移到 target_category_id）/ "uncategorize"（仅取消本分类归属，保留表情）/ "trash"（移入回收站）。
#[tauri::command]
pub fn delete_category(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    mode: Option<String>,
    target_category_id: Option<i64>,
) -> Result<queries::DeleteCategoryResult, AppError> {
    let mode = DeleteCategoryMode::parse(mode.as_deref())?;
    let result = { let db = state.lock_db(); queries::delete_category(&db, id, mode, target_category_id, now_millis())? };
    notify_library_changed(&app);
    Ok(result)
}

#[tauri::command]
pub fn reorder_categories(app: AppHandle, state: State<'_, AppState>, ids: Vec<i64>) -> Result<Vec<CategoryDto>, AppError> {
    let result = { let db = state.lock_db(); queries::reorder_categories(&db, &ids)? };
    notify_library_changed(&app);
    Ok(result)
}

#[tauri::command]
pub fn list_tags(state: State<'_, AppState>) -> Result<Vec<TagDto>, AppError> {
    let db = state.lock_db();
    queries::list_tags(&db)
}

#[tauri::command]
pub fn upsert_tag(app: AppHandle, state: State<'_, AppState>, input: UpsertTagInput) -> Result<TagDto, AppError> {
    let result = { let db = state.lock_db(); queries::upsert_tag(&db, &input)? };
    notify_library_changed(&app);
    Ok(result)
}

/// 持久化迷你窗长按调整后的标签胶囊顺序；必须提交全部标签的一个排列。
#[tauri::command]
pub fn reorder_tags(app: AppHandle, state: State<'_, AppState>, ids: Vec<i64>) -> Result<Vec<TagDto>, AppError> {
    let result = { let db = state.lock_db(); queries::reorder_tags(&db, &ids)? };
    notify_library_changed(&app);
    Ok(result)
}

#[tauri::command]
pub fn delete_tag(app: AppHandle, state: State<'_, AppState>, id: i64) -> Result<usize, AppError> {
    let deleted = { let db = state.lock_db(); queries::delete_tag(&db, id)? };
    if deleted > 0 { notify_library_changed(&app); }
    Ok(deleted)
}

#[tauri::command]
pub fn get_sticker_detail(state: State<'_, AppState>, id: i64) -> Result<StickerDto, AppError> {
    let db = state.lock_db();
    let data_root = state.data_root();
    let mut dto = queries::get_sticker_detail(&db, id)?;
    queries::fill_abs_paths(&mut dto, &data_root);
    Ok(dto)
}

#[tauri::command]
pub fn update_sticker(app: AppHandle, state: State<'_, AppState>, input: UpdateStickerInput) -> Result<StickerDto, AppError> {
    let dto = {
        let db = state.lock_db();
        let data_root = state.data_root();
        let mut dto = queries::update_sticker(&db, &input, now_millis())?;
        queries::fill_abs_paths(&mut dto, &data_root);
        dto
    };
    if input.is_favorite.is_some() {
        // 仅供迷你窗原地同步收藏状态；普通 library://changed 仍负责其他页面刷新。
        if let Err(err) = app.emit("library://favorite-changed", &dto) {
            eprintln!("[MemeDock] 广播收藏状态失败：{err}");
        }
    }
    notify_library_changed(&app);
    Ok(dto)
}

#[tauri::command]
pub fn batch_update_stickers(app: AppHandle, state: State<'_, AppState>, input: BatchUpdateInput) -> Result<usize, AppError> {
    let changed = { let db = state.lock_db(); queries::batch_update_stickers(&db, &input, now_millis())? };
    if changed > 0 { notify_library_changed(&app); }
    Ok(changed)
}

#[tauri::command]
pub fn delete_stickers(app: AppHandle, state: State<'_, AppState>, ids: Vec<i64>, permanent: bool) -> Result<DeleteStickersResult, AppError> {
    let result = {
        let db = state.lock_db();
        let data_root = state.data_root();
        queries::delete_stickers(&db, &data_root, &ids, permanent, now_millis())?
    };
    if result.deleted > 0 { notify_library_changed(&app); }
    Ok(result)
}

#[tauri::command]
pub fn restore_stickers(app: AppHandle, state: State<'_, AppState>, ids: Vec<i64>) -> Result<usize, AppError> {
    let restored = { let db = state.lock_db(); queries::restore_stickers(&db, &ids, now_millis())? };
    if restored > 0 { notify_library_changed(&app); }
    Ok(restored)
}

#[tauri::command]
pub fn reveal_in_explorer(state: State<'_, AppState>, id: i64) -> Result<(), AppError> {
    let mut dto = {
        let db = state.lock_db();
        let data_root = state.data_root();
        let mut dto = queries::get_sticker_detail(&db, id)?;
        queries::fill_abs_paths(&mut dto, &data_root);
        dto
    };
    let _ = &mut dto;
    platform::reveal_in_file_manager(Path::new(&dto.file_abs_path))
}

#[tauri::command]
pub fn copy_sticker_to_clipboard(state: State<'_, AppState>, id: i64) -> Result<(), AppError> {
    let path = {
        let db = state.lock_db();
        let data_root = state.data_root();
        let mut dto = queries::get_sticker_detail(&db, id)?;
        queries::fill_abs_paths(&mut dto, &data_root);
        dto.file_abs_path
    };
    platform::write_sticker_clipboard(Path::new(&path), ClipboardMode::FileDrop)
        .map_err(|err| AppError::coded("clipboard_error", format!("复制原图到剪贴板失败：{err}")))
}

#[tauri::command]
pub fn preview_pinyin(text: String) -> PinyinPreview {
    let (full, abbr) = queries::preview_pinyin(&text);
    PinyinPreview { full, abbr }
}

#[tauri::command]
pub async fn probe_qq_sources(manual_paths: Option<Vec<String>>) -> Result<QqProbeResult, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        Ok::<QqProbeResult, AppError>(sync::qq_probe::probe_qq_sources(&manual_paths.unwrap_or_default()))
    })
    .await
    .map_err(|err| AppError::internal(format!("QQ 目录探测任务执行异常：{err}")))?
}

#[tauri::command]
pub async fn sync_qq_directories(app: AppHandle, input: QqSyncInput) -> Result<QqSyncResult, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state.begin_shared_operation();
        // 与后台自动增量、迷你窗同步共用同一把 QQ 入库串行锁，避免同一目录并发扫入。
        let _gate = sync::lock_qq_sync();
        let data_root = state.data_root();
        let mut last_phase = String::new();
        let mut last_scanned = usize::MAX;
        let result = sync::perform_qq_sync(&state.db, &data_root, &input, &mut |progress| {
            if progress.phase == "done" || progress.phase != last_phase || progress.scanned != last_scanned {
                last_phase = progress.phase.clone();
                last_scanned = progress.scanned;
                if let Err(err) = app.emit("sync://progress", &progress) {
                    eprintln!("[MemeDock] 发送 sync://progress 失败：{err}");
                }
            }
        })?;
        if !result.report.imported.is_empty() || result.updated_categories > 0 { notify_library_changed(&app); }
        // 新登记/重新启用的缓存桶来源目录只在这里追加放行，失败不影响同步结果。
        let data_root_after = app.state::<AppState>().data_root();
        allow_pool_asset_directories(&app, &data_root_after);
        Ok::<QqSyncResult, AppError>(result)
    })
    .await
    .map_err(|err| AppError::internal(format!("QQ 同步任务执行异常：{err}")))?
}

/// 只读试算：按已入库表情的 source_ref 匹配来源桶，不创建分类、不改任何记录。
#[tauri::command]
pub fn preview_qq_reclassify(state: State<'_, AppState>) -> Result<sync::reclassify::QqReclassifyPreviewDto, AppError> {
    let db = state.lock_db();
    sync::reclassify::preview_qq_reclassify(&db)
}

/// 用户确认后执行：只更新 qq_scan 行的 category_id / updated_at，事务内按需创建缺失的目标分类。
#[tauri::command]
pub async fn apply_qq_reclassify(app: AppHandle) -> Result<sync::reclassify::QqReclassifyApplyResult, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state.begin_shared_operation();
        let result = {
            let db = state.lock_db();
            sync::reclassify::apply_qq_reclassify(&db)?
        };
        if result.moved_count > 0 { notify_library_changed(&app); }
        Ok::<sync::reclassify::QqReclassifyApplyResult, AppError>(result)
    })
    .await
    .map_err(|err| AppError::internal(format!("按来源重新分拣任务执行异常：{err}")))?
}

#[tauri::command]
pub fn list_sync_logs(state: State<'_, AppState>, limit: Option<i64>) -> Result<Vec<SyncLogDto>, AppError> {
    let db = state.lock_db();
    sync::list_sync_logs(&db, limit)
}

#[tauri::command]
pub fn list_sync_sources(state: State<'_, AppState>) -> Result<Vec<SyncSourceDto>, AppError> {
    let db = state.lock_db();
    sync::list_sync_sources(&db)
}

/// 只允许用户显式调整已入库 QQ 来源的启用/自动监听开关；后台服务只读取 enabled && auto_watch 的 QQ 来源。
#[tauri::command]
pub fn update_sync_source(
    app: AppHandle,
    state: State<'_, AppState>,
    id: i64,
    patch: SyncSourcePatch,
) -> Result<SyncSourceDto, AppError> {
    let updated = {
        let db = state.lock_db();
        sync::update_sync_source(&db, id, &patch)?
    };
    sync::auto_sync::notify_watch_config_changed();
    let data_root = state.data_root();
    allow_pool_asset_directories(&app, &data_root);
    Ok(updated)
}

/// 迷你窗「同步」按钮：后台增量扫描所有已启用的 QQ 来源（不受 auto_watch 勾选影响），不打开管理窗口。
#[tauri::command]
pub async fn sync_enabled_qq_sources(app: AppHandle) -> Result<AutoSyncOutcome, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let outcome = sync::auto_sync::sync_candidates_with_app(&app, false);
        if outcome.imported_count > 0 || outcome.updated_categories > 0 {
            notify_library_changed(&app);
        }
        Ok::<AutoSyncOutcome, AppError>(outcome)
    })
    .await
    .map_err(|err| AppError::internal(format!("后台增量同步任务执行异常：{err}")))?
}

// ---------------------------------------------------------------------------
// QQ 淘金池（零拷贝索引）IPC：只操作 cache_pool_items / pool_thumbs，绝不改动 QQ 缓存原文件。
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_cache_pool_items(
    app: AppHandle,
    input: Option<pool::ListPoolInput>,
) -> Result<pool::PoolPage, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state.begin_shared_operation();
        let data_root = state.data_root();
        pool::list_pool_items(&state.db, &data_root, &input.unwrap_or_default())
    })
    .await
    .map_err(|err| AppError::internal(format!("读取淘金池任务执行异常：{err}")))?
}

#[tauri::command]
pub async fn ensure_pool_thumbs(
    app: AppHandle,
    ids: Vec<i64>,
    force_retry: Option<bool>,
) -> Result<pool::EnsurePoolThumbsResult, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state.begin_shared_operation();
        let data_root = state.data_root();
        pool::ensure_pool_thumbs(&state.db, &data_root, &ids, force_retry.unwrap_or(false))
    })
    .await
    .map_err(|err| AppError::internal(format!("生成淘金池缩略图任务执行异常：{err}")))?
}

#[tauri::command]
pub async fn promote_pool_items(
    app: AppHandle,
    ids: Vec<i64>,
    target_category_id: Option<i64>,
    mark_favorite: Option<bool>,
) -> Result<pool::PromotePoolResult, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state.begin_shared_operation();
        let data_root = state.data_root();
        let result = pool::promote_pool_items(&state.db, &data_root, &ids, target_category_id, mark_favorite.unwrap_or(false))?;
        // 只有精选主库真的新增了表情才广播；已存在同哈希只是去重关联，不改既有主库记录。
        if result.promoted > 0 {
            notify_library_changed(&app);
        }
        Ok::<pool::PromotePoolResult, AppError>(result)
    })
    .await
    .map_err(|err| AppError::internal(format!("淘金池收入精选任务执行异常：{err}")))?
}

/// 淘金池卡片右下角 ❤️：只控制智能视图「收藏」。未入库时一并收入主库（不指定分类）；取消收藏不移除主库记录。
/// favorite 省略时按当前收藏状态取反；显式 true/false 用于批量/幂等操作。返回后前端刷新当前页以同步亮暗。
#[tauri::command]
pub async fn toggle_pool_favorite(
    app: AppHandle,
    ids: Vec<i64>,
    favorite: Option<bool>,
) -> Result<pool::PoolToggleResult, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state.begin_shared_operation();
        let data_root = state.data_root();
        let result = pool::toggle_pool_flag(&state.db, &data_root, &ids, pool::PoolFlag::Favorite, favorite)?;
        if result.changed > 0 {
            notify_library_changed(&app);
        }
        Ok::<pool::PoolToggleResult, AppError>(result)
    })
    .await
    .map_err(|err| AppError::internal(format!("淘金池收藏切换任务执行异常：{err}")))?
}

/// 淘金池卡片 ⭐：联动顶栏「默认收入分类」。category_id = None 表示「不指定分类」：点亮仅把图收入主库（无分类），
/// 已在主库则保持点亮。included 省略时按该分类下的当前归属取反；显式 true/false 用于批量幂等操作。
#[tauri::command]
pub async fn toggle_pool_category(
    app: AppHandle,
    ids: Vec<i64>,
    category_id: Option<i64>,
    included: Option<bool>,
) -> Result<pool::PoolToggleResult, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state.begin_shared_operation();
        let data_root = state.data_root();
        let result = pool::toggle_pool_flag(&state.db, &data_root, &ids, pool::PoolFlag::Category(category_id), included)?;
        if result.changed > 0 {
            notify_library_changed(&app);
        }
        Ok::<pool::PoolToggleResult, AppError>(result)
    })
    .await
    .map_err(|err| AppError::internal(format!("淘金池分类开关任务执行异常：{err}")))?
}

/// 把淘金池条目长按拖到标签胶囊：未入库则收入主库并追加标签，已入库则只追加该标签。
#[tauri::command]
pub async fn tag_pool_items(app: AppHandle, id: i64, tag_id: i64) -> Result<pool::PoolTagResult, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state.begin_shared_operation();
        let data_root = state.data_root();
        let result = pool::tag_pool_items(&state.db, &data_root, id, tag_id)?;
        if result.changed > 0 {
            notify_library_changed(&app);
        }
        Ok::<pool::PoolTagResult, AppError>(result)
    })
    .await
    .map_err(|err| AppError::internal(format!("淘金池标签归类任务执行异常：{err}")))?
}

#[tauri::command]
pub fn ignore_pool_items(state: State<'_, AppState>, ids: Vec<i64>) -> Result<usize, AppError> {
    let _operation = state.begin_shared_operation();
    pool::ignore_pool_items(&state.db, &ids)
}

#[tauri::command]
pub fn restore_pool_items(state: State<'_, AppState>, ids: Vec<i64>) -> Result<usize, AppError> {
    let _operation = state.begin_shared_operation();
    pool::restore_pool_items(&state.db, &ids)
}

#[tauri::command]
pub async fn cleanup_missing_pool_items(app: AppHandle) -> Result<pool::CleanupPoolResult, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state.begin_shared_operation();
        let data_root = state.data_root();
        pool::cleanup_missing_pool_items(&state.db, &data_root)
    })
    .await
    .map_err(|err| AppError::internal(format!("清理淘金池失效索引任务执行异常：{err}")))?
}

/// 旧库瘦身只读试算：不写库、不删文件，供前端向导预览。
#[tauri::command]
pub async fn preview_qq_slimming(app: AppHandle) -> Result<slim::QqSlimPreview, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let data_root = state.data_root();
        slim::preview_qq_slimming(&state.db, &data_root)
    })
    .await
    .map_err(|err| AppError::internal(format!("旧库瘦身试算任务执行异常：{err}")))?
}

/// 旧库瘦身确认执行：必须显式传入 confirm=true（前端二次确认后才会传），否则拒绝。
#[tauri::command]
pub async fn apply_qq_slimming(app: AppHandle, confirm: bool) -> Result<slim::QqSlimApplyResult, AppError> {
    if !confirm {
        return Err(AppError::coded("confirmation_required", "旧库瘦身需要用户明确确认后才能执行"));
    }
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _operation = state.begin_shared_operation();
        let data_root = state.data_root();
        let result = slim::apply_qq_slimming(&state.db, &data_root)?;
        if result.migrated > 0 {
            notify_library_changed(&app);
        }
        Ok::<slim::QqSlimApplyResult, AppError>(result)
    })
    .await
    .map_err(|err| AppError::internal(format!("旧库瘦身任务执行异常：{err}")))?
}
