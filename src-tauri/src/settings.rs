//! 迷你窗口 / 发送流程需要的设置项，直接复用 v1 的 `settings` 表（value 为 JSON 字面量）。
//! 这里只读 M2 用到的键；不修改表结构，也不引入 M3–M5 的设置管理界面。

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::AppError;

pub const DEFAULT_HOTKEY: &str = "Alt+E";
pub const DEFAULT_CLIPBOARD_MODE: &str = "smart";
pub const DEFAULT_AUTO_PASTE_DELAY_MS: u64 = 100;
pub const MIN_AUTO_PASTE_DELAY_MS: u64 = 50;
pub const MAX_AUTO_PASTE_DELAY_MS: u64 = 300;
pub const DEFAULT_HOVER_PLAY_DELAY_MS: u64 = 150;
pub const MAX_HOVER_PLAY_DELAY_MS: u64 = 2000;
pub const DEFAULT_LAYOUT_MODE: &str = "auto";
pub const DEFAULT_TILE_DENSITY: &str = "normal";
pub const MIN_FIXED_COLS: u64 = 3;
pub const MAX_FIXED_COLS: u64 = 8;
pub const DEFAULT_FIXED_COLS: u64 = 4;
pub const DEFAULT_PAGE_MODE: &str = "pagination";
pub const DEFAULT_PAGE_SIZE: u64 = 48;
pub const PAGE_SIZES: [u64; 4] = [24, 48, 60, 100];
/// 启动后静默增量同步、运行期轮询新增文件默认开启。
pub const DEFAULT_AUTO_SYNC_ON_STARTUP: bool = true;
pub const DEFAULT_AUTO_WATCH_SYNC: bool = true;
pub const DEFAULT_AUTO_WATCH_POLL_MS: u64 = 2000;
pub const MIN_AUTO_WATCH_POLL_MS: u64 = 1000;
pub const MAX_AUTO_WATCH_POLL_MS: u64 = 10_000;
pub const DEFAULT_AUTO_WATCH_DEBOUNCE_MS: u64 = 1500;
pub const MIN_AUTO_WATCH_DEBOUNCE_MS: u64 = 500;
pub const MAX_AUTO_WATCH_DEBOUNCE_MS: u64 = 5000;
pub const DEFAULT_MINI_VISIBILITY_MODE: &str = "click_hide";
pub const DEFAULT_MINI_HOVER_PREVIEW_ENABLED: bool = true;
pub const DEFAULT_MINI_HOVER_PREVIEW_DELAY_MS: u64 = 350;
pub const MIN_MINI_HOVER_PREVIEW_DELAY_MS: u64 = 100;
pub const MAX_MINI_HOVER_PREVIEW_DELAY_MS: u64 = 1500;
pub const DEFAULT_MAIN_LAYOUT_MODE: &str = "auto";
pub const DEFAULT_MAIN_TILE_DENSITY: &str = "normal";
pub const DEFAULT_MINI_WIDTH: u64 = 540;
pub const DEFAULT_MINI_HEIGHT: u64 = 640;
pub const MIN_MINI_WIDTH: u64 = 360;
pub const MAX_MINI_WIDTH: u64 = 1400;
pub const MIN_MINI_HEIGHT: u64 = 400;
pub const MAX_MINI_HEIGHT: u64 = 1100;
pub const MINI_WIDTH_KEY: &str = "mini_window_width";
pub const MINI_HEIGHT_KEY: &str = "mini_window_height";
/// 迷你窗默认只展示精选智能视图：不包含「全部」（v7 起侧栏/迷你窗不再有「未分类」智能视图）。
pub const MINI_VISIBLE_SMART_VIEWS_KEY: &str = "mini_visible_smart_views";
/// 用户显式在迷你窗隐藏的分类 id；未分类表情不再有侧栏入口，在迷你窗的常用/最近/收藏中照常出现。
pub const MINI_HIDDEN_CATEGORY_IDS_KEY: &str = "mini_hidden_category_ids";
pub const MINI_SHOW_TAGS_BAR_KEY: &str = "mini_show_tags_bar";
pub const DEFAULT_MINI_VISIBLE_SMART_VIEWS: [&str; 3] = ["frequent", "recent", "favorite"];
pub const DEFAULT_MINI_SHOW_TAGS_BAR: bool = true;
/// 迷你窗智能视图允许的取值与规范顺序（不含回收站）。
pub const MINI_SMART_VIEW_OPTIONS: [&str; 4] = ["frequent", "recent", "favorite", "all"];
pub const MIN_MAIN_FIXED_COLS: u64 = 3;
pub const MAX_MAIN_FIXED_COLS: u64 = 12;

/// 前端通过 `get_mini_bootstrap` 以及 `use_sticker` 共享的配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MiniSettings {
    pub global_hotkey: String,
    pub clipboard_mode: String,
    pub auto_paste: bool,
    pub auto_paste_delay_ms: u64,
    pub hover_play_delay_ms: u64,
    pub auto_hide_on_send: bool,
    /// 启动约 4 秒后静默扫描已启用且开启自动监听的 QQ 来源。
    pub auto_sync_on_startup: bool,
    /// 运行期轮询新增文件的全局总开关。
    pub auto_watch_sync: bool,
    pub auto_watch_poll_ms: u64,
    pub auto_watch_debounce_ms: u64,
    /// `auto` 根据容器宽度计算列数；`fixed` 使用 `mini_fixed_cols`。
    pub mini_layout_mode: String,
    /// `compact` 约 68px、`normal` 约 84px、`large` 约 108px。
    pub mini_tile_density: String,
    pub mini_fixed_cols: u64,
    /// `pagination`（默认）或 `infinite`。
    pub mini_page_mode: String,
    pub mini_page_size: u64,
    /// click_hide（默认）/ stay_open / blur_hide。
    pub mini_visibility_mode: String,
    pub mini_hover_preview_enabled: bool,
    pub mini_hover_preview_delay_ms: u64,
    pub main_layout_mode: String,
    pub main_tile_density: String,
    /// None 表示使用密度对应的自适应目标宽度；有值时固定 3..=12 列。
    pub main_fixed_cols: Option<u64>,
    /// 迷你窗持久化逻辑尺寸（DIP）；缺失时使用 540×640。
    pub mini_window_width: u64,
    pub mini_window_height: u64,
    /// 迷你窗显示哪些智能视图；默认 `["frequent", "recent", "favorite"]`。
    pub mini_visible_smart_views: Vec<String>,
    /// 迷你窗中隐藏的用户分类 id；默认空数组。
    pub mini_hidden_category_ids: Vec<i64>,
    /// 是否在迷你窗分类条下方显示标签胶囊条；无标签时前端自动隐藏。
    pub mini_show_tags_bar: bool,
}

impl Default for MiniSettings {
    fn default() -> Self {
        Self {
            global_hotkey: DEFAULT_HOTKEY.to_string(),
            clipboard_mode: DEFAULT_CLIPBOARD_MODE.to_string(),
            auto_paste: true,
            auto_paste_delay_ms: DEFAULT_AUTO_PASTE_DELAY_MS,
            hover_play_delay_ms: DEFAULT_HOVER_PLAY_DELAY_MS,
            auto_hide_on_send: true,
            auto_sync_on_startup: DEFAULT_AUTO_SYNC_ON_STARTUP,
            auto_watch_sync: DEFAULT_AUTO_WATCH_SYNC,
            auto_watch_poll_ms: DEFAULT_AUTO_WATCH_POLL_MS,
            auto_watch_debounce_ms: DEFAULT_AUTO_WATCH_DEBOUNCE_MS,
            mini_layout_mode: DEFAULT_LAYOUT_MODE.to_string(),
            mini_tile_density: DEFAULT_TILE_DENSITY.to_string(),
            mini_fixed_cols: DEFAULT_FIXED_COLS,
            mini_page_mode: DEFAULT_PAGE_MODE.to_string(),
            mini_page_size: DEFAULT_PAGE_SIZE,
            mini_visibility_mode: DEFAULT_MINI_VISIBILITY_MODE.to_string(),
            mini_hover_preview_enabled: DEFAULT_MINI_HOVER_PREVIEW_ENABLED,
            mini_hover_preview_delay_ms: DEFAULT_MINI_HOVER_PREVIEW_DELAY_MS,
            main_layout_mode: DEFAULT_MAIN_LAYOUT_MODE.to_string(),
            main_tile_density: DEFAULT_MAIN_TILE_DENSITY.to_string(),
            main_fixed_cols: None,
            mini_window_width: DEFAULT_MINI_WIDTH,
            mini_window_height: DEFAULT_MINI_HEIGHT,
            mini_visible_smart_views: DEFAULT_MINI_VISIBLE_SMART_VIEWS.iter().map(|v| (*v).to_string()).collect(),
            mini_hidden_category_ids: Vec::new(),
            mini_show_tags_bar: DEFAULT_MINI_SHOW_TAGS_BAR,
        }
    }
}

fn read_raw(conn: &Connection, key: &str) -> Result<Option<String>, AppError> {
    let raw = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| row.get::<_, String>(0))
        .optional()?;
    Ok(raw)
}

fn read_json(conn: &Connection, key: &str) -> Result<Option<Value>, AppError> {
    // 非法 JSON 或缺失值都视为未配置，回退默认值，而不是让迷你窗口起不来。
    Ok(read_raw(conn, key)?.and_then(|raw| serde_json::from_str::<Value>(&raw).ok()))
}

fn as_u64(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    value
        .as_u64()
        .or_else(|| value.as_i64().filter(|number| *number >= 0).map(|number| number as u64))
}

/// 迷你窗设置弹层提交的局部更新；只接收白名单字段。
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MiniSettingsPatch {
    pub auto_hide_on_send: Option<bool>,
    pub auto_paste: Option<bool>,
    pub auto_paste_delay_ms: Option<u64>,
    pub hover_play_delay_ms: Option<u64>,
    pub auto_sync_on_startup: Option<bool>,
    pub auto_watch_sync: Option<bool>,
    pub auto_watch_poll_ms: Option<u64>,
    pub auto_watch_debounce_ms: Option<u64>,
    pub mini_layout_mode: Option<String>,
    pub mini_tile_density: Option<String>,
    pub mini_fixed_cols: Option<i64>,
    pub mini_page_mode: Option<String>,
    pub mini_page_size: Option<i64>,
    pub mini_visibility_mode: Option<String>,
    pub mini_hover_preview_enabled: Option<bool>,
    pub mini_hover_preview_delay_ms: Option<u64>,
    pub main_layout_mode: Option<String>,
    pub main_tile_density: Option<String>,
    /// 传 0 清除固定列数（恢复自适应）；3..=12 夹取保存。
    pub main_fixed_cols: Option<i64>,
    pub mini_window_width: Option<i64>,
    pub mini_window_height: Option<i64>,
    pub mini_visible_smart_views: Option<Vec<String>>,
    pub mini_hidden_category_ids: Option<Vec<i64>>,
    pub mini_show_tags_bar: Option<bool>,
}

/// 规范化迷你窗可见智能视图：只接受已知智能视图，去重并保持调用方传入的顺序。
pub fn normalize_mini_visible_smart_views(raw: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in raw {
        let value = item.trim().to_ascii_lowercase();
        if MINI_SMART_VIEW_OPTIONS.contains(&value.as_str()) && !out.iter().any(|existing| existing == &value) {
            out.push(value);
        }
    }
    out
}

/// 规范化隐藏分类 id：只保留正整数（i64 范围内），去重并保持顺序。
pub fn normalize_mini_hidden_category_ids(raw: &[i64]) -> Vec<i64> {
    let mut out: Vec<i64> = Vec::new();
    for id in raw {
        if *id > 0 && !out.contains(id) {
            out.push(*id);
        }
    }
    out
}

fn normalized_visibility(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "click_hide" => Some("click_hide"),
        "stay_open" => Some("stay_open"),
        "blur_hide" => Some("blur_hide"),
        _ => None,
    }
}

fn normalized_main_layout(raw: &str) -> &'static str {
    if raw.trim().eq_ignore_ascii_case("fixed") { "fixed" } else { "auto" }
}

fn normalized_main_density(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "compact" => "compact",
        "large" => "large",
        _ => "normal",
    }
}

fn normalized_hotkey(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() { fallback.to_string() } else { trimmed.to_string() }
}

fn normalized_layout(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fixed" => "fixed",
        _ => "auto",
    }
}

fn normalized_density(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "compact" => "compact",
        "large" => "large",
        _ => "normal",
    }
}

fn normalized_page_mode(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "infinite" => "infinite",
        _ => "pagination",
    }
}

fn normalized_cols(raw: i64) -> u64 {
    raw.clamp(MIN_FIXED_COLS as i64, MAX_FIXED_COLS as i64) as u64
}

/// 每页条数只接受 24 / 48 / 60 / 100；旧库或手改的异常值取最接近的档位（默认 48）。
pub fn normalized_page_size(raw: u64) -> u64 {
    PAGE_SIZES.iter().copied().min_by_key(|size| size.abs_diff(raw)).unwrap_or(DEFAULT_PAGE_SIZE)
}

/// 读取并校正设置：缺失、类型错误、损坏的 JSON 都回退默认值；数值范围在这里统一 clamp。
pub fn read_mini_settings(conn: &Connection) -> Result<MiniSettings, AppError> {
    let defaults = MiniSettings::default();

    let hotkey_value = read_json(conn, "global_hotkey")?;
    let hotkey = hotkey_value
        .as_ref()
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(DEFAULT_HOTKEY)
        .to_string();

    let clipboard_mode_value = read_json(conn, "clipboard_mode")?;
    let clipboard_mode = match clipboard_mode_value
        .as_ref()
        .and_then(Value::as_str)
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("file_drop") => "file_drop",
        Some("bitmap") => "bitmap",
        Some("smart") => "smart",
        _ => DEFAULT_CLIPBOARD_MODE,
    }
    .to_string();

    let auto_paste = read_json(conn, "auto_paste")?
        .as_ref()
        .and_then(Value::as_bool)
        .unwrap_or(defaults.auto_paste);

    let auto_paste_delay_ms = as_u64(read_json(conn, "auto_paste_delay_ms")?.as_ref())
        .unwrap_or(DEFAULT_AUTO_PASTE_DELAY_MS)
        .clamp(MIN_AUTO_PASTE_DELAY_MS, MAX_AUTO_PASTE_DELAY_MS);

    let hover_play_delay_ms = as_u64(read_json(conn, "hover_play_delay_ms")?.as_ref())
        .unwrap_or(DEFAULT_HOVER_PLAY_DELAY_MS)
        .min(MAX_HOVER_PLAY_DELAY_MS);
    let read_bool = |key: &str, fallback: bool| -> Result<bool, AppError> {
        Ok(read_json(conn, key)?.as_ref().and_then(Value::as_bool).unwrap_or(fallback))
    };
    let read_string = |key: &str| -> Result<Option<String>, AppError> {
        Ok(read_json(conn, key)?.as_ref().and_then(Value::as_str).map(str::to_string))
    };
    let auto_hide_on_send = read_bool("auto_hide_on_send", defaults.auto_hide_on_send)?;
    let auto_sync_on_startup = read_bool("auto_sync_on_startup", defaults.auto_sync_on_startup)?;
    let auto_watch_sync = read_bool("auto_watch_sync", defaults.auto_watch_sync)?;
    let auto_watch_poll_ms = as_u64(read_json(conn, "auto_watch_poll_ms")?.as_ref())
        .unwrap_or(DEFAULT_AUTO_WATCH_POLL_MS)
        .clamp(MIN_AUTO_WATCH_POLL_MS, MAX_AUTO_WATCH_POLL_MS);
    let auto_watch_debounce_ms = as_u64(read_json(conn, "auto_watch_debounce_ms")?.as_ref())
        .unwrap_or(DEFAULT_AUTO_WATCH_DEBOUNCE_MS)
        .clamp(MIN_AUTO_WATCH_DEBOUNCE_MS, MAX_AUTO_WATCH_DEBOUNCE_MS);
    let mini_layout_mode = read_string("mini_layout_mode")?
        .map(|raw| normalized_layout(&raw))
        .unwrap_or(DEFAULT_LAYOUT_MODE).to_string();
    let mini_tile_density = read_string("mini_tile_density")?
        .map(|raw| normalized_density(&raw))
        .unwrap_or(DEFAULT_TILE_DENSITY).to_string();
    let mini_fixed_cols = as_u64(read_json(conn, "mini_fixed_cols")?.as_ref())
        .map(|cols| cols.clamp(MIN_FIXED_COLS, MAX_FIXED_COLS))
        .unwrap_or(DEFAULT_FIXED_COLS);
    let mini_page_mode = read_string("mini_page_mode")?
        .map(|raw| normalized_page_mode(&raw))
        .unwrap_or(DEFAULT_PAGE_MODE).to_string();
    let mini_page_size = as_u64(read_json(conn, "mini_page_size")?.as_ref())
        .map(normalized_page_size)
        .unwrap_or(DEFAULT_PAGE_SIZE);
    // 旧库只有 auto_hide_on_send：false 表示发送后保持打开，迁移为 stay_open；true 对应 click_hide。
    let mini_visibility_mode = match read_string("mini_visibility_mode")?.as_deref().and_then(normalized_visibility) {
        Some(mode) => mode,
        None => if auto_hide_on_send { "click_hide" } else { "stay_open" },
    }.to_string();
    let mini_hover_preview_enabled = read_bool("mini_hover_preview_enabled", defaults.mini_hover_preview_enabled)?;
    let mini_hover_preview_delay_ms = as_u64(read_json(conn, "mini_hover_preview_delay_ms")?.as_ref())
        .unwrap_or(DEFAULT_MINI_HOVER_PREVIEW_DELAY_MS)
        .clamp(MIN_MINI_HOVER_PREVIEW_DELAY_MS, MAX_MINI_HOVER_PREVIEW_DELAY_MS);
    let main_layout_mode = read_string("main_layout_mode")?
        .map(|raw| normalized_main_layout(&raw))
        .unwrap_or(DEFAULT_MAIN_LAYOUT_MODE).to_string();
    let main_tile_density = read_string("main_tile_density")?
        .map(|raw| normalized_main_density(&raw))
        .unwrap_or(DEFAULT_MAIN_TILE_DENSITY).to_string();
    let main_fixed_cols = as_u64(read_json(conn, "main_fixed_cols")?.as_ref())
        .map(|cols| cols.clamp(MIN_MAIN_FIXED_COLS, MAX_MAIN_FIXED_COLS));

    let mini_window_width = as_u64(read_json(conn, MINI_WIDTH_KEY)?.as_ref()).unwrap_or(DEFAULT_MINI_WIDTH);
    let mini_window_height = as_u64(read_json(conn, MINI_HEIGHT_KEY)?.as_ref()).unwrap_or(DEFAULT_MINI_HEIGHT);

    // 注意：非法类型或缺失回退默认；合法数组即使为空也保留（表示全部隐藏，由前端兜底）。
    let mini_visible_smart_views = match read_json(conn, MINI_VISIBLE_SMART_VIEWS_KEY)?.as_ref().and_then(Value::as_array) {
        Some(items) => {
            let raw: Vec<String> = items.iter().filter_map(Value::as_str).map(str::to_string).collect();
            normalize_mini_visible_smart_views(&raw)
        }
        None => defaults.mini_visible_smart_views.clone(),
    };
    let mini_hidden_category_ids = match read_json(conn, MINI_HIDDEN_CATEGORY_IDS_KEY)?.as_ref().and_then(Value::as_array) {
        Some(items) => {
            let raw: Vec<i64> = items.iter().filter_map(|item| item.as_i64()).collect();
            normalize_mini_hidden_category_ids(&raw)
        }
        None => defaults.mini_hidden_category_ids.clone(),
    };
    let mini_show_tags_bar = read_bool(MINI_SHOW_TAGS_BAR_KEY, defaults.mini_show_tags_bar)?;

    Ok(MiniSettings {
        global_hotkey: hotkey,
        clipboard_mode,
        auto_paste,
        auto_paste_delay_ms,
        hover_play_delay_ms,
        auto_hide_on_send,
        auto_sync_on_startup,
        auto_watch_sync,
        auto_watch_poll_ms,
        auto_watch_debounce_ms,
        mini_layout_mode,
        mini_tile_density,
        mini_fixed_cols,
        mini_page_mode,
        mini_page_size,
        mini_visibility_mode,
        mini_hover_preview_enabled,
        mini_hover_preview_delay_ms,
        main_layout_mode,
        main_tile_density,
        main_fixed_cols,
        mini_window_width,
        mini_window_height,
        mini_visible_smart_views,
        mini_hidden_category_ids,
        mini_show_tags_bar,
    })
}

/// 合并并持久化迷你窗设置，返回规范化后的完整设置（供前端立即同步）。
pub fn write_mini_settings(conn: &Connection, patch: &MiniSettingsPatch) -> Result<MiniSettings, AppError> {
    let mut next = read_mini_settings(conn)?;
    if let Some(value) = patch.auto_hide_on_send { next.auto_hide_on_send = value; }
    if let Some(value) = patch.auto_paste { next.auto_paste = value; }
    if let Some(value) = patch.auto_paste_delay_ms {
        next.auto_paste_delay_ms = value.clamp(MIN_AUTO_PASTE_DELAY_MS, MAX_AUTO_PASTE_DELAY_MS);
    }
    if let Some(value) = patch.hover_play_delay_ms { next.hover_play_delay_ms = value.min(MAX_HOVER_PLAY_DELAY_MS); }
    if let Some(value) = patch.auto_sync_on_startup { next.auto_sync_on_startup = value; }
    if let Some(value) = patch.auto_watch_sync { next.auto_watch_sync = value; }
    if let Some(value) = patch.auto_watch_poll_ms {
        next.auto_watch_poll_ms = value.clamp(MIN_AUTO_WATCH_POLL_MS, MAX_AUTO_WATCH_POLL_MS);
    }
    if let Some(value) = patch.auto_watch_debounce_ms {
        next.auto_watch_debounce_ms = value.clamp(MIN_AUTO_WATCH_DEBOUNCE_MS, MAX_AUTO_WATCH_DEBOUNCE_MS);
    }
    if let Some(raw) = patch.mini_layout_mode.as_deref() { next.mini_layout_mode = normalized_layout(raw).to_string(); }
    if let Some(raw) = patch.mini_tile_density.as_deref() { next.mini_tile_density = normalized_density(raw).to_string(); }
    if let Some(raw) = patch.mini_fixed_cols { next.mini_fixed_cols = normalized_cols(raw); }
    if let Some(raw) = patch.mini_page_mode.as_deref() { next.mini_page_mode = normalized_page_mode(raw).to_string(); }
    if let Some(raw) = patch.mini_page_size {
        next.mini_page_size = normalized_page_size(raw.max(0) as u64);
    }
    if let Some(raw) = patch.mini_visibility_mode.as_deref() {
        next.mini_visibility_mode = normalized_visibility(raw).unwrap_or(DEFAULT_MINI_VISIBILITY_MODE).to_string();
    } else if let Some(auto_hide) = patch.auto_hide_on_send {
        next.mini_visibility_mode = if auto_hide { "click_hide" } else { "stay_open" }.to_string();
    }
    // 保留旧键作为兼容镜像，旧版本读取时仍可得到一致含义。
    next.auto_hide_on_send = next.mini_visibility_mode == "click_hide";
    if let Some(value) = patch.mini_hover_preview_enabled { next.mini_hover_preview_enabled = value; }
    if let Some(value) = patch.mini_hover_preview_delay_ms {
        next.mini_hover_preview_delay_ms = value.clamp(MIN_MINI_HOVER_PREVIEW_DELAY_MS, MAX_MINI_HOVER_PREVIEW_DELAY_MS);
    }
    if let Some(raw) = patch.main_layout_mode.as_deref() { next.main_layout_mode = normalized_main_layout(raw).to_string(); }
    if let Some(raw) = patch.main_tile_density.as_deref() { next.main_tile_density = normalized_main_density(raw).to_string(); }
    if let Some(raw) = patch.main_fixed_cols {
        next.main_fixed_cols = if raw <= 0 { None } else { Some(raw.clamp(MIN_MAIN_FIXED_COLS as i64, MAX_MAIN_FIXED_COLS as i64) as u64) };
    }
    if let Some(value) = patch.mini_window_width { next.mini_window_width = clamp_window_width(value); }
    if let Some(value) = patch.mini_window_height { next.mini_window_height = clamp_window_height(value); }
    if let Some(raw) = patch.mini_visible_smart_views.as_deref() {
        next.mini_visible_smart_views = normalize_mini_visible_smart_views(raw);
    }
    if let Some(raw) = patch.mini_hidden_category_ids.as_deref() {
        next.mini_hidden_category_ids = normalize_mini_hidden_category_ids(raw);
    }
    if let Some(value) = patch.mini_show_tags_bar { next.mini_show_tags_bar = value; }
    let main_fixed_cols_json = next.main_fixed_cols.map_or_else(|| "null".to_string(), |cols| cols.to_string());
    let entries: [(&str, String); 26] = [
        ("global_hotkey", serde_json::to_string(&next.global_hotkey).unwrap_or_default()),
        ("clipboard_mode", serde_json::to_string(&next.clipboard_mode).unwrap_or_default()),
        ("auto_paste", next.auto_paste.to_string()),
        ("auto_paste_delay_ms", next.auto_paste_delay_ms.to_string()),
        ("hover_play_delay_ms", next.hover_play_delay_ms.to_string()),
        ("auto_hide_on_send", next.auto_hide_on_send.to_string()),
        ("auto_sync_on_startup", next.auto_sync_on_startup.to_string()),
        ("auto_watch_sync", next.auto_watch_sync.to_string()),
        ("auto_watch_poll_ms", next.auto_watch_poll_ms.to_string()),
        ("auto_watch_debounce_ms", next.auto_watch_debounce_ms.to_string()),
        ("mini_layout_mode", serde_json::to_string(&next.mini_layout_mode).unwrap_or_default()),
        ("mini_tile_density", serde_json::to_string(&next.mini_tile_density).unwrap_or_default()),
        ("mini_fixed_cols", next.mini_fixed_cols.to_string()),
        ("mini_page_mode", serde_json::to_string(&next.mini_page_mode).unwrap_or_default()),
        ("mini_page_size", next.mini_page_size.to_string()),
        ("mini_visibility_mode", serde_json::to_string(&next.mini_visibility_mode).unwrap_or_default()),
        ("mini_hover_preview_enabled", next.mini_hover_preview_enabled.to_string()),
        ("mini_hover_preview_delay_ms", next.mini_hover_preview_delay_ms.to_string()),
        ("main_layout_mode", serde_json::to_string(&next.main_layout_mode).unwrap_or_default()),
        ("main_tile_density", serde_json::to_string(&next.main_tile_density).unwrap_or_default()),
        ("main_fixed_cols", main_fixed_cols_json),
        (MINI_WIDTH_KEY, next.mini_window_width.to_string()),
        (MINI_HEIGHT_KEY, next.mini_window_height.to_string()),
        (MINI_VISIBLE_SMART_VIEWS_KEY, serde_json::to_string(&next.mini_visible_smart_views).unwrap_or_else(|_| "[]".to_string())),
        (MINI_HIDDEN_CATEGORY_IDS_KEY, serde_json::to_string(&next.mini_hidden_category_ids).unwrap_or_else(|_| "[]".to_string())),
        (MINI_SHOW_TAGS_BAR_KEY, next.mini_show_tags_bar.to_string()),
    ];
    let tx = conn.unchecked_transaction()?;
    for (key, value) in &entries {
        tx.execute("INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)", rusqlite::params![key, value])?;
    }
    tx.commit()?;
    Ok(next)
}

/// 将窗口逻辑像素夹取到支持范围；恢复默认时不会复用旧的极小/超大值。
pub fn clamp_window_width(width: i64) -> u64 {
    width.clamp(MIN_MINI_WIDTH as i64, MAX_MINI_WIDTH as i64) as u64
}
pub fn clamp_window_height(height: i64) -> u64 {
    height.clamp(MIN_MINI_HEIGHT as i64, MAX_MINI_HEIGHT as i64) as u64
}

/// 仅写入窗口尺寸两键，不覆盖其他设置；非法/伪尺寸在调用方已忽略，这里再兜底夹取。
/// 非有限值或 <=0 不覆盖数据库中的有效值。
pub fn write_mini_window_size(conn: &Connection, width: f64, height: f64) -> Result<bool, AppError> {
    if !width.is_finite() || !height.is_finite() || width < MIN_MINI_WIDTH as f64 || height < MIN_MINI_HEIGHT as f64 {
        return Ok(false);
    }
    let width = (width.round() as i64).clamp(MIN_MINI_WIDTH as i64, MAX_MINI_WIDTH as i64);
    let height = (height.round() as i64).clamp(MIN_MINI_HEIGHT as i64, MAX_MINI_HEIGHT as i64);
    let tx = conn.unchecked_transaction()?;
    tx.execute("INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)", rusqlite::params![MINI_WIDTH_KEY, width.to_string()])?;
    tx.execute("INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)", rusqlite::params![MINI_HEIGHT_KEY, height.to_string()])?;
    tx.commit()?;
    Ok(true)
}

/// 浏览页状态独立存放：迷你窗与主窗互不串页，随 SQLite 数据库/data_root 一起迁移。
pub fn browse_state_key(scope: &str) -> Result<&'static str, AppError> {
    match scope {
        "mini" => Ok("mini_browse_state"),
        "main" => Ok("main_browse_state"),
        _ => Err(AppError::coded("invalid_browse_scope", "未知的浏览状态窗口标识")),
    }
}

/// 读取原始 JSON；损坏/超长视为未保存，由前端回退到全部/第 1 页。
pub fn read_browse_state(conn: &Connection, scope: &str) -> Result<Option<String>, AppError> {
    let key = browse_state_key(scope)?;
    Ok(read_raw(conn, key)?.filter(|raw| browse_state_is_valid(raw)))
}

/// 与前端 serializeBrowseState 产出的结构一致：仅允许已知智能视图、正整数分类/页码及最多 50 个页码键。
fn browse_state_is_valid(raw: &str) -> bool {
    if raw.len() > 65_536 { return false; }
    let Ok(value) = serde_json::from_str::<Value>(raw) else { return false; };
    let Some(object) = value.as_object() else { return false; };
    // tagId 是可选扩展字段（只存在激活的标签筛选时前端才写入），其余仍只允许三键结构。
    let keys_ok = object.len() == 3 || (object.len() == 4 && object.contains_key("tagId"));
    if !keys_ok || !object.contains_key("smartView") || !object.contains_key("categoryId") || !object.contains_key("pagesByView") {
        return false;
    }
    let valid_tag = match object.get("tagId") {
        None | Some(Value::Null) => true,
        Some(value) => value.as_u64().is_some_and(|id| id > 0 && id <= i64::MAX as u64),
    };
    if !valid_tag { return false; }
    let valid_view = object.get("smartView").and_then(Value::as_str)
        .is_some_and(|view| ["all", "frequent", "recent", "favorite", "trashed"].contains(&view));
    if !valid_view { return false; }
    let valid_category = match object.get("categoryId") {
        Some(Value::Null) => true,
        Some(value) => value.as_u64().is_some_and(|id| id > 0 && id <= i64::MAX as u64),
        None => false,
    };
    if !valid_category { return false; }
    let Some(pages) = object.get("pagesByView").and_then(Value::as_object) else { return false; };
    if pages.len() > 50 { return false; }
    pages.iter().all(|(key, page)| {
        let valid_key = key.strip_prefix("smart:").is_some_and(|view| ["all", "frequent", "recent", "favorite", "trashed"].contains(&view))
            || key.strip_prefix("cat:").is_some_and(|id| !id.starts_with('0') && id.parse::<u64>().is_ok_and(|id| id > 0 && id <= i64::MAX as u64))
            || key.strip_prefix("tag:").is_some_and(|id| !id.starts_with('0') && id.parse::<u64>().is_ok_and(|id| id > 0 && id <= i64::MAX as u64));
        let valid_page = page.as_u64().is_some_and(|page| page > 0 && page <= i64::MAX as u64);
        valid_key && valid_page
    })
}

/// 前端提交已规范化的浏览状态（视图、分类、最多 50 个页码）。写入前做结构与上限校验，不覆盖任何其他设置。
pub fn write_browse_state(conn: &Connection, scope: &str, raw: &str) -> Result<(), AppError> {
    let key = browse_state_key(scope)?;
    if !browse_state_is_valid(raw) {
        return Err(AppError::coded("invalid_browse_state", "浏览状态结构、页码或数量不合法"));
    }
    conn.execute("INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)", rusqlite::params![key, raw])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn test_conn() -> (tempfile::TempDir, Connection) {
        let dir = tempdir().expect("tempdir");
        let conn = crate::db::open(&dir.path().join("library.db")).expect("open db");
        (dir, conn)
    }

    #[test]
    fn defaults_match_design_when_table_has_only_v1_defaults() {
        let (_dir, conn) = test_conn();
        let settings = read_mini_settings(&conn).unwrap();
        assert_eq!(settings.global_hotkey, "Alt+E");
        assert_eq!(settings.clipboard_mode, "smart");
        assert!(settings.auto_paste);
        assert_eq!(settings.auto_paste_delay_ms, 100);
        assert_eq!(settings.hover_play_delay_ms, 150);
        assert!(settings.auto_hide_on_send);
        assert!(settings.auto_sync_on_startup);
        assert!(settings.auto_watch_sync);
        assert_eq!(settings.auto_watch_poll_ms, 2000);
        assert_eq!(settings.auto_watch_debounce_ms, 1500);
        assert_eq!(settings.mini_layout_mode, "auto");
        assert_eq!(settings.mini_tile_density, "normal");
        assert_eq!(settings.mini_fixed_cols, 4);
        assert_eq!(settings.mini_page_mode, "pagination");
        assert_eq!(settings.mini_page_size, 48);
    }

    #[test]
    fn legacy_quick_save_rows_are_inert_and_never_serialized() {
        let (_dir, conn) = test_conn();
        let set = |key: &str, value: &str| {
            conn.execute("INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)", rusqlite::params![key, value]).unwrap();
        };
        set("quick_save_enabled", "true");
        set("quick_save_hotkey", "\"Alt+S\"");
        set("global_hotkey", "\"Ctrl+Shift+E\"");
        let settings = read_mini_settings(&conn).unwrap();
        assert_eq!(settings.global_hotkey, "Ctrl+Shift+E");
        assert_eq!(settings.auto_paste, MiniSettings::default().auto_paste);
        let json = serde_json::to_value(&settings).unwrap();
        assert!(json.get("quickSaveEnabled").is_none());
        assert!(json.get("quickSaveHotkey").is_none());
        assert!(json.get("quickSaveRegistered").is_none());
        assert!(json.get("quickSaveConflict").is_none());
        // 写入其它设置不会复活或改写旧秒存键，旧库行原样保留。
        let saved = write_mini_settings(&conn, &MiniSettingsPatch { auto_paste: Some(false), ..MiniSettingsPatch::default() }).unwrap();
        assert!(!saved.auto_paste);
        assert_eq!(saved.global_hotkey, "Ctrl+Shift+E");
        assert_eq!(read_raw(&conn, "quick_save_enabled").unwrap().as_deref(), Some("true"));
        assert_eq!(read_mini_settings(&conn).unwrap(), saved);
    }

    #[test]
    fn missing_and_malformed_values_fall_back_to_defaults() {
        let (_dir, conn) = test_conn();
        conn.execute("DELETE FROM settings WHERE key IN ('global_hotkey','clipboard_mode','auto_paste','auto_paste_delay_ms','hover_play_delay_ms')", []).unwrap();
        let settings = read_mini_settings(&conn).unwrap();
        assert_eq!(settings, MiniSettings::default());

        conn.execute("INSERT OR REPLACE INTO settings(key,value) VALUES('global_hotkey','not-json')", []).unwrap();
        conn.execute("INSERT OR REPLACE INTO settings(key,value) VALUES('clipboard_mode','\"alien\"')", []).unwrap();
        conn.execute("INSERT OR REPLACE INTO settings(key,value) VALUES('auto_paste','\"yes\"')", []).unwrap();
        conn.execute("INSERT OR REPLACE INTO settings(key,value) VALUES('auto_paste_delay_ms','\"fast\"')", []).unwrap();
        conn.execute("INSERT OR REPLACE INTO settings(key,value) VALUES('hover_play_delay_ms','-5')", []).unwrap();
        let settings = read_mini_settings(&conn).unwrap();
        assert_eq!(settings, MiniSettings::default());
    }

    #[test]
    fn numeric_ranges_are_clamped_and_valid_values_are_kept() {
        let (_dir, conn) = test_conn();
        let set = |key: &str, value: &str| {
            conn.execute("INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)", rusqlite::params![key, value]).unwrap();
        };
        set("auto_paste_delay_ms", "5");
        set("hover_play_delay_ms", "999999");
        let settings = read_mini_settings(&conn).unwrap();
        assert_eq!(settings.auto_paste_delay_ms, 50);
        assert_eq!(settings.hover_play_delay_ms, 2000);

        set("auto_paste_delay_ms", "9999");
        set("hover_play_delay_ms", "0");
        let settings = read_mini_settings(&conn).unwrap();
        assert_eq!(settings.auto_paste_delay_ms, 300);
        assert_eq!(settings.hover_play_delay_ms, 0);

        set("auto_paste_delay_ms", "180");
        set("global_hotkey", "\"Ctrl+Shift+Space\"");
        set("clipboard_mode", "\"bitmap\"");
        set("auto_paste", "false");
        let settings = read_mini_settings(&conn).unwrap();
        assert_eq!(settings.auto_paste_delay_ms, 180);
        assert_eq!(settings.global_hotkey, "Ctrl+Shift+Space");
        assert_eq!(settings.clipboard_mode, "bitmap");
        assert!(!settings.auto_paste);
    }

    #[test]
    fn mini_experience_settings_round_trip_and_ignore_bad_values() {
        let (_dir, conn) = test_conn();
        let set = |key: &str, value: &str| {
            conn.execute("INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)", rusqlite::params![key, value]).unwrap();
        };
        for (key, value) in [
            ("auto_hide_on_send", "false"),
            ("mini_layout_mode", "\"fixed\""),
            ("mini_tile_density", "\"compact\""),
            ("mini_fixed_cols", "99"),
            ("mini_page_mode", "\"infinite\""),
            ("mini_page_size", "100"),
        ] { set(key, value); }
        let settings = read_mini_settings(&conn).unwrap();
        assert!(!settings.auto_hide_on_send);
        assert_eq!(settings.mini_layout_mode, "fixed");
        assert_eq!(settings.mini_tile_density, "compact");
        assert_eq!(settings.mini_fixed_cols, 8);
        assert_eq!(settings.mini_page_mode, "infinite");
        assert_eq!(settings.mini_page_size, 100);

        set("mini_fixed_cols", "1");
        set("mini_page_size", "61");
        set("mini_layout_mode", "\"diagonal\"");
        set("mini_tile_density", "null");
        set("mini_page_mode", "123");
        set("auto_hide_on_send", "\"no\"");
        let settings = read_mini_settings(&conn).unwrap();
        assert_eq!(settings.mini_fixed_cols, 3);
        assert_eq!(settings.mini_page_size, 60);
        assert_eq!(settings.mini_layout_mode, "auto");
        assert_eq!(settings.mini_tile_density, "normal");
        assert_eq!(settings.mini_page_mode, "pagination");
        assert!(settings.auto_hide_on_send);
    }

    #[test]
    fn partial_patch_persists_and_clamps() {
        let (_dir, conn) = test_conn();
        let saved = write_mini_settings(&conn, &MiniSettingsPatch {
            auto_hide_on_send: Some(false),
            auto_paste: Some(false),
            mini_layout_mode: Some("FIXED".into()),
            mini_tile_density: Some("large".into()),
            mini_fixed_cols: Some(1),
            mini_page_mode: Some("infinite".into()),
            mini_page_size: Some(24),
            ..MiniSettingsPatch::default()
        }).unwrap();
        assert!(!saved.auto_hide_on_send);
        assert!(!saved.auto_paste);
        assert_eq!(saved.mini_fixed_cols, 3);
        assert_eq!(saved.mini_layout_mode, "fixed");
        assert_eq!(saved.mini_tile_density, "large");
        assert_eq!(saved.mini_page_mode, "infinite");
        assert_eq!(saved.mini_page_size, 24);
        assert_eq!(saved.global_hotkey, "Alt+E");
        let reloaded = read_mini_settings(&conn).unwrap();
        assert_eq!(reloaded, saved);
    }

    #[test]
    fn auto_sync_values_are_persisted_and_clamped() {
        let (dir, conn) = test_conn();
        let saved = write_mini_settings(&conn, &MiniSettingsPatch {
            auto_sync_on_startup: Some(false),
            auto_watch_sync: Some(false),
            auto_watch_poll_ms: Some(50),
            auto_watch_debounce_ms: Some(99_999),
            ..MiniSettingsPatch::default()
        }).unwrap();
        assert!(!saved.auto_sync_on_startup);
        assert!(!saved.auto_watch_sync);
        assert_eq!(saved.auto_watch_poll_ms, MIN_AUTO_WATCH_POLL_MS);
        assert_eq!(saved.auto_watch_debounce_ms, MAX_AUTO_WATCH_DEBOUNCE_MS);
        // 只改新开关不能丢失其它字段。
        let toggled = write_mini_settings(&conn, &MiniSettingsPatch { auto_watch_sync: Some(true), ..MiniSettingsPatch::default() }).unwrap();
        assert!(toggled.auto_watch_sync);
        drop(conn);
        let reopened = crate::db::open(&dir.path().join("library.db")).unwrap();
        assert_eq!(read_mini_settings(&reopened).unwrap(), toggled);

        conn_reopen_checks(&reopened);
    }

    fn conn_reopen_checks(conn: &Connection) {
        for (key, value) in [("auto_watch_poll_ms", "999999"), ("auto_watch_debounce_ms", "1")] {
            conn.execute("INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)", rusqlite::params![key, value]).unwrap();
        }
        let settings = read_mini_settings(conn).unwrap();
        assert_eq!(settings.auto_watch_poll_ms, MAX_AUTO_WATCH_POLL_MS);
        assert_eq!(settings.auto_watch_debounce_ms, MIN_AUTO_WATCH_DEBOUNCE_MS);
        // 旧库没有这些键，缺失时保持兼容默认值。
        for key in ["auto_sync_on_startup", "auto_watch_sync", "auto_watch_poll_ms", "auto_watch_debounce_ms"] {
            conn.execute("DELETE FROM settings WHERE key = ?1", [key]).unwrap();
        }
        assert_eq!(read_mini_settings(conn).unwrap(), MiniSettings::default());
    }

    #[test]
    fn visibility_mode_migrates_legacy_flag_and_round_trips_explicit_modes() {
        let (_dir, conn) = test_conn();
        let set = |key: &str, value: &str| {
            conn.execute("INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)", rusqlite::params![key, value]).unwrap();
        };
        assert_eq!(read_mini_settings(&conn).unwrap().mini_visibility_mode, "click_hide");
        // 旧库：未迁移前只有 auto_hide_on_send。
        set("auto_hide_on_send", "false");
        let legacy_stay = read_mini_settings(&conn).unwrap();
        assert_eq!(legacy_stay.mini_visibility_mode, "stay_open");
        set("auto_hide_on_send", "true");
        let legacy_hide = read_mini_settings(&conn).unwrap();
        assert_eq!(legacy_hide.mini_visibility_mode, "click_hide");
        // 显式的新键优先，即使旧镜像值与之不一致；无效的新值仍回退旧键。
        set("mini_visibility_mode", "\"blur_hide\"");
        assert_eq!(read_mini_settings(&conn).unwrap().mini_visibility_mode, "blur_hide");
        set("mini_visibility_mode", "\"unknown\"");
        assert_eq!(read_mini_settings(&conn).unwrap().mini_visibility_mode, "click_hide");

        let blur = write_mini_settings(&conn, &MiniSettingsPatch { mini_visibility_mode: Some(" BLUR_HIDE ".into()), ..MiniSettingsPatch::default() }).unwrap();
        assert_eq!(blur.mini_visibility_mode, "blur_hide");
        assert!(!blur.auto_hide_on_send, "旧版本读取的兼容镜像应同步");
        assert_eq!(read_raw(&conn, "auto_hide_on_send").unwrap().as_deref(), Some("false"));
        assert_eq!(read_mini_settings(&conn).unwrap(), blur);
        // 后续只改别的设置，不能把已选的显式模式重置或从镜像倒推。
        let other = write_mini_settings(&conn, &MiniSettingsPatch { auto_watch_sync: Some(true), auto_hide_on_send: None, ..MiniSettingsPatch::default() }).unwrap();
        assert_eq!(other.mini_visibility_mode, "blur_hide");
        assert!(!other.auto_hide_on_send);
        let stay = write_mini_settings(&conn, &MiniSettingsPatch { mini_visibility_mode: Some("stay_open".into()), auto_hide_on_send: Some(true), ..MiniSettingsPatch::default() }).unwrap();
        assert_eq!(stay.mini_visibility_mode, "stay_open", "新键与旧键同传时新键优先");
        assert!(!stay.auto_hide_on_send);
        // 只传旧键仍可兼容写入，并映射到三选一。
        let migrated = write_mini_settings(&conn, &MiniSettingsPatch { auto_hide_on_send: Some(false), ..MiniSettingsPatch::default() }).unwrap();
        assert_eq!(migrated.mini_visibility_mode, "stay_open");
        let invalid = write_mini_settings(&conn, &MiniSettingsPatch { mini_visibility_mode: Some("never".into()), ..MiniSettingsPatch::default() }).unwrap();
        assert_eq!(invalid.mini_visibility_mode, "click_hide");
        assert!(invalid.auto_hide_on_send);
        let old_client = write_mini_settings(&conn, &MiniSettingsPatch { auto_hide_on_send: Some(false), ..MiniSettingsPatch::default() }).unwrap();
        assert_eq!(old_client.mini_visibility_mode, "stay_open");
        assert!(read_mini_settings(&conn).unwrap().auto_sync_on_startup, "更新可见性不能覆盖其它设置");
    }

    #[test]
    fn hover_preview_and_main_layout_settings_persist_and_clamp() {
        let (dir, conn) = test_conn();
        let saved = write_mini_settings(&conn, &MiniSettingsPatch {
            mini_hover_preview_enabled: Some(false),
            mini_hover_preview_delay_ms: Some(50_000),
            main_layout_mode: Some("FIXED".into()),
            main_tile_density: Some("compact".into()),
            main_fixed_cols: Some(99),
            ..MiniSettingsPatch::default()
        }).unwrap();
        assert!(!saved.mini_hover_preview_enabled);
        assert_eq!(saved.mini_hover_preview_delay_ms, MAX_MINI_HOVER_PREVIEW_DELAY_MS);
        assert_eq!((saved.main_layout_mode.as_str(), saved.main_tile_density.as_str(), saved.main_fixed_cols), ("fixed", "compact", Some(12)));
        let too_small = write_mini_settings(&conn, &MiniSettingsPatch { mini_hover_preview_delay_ms: Some(1), main_fixed_cols: Some(1), ..MiniSettingsPatch::default() }).unwrap();
        assert_eq!(too_small.mini_hover_preview_delay_ms, MIN_MINI_HOVER_PREVIEW_DELAY_MS);
        assert_eq!(too_small.main_fixed_cols, Some(3));
        let auto = write_mini_settings(&conn, &MiniSettingsPatch { main_fixed_cols: Some(0), main_tile_density: Some("large".into()), main_layout_mode: Some("auto".into()), ..MiniSettingsPatch::default() }).unwrap();
        assert_eq!(auto.main_fixed_cols, None);
        assert_eq!((auto.main_layout_mode.as_str(), auto.main_tile_density.as_str()), ("auto", "large"));
        drop(conn);
        let reopened = crate::db::open(&dir.path().join("library.db")).unwrap();
        assert_eq!(read_mini_settings(&reopened).unwrap(), auto);
    }

    #[test]
    fn browse_states_are_independent_validated_and_survive_reopen_without_touching_settings() {
        let (dir, conn) = test_conn();
        let before = write_mini_settings(&conn, &MiniSettingsPatch { main_tile_density: Some("large".into()), ..MiniSettingsPatch::default() }).unwrap();
        let mini = r#"{"smartView":"frequent","categoryId":3,"pagesByView":{"smart:all":2,"cat:3":7,"smart:favorite":1}}"#;
        let main = r#"{"smartView":"all","categoryId":null,"pagesByView":{"cat:27":4}}"#;
        assert_eq!(browse_state_key("mini").unwrap(), "mini_browse_state");
        assert_eq!(browse_state_key("main").unwrap(), "main_browse_state");
        assert_eq!(write_browse_state(&conn, "other", mini).unwrap_err().code(), "invalid_browse_scope");
        assert_eq!(read_browse_state(&conn, "other").unwrap_err().code(), "invalid_browse_scope");
        assert_eq!(read_browse_state(&conn, "mini").unwrap(), None);
        write_browse_state(&conn, "mini", mini).unwrap();
        write_browse_state(&conn, "main", main).unwrap();
        assert_eq!(read_browse_state(&conn, "mini").unwrap().as_deref(), Some(mini));
        assert_eq!(read_browse_state(&conn, "main").unwrap().as_deref(), Some(main));
        assert_eq!(read_mini_settings(&conn).unwrap(), before, "浏览位置不能覆盖其它设置");
        drop(conn);
        let reopened = crate::db::open(&dir.path().join("library.db")).unwrap();
        assert_eq!(read_browse_state(&reopened, "mini").unwrap().as_deref(), Some(mini));
        assert_eq!(read_browse_state(&reopened, "main").unwrap().as_deref(), Some(main));
        assert_eq!(read_mini_settings(&reopened).unwrap(), before);
        let conn = reopened;

        let fifty: String = (1..=50).map(|id| format!("\"cat:{id}\":{}", id + 1)).collect::<Vec<_>>().join(",");
        let valid_fifty = format!(r#"{{"smartView":"all","categoryId":50,"pagesByView":{{{fifty}}}}}"#);
        write_browse_state(&conn, "mini", &valid_fifty).unwrap();
        assert_eq!(read_browse_state(&conn, "mini").unwrap().as_deref(), Some(valid_fifty.as_str()));
        let fifty_one = format!(r#"{{"smartView":"all","categoryId":50,"pagesByView":{{{fifty},"smart:all":1}}}}"#);
        for bad in [
            "not-json".to_string(), "[]".to_string(), "null".to_string(), "{}".to_string(),
            r#"{"smartView":"all","pagesByView":{}}"#.to_string(),
            r#"{"smartView":"all","categoryId":null,"pagesByView":{},"extra":1}"#.to_string(),
            r#"{"smartView":"unknown","categoryId":null,"pagesByView":{}}"#.to_string(),
            r#"{"smartView":"all","categoryId":0,"pagesByView":{}}"#.to_string(),
            r#"{"smartView":"all","categoryId":"3","pagesByView":{}}"#.to_string(),
            r#"{"smartView":"all","categoryId":null,"pagesByView":[]}"#.to_string(),
            r#"{"smartView":"all","categoryId":null,"pagesByView":{"smart:other":1}}"#.to_string(),
            r#"{"smartView":"all","categoryId":null,"pagesByView":{"cat:0":1}}"#.to_string(),
            r#"{"smartView":"all","categoryId":null,"pagesByView":{"cat:03":1}}"#.to_string(),
            r#"{"smartView":"all","categoryId":null,"pagesByView":{"cat:abc":1}}"#.to_string(),
            r#"{"smartView":"all","categoryId":null,"pagesByView":{"smart:all":0}}"#.to_string(),
            r#"{"smartView":"all","categoryId":null,"pagesByView":{"smart:all":-1}}"#.to_string(),
            r#"{"smartView":"all","categoryId":null,"pagesByView":{"smart:all":1.5}}"#.to_string(),
            r#"{"smartView":"all","categoryId":null,"pagesByView":{"smart:all":"2"}}"#.to_string(),
            fifty_one,
            format!("{}{}", " ".repeat(65_537), r#"{"smartView":"all","categoryId":null,"pagesByView":{}}"#),
        ] {
            let err = write_browse_state(&conn, "mini", &bad).unwrap_err();
            assert_eq!(err.code(), "invalid_browse_state", "应拒绝：{bad:.80}");
        }
        assert_eq!(read_browse_state(&conn, "mini").unwrap().as_deref(), Some(valid_fifty.as_str()), "非法写入不得破坏已保存位置");
        assert_eq!(read_mini_settings(&conn).unwrap(), before);

        // 手改/旧版损坏的数据库值按未保存处理（前端回退第 1 页），且不会报错阻断启动。
        for raw in [
            r#"{"smartView":"all","categoryId":null,"pagesByView":{"smart:all":-9}}"#,
            r#"{"smartView":"all","categoryId":"bad","pagesByView":{}}"#,
            "[]",
            "not-json",
        ] {
            conn.execute("INSERT OR REPLACE INTO settings(key,value) VALUES('mini_browse_state',?1)", [raw]).unwrap();
            assert_eq!(read_browse_state(&conn, "mini").unwrap(), None, "raw={raw}");
        }
        // mini 损坏不影响 main 独立键，也不影响其它设置。
        assert_eq!(read_browse_state(&conn, "main").unwrap().as_deref(), Some(main));
        let trashed = r#"{"smartView":"trashed","categoryId":null,"pagesByView":{"smart:all":8}}"#;
        conn.execute("INSERT OR REPLACE INTO settings(key,value) VALUES('mini_browse_state',?1)", [trashed]).unwrap();
        assert_eq!(read_browse_state(&conn, "mini").unwrap().as_deref(), Some(trashed));
        assert_eq!(read_mini_settings(&conn).unwrap(), before);
    }

    #[test]
    fn mini_window_size_defaults_round_trips_and_ignores_pseudo_sizes_across_restart() {
        let (dir, conn) = test_conn();
        let initial = read_mini_settings(&conn).unwrap();
        assert_eq!((initial.mini_window_width, initial.mini_window_height), (540, 640));
        assert_eq!((DEFAULT_MINI_WIDTH, DEFAULT_MINI_HEIGHT), (540, 640));
        let path = dir.path().join("library.db");
        assert!(write_mini_window_size(&conn, 913.0, 777.0).unwrap());
        let saved = read_mini_settings(&conn).unwrap();
        assert_eq!((saved.mini_window_width, saved.mini_window_height), (913, 777));
        let keys: Vec<(String, String)> = {
            let mut stmt = conn.prepare("SELECT key, value FROM settings WHERE key IN (?1, ?2) ORDER BY key").unwrap();
            stmt.query_map(rusqlite::params![MINI_WIDTH_KEY, MINI_HEIGHT_KEY], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
        };
        assert_eq!(keys, vec![(MINI_HEIGHT_KEY.to_string(), "777".to_string()), (MINI_WIDTH_KEY.to_string(), "913".to_string())]);
        // 完全断开连接重开同一 SQLite：尺寸与其他设置仍在，不依赖窗口生命周期内的内存。
        drop(conn);
        let reopened = crate::db::open(&path).unwrap();
        assert_eq!(read_mini_settings(&reopened).unwrap(), saved);
        for (width, height) in [(0.0, 0.0), (0.0, 777.0), (913.0, 0.0), (200.0, 777.0), (913.0, 200.0), (f64::NAN, 777.0), (913.0, f64::INFINITY)] {
            assert!(!write_mini_window_size(&reopened, width, height).unwrap(), "伪尺寸必须忽略: {width}x{height}");
            assert_eq!(read_mini_settings(&reopened).unwrap(), saved, "伪尺寸不可覆盖已落盘的有效值: {width}x{height}");
        }
        assert!(write_mini_window_size(&reopened, 99999.0, 99999.0).unwrap());
        let clamped = read_mini_settings(&reopened).unwrap();
        assert_eq!((clamped.mini_window_width, clamped.mini_window_height), (MAX_MINI_WIDTH, MAX_MINI_HEIGHT));
        assert!(!write_mini_window_size(&reopened, 200.0, 500.0).unwrap(), "高度合法但宽度非法也必须拒绝");
        assert_eq!(read_mini_settings(&reopened).unwrap(), clamped, "非法一对尺寸不得只更新其中一个键");
        let mut patch = MiniSettingsPatch::default();
        patch.mini_window_width = Some(360);
        patch.mini_window_height = Some(400);
        let minimum = write_mini_settings(&reopened, &patch).unwrap();
        assert_eq!((minimum.mini_window_width, minimum.mini_window_height), (MIN_MINI_WIDTH, MIN_MINI_HEIGHT));
        drop(reopened);
        let final_conn = crate::db::open(&path).unwrap();
        assert_eq!(read_mini_settings(&final_conn).unwrap(), minimum);
    }

    #[test]
    fn mini_visibility_defaults_hide_all_and_drop_legacy_inbox_and_round_trip_through_sqlite() {
        let (dir, conn) = test_conn();
        let defaults = read_mini_settings(&conn).unwrap();
        assert_eq!(defaults.mini_visible_smart_views, vec!["frequent", "recent", "favorite"]);
        assert!(defaults.mini_hidden_category_ids.is_empty());
        assert!(defaults.mini_show_tags_bar, "标签条默认开启，无标签时由界面自动隐藏");
        assert!(!defaults.mini_visible_smart_views.iter().any(|v| v == "all" || v == "inbox"), "v7 起未分类不再是智能视图");

        // 整体替换：打开全部、隐藏分类、关闭标签条，并拒绝未知/重复/非正数项；旧设置残留的 inbox 被安全丢弃。
        let mut patch = MiniSettingsPatch::default();
        patch.mini_visible_smart_views = Some(vec![" ALL ".into(), "favorite".into(), "inbox".into(), "favorite".into(), "trashed".into(), "bogus".into()]);
        patch.mini_hidden_category_ids = Some(vec![7, -1, 0, 7, 3]);
        patch.mini_show_tags_bar = Some(false);
        let saved = write_mini_settings(&conn, &patch).unwrap();
        assert_eq!(saved.mini_visible_smart_views, vec!["all", "favorite"]);
        assert_eq!(saved.mini_hidden_category_ids, vec![7, 3]);
        assert!(!saved.mini_show_tags_bar);

        // 关闭连接重开：三项设置真正落盘；只改标签条不覆盖另外两项。
        drop(conn);
        let reopened = crate::db::open(&dir.path().join("library.db")).unwrap();
        assert_eq!(read_mini_settings(&reopened).unwrap(), saved);
        let mut only_tags = MiniSettingsPatch::default();
        only_tags.mini_show_tags_bar = Some(true);
        let after = write_mini_settings(&reopened, &only_tags).unwrap();
        assert!(after.mini_show_tags_bar);
        assert_eq!(after.mini_visible_smart_views, saved.mini_visible_smart_views);
        assert_eq!(after.mini_hidden_category_ids, saved.mini_hidden_category_ids);

        // 显式保存空数组表示用户隐藏了全部智能视图，必须原样保留而不是悄悄恢复默认。
        let mut empty = MiniSettingsPatch::default();
        empty.mini_visible_smart_views = Some(Vec::new());
        empty.mini_hidden_category_ids = Some(Vec::new());
        let cleared = write_mini_settings(&reopened, &empty).unwrap();
        assert!(cleared.mini_visible_smart_views.is_empty());
        assert!(cleared.mini_hidden_category_ids.is_empty());
        assert_eq!(read_mini_settings(&reopened).unwrap(), cleared);

        // 损坏的 JSON/类型错误/伪布尔值回退默认；负数与小数分类 id 被忽略。
        for (key, raw) in [
            (MINI_VISIBLE_SMART_VIEWS_KEY, "not-json"),
            (MINI_VISIBLE_SMART_VIEWS_KEY, "\"all\""),
            (MINI_HIDDEN_CATEGORY_IDS_KEY, "\"7\""),
            (MINI_SHOW_TAGS_BAR_KEY, "\"yes\""),
        ] {
            reopened.execute("INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)", rusqlite::params![key, raw]).unwrap();
        }
        assert_eq!(read_mini_settings(&reopened).unwrap(), MiniSettings::default());
        reopened.execute("INSERT OR REPLACE INTO settings(key,value) VALUES(?1,?2)", rusqlite::params![MINI_HIDDEN_CATEGORY_IDS_KEY, "[7, -1, 2.5, \"3\", 0]"]).unwrap();
        assert_eq!(read_mini_settings(&reopened).unwrap().mini_hidden_category_ids, vec![7]);
    }

    #[test]
    fn browse_state_accepts_optional_tag_filter_and_tag_page_keys_only() {
        let (_dir, conn) = test_conn();
        let with_tag = r#"{"smartView":"favorite","categoryId":7,"tagId":3,"pagesByView":{"tag:3":4,"cat:7":2}}"#;
        write_browse_state(&conn, "mini", with_tag).unwrap();
        assert_eq!(read_browse_state(&conn, "mini").unwrap().as_deref(), Some(with_tag));
        let tag_only = r#"{"smartView":"all","categoryId":null,"pagesByView":{"tag:12":3}}"#;
        write_browse_state(&conn, "mini", tag_only).unwrap();
        assert_eq!(read_browse_state(&conn, "mini").unwrap().as_deref(), Some(tag_only));
        for bad in [
            r#"{"smartView":"all","categoryId":null,"tagId":0,"pagesByView":{}}"#,
            r#"{"smartView":"all","categoryId":null,"tagId":"3","pagesByView":{}}"#,
            r#"{"smartView":"all","categoryId":null,"tagId":3,"extra":1,"pagesByView":{}}"#,
            r#"{"smartView":"all","categoryId":null,"pagesByView":{"tag:0":2}}"#,
            r#"{"smartView":"all","categoryId":null,"pagesByView":{"tag:03":2}}"#,
            r#"{"smartView":"all","categoryId":null,"pagesByView":{"tag:3":0}}"#,
            r#"{"smartView":"all","categoryId":null,"pagesByView":{"tag:-2":2}}"#,
            r#"{"smartView":"inbox","categoryId":null,"pagesByView":{}}"#,
            r#"{"smartView":"all","categoryId":null,"pagesByView":{"smart:inbox":2}}"#,
        ] {
            let err = write_browse_state(&conn, "mini", bad).unwrap_err();
            assert_eq!(err.code(), "invalid_browse_state", "应拒绝：{bad}");
        }
        assert_eq!(read_browse_state(&conn, "mini").unwrap().as_deref(), Some(tag_only), "非法写入不得破坏已保存的标签位置");
    }
}
