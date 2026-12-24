//! 迷你窗口生命周期：全局快捷键、托盘/快捷键呼出、DPI 安全定位、失焦图钉状态。
//! M2 仅负责 M2 范围（呼出/收起/发送），不涉及 M3 的拼音检索或分类管理。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use crate::error::AppError;
use crate::platform::{self, WindowHandle};
use crate::settings::{self, MiniSettings};
use crate::state::AppState;

pub const MINI_LABEL: &str = "mini";
pub const TRAY_ID: &str = "main-tray";
/// 迷你窗口设计逻辑尺寸（未缩放 DIP）；实际物理尺寸按目标显示器缩放。
pub const DEFAULT_MINI_WIDTH: f64 = settings::DEFAULT_MINI_WIDTH as f64;
pub const DEFAULT_MINI_HEIGHT: f64 = settings::DEFAULT_MINI_HEIGHT as f64;
/// 尺寸变化防抖；隐藏/关闭/退出时立即 flush。
pub const WINDOW_SIZE_SAVE_DEBOUNCE: Duration = Duration::from_millis(400);
/// 光标右下偏移（逻辑像素），再按目标显示器 scale factor 换算成物理像素。
pub const CURSOR_OFFSET_LOGICAL: f64 = 12.0;

/// 全局快捷键注册状态（冲突时注册失败，但不能静默）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyStatus {
    pub hotkey: String,
    pub registered: bool,
    pub conflict: Option<String>,
}

/// 事件 `hotkey://conflict` 的负载，与 DESIGN 契约一致。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyConflictPayload {
    pub hotkey: String,
    pub message: String,
}

/// `get_mini_bootstrap` 返回值：前端一次拿到初始状态，而不必调用 M3 的 get_settings。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MiniBootstrap {
    pub hotkey: String,
    pub hotkey_registered: bool,
    pub hotkey_conflict: Option<String>,
    pub pinned: bool,
    pub hover_play_delay_ms: u64,
    pub clipboard_mode: String,
    pub auto_paste: bool,
    pub auto_paste_delay_ms: u64,
    pub auto_hide_on_send: bool,
    pub auto_sync_on_startup: bool,
    pub auto_watch_sync: bool,
    pub auto_watch_poll_ms: u64,
    pub auto_watch_debounce_ms: u64,
    pub mini_layout_mode: String,
    pub mini_tile_density: String,
    pub mini_fixed_cols: u64,
    pub mini_page_mode: String,
    pub mini_page_size: u64,
    pub mini_visibility_mode: String,
    pub mini_hover_preview_enabled: bool,
    pub mini_hover_preview_delay_ms: u64,
    pub main_layout_mode: String,
    pub main_tile_density: String,
    pub main_fixed_cols: Option<u64>,
    pub mini_window_width: u64,
    pub mini_window_height: u64,
    /// 迷你窗可见的智能视图（默认常用/最近/收藏，不默认展示全部与未分类）与隐藏分类。
    pub mini_visible_smart_views: Vec<String>,
    pub mini_hidden_category_ids: Vec<i64>,
    pub mini_show_tags_bar: bool,
}

/// 独立于 `AppState` 管理的迷你窗口状态；不改动 `AppState::new` 的签名与数据目录逻辑。
pub struct MiniState {
    pinned: AtomicBool,
    prev_hwnd: Mutex<Option<WindowHandle>>,
    /// 自动粘贴过渡保护：置位期间禁止 blur_hide/快捷键中间态收起，也不发 mini://hidden。
    is_sending_paste: AtomicBool,
    hotkey: Mutex<HotkeyStatus>,
    /// 最近一次有效可见窗口逻辑尺寸（待防抖写盘）；不覆盖 SQLite 中已落盘的有效值。
    window_size: Mutex<WindowSizeBuffer>,
}

#[derive(Debug, Default)]
struct WindowSizeBuffer {
    width: u64,
    height: u64,
    generation: u64,
    worker_running: bool,
    worker_token: u64,
}

impl Default for MiniState {
    fn default() -> Self {
        Self::new()
    }
}

impl MiniState {
    pub fn new() -> Self {
        Self {
            pinned: AtomicBool::new(false),
            prev_hwnd: Mutex::new(None),
            is_sending_paste: AtomicBool::new(false),
            hotkey: Mutex::new(HotkeyStatus {
                hotkey: settings::DEFAULT_HOTKEY.to_string(),
                registered: false,
                conflict: None,
            }),
            window_size: Mutex::new(WindowSizeBuffer::default()),
        }
    }

    pub fn pinned(&self) -> bool {
        self.pinned.load(Ordering::SeqCst)
    }

    pub fn set_pinned(&self, pinned: bool) {
        self.pinned.store(pinned, Ordering::SeqCst);
    }

    pub fn set_prev_hwnd(&self, handle: Option<WindowHandle>) {
        *self.prev_hwnd.lock().unwrap_or_else(|poison| poison.into_inner()) = handle;
    }

    pub fn prev_hwnd(&self) -> Option<WindowHandle> {
        *self.prev_hwnd.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn is_sending_paste(&self) -> bool {
        self.is_sending_paste.load(Ordering::SeqCst)
    }

    /// 进入一次自动粘贴过渡；同一时间只允许一个发送流程。Drop 时自动清标志。
    pub fn try_begin_paste(&self) -> Option<PasteTransitionGuard<'_>> {
        self.is_sending_paste
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| PasteTransitionGuard { state: self })
    }

    pub fn hotkey_status(&self) -> HotkeyStatus {
        self.hotkey.lock().unwrap_or_else(|poison| poison.into_inner()).clone()
    }

    pub fn set_hotkey_status(&self, status: HotkeyStatus) {
        *self.hotkey.lock().unwrap_or_else(|poison| poison.into_inner()) = status;
    }
}

/// 过滤隐藏/最小化/0×0/拖动中的过小伪尺寸，换算成逻辑尺寸后调度 400ms 防抖写盘。
/// 纯换算/过滤：隐藏、最小化、0×0、拖动中的过小伪尺寸不进入防抖缓冲；
/// 正常事件按窗口 DPI 从物理像素换算为逻辑像素，再夹到设置允许的范围。
pub fn logical_window_size_for_save(
    physical_width: u32, physical_height: u32, scale: f64, visible: bool, minimized: bool,
) -> Option<(u64, u64)> {
    if physical_width == 0 || physical_height == 0 || !visible || minimized { return None; }
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let logical_width = f64::from(physical_width) / scale;
    let logical_height = f64::from(physical_height) / scale;
    if !logical_width.is_finite() || !logical_height.is_finite()
        || logical_width < settings::MIN_MINI_WIDTH as f64 * 0.5
        || logical_height < settings::MIN_MINI_HEIGHT as f64 * 0.5 { return None; }
    Some((
        settings::clamp_window_width(logical_width.round() as i64),
        settings::clamp_window_height(logical_height.round() as i64),
    ))
}

pub fn schedule_window_size_save(app: &AppHandle, physical_width: u32, physical_height: u32) {
    if physical_width == 0 || physical_height == 0 { return; }
    let Some(window) = app.get_webview_window(MINI_LABEL) else { return; };
    let hwnd = mini_window_handle(&window);
    let visible = platform::is_window_visible(hwnd);
    let minimized = platform::is_window_minimized(hwnd);
    let scale = window.scale_factor().ok().filter(|value| value.is_finite() && *value > 0.0).unwrap_or(1.0);
    let Some((width, height)) = logical_window_size_for_save(physical_width, physical_height, scale, visible, minimized) else { return; };
    let mini = app.state::<MiniState>();
    let mut buffer = mini.window_size.lock().unwrap_or_else(|poison| poison.into_inner());
    if buffer.width == width && buffer.height == height && (buffer.generation != 0 || buffer.worker_running) { return; }
    buffer.width = width;
    buffer.height = height;
    buffer.generation = buffer.generation.wrapping_add(1);
    if buffer.worker_running { return; }
    buffer.worker_running = true;
    buffer.worker_token = buffer.worker_token.wrapping_add(1);
    let token = buffer.worker_token;
    drop(buffer);
    let worker_app = app.clone();
    std::thread::spawn(move || window_size_worker(worker_app, token));
}

fn persist_window_size(app: &AppHandle, width: u64, height: u64) {
    let state = app.state::<AppState>();
    let db = state.lock_db();
    if let Err(err) = settings::write_mini_window_size(&db, width as f64, height as f64) {
        eprintln!("[MemeDock] 保存迷你窗口尺寸失败：{err}");
    }
}

/// 单飞防抖线程：生成号变化说明仍有拖动事件，继续等下一轮；稳定 400ms 后落盘。
fn window_size_worker(app: AppHandle, token: u64) {
    loop {
        std::thread::sleep(WINDOW_SIZE_SAVE_DEBOUNCE);
        let snapshot = {
            let mini = app.state::<MiniState>();
            let mut buffer = mini.window_size.lock().unwrap_or_else(|poison| poison.into_inner());
            if !buffer.worker_running || buffer.worker_token != token { return; }
            if buffer.generation != 0 {
                buffer.generation = 0;
                let size = (buffer.width, buffer.height);
                buffer.width = 0;
                buffer.height = 0;
                buffer.worker_running = false;
                Some(size)
            } else { None }
        };
        if let Some((width, height)) = snapshot {
            if width > 0 && height > 0 { persist_window_size(&app, width, height); }
            return;
        }
    }
}

/// 隐藏/关闭/退出或修改尺寸前立刻写入挂起值；同时使旧防抖线程失效，避免旧值回写。
pub fn flush_pending_window_size(app: &AppHandle) {
    let snapshot = {
        let mini = app.state::<MiniState>();
        let mut buffer = mini.window_size.lock().unwrap_or_else(|poison| poison.into_inner());
        buffer.worker_running = false;
        buffer.worker_token = buffer.worker_token.wrapping_add(1);
        buffer.generation = buffer.generation.wrapping_add(1);
        let size = (buffer.width, buffer.height);
        buffer.width = 0;
        buffer.height = 0;
        size
    };
    if snapshot.0 > 0 && snapshot.1 > 0 { persist_window_size(app, snapshot.0, snapshot.1); }
}

/// 仅用 Win32 真实可见性判定窗口是否属于“切换时收起”。
pub struct PasteTransitionGuard<'a> {
    state: &'a MiniState,
}

impl Drop for PasteTransitionGuard<'_> {
    fn drop(&mut self) {
        self.state.is_sending_paste.store(false, Ordering::SeqCst);
    }
}

/// 仅用 Win32 真实可见性判定窗口是否属于"切换时收起"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MiniToggleAction {
    Hide,
    Show,
    /// 窗口当前处于发送粘贴的内部隐藏过渡期，此时不把中间态当作可呼出状态。
    IgnoreTransition,
}

/// Alt+E 判定不依赖焦点：真实可见一律隐藏（包括 SW_SHOWNOACTIVATE 后的可见未聚焦）。
pub fn toggle_action(real_visible: bool, sending_paste: bool) -> MiniToggleAction {
    if real_visible {
        MiniToggleAction::Hide
    } else if sending_paste {
        MiniToggleAction::IgnoreTransition
    } else {
        MiniToggleAction::Show
    }
}

fn mini_window_handle(window: &WebviewWindow) -> WindowHandle {
    window.hwnd().map(|handle| handle.0 as WindowHandle).unwrap_or(0)
}

/// 物理像素矩形（可为负坐标：位于主屏左侧或上方的副屏）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

/// 计算出的迷你窗口最终物理位置与尺寸；保证完整落在 work area 内。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// 一个显示器的物理边界、工作区（扣除任务栏）和缩放因子。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorInfo {
    pub bounds: Rect,
    pub work: Rect,
    pub scale_factor: f64,
}

fn rect_contains(rect: Rect, x: f64, y: f64) -> bool {
    if !x.is_finite() || !y.is_finite() || rect.width == 0 || rect.height == 0 {
        return false;
    }
    let left = rect.x as f64;
    let top = rect.y as f64;
    let right = left + rect.width as f64;
    let bottom = top + rect.height as f64;
    x >= left && x < right && y >= top && y < bottom
}

fn rect_distance_sq(rect: Rect, x: f64, y: f64) -> f64 {
    let left = rect.x as f64;
    let right = left + rect.width as f64;
    let top = rect.y as f64;
    let bottom = top + rect.height as f64;
    let dx = if x < left {
        left - x
    } else if x > right {
        x - right
    } else {
        0.0
    };
    let dy = if y < top {
        top - y
    } else if y > bottom {
        y - bottom
    } else {
        0.0
    };
    dx * dx + dy * dy
}

/// 选择光标所在显示器：优先用物理 bounds 命中（包含负坐标副屏），否则取距离最近的显示器。
/// 空列表返回 None；坐标非有限值（NaN/inf）时回退到第一个显示器。
pub fn pick_monitor(monitors: &[MonitorInfo], cursor: (f64, f64)) -> Option<usize> {
    if monitors.is_empty() {
        return None;
    }
    if !cursor.0.is_finite() || !cursor.1.is_finite() {
        return Some(0);
    }
    if let Some(index) = monitors.iter().position(|monitor| rect_contains(monitor.bounds, cursor.0, cursor.1)) {
        return Some(index);
    }
    monitors
        .iter()
        .enumerate()
        .min_by(|(left_index, left), (right_index, right)| {
            rect_distance_sq(left.bounds, cursor.0, cursor.1)
                .total_cmp(&rect_distance_sq(right.bounds, cursor.0, cursor.1))
                .then_with(|| left_index.cmp(right_index))
        })
        .map(|(index, _)| index)
}

/// 把逻辑尺寸换算成目标显示器的物理像素尺寸；无效的 scale factor 回退为 1.0。
pub fn physical_size_for_scale(logical_width: f64, logical_height: f64, target_scale: f64) -> Size {
    let scale = if target_scale.is_finite() && target_scale > 0.0 { target_scale } else { 1.0 };
    let width = (logical_width * scale).round().clamp(1.0, u32::MAX as f64) as u32;
    let height = (logical_height * scale).round().clamp(1.0, u32::MAX as f64) as u32;
    Size { width, height }
}

/// 在给定显示器工作区中放置弹窗。
///
/// - `work` / `desired` / `cursor` / `offset` 全部是物理像素；
/// - 窗口大于工作区时先收缩到工作区尺寸（不会超出任务栏或屏幕）；
/// - 以光标右下偏移为锚点，再在两个轴上 clamp 到工作区（支持负坐标副屏与高 DPI）；
/// - 光标坐标非有限值时退回到工作区正中。
pub fn place_popup(work: Rect, desired: Size, cursor: (f64, f64), offset: i32) -> Placement {
    let desired_width = desired.width.max(1);
    let desired_height = desired.height.max(1);
    if work.width == 0 || work.height == 0 {
        // 异常/尚未初始化的工作区：至少返回有限尺寸，不 panic、不除零。
        return Placement {
            x: work.x,
            y: work.y,
            width: desired_width,
            height: desired_height,
        };
    }

    let width = desired_width.min(work.width);
    let height = desired_height.min(work.height);
    let left = i64::from(work.x);
    let top = i64::from(work.y);
    let right = left + i64::from(work.width);
    let bottom = top + i64::from(work.height);
    // 正常情况 max_x >= left、max_y >= top；再与 i32 边界取小，防止异常超大工作区在转换时溢出。
    let max_x = (right - i64::from(width)).min(i64::from(i32::MAX));
    let max_y = (bottom - i64::from(height)).min(i64::from(i32::MAX));

    let cursor_is_finite = cursor.0.is_finite() && cursor.1.is_finite();
    let (raw_x, raw_y) = if cursor_is_finite {
        // f64 as i64 在 Rust 中饱和转换，极大/极小值不会回绕。
        let anchor_x = cursor.0.round() as i64;
        let anchor_y = cursor.1.round() as i64;
        (anchor_x.saturating_add(i64::from(offset)), anchor_y.saturating_add(i64::from(offset)))
    } else {
        (left + (i64::from(work.width) - i64::from(width)) / 2, top + (i64::from(work.height) - i64::from(height)) / 2)
    };
    let x = raw_x.clamp(left, max_x) as i32;
    let y = raw_y.clamp(top, max_y) as i32;
    Placement { x, y, width, height }
}

fn monitor_infos(app: &AppHandle) -> Vec<MonitorInfo> {
    app.available_monitors()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|monitor| {
            let position = monitor.position();
            let size = monitor.size();
            if size.width == 0 || size.height == 0 {
                return None;
            }
            let bounds = Rect {
                x: position.x,
                y: position.y,
                width: size.width,
                height: size.height,
            };
            // work_area 已扣除任务栏，坐标与尺寸均为物理像素；个别平台可能返回全零，此时退回 bounds。
            let area = monitor.work_area();
            let work = if area.size.width > 0 && area.size.height > 0 {
                Rect {
                    x: area.position.x,
                    y: area.position.y,
                    width: area.size.width,
                    height: area.size.height,
                }
            } else {
                bounds
            };
            let raw_scale = monitor.scale_factor();
            let scale_factor = if raw_scale.is_finite() && raw_scale > 0.0 { raw_scale } else { 1.0 };
            Some(MonitorInfo {
                bounds,
                work,
                scale_factor,
            })
        })
        .collect()
}

/// 只从 SQLite settings 读取逻辑尺寸，绝不把尚未稳定的窗口当前尺寸写回。
fn persisted_logical_size(app: &AppHandle) -> (f64, f64) {
    let state = app.state::<AppState>();
    let db = state.lock_db();
    match settings::read_mini_settings(&db) {
        Ok(saved) => (
            settings::clamp_window_width(saved.mini_window_width as i64) as f64,
            settings::clamp_window_height(saved.mini_window_height as i64) as f64,
        ),
        Err(_) => (DEFAULT_MINI_WIDTH, DEFAULT_MINI_HEIGHT),
    }
}

/// 设置弹层「应用」：夹取逻辑尺寸、按所在显示器 DPI/工作区换算，立刻移动并调整真实窗口，再写 SQLite。
pub fn apply_mini_window_size(app: &AppHandle, width: i64, height: i64) -> Result<(), AppError> {
    flush_pending_window_size(app);
    let window = app.get_webview_window(MINI_LABEL)
        .ok_or_else(|| AppError::coded("mini_window_missing", "迷你窗口尚未创建"))?;
    let logical_width = settings::clamp_window_width(width) as f64;
    let logical_height = settings::clamp_window_height(height) as f64;
    let monitors = monitor_infos(app);
    let cursor = app.cursor_position().ok().map(|p| (p.x, p.y));
    let window_anchor = window.outer_position().ok().and_then(|position| {
        let size = window.outer_size().ok()?;
        Some((f64::from(position.x) + f64::from(size.width) / 2.0, f64::from(position.y) + f64::from(size.height) / 2.0))
    });
    let anchor = window_anchor.or(cursor);
    let index = anchor.and_then(|point| pick_monitor(&monitors, point)).unwrap_or(0);
    let (work, scale) = match monitors.get(index) {
        Some(monitor) => (monitor.work, monitor.scale_factor),
        // 极少数平台拿不到显示器：仍按当前缩放应用逻辑尺寸，不伪造工作区上限。
        None => {
            let fallback_scale = window.scale_factor().ok().filter(|v| v.is_finite() && *v > 0.0).unwrap_or(1.0);
            (Rect { x: 0, y: 0, width: u32::MAX / 2, height: u32::MAX / 2 }, fallback_scale)
        }
    };
    let desired = physical_size_for_scale(logical_width, logical_height, scale);
    let capped = Size { width: desired.width.min(work.width.max(1)), height: desired.height.min(work.height.max(1)) };
    let placement = place_popup(work, capped, anchor.unwrap_or((f64::NAN, f64::NAN)), 0);
    window.set_position(PhysicalPosition::new(placement.x, placement.y))
        .map_err(|err| AppError::internal(format!("设置迷你窗口位置失败：{err}")))?;
    window.set_size(PhysicalSize::new(placement.width, placement.height))
        .map_err(|err| AppError::internal(format!("设置迷你窗口尺寸失败：{err}")))?;
    let actual_width = f64::from(placement.width) / scale;
    let actual_height = f64::from(placement.height) / scale;
    let state = app.state::<AppState>();
    let db = state.lock_db();
    settings::write_mini_window_size(&db, actual_width, actual_height)?;
    Ok(())
}

/// 依据鼠标所在显示器的工作区、该显示器 scale factor 与 SQLite 中保存的逻辑尺寸定位迷你窗口。
fn position_mini_window(app: &AppHandle, window: &WebviewWindow) -> Result<Placement, String> {
    let monitors = monitor_infos(app);
    if monitors.is_empty() {
        return Err("未找到可用显示器".to_string());
    }
    let cursor_raw = app.cursor_position().ok().map(|position| (position.x, position.y));
    let monitor_index = cursor_raw.and_then(|cursor| pick_monitor(&monitors, cursor)).unwrap_or(0);
    let monitor = monitors[monitor_index];
    let cursor = cursor_raw
        .filter(|(x, y)| x.is_finite() && y.is_finite())
        .unwrap_or((
            f64::from(monitor.work.x) + f64::from(monitor.work.width) / 2.0,
            f64::from(monitor.work.y) + f64::from(monitor.work.height) / 2.0,
        ));

    let (logical_width, logical_height) = persisted_logical_size(app);
    let desired = physical_size_for_scale(logical_width, logical_height, monitor.scale_factor);
    let offset = (CURSOR_OFFSET_LOGICAL * monitor.scale_factor).round() as i32;
    let placement = place_popup(monitor.work, desired, cursor, offset);

    // 先移动（可能触发跨屏 DPI 变化），再按目标物理尺寸校正；顺序保证不会被旧显示器 DPI 二次缩放。
    window
        .set_position(PhysicalPosition::new(placement.x, placement.y))
        .map_err(|err| format!("设置迷你窗口位置失败：{err}"))?;
    window
        .set_size(PhysicalSize::new(placement.width, placement.height))
        .map_err(|err| format!("设置迷你窗口尺寸失败：{err}"))?;
    Ok(placement)
}

/// 呼出迷你窗口：
/// 1. 在任何窗口变化之前记录 `GetForegroundWindow` 作为稍后恢复粘贴的目标；
/// 2. 按光标所在显示器的物理工作区和 DPI 定位，保证窗口完整落在工作区内；
/// 3. 显示、置顶、聚焦，并通知前端重置交互状态（清空搜索/聚焦搜索框）。
pub fn open_mini(app: &AppHandle) {
    let mini = app.state::<MiniState>();
    let Some(window) = app.get_webview_window(MINI_LABEL) else {
        eprintln!("[MemeDock] 迷你窗口尚未创建，无法呼出");
        return;
    };
    // 迷你窗口已经可见且聚焦时（例如再次点托盘菜单）不能把自身记成粘贴目标，保留上次的前台窗口。
    let already_active = platform::is_window_visible(mini_window_handle(&window)) && window.is_focused().unwrap_or(false);
    if !already_active {
        mini.set_prev_hwnd(platform::capture_foreground_window());
    }
    if let Err(err) = position_mini_window(app, &window) {
        eprintln!("[MemeDock] 定位迷你窗口失败，将按系统默认位置显示：{err}");
    }
    if let Err(err) = window.show() {
        eprintln!("[MemeDock] 显示迷你窗口失败：{err}");
        return;
    }
    if let Err(err) = window.set_always_on_top(true) {
        eprintln!("[MemeDock] 设置迷你窗口置顶失败：{err}");
    }
    if let Err(err) = window.set_focus() {
        eprintln!("[MemeDock] 聚焦迷你窗口失败：{err}");
    }
    if let Err(err) = app.emit_to(MINI_LABEL, "mini://opened", ()) {
        eprintln!("[MemeDock] 通知迷你窗口已打开失败：{err}");
    }
}

/// 收起成功后通知前端清理仅属于可见状态的资源（悬停预览定时器/原图节点）。
pub(crate) fn notify_mini_hidden(app: &AppHandle) {
    if let Err(err) = app.emit_to(MINI_LABEL, "mini://hidden", ()) {
        eprintln!("[MemeDock] 通知迷你窗口已隐藏失败：{err}");
    }
}

pub fn hide_mini(app: &AppHandle) -> Result<(), AppError> {
    flush_pending_window_size(app);
    let window = app
        .get_webview_window(MINI_LABEL)
        .ok_or_else(|| AppError::coded("mini_window_missing", "迷你窗口尚未创建"))?;
    window
        .hide()
        .map_err(|err| AppError::internal(format!("隐藏迷你窗口失败：{err}")))?;
    notify_mini_hidden(app);
    Ok(())
}

/// 全局快捷键行为：迷你窗口已显示则收起，否则呼出。
pub fn toggle_mini(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MINI_LABEL) {
        let mini = app.state::<MiniState>();
        let real_visible = platform::is_window_visible(mini_window_handle(&window));
        match toggle_action(real_visible, mini.is_sending_paste()) {
            MiniToggleAction::Hide => {
                if let Err(err) = hide_mini(app) {
                    eprintln!("[MemeDock] 快捷键收起迷你窗口失败：{err}");
                }
                return;
            }
            MiniToggleAction::IgnoreTransition => return,
            MiniToggleAction::Show => {}
        }
    }
    open_mini(app);
}

fn notify_hotkey_conflict(app: &AppHandle, hotkey: &str, message: &str) {
    let payload = HotkeyConflictPayload {
        hotkey: hotkey.to_string(),
        message: message.to_string(),
    };
    if let Err(err) = app.emit("hotkey://conflict", payload) {
        eprintln!("[MemeDock] 发送快捷键冲突事件失败：{err}");
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(format!("MemeDock — 快捷键 {hotkey} 注册冲突，请查看提示")));
    }
    app.dialog()
        .message(format!(
            "{message}\n\n请关闭占用该快捷键的程序，或修改数据目录配置库 settings 表中的 global_hotkey 后重启 MemeDock。\n在修复之前，你仍可通过托盘菜单「显示迷你窗口」呼出。"
        ))
        .title("MemeDock 快捷键冲突")
        .kind(MessageDialogKind::Warning)
        .show(|_| {});
}

/// 启动时注册全局快捷键（默认 Alt+E）。冲突时记录状态、发事件、更新托盘提示并弹警告框，绝不静默失败。
/// 托盘提示仅在全局呼出快捷键真实注册冲突时显示警告，否则使用普通标题。
pub fn tray_tooltip_for(app: &AppHandle) -> String {
    let mini = app.state::<MiniState>();
    tray_tooltip_text(&mini.hotkey_status())
}

pub fn tray_tooltip_text(main: &HotkeyStatus) -> String {
    if !main.registered {
        return format!("MemeDock — 快捷键 {} 注册冲突，请查看提示", main.hotkey);
    }
    "MemeDock".to_string()
}

pub fn refresh_tray_tooltip(app: &AppHandle) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(tray_tooltip_for(app)));
    }
}

pub fn register_global_shortcut(app: &AppHandle) {
    let hotkey = {
        let state = app.state::<AppState>();
        let db = state.lock_db();
        match settings::read_mini_settings(&db) {
            Ok(settings) => settings.global_hotkey,
            Err(err) => {
                eprintln!("[MemeDock] 读取全局快捷键设置失败，回退默认值：{err}");
                settings::DEFAULT_HOTKEY.to_string()
            }
        }
    };
    let mini = app.state::<MiniState>();
    let registration = app.global_shortcut().on_shortcut(hotkey.as_str(), |app, _shortcut, event| {
        if event.state == ShortcutState::Pressed {
            toggle_mini(app);
        }
    });
    match registration {
        Ok(()) => {
            eprintln!("[MemeDock] 全局快捷键已注册：{hotkey}");
            mini.set_hotkey_status(HotkeyStatus {
                hotkey,
                registered: true,
                conflict: None,
            });
        }
        Err(err) => {
            let message = format!("全局快捷键 {hotkey} 注册失败（可能已被其他程序占用）：{err}");
            eprintln!("[MemeDock] {message}");
            mini.set_hotkey_status(HotkeyStatus {
                hotkey: hotkey.clone(),
                registered: false,
                conflict: Some(message.clone()),
            });
            notify_hotkey_conflict(app, &hotkey, &message);
        }
    }
    refresh_tray_tooltip(app);
}

/// 前端初始化：返回快捷键状态、图钉状态与迷你窗口所需设置。
pub fn bootstrap(app: &AppHandle) -> Result<MiniBootstrap, AppError> {
    let mini = app.state::<MiniState>();
    let settings: MiniSettings = {
        let state = app.state::<AppState>();
        let db = state.lock_db();
        settings::read_mini_settings(&db)?
    };
    let hotkey = mini.hotkey_status();
    let (mini_window_width, mini_window_height) = persisted_logical_size(app);
    Ok(MiniBootstrap {
        hotkey: hotkey.hotkey,
        hotkey_registered: hotkey.registered,
        hotkey_conflict: hotkey.conflict,
        pinned: mini.pinned(),
        hover_play_delay_ms: settings.hover_play_delay_ms,
        clipboard_mode: settings.clipboard_mode,
        auto_paste: settings.auto_paste,
        auto_paste_delay_ms: settings.auto_paste_delay_ms,
        auto_hide_on_send: settings.auto_hide_on_send,
        auto_sync_on_startup: settings.auto_sync_on_startup,
        auto_watch_sync: settings.auto_watch_sync,
        auto_watch_poll_ms: settings.auto_watch_poll_ms,
        auto_watch_debounce_ms: settings.auto_watch_debounce_ms,
        mini_layout_mode: settings.mini_layout_mode,
        mini_tile_density: settings.mini_tile_density,
        mini_fixed_cols: settings.mini_fixed_cols,
        mini_page_mode: settings.mini_page_mode,
        mini_page_size: settings.mini_page_size,
        mini_visibility_mode: settings.mini_visibility_mode,
        mini_hover_preview_enabled: settings.mini_hover_preview_enabled,
        mini_hover_preview_delay_ms: settings.mini_hover_preview_delay_ms,
        main_layout_mode: settings.main_layout_mode,
        main_tile_density: settings.main_tile_density,
        main_fixed_cols: settings.main_fixed_cols,
        mini_window_width: mini_window_width.round() as u64,
        mini_window_height: mini_window_height.round() as u64,
        mini_visible_smart_views: settings.mini_visible_smart_views,
        mini_hidden_category_ids: settings.mini_hidden_category_ids,
        mini_show_tags_bar: settings.mini_show_tags_bar,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
        Rect { x, y, width, height }
    }

    fn monitor(bounds: Rect, work: Rect, scale_factor: f64) -> MonitorInfo {
        MonitorInfo { bounds, work, scale_factor }
    }

    fn three_monitors() -> Vec<MonitorInfo> {
        vec![
            // 主屏：1920x1080，底部任务栏占 40px。
            monitor(rect(0, 0, 1920, 1080), rect(0, 0, 1920, 1040), 1.0),
            // 左侧副屏：负 X + 125% 缩放 + 较宽工作区。
            monitor(rect(-2560, 0, 2560, 1440), rect(-2560, 0, 2560, 1400), 1.25),
            // 主屏下方的副屏：负 Y + 150% 缩放。
            monitor(rect(0, 1080, 1600, 900), rect(0, 1080, 1600, 860), 1.5),
        ]
    }

    #[test]
    fn pick_monitor_selects_negative_coordinate_secondary_monitors() {
        let monitors = three_monitors();
        assert_eq!(pick_monitor(&monitors, (100.0, 100.0)), Some(0));
        assert_eq!(pick_monitor(&monitors, (-2500.0, 500.0)), Some(1));
        assert_eq!(pick_monitor(&monitors, (800.0, 1500.0)), Some(2));
        // 右边界属于下一个显示器、不属于当前显示器；这里落在空白处，按距离选择。
        assert_eq!(pick_monitor(&monitors, (5000.0, 200.0)), Some(0));
        assert_eq!(pick_monitor(&monitors, (-3000.0, 100.0)), Some(1));
        // 下方副屏底边之外最近的是副屏。
        assert_eq!(pick_monitor(&monitors, (800.0, 2100.0)), Some(2));
        assert_eq!(pick_monitor(&[], (0.0, 0.0)), None);
        assert_eq!(pick_monitor(&monitors, (f64::NAN, 1.0)), Some(0));
    }

    #[test]
    fn physical_size_uses_target_monitor_scale() {
        assert_eq!(physical_size_for_scale(380.0, 480.0, 1.0), Size { width: 380, height: 480 });
        assert_eq!(physical_size_for_scale(380.0, 480.0, 1.25), Size { width: 475, height: 600 });
        assert_eq!(physical_size_for_scale(380.0, 480.0, 1.5), Size { width: 570, height: 720 });
        assert_eq!(physical_size_for_scale(380.0, 480.0, 1.75), Size { width: 665, height: 840 });
        assert_eq!(physical_size_for_scale(380.0, 480.0, f64::NAN), Size { width: 380, height: 480 });
        assert_eq!(physical_size_for_scale(380.0, 480.0, 0.0), Size { width: 380, height: 480 });
    }

    #[test]
    fn popup_near_cursor_is_clamped_to_all_four_work_area_edges() {
        let work = rect(0, 0, 1920, 1040);
        let desired = Size { width: 456, height: 576 };
        // 中央：跟随光标右下偏移。
        assert_eq!(
            place_popup(work, desired, (500.0, 300.0), 12),
            Placement { x: 512, y: 312, width: 456, height: 576 }
        );
        // 左上角：不产生负坐标。
        assert_eq!(
            place_popup(work, desired, (2.0, 1.0), 12),
            Placement { x: 14, y: 13, width: 456, height: 576 }
        );
        // 负的偏移越过左上角也要 clamp。
        assert_eq!(
            place_popup(work, desired, (0.0, 0.0), -50),
            Placement { x: 0, y: 0, width: 456, height: 576 }
        );
        // 右下角：贴着工作区底部（不被 40px 任务栏遮挡）。
        assert_eq!(
            place_popup(work, desired, (1919.0, 1039.0), 12),
            Placement { x: 1464, y: 464, width: 456, height: 576 }
        );
        assert_eq!(1040 - 576, 464);
        // 异常超大光标也不能越界或溢出。
        let huge = place_popup(work, desired, (1e300, -1e300), 12);
        assert_eq!(huge, Placement { x: 1464, y: 0, width: 456, height: 576 });
    }

    #[test]
    fn popup_on_negative_coordinate_high_dpi_monitor_stays_in_work_area() {
        // 左侧 125% 缩放副屏，物理工作区 x∈[-2560, 0), y∈[0, 1400)。
        let work = rect(-2560, 0, 2560, 1400);
        let desired = physical_size_for_scale(380.0, 480.0, 1.25); // 475x600
        let offset = (CURSOR_OFFSET_LOGICAL * 1.25).round() as i32; // 15
        assert_eq!(offset, 15);
        // 光标在副屏中部：向右下偏移，仍以负坐标为基准。
        assert_eq!(
            place_popup(work, desired, (-2000.0, 300.0), offset),
            Placement { x: -1985, y: 315, width: 475, height: 600 }
        );
        // 副屏右下角：贴着工作区右边界 x=0 与底边 y=1400。
        let bottom_right = place_popup(work, desired, (-1.0, 1399.0), offset);
        assert_eq!(bottom_right, Placement { x: -475, y: 800, width: 475, height: 600 });
        assert!(bottom_right.x + bottom_right.width as i32 <= 0);
        assert!(bottom_right.y + bottom_right.height as i32 <= 1400);
        // 工作区左上角 clamp：结果不能小于 -2560/0；右缘不能越过 0。
        assert_eq!(
            place_popup(work, desired, (-3000.0, -300.0), offset),
            Placement { x: -2560, y: 0, width: 475, height: 600 }
        );
        // 下方副屏（负 Y）与顶部任务栏偏移同样安全。
        let below = rect(0, -900, 1600, 860);
        let desired_below = physical_size_for_scale(380.0, 480.0, 1.5); // 570x720
        let placement = place_popup(below, desired_below, (1599.0, -41.0), 18);
        assert_eq!(placement, Placement { x: 1030, y: -760, width: 570, height: 720 });
        assert!(placement.x >= 0 && placement.y >= -900);
        assert!(placement.y + placement.height as i32 <= -40); // 不侵入位于副屏底部的任务栏
    }

    #[test]
    fn oversized_or_zero_work_area_is_handled_without_panicking() {
        // 高 DPI 小屏：想要的 570x720 比工作区大，先收缩到工作区尺寸。
        let tiny_work = rect(0, 0, 400, 300);
        let desired = Size { width: 570, height: 720 };
        let placement = place_popup(tiny_work, desired, (250.0, 200.0), 15);
        assert_eq!(placement, Placement { x: 0, y: 0, width: 400, height: 300 });

        // 非有限光标：回到居中，再 clamp。
        let work = rect(0, 0, 1000, 1000);
        let desired = Size { width: 200, height: 100 };
        assert_eq!(
            place_popup(work, desired, (f64::NAN, f64::INFINITY), 12),
            Placement { x: 400, y: 450, width: 200, height: 100 }
        );

        // 空工作区极端回退。
        let zero = rect(-10, -20, 0, 0);
        assert_eq!(
            place_popup(zero, Size { width: 0, height: 0 }, (0.0, 0.0), 12),
            Placement { x: -10, y: -20, width: 1, height: 1 }
        );
    }

    #[test]
    fn only_real_registration_conflicts_change_tray_tooltip() {
        let ok = HotkeyStatus { hotkey: "Alt+E".into(), registered: true, conflict: None };
        let failed = HotkeyStatus { hotkey: "Alt+E".into(), registered: false, conflict: Some("占用".into()) };
        assert_eq!(tray_tooltip_text(&ok), "MemeDock");
        assert!(tray_tooltip_text(&failed).contains("Alt+E 注册冲突"));
        assert_eq!(tray_tooltip_text(&HotkeyStatus { hotkey: "Alt+S".into(), registered: true, conflict: None }), "MemeDock");
    }

    #[test]
    fn mini_state_defaults_and_updates_are_independent() {
        let state = MiniState::new();
        assert!(!state.pinned());
        assert_eq!(state.prev_hwnd(), None);
        assert_eq!(state.hotkey_status(), HotkeyStatus { hotkey: "Alt+E".to_string(), registered: false, conflict: None });
        state.set_pinned(true);
        state.set_prev_hwnd(Some(0x1234));
        state.set_hotkey_status(HotkeyStatus { hotkey: "Ctrl+Shift+Space".to_string(), registered: false, conflict: Some("占用".to_string()) });
        assert!(state.pinned());
        assert_eq!(state.prev_hwnd(), Some(0x1234));
        assert!(state.hotkey_status().conflict.is_some());
        state.set_prev_hwnd(None);
        state.set_pinned(false);
        assert_eq!(state.prev_hwnd(), None);
        assert!(!state.pinned());
    }

    #[test]
    fn alt_e_toggle_uses_real_visibility_not_focus_or_cache() {
        // 可见（即使是被 SW_SHOWNOACTIVATE 恢复的未聚焦窗口）一律隐藏。
        assert_eq!(toggle_action(true, false), MiniToggleAction::Hide);
        assert_eq!(toggle_action(true, true), MiniToggleAction::Hide);
        // 真实隐藏后才允许呼出；粘贴过渡内部隐藏态不误触发重开。
        assert_eq!(toggle_action(false, false), MiniToggleAction::Show);
        assert_eq!(toggle_action(false, true), MiniToggleAction::IgnoreTransition);
    }

    #[test]
    fn window_size_events_ignore_hidden_minimized_zero_and_tiny_pseudo_sizes() {
        let normal = logical_window_size_for_save(1080, 1280, 2.0, true, false);
        assert_eq!(normal, Some((540, 640)), "200% 缩放的物理值应换算为逻辑像素");
        for (w, h, scale, visible, minimized) in [
            (0, 1280, 1.0, true, false), (1080, 0, 1.0, true, false), (0, 0, 1.0, true, false),
            (1080, 1280, 2.0, false, false), (1080, 1280, 2.0, true, true),
            (200, 1280, 2.0, true, false), (1080, 200, 2.0, true, false),
        ] {
            assert_eq!(logical_window_size_for_save(w, h, scale, visible, minimized), None, "伪尺寸不得覆盖已保存值: {w}x{h} scale={scale} visible={visible} minimized={minimized}");
        }
    }

    #[test]
    fn window_size_uses_actual_dpi_and_clamps_to_supported_range() {
        assert_eq!(logical_window_size_for_save(900, 800, 1.25, true, false), Some((720, 640)));
        assert_eq!(logical_window_size_for_save(2160, 2560, 2.0, true, false), Some((1080, 1100)), "超过逻辑上限的高度夹到 1100");
        assert_eq!(logical_window_size_for_save(100, 100, 1.0, true, false), None, "极小伪尺寸应忽略而不是覆盖");
        assert_eq!(logical_window_size_for_save(200, 220, 1.0, true, false), Some((360, 400)), "真实但小于下限的尺寸夹取到支持范围");
        assert_eq!(logical_window_size_for_save(1080, 1280, 0.0, true, false), Some((1080, 1100)), "异常 DPI 回退 1x 并仍受范围约束");
        assert_eq!(logical_window_size_for_save(1080, 1280, f64::NAN, true, false), Some((1080, 1100)));
    }
}
