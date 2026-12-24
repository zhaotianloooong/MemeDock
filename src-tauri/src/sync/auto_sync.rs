//! 轻量后台增量同步：标准库轮询（不引入 notify/额外依赖）+ 稳定窗口防抖。
//! 只监听 enabled && auto_watch && source_type == "qq_scan" 的来源；入库仍走现有魔数 + SHA-256 去重管线。
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use super::folder_scanner::collect_image_files;
use super::qq_buckets::{classify_cache_directory, QqCategoryKind};
use super::{
    list_sync_sources, lock_qq_sync, normalize_input_path, path_lookup_key, perform_qq_sync,
    QqSyncInput, SyncSourceDto,
};
use crate::settings;
use crate::state::AppState;
use crate::error::AppError;

pub const AUTO_SYNC_RESULT_EVENT: &str = "sync://auto-result";
pub const STARTUP_SYNC_DELAY: Duration = Duration::from_secs(4);
pub const RETRY_DELAY: Duration = Duration::from_millis(350);
const TRAY_FEEDBACK_MS: u64 = 4000;
static WATCH_CONFIG_REVISION: AtomicU64 = AtomicU64::new(0);
const LEGACY_WATCH_BACKFILL_KEY: &str = "auto_watch_legacy_personal_original_v1";

/// 设置/来源开关变更后调用，让轮询线程立即重读配置，而不是等完一个长周期。
pub fn notify_watch_config_changed() {
    WATCH_CONFIG_REVISION.fetch_add(1, Ordering::SeqCst);
}

/// 一次性兼容旧库：M3.5 之前没有来源开关界面，旧同步把所有来源的 auto_watch 都写成了 0。
/// 首次运行本版本时，仅把能按既有 M3 规则确认的「QQ个人收藏」原图来源默认纳入监听；
/// 缩略图/缓存/商城/聊天图片/未知目录一律保持 0。写入一次性标记后不再执行，绝不覆盖用户之后的关闭选择。
pub fn backfill_legacy_personal_original_watch(conn: &rusqlite::Connection) -> Result<usize, AppError> {
    use rusqlite::OptionalExtension;
    let already_done: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [LEGACY_WATCH_BACKFILL_KEY], |row| row.get(0))
        .optional()?;
    if already_done.is_some() { return Ok(0); }
    let candidates: Vec<(i64, String)> = {
        let mut stmt = conn.prepare("SELECT id, path FROM sync_sources WHERE source_type = 'qq_scan' AND auto_watch = 0")?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let tx = conn.unchecked_transaction()?;
    let mut auto_enabled = 0usize;
    for (id, path) in candidates {
        if classify_cache_directory(&path) == Some(QqCategoryKind::PersonalOriginal) {
            auto_enabled += tx.execute("UPDATE sync_sources SET auto_watch = 1 WHERE id = ?1 AND auto_watch = 0", [id])?;
        }
    }
    tx.execute("INSERT OR REPLACE INTO settings(key, value) VALUES (?1, 'true')", [LEGACY_WATCH_BACKFILL_KEY])?;
    tx.commit()?;
    Ok(auto_enabled)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoSyncOutcome {
    pub imported_count: usize,
    /// 仅淘金池的静默索引计数：只增删缓存索引、不新增精选时绝不弹出「已同步新收藏」。
    pub pool_indexed: usize,
    pub pool_updated: usize,
    pub updated_categories: usize,
    pub scanned_count: usize,
    pub duplicate_count: usize,
    pub filtered_count: usize,
    pub error_count: usize,
    pub source_count: usize,
    pub retried_sources: usize,
    pub failed_sources: usize,
}

pub fn is_qq_source(source: &SyncSourceDto) -> bool {
    source.source_type == "qq_scan" && !source.path.trim().is_empty()
}

/// 自动启动/后台轮询的候选：已启用、显式开启 auto_watch 的 QQ 来源。
pub fn auto_watch_candidates(sources: &[SyncSourceDto]) -> Vec<SyncSourceDto> {
    sources
        .iter()
        .filter(|source| is_qq_source(source) && source.enabled && source.auto_watch)
        .cloned()
        .collect()
}

/// 迷你窗「同步」按钮：手动触发所有已启用的 QQ 来源，不受全局自动监听开关影响。
pub fn enabled_scan_candidates(sources: &[SyncSourceDto]) -> Vec<SyncSourceDto> {
    sources
        .iter()
        .filter(|source| is_qq_source(source) && source.enabled)
        .cloned()
        .collect()
}

/// 对给定来源逐个执行现有同步；任一次报告文件级错误时等待片刻重试同一来源一次，仍失败则安全跳过。
pub fn run_qq_sources(
    conn: &Mutex<rusqlite::Connection>,
    data_root: &Path,
    sources: &[SyncSourceDto],
    retry_delay: Duration,
) -> AutoSyncOutcome {
    let mut outcome = AutoSyncOutcome::default();
    for source in sources.iter().filter(|source| is_qq_source(source)) {
        outcome.source_count += 1;
        let request = QqSyncInput {
            paths: vec![source.path.clone()],
            category_id: None,
            targets: None,
            update_duplicate_categories: false,
            min_size_kb: Some(source.min_size_kb.max(0) as u64),
            min_dim_px: Some(source.min_dim_px.max(0) as u32),
            operation_id: None,
        };
        let mut result = perform_qq_sync(conn, data_root, &request, &mut |_progress| {});
        if result.as_ref().is_ok_and(|sync| !sync.report.errors.is_empty()) {
            outcome.retried_sources += 1;
            eprintln!("[MemeDock] 增量同步 {} 遇到未落盘/占用文件，稍后重试一次", source.path);
            if !retry_delay.is_zero() {
                std::thread::sleep(retry_delay);
            }
            result = perform_qq_sync(conn, data_root, &request, &mut |_progress| {});
        }
        match result {
            Ok(sync) => {
                outcome.imported_count += sync.report.imported.len();
                outcome.pool_indexed += sync.pool_indexed;
                outcome.pool_updated += sync.pool_updated;
                outcome.updated_categories += sync.updated_categories;
                outcome.scanned_count += sync.report.scanned;
                outcome.duplicate_count += sync.report.duplicates.len();
                outcome.filtered_count += sync.report.filtered.len();
                if !sync.report.errors.is_empty() {
                    // 文件占用重试一次仍失败、或目录暂时消失：留在日志中，本次跳过，不向用户弹错。
                    outcome.failed_sources += 1;
                    outcome.error_count += sync.report.errors.len();
                    if let Some(first) = sync.report.errors.first() {
                        eprintln!("[MemeDock] 增量同步跳过 {}：{}", source.path, first.message);
                    }
                }
            }
            Err(err) => {
                outcome.failed_sources += 1;
                outcome.error_count += 1;
                eprintln!("[MemeDock] 增量同步 {} 失败，已跳过：{err}", source.path);
            }
        }
    }
    outcome
}

/// 读来源列表并串行执行自动增量。始终先拿共享数据目录操作锁，与 M1 迁移互斥；不碰迁移/配置逻辑。
pub fn sync_candidates_with_app(app: &AppHandle, auto_only: bool) -> AutoSyncOutcome {
    let state = app.state::<AppState>();
    let _operation = state.begin_shared_operation();
    let _gate = lock_qq_sync();
    let sources = {
        let db = state.lock_db();
        match list_sync_sources(&db) {
            Ok(sources) => sources,
            Err(err) => {
                eprintln!("[MemeDock] 读取 QQ 同步来源失败，本轮保持静默：{err}");
                return AutoSyncOutcome::default();
            }
        }
    };
    let selected = if auto_only { auto_watch_candidates(&sources) } else { enabled_scan_candidates(&sources) };
    if selected.is_empty() {
        return AutoSyncOutcome::default();
    }
    let data_root = state.data_root();
    run_qq_sources(&state.db, &data_root, &selected, RETRY_DELAY)
}

pub fn auto_sync_message(imported_count: usize) -> String {
    format!("已同步 {imported_count} 张新收藏")
}

/// 自动同步的非侵入反馈：有新增才发 library://changed、迷你窗轻提示与托盘气泡，否则完全静默。
pub fn publish_auto_sync(app: &AppHandle, outcome: &AutoSyncOutcome) {
    if outcome.imported_count == 0 {
        return;
    }
    let message = auto_sync_message(outcome.imported_count);
    if let Err(err) = app.emit("library://changed", ()) {
        eprintln!("[MemeDock] 自动同步后发送 library://changed 失败：{err}");
    }
    if let Err(err) = app.emit(AUTO_SYNC_RESULT_EVENT, outcome) {
        eprintln!("[MemeDock] 发送自动同步结果事件失败：{err}");
    }
    if let Some(tray) = app.tray_by_id(crate::mini::TRAY_ID) {
        let _ = tray.set_tooltip(Some(format!("MemeDock — {message}")));
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(TRAY_FEEDBACK_MS));
            crate::mini::refresh_tray_tooltip(&app);
        });
    }
    eprintln!("[MemeDock] {message}（来源 {} 个，失败/跳过 {} 个来源）", outcome.source_count, outcome.failed_sources);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceFingerprint {
    Available { signature: u64, file_count: usize },
    /// 目录暂不可读/不存在/有文件占用：这一轮不更新基线，避免把暂时读不到误当作删除或新增。
    Unavailable,
}

/// 只对实际被监听目录做轻量指纹：文件路径 + 长度 + 修改时间；不读取图片内容、不解码、不哈希原图。
pub fn fingerprint_source(root: &Path) -> SourceFingerprint {
    if !root.is_dir() {
        return SourceFingerprint::Unavailable;
    }
    let scan = collect_image_files(root, true);
    if !scan.errors.is_empty() {
        return SourceFingerprint::Unavailable;
    }
    let mut hasher = DefaultHasher::new();
    for path in &scan.paths {
        let Ok(meta) = std::fs::metadata(path) else {
            return SourceFingerprint::Unavailable;
        };
        path.to_string_lossy().to_lowercase().hash(&mut hasher);
        meta.len().hash(&mut hasher);
        let stamp = meta.modified().ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| (duration.as_secs(), duration.as_nanos()))
            .unwrap_or((0, 0));
        stamp.hash(&mut hasher);
    }
    SourceFingerprint::Available { signature: hasher.finish(), file_count: scan.paths.len() }
}

fn watch_key(path: &str) -> String {
    path_lookup_key(&normalize_input_path(path))
}

#[derive(Debug, Clone)]
struct PendingChange {
    fingerprint: SourceFingerprint,
    changed_at_ms: u64,
}

/// 防抖状态机：本轮指纹相对基线发生变化后进入 pending；只有连续稳定满 debounce_ms 才出队。
/// 每次变化（含写入未完成的长度/时间变化）都会重置计时；不可读轮次不清基线也不重置 pending。
#[derive(Debug, Default)]
pub struct WatchTracker {
    baselines: HashMap<String, SourceFingerprint>,
    pending: HashMap<String, PendingChange>,
}

impl WatchTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.baselines.clear();
        self.pending.clear();
    }

    pub fn retain_sources(&mut self, active_keys: &HashSet<String>) {
        self.baselines.retain(|key, _| active_keys.contains(key));
        self.pending.retain(|key, _| active_keys.contains(key));
    }

    /// 初始化现有文件的基线：已有内容只记录、不触发导入；之后新增或改写的文件才进入防抖。
    /// 暂不可用的目录也记下哨兵基线，待它稍后出现/恢复读取时按变化进入防抖，避免漏掉首次写盘的收藏。
    pub fn seed(&mut self, samples: &[(String, SourceFingerprint)]) {
        let mut seen = HashSet::new();
        for (key, fingerprint) in samples {
            self.baselines.insert(key.clone(), fingerprint.clone());
            self.pending.remove(key);
            seen.insert(key.clone());
        }
        self.baselines.retain(|key, _| seen.contains(key));
        self.pending.retain(|key, _| seen.contains(key));
    }

    /// 返回已经稳定满防抖窗口的来源 key（升序），并立即把它们的新指纹记为基线防止重复触发。
    pub fn observe(&mut self, now_ms: u64, samples: &[(String, SourceFingerprint)], debounce_ms: u64) -> Vec<String> {
        let mut ready = Vec::new();
        for (key, fingerprint) in samples {
            match self.baselines.get(key) {
                None => {
                    self.baselines.insert(key.clone(), fingerprint.clone());
                    self.pending.remove(key);
                }
                // 本轮暂时不可读：旧基线和 pending 计时都原样保留。
                Some(_) if matches!(fingerprint, SourceFingerprint::Unavailable) => {}
                Some(baseline) if baseline == fingerprint => {
                    self.pending.remove(key);
                }
                Some(_) => {
                    let stable_since = match self.pending.get(key) {
                        Some(pending) if &pending.fingerprint == fingerprint => Some(pending.changed_at_ms),
                        _ => {
                            self.pending.insert(key.clone(), PendingChange { fingerprint: fingerprint.clone(), changed_at_ms: now_ms });
                            None
                        }
                    };
                    if stable_since.is_some_and(|since| now_ms.saturating_sub(since) >= debounce_ms) {
                        ready.push(key.clone());
                        self.baselines.insert(key.clone(), fingerprint.clone());
                    }
                }
            }
        }
        ready.sort();
        for key in &ready {
            self.pending.remove(key);
        }
        ready
    }
}

#[derive(Debug, Clone)]
struct WatchConfig {
    revision: u64,
    auto_sync_on_startup: bool,
    auto_watch_sync: bool,
    poll_ms: u64,
    debounce_ms: u64,
    auto_sources: Vec<SyncSourceDto>,
}

fn read_watch_config(app: &AppHandle) -> Option<WatchConfig> {
    let revision = WATCH_CONFIG_REVISION.load(Ordering::SeqCst);
    let state = app.state::<AppState>();
    let db = state.lock_db();
    let settings = match settings::read_mini_settings(&db) {
        Ok(settings) => settings,
        Err(err) => {
            eprintln!("[MemeDock] 读取自动同步设置失败，本轮保持静默：{err}");
            return None;
        }
    };
    let sources = match list_sync_sources(&db) {
        Ok(sources) => sources,
        Err(err) => {
            eprintln!("[MemeDock] 读取自动监听来源失败，本轮保持静默：{err}");
            return None;
        }
    };
    Some(WatchConfig {
        revision,
        auto_sync_on_startup: settings.auto_sync_on_startup,
        auto_watch_sync: settings.auto_watch_sync,
        poll_ms: settings.auto_watch_poll_ms,
        debounce_ms: settings.auto_watch_debounce_ms,
        auto_sources: auto_watch_candidates(&sources),
    })
}

fn wait_for_config_change(milliseconds: u64, revision: u64) {
    let mut waited = 0;
    while waited < milliseconds {
        let step = 250.min(milliseconds - waited);
        std::thread::sleep(Duration::from_millis(step));
        waited += step;
        if WATCH_CONFIG_REVISION.load(Ordering::SeqCst) != revision {
            break;
        }
    }
}

fn samples_for(sources: &[SyncSourceDto]) -> Vec<(String, SourceFingerprint)> {
    sources.iter().map(|source| (watch_key(&source.path), fingerprint_source(Path::new(&source.path)))).collect()
}

/// 启动后台线程：等待约 4 秒后做一次静默增量扫描，此后按低频配置只轮询用户开启监听的来源。
pub fn start_auto_sync(app: AppHandle) {
    let spawned = std::thread::Builder::new().name("memedock-qq-auto-sync".to_string()).spawn(move || run_watcher(&app));
    if let Err(err) = spawned {
        eprintln!("[MemeDock] 启动后台自动增量同步线程失败（不影响手动同步）：{err}");
    }
}

fn run_watcher(app: &AppHandle) {
    let clock = Instant::now();
    let mut tracker = WatchTracker::new();
    std::thread::sleep(STARTUP_SYNC_DELAY);
    if let Some(config) = read_watch_config(app) {
        // 先记下启动瞬间的文件指纹；启动扫描期间新增的文件仍会相对旧基线被检测到。
        if config.auto_watch_sync {
            tracker.seed(&samples_for(&config.auto_sources));
        }
        if config.auto_sync_on_startup && !config.auto_sources.is_empty() {
            let outcome = sync_candidates_with_app(app, true);
            publish_auto_sync(app, &outcome);
        }
    }
    loop {
        let Some(config) = read_watch_config(app) else {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        };
        if !config.auto_watch_sync || config.auto_sources.is_empty() {
            tracker.clear();
            wait_for_config_change(config.poll_ms, config.revision);
            continue;
        }
        let active_keys: HashSet<String> = config.auto_sources.iter().map(|source| watch_key(&source.path)).collect();
        tracker.retain_sources(&active_keys);
        let now_ms = clock.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let samples = samples_for(&config.auto_sources);
        let ready = tracker.observe(now_ms, &samples, config.debounce_ms);
        if !ready.is_empty() {
            let ready_set: HashSet<&str> = ready.iter().map(String::as_str).collect();
            let selected: Vec<SyncSourceDto> = config.auto_sources.iter()
                .filter(|source| ready_set.contains(watch_key(&source.path).as_str()))
                .cloned().collect();
            if !selected.is_empty() {
                // 轮询触发的增量只扫描稳定的新增/变化来源；同时仍通过共享操作锁与数据迁移互斥。
                let state = app.state::<AppState>();
                let outcome = {
                    let _operation = state.begin_shared_operation();
                    let _gate = lock_qq_sync();
                    let data_root = state.data_root();
                    run_qq_sources(&state.db, &data_root, &selected, RETRY_DELAY)
                };
                publish_auto_sync(app, &outcome);
            }
        }
        wait_for_config_change(config.poll_ms, config.revision);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::queries;
    use image::{ImageFormat, RgbaImage};
    use std::fs;
    use tempfile::tempdir;

    fn available(signature: u64) -> SourceFingerprint {
        SourceFingerprint::Available { signature, file_count: 1 }
    }

    fn sample(key: &str, signature: u64) -> (String, SourceFingerprint) {
        (key.to_string(), available(signature))
    }

    fn source(id: i64, path: &str, enabled: bool, auto_watch: bool, kind: &str) -> SyncSourceDto {
        SyncSourceDto { id, name: "test".into(), source_type: kind.into(), path: path.into(), enabled, auto_watch, min_size_kb: 1, min_dim_px: 32, last_scan_at: None, target_category_id: None }
    }

    #[test]
    fn legacy_backfill_watches_only_personal_original_once_and_respects_later_opt_out() {
        let tmp = tempdir().unwrap();
        let conn = crate::db::open(&tmp.path().join("library.db")).unwrap();
        let rows = [
            ("account A Ori", r"D:\QQ\1405512654\nt_qq\nt_data\Emoji\personal_emoji\Ori", 0),
            ("account B Ori", r"E:\Tencent Files\2670195316\nt_qq\nt_data\Emoji\personal_emoji\Ori", 0),
            ("legacy Ori already watched", r"D:\QQ\1405512654\CustomFace\Ori", 1),
            ("Thumb", r"D:\QQ\1405512654\nt_qq\nt_data\Emoji\personal_emoji\Thumb", 0),
            ("marketface", r"D:\QQ\1405512654\nt_qq\nt_data\Emoji\marketface", 0),
            ("emoji-recv", r"D:\QQ\1405512654\nt_qq\nt_data\Emoji\emoji-recv", 0),
            ("chat image", r"D:\QQ\1405512654\Image\Group2", 0),
            ("custom dir", r"D:\我的收藏\QQ", 0),
        ];
        for (name, path, watch) in rows {
            conn.execute("INSERT INTO sync_sources(name, source_type, path, enabled, auto_watch) VALUES (?1, 'qq_scan', ?2, 1, ?3)", rusqlite::params![name, path, watch]).unwrap();
        }
        assert_eq!(backfill_legacy_personal_original_watch(&conn).unwrap(), 2, "只自动纳入两个原本未监听的个人收藏原图来源");
        let sources = list_sync_sources(&conn).unwrap();
        for source in &sources {
            let original = matches!(source.name.as_str(), "account A Ori" | "account B Ori" | "legacy Ori already watched");
            assert_eq!(source.auto_watch, original, "{}", source.name);
        }
        conn.execute("UPDATE sync_sources SET auto_watch = 0 WHERE name = 'account A Ori'", []).unwrap();
        assert_eq!(backfill_legacy_personal_original_watch(&conn).unwrap(), 0, "一次性标记存在时不再回填");
        let after = list_sync_sources(&conn).unwrap();
        assert!(!after.iter().find(|s| s.name == "account A Ori").unwrap().auto_watch, "不能覆盖用户之后的关闭选择");
    }

    #[test]
    fn only_enabled_auto_watch_qq_sources_are_watched_and_manual_button_ignores_auto_watch_flag() {
        let sources = vec![
            source(1, r"C:\QQ\Ori", true, true, "qq_scan"),
            source(2, r"C:\QQ\marketface", true, false, "qq_scan"),
            source(3, r"C:\QQ\Image", false, true, "qq_scan"),
            source(4, r"C:\Other", true, true, "manual"),
            source(5, "   ", true, true, "qq_scan"),
        ];
        let auto = auto_watch_candidates(&sources);
        assert_eq!(auto.iter().map(|s| s.id).collect::<Vec<_>>(), vec![1]);
        let manual = enabled_scan_candidates(&sources);
        assert_eq!(manual.iter().map(|s| s.id).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn debounce_waits_for_stable_fingerprint_and_resets_on_further_changes() {
        let mut tracker = WatchTracker::new();
        let a = sample("ori", 1);
        assert!(tracker.observe(0, std::slice::from_ref(&a), 1500).is_empty(), "首次见面只建立基线");
        let b = sample("ori", 2);
        assert!(tracker.observe(100, std::slice::from_ref(&b), 1500).is_empty());
        assert!(tracker.observe(1000, std::slice::from_ref(&b), 1500).is_empty(), "才过 900ms");
        assert!(tracker.observe(1599, std::slice::from_ref(&b), 1500).is_empty(), "1499ms 仍不稳定");
        let c = sample("ori", 3);
        assert!(tracker.observe(1600, std::slice::from_ref(&c), 1500).is_empty(), "写盘继续变化，重置计时");
        assert!(tracker.observe(3000, std::slice::from_ref(&c), 1500).is_empty(), "距变化仅 1400ms");
        assert_eq!(tracker.observe(3100, std::slice::from_ref(&c), 1500), vec!["ori".to_string()], "稳定满 1500ms 才触发");
        assert!(tracker.observe(3300, std::slice::from_ref(&c), 1500).is_empty(), "触发后已提交基线，不重复触发");
        // 写完后的最终指纹又回到旧基线时，应取消 pending。
        let b_again = sample("ori", 2);
        assert!(tracker.observe(3400, std::slice::from_ref(&b_again), 1500).is_empty());
        assert!(tracker.observe(4000, std::slice::from_ref(&c), 1500).is_empty(), "变回基线清除 pending");
        assert!(tracker.observe(10_000, std::slice::from_ref(&c), 1500).is_empty());
    }

    #[test]
    fn unavailable_directory_becomes_pending_once_when_it_first_appears() {
        let mut tracker = WatchTracker::new();
        let missing = ("ori".to_string(), SourceFingerprint::Unavailable);
        let present = sample("ori", 42);
        tracker.seed(std::slice::from_ref(&missing));
        assert!(tracker.observe(100, std::slice::from_ref(&present), 1500).is_empty(), "目录刚出现先进入防抖");
        assert_eq!(tracker.observe(1600, std::slice::from_ref(&present), 1500), vec!["ori".to_string()]);
        assert!(tracker.observe(1700, std::slice::from_ref(&present), 1500).is_empty());

        // 运行中新增的监听来源如果第一次扫描恰好不可用，也不能把之后首次出现的文件静默当作旧基线。
        let mut fresh = WatchTracker::new();
        assert!(fresh.observe(0, std::slice::from_ref(&missing), 1500).is_empty());
        assert!(fresh.observe(500, std::slice::from_ref(&present), 1500).is_empty());
        assert_eq!(fresh.observe(2000, std::slice::from_ref(&present), 1500), vec!["ori".to_string()]);
    }

    #[test]
    fn unavailable_scans_never_reset_baseline_or_pending_and_removed_sources_are_forgotten() {
        let mut tracker = WatchTracker::new();
        tracker.seed(&[sample("a", 1), sample("b", 10)]);
        let b = sample("b", 11);
        assert!(tracker.observe(100, std::slice::from_ref(&b), 1500).is_empty());
        let unavailable = ("b".to_string(), SourceFingerprint::Unavailable);
        assert!(tracker.observe(700, std::slice::from_ref(&unavailable), 1500).is_empty());
        assert!(tracker.observe(1599, std::slice::from_ref(&b), 1500).is_empty(), "占用轮次不重置 pending 计时，1599-100 仅 1499ms");
        assert_eq!(tracker.observe(1600, std::slice::from_ref(&b), 1500), vec!["b".to_string()]);
        let new_source = sample("c", 99);
        assert!(tracker.observe(1800, std::slice::from_ref(&new_source), 1500).is_empty(), "新加入监听只建基线，不把旧文件当新增");
        let only_c: HashSet<String> = ["c".to_string()].into_iter().collect();
        tracker.retain_sources(&only_c);
        let a_changed = sample("a", 2);
        assert!(tracker.observe(2000, std::slice::from_ref(&a_changed), 1500).is_empty());
        assert!(tracker.observe(9000, std::slice::from_ref(&a_changed), 1500).is_empty(), "已移出监听的来源不触发");
    }

    #[test]
    fn fingerprint_tracks_magic_images_only_and_reports_unavailable_directory() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("Ori");
        fs::create_dir_all(&root).unwrap();
        let first = root.join("first.cache");
        fs::write(&first, b"GIF89a\x01\x00\x01\x00").unwrap();
        fs::write(root.join("notes.txt"), b"not image").unwrap();
        let initial = fingerprint_source(&root);
        let SourceFingerprint::Available { file_count, signature } = initial.clone() else { panic!("expected available") };
        assert_eq!(file_count, 1);
        fs::write(root.join("notes.txt"), b"not image but changed").unwrap();
        assert_eq!(fingerprint_source(&root), initial, "非图片文件不触发增量");
        fs::write(root.join("second.cache"), b"\x89PNG\r\n\x1a\n").unwrap();
        match fingerprint_source(&root) {
            SourceFingerprint::Available { file_count, signature: changed } => { assert_eq!(file_count, 2); assert_ne!(changed, signature); }
            other => panic!("unexpected {other:?}"),
        }
        fs::write(&first, b"GIF89a\x01\x00\x01\x00\xff").unwrap();
        assert_ne!(fingerprint_source(&root), initial, "同一路径写盘变化也会改变指纹");
        assert_eq!(fingerprint_source(&dir.path().join("missing")), SourceFingerprint::Unavailable);
    }

    fn write_png(path: &Path, seed: u32) {
        let mut state = seed.wrapping_mul(747796405).wrapping_add(2891336453);
        let img = RgbaImage::from_fn(48, 48, |_, _| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            image::Rgba([(state >> 24) as u8, (state >> 16) as u8, (state >> 8) as u8, 255])
        });
        image::DynamicImage::ImageRgba8(img).save_with_format(path, ImageFormat::Png).unwrap();
    }

    #[test]
    fn incremental_run_uses_magic_and_sha_pipeline_preserves_watch_choice_and_skips_bad_files_after_one_retry() {
        let tmp = tempdir().unwrap();
        let data_root = tmp.path().join("data");
        fs::create_dir_all(data_root.join("library")).unwrap();
        fs::create_dir_all(data_root.join("thumbs")).unwrap();
        let ori = tmp.path().join("NTQQ").join("nt_data").join("Emoji").join("personal_emoji").join("Ori");
        fs::create_dir_all(&ori).unwrap();
        let conn = Mutex::new(crate::db::open(&data_root.join("library.db")).unwrap());
        let raw_path = ori.to_string_lossy().into_owned();
        {
            let db = conn.lock().unwrap();
            db.execute("INSERT INTO sync_sources(name,source_type,path,enabled,auto_watch,min_size_kb,min_dim_px) VALUES('Ori','qq_scan',?1,1,1,1,32)", [&raw_path]).unwrap();
        }
        write_png(&ori.join("new-favorite.png"), 11);
        let sources = { let db = conn.lock().unwrap(); auto_watch_candidates(&list_sync_sources(&db).unwrap()) };
        assert_eq!(sources.len(), 1);
        let first = run_qq_sources(&conn, &data_root, &sources, Duration::ZERO);
        assert_eq!((first.imported_count, first.source_count, first.retried_sources, first.failed_sources, first.error_count), (1, 1, 0, 0, 0));
        {
            let db = conn.lock().unwrap();
            let categories = queries::list_categories(&db).unwrap();
            let favorites = categories.iter().find(|c| c.name == "QQ个人收藏 - 未知账号").expect("无账号路径进入未知账号收藏分类");
            let category_id: Option<i64> = db.query_row("SELECT sc.category_id FROM sticker_categories sc JOIN stickers s ON s.id = sc.sticker_id WHERE s.source_type='qq_scan' LIMIT 1", [], |row| row.get(0)).unwrap();
            assert_eq!(category_id, Some(favorites.id));
            assert!(list_sync_sources(&db).unwrap()[0].auto_watch, "自动同步写回来源后仍保留 auto_watch=1");
            db.execute("UPDATE sync_sources SET auto_watch=1 WHERE id=1", []).unwrap();
        }
        let second = run_qq_sources(&conn, &data_root, &sources, Duration::ZERO);
        assert_eq!((second.imported_count, second.duplicate_count, second.retried_sources), (0, 1, 0), "重复文件 SHA-256 去重，无新增保持静默由发布层保证");
        let updated = {
            let db = conn.lock().unwrap();
            crate::sync::update_sync_source(&db, 1, &crate::sync::SyncSourcePatch { enabled: Some(false), auto_watch: Some(true) }).unwrap_err()
        };
        assert_eq!(updated.code(), "sync_source_disabled");
        let toggled_off = {
            let db = conn.lock().unwrap();
            crate::sync::update_sync_source(&db, 1, &crate::sync::SyncSourcePatch { enabled: Some(true), auto_watch: Some(false) }).unwrap()
        };
        assert!(!toggled_off.auto_watch && toggled_off.enabled);
        {
            let db = conn.lock().unwrap();
            db.execute("UPDATE sync_sources SET auto_watch=1 WHERE id=1", []).unwrap();
        }
        // 第二个文件只有 PNG 魔数、无法解码：第一次报告文件错误 -> 恰好重试一次 -> 仍失败则跳过，已有收藏不受影响。
        // 文件头合法且大于 1 KB 的最小文件大小阈值，才进入魔数识别后的真实解码失败路径。
        let mut truncated_png = b"\x89PNG\r\n\x1a\n".to_vec();
        truncated_png.resize(2048, 0);
        fs::write(ori.join("still-writing.png"), truncated_png).unwrap();
        let degraded = run_qq_sources(&conn, &data_root, &sources, Duration::ZERO);
        assert_eq!((degraded.imported_count, degraded.retried_sources, degraded.failed_sources), (0, 1, 1));
        assert_eq!(degraded.error_count, 1);
        assert!(degraded.error_count >= 1);
        let total: i64 = { let db = conn.lock().unwrap(); db.query_row("SELECT COUNT(*) FROM stickers", [], |row| row.get(0)).unwrap() };
        assert_eq!(total, 1);
    }

    #[test]
    fn auto_incremental_reuses_renamed_binding_and_rebinds_only_after_category_deletion() {
        let tmp = tempdir().unwrap();
        let data_root = tmp.path().join("data");
        fs::create_dir_all(data_root.join("library")).unwrap();
        fs::create_dir_all(data_root.join("thumbs")).unwrap();
        // 明确的 QQ 号路径：分类名应能从账号推导；不碰生产目录。
        let ori = tmp.path().join("123456").join("NTQQ").join("nt_data").join("Emoji").join("personal_emoji").join("Ori");
        fs::create_dir_all(&ori).unwrap();
        let conn = Mutex::new(crate::db::open(&data_root.join("library.db")).unwrap());
        let raw_path = ori.to_string_lossy().into_owned();
        {
            let db = conn.lock().unwrap();
            db.execute("INSERT INTO sync_sources(name,source_type,path,enabled,auto_watch,min_size_kb,min_dim_px) VALUES('Ori','qq_scan',?1,1,1,1,32)", [&raw_path]).unwrap();
        }
        write_png(&ori.join("first.png"), 41);
        let candidates = |db: &Mutex<rusqlite::Connection>| auto_watch_candidates(&list_sync_sources(&db.lock().unwrap()).unwrap());
        let first = run_qq_sources(&conn, &data_root, &candidates(&conn), Duration::ZERO);
        assert_eq!((first.imported_count, first.source_count, first.failed_sources), (1, 1, 0));
        let (bound_id, original_id, original_name) = {
            let db = conn.lock().unwrap();
            let source = &list_sync_sources(&db).unwrap()[0];
            let id = source.target_category_id.expect("初次扫描应写入目录绑定");
            let category = queries::find_category(&db, id).unwrap().unwrap();
            assert_eq!(category.name, "QQ个人收藏 - 123456");
            assert_eq!(source.auto_watch, true);
            (id, id, category.name)
        };
        {
            let db = conn.lock().unwrap();
            db.execute("UPDATE categories SET name='大号收藏' WHERE id=?1", [bound_id]).unwrap();
        }
        write_png(&ori.join("second.png"), 42);
        let second = run_qq_sources(&conn, &data_root, &candidates(&conn), Duration::ZERO);
        assert_eq!((second.imported_count, second.duplicate_count, second.source_count, second.failed_sources), (1, 1, 1, 0));
        {
            let db = conn.lock().unwrap();
            let source = &list_sync_sources(&db).unwrap()[0];
            assert_eq!(source.target_category_id, Some(original_id));
            let category = queries::find_category(&db, bound_id).unwrap().unwrap();
            assert_eq!(category.name, "大号收藏", "自动增量不能把用户改过的名称改回去");
            let second_id: i64 = db.query_row("SELECT id FROM stickers WHERE orig_filename='second.png'", [], |row| row.get(0)).unwrap();
            let imported = queries::sticker_category_ids(&db, second_id).unwrap();
            assert_eq!(imported, vec![original_id]);
            assert_eq!(queries::find_category(&db, imported[0]).unwrap().unwrap().name, "大号收藏");
            assert!(queries::find_category_by_name(&db, &original_name).unwrap().is_none());
            let with_name: i64 = db.query_row("SELECT COUNT(*) FROM categories WHERE name='大号收藏'", [], |row| row.get(0)).unwrap();
            assert_eq!(with_name, 1);
            // 删除被绑定分类（外键将来源映射置空）；已有收藏保留，仅归属回退。
            db.execute("DELETE FROM categories WHERE id=?1", [bound_id]).unwrap();
            assert_eq!(list_sync_sources(&db).unwrap()[0].target_category_id, None);
        }
        // 已登记来源的自动增量不依赖重新走“用户勾选目录”步骤，也能发现绑定失效并重建后回写新 ID。
        write_png(&ori.join("third.png"), 43);
        let third = run_qq_sources(&conn, &data_root, &candidates(&conn), Duration::ZERO);
        assert_eq!(third.imported_count, 1);
        assert_eq!(third.failed_sources, 0);
        let rebuilt_id = {
            let db = conn.lock().unwrap();
            let rebuilt = queries::find_category_by_name(&db, &original_name).unwrap().expect("绑定失效应回退到账号默认名重建");
            assert_ne!(rebuilt.id, original_id);
            let source = &list_sync_sources(&db).unwrap()[0];
            assert_eq!(source.target_category_id, Some(rebuilt.id), "重建后更新映射，后续继续复用");
            let third_id: i64 = db.query_row("SELECT id FROM stickers WHERE orig_filename='third.png'", [], |row| row.get(0)).unwrap();
            let imported = queries::sticker_category_ids(&db, third_id).unwrap();
            assert_eq!(imported, vec![rebuilt.id], "回退重建后加入新分类，不再有旧分类绑定");
            db.execute("UPDATE categories SET name='新大号收藏' WHERE id=?1", [rebuilt.id]).unwrap();
            rebuilt.id
        };
        write_png(&ori.join("fourth.png"), 44);
        let fourth = run_qq_sources(&conn, &data_root, &candidates(&conn), Duration::ZERO);
        assert_eq!(fourth.imported_count, 1);
        let db = conn.lock().unwrap();
        let final_source = &list_sync_sources(&db).unwrap()[0];
        assert_eq!(final_source.target_category_id, Some(rebuilt_id));
        assert_eq!(queries::find_category(&db, rebuilt_id).unwrap().unwrap().name, "新大号收藏");
        let fourth_id: i64 = db.query_row("SELECT id FROM stickers WHERE orig_filename='fourth.png'", [], |row| row.get(0)).unwrap();
        let imported = queries::sticker_category_ids(&db, fourth_id).unwrap();
        assert_eq!(imported, vec![rebuilt_id]);
        assert_eq!(queries::find_category(&db, imported[0]).unwrap().unwrap().name, "新大号收藏");
        assert!(queries::find_category_by_name(&db, &original_name).unwrap().is_none());
        let total: i64 = db.query_row("SELECT COUNT(*) FROM stickers", [], |row| row.get(0)).unwrap();
        assert_eq!(total, 4, "重复扫描只跳过重复，不丢任何原有收藏");
    }
}
