//! QQ 本地缓存同步：调用只读扫描器 + 统一入库管线，并把来源与日志持久化。
pub mod auto_sync;
pub mod folder_scanner;
pub mod qq_buckets;
pub mod qq_probe;
pub mod reclassify;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use crate::core::importer::{self, ImportFileError, ImportOptions, ImportReport};
use crate::core::pool;
use crate::db::queries;
use crate::error::AppError;

use folder_scanner::collect_image_files;
use qq_buckets::{classify_cache_directory, extract_account_from_path, QqCategoryKind};

/// 手动同步、迷你窗按钮与后台自动增量共用同一把串行锁：避免同时扫描/解码同一批文件时做无用功。
pub fn lock_qq_sync() -> MutexGuard<'static, ()> {
    static QQ_SYNC_GATE: Mutex<()> = Mutex::new(());
    QQ_SYNC_GATE.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// 每个选中目录的目标分类（分类名由用户确认，可编辑）。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QqSyncTarget {
    pub path: String,
    pub category_name: String,
    #[serde(default)]
    pub category_kind: Option<QqCategoryKind>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QqSyncInput {
    pub paths: Vec<String>,
    /// 兼容旧调用：显式 category_id 优先于 targets；未传 targets 时按目录自动分桶。
    pub category_id: Option<i64>,
    #[serde(default)]
    pub targets: Option<Vec<QqSyncTarget>>,
    /// 重复内容默认只跳过；勾选后仅把已有 qq_scan 行归入本次所选分类，不动其它来源。
    #[serde(default)]
    pub update_duplicate_categories: bool,
    pub min_size_kb: Option<u64>,
    pub min_dim_px: Option<u32>,
    pub operation_id: Option<String>,
}

#[derive(Debug, Clone, Copy)]
struct ResolvedSyncTarget {
    category_id: i64,
}

fn normalize_input_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() { return String::new(); }
    Path::new(trimmed).components().as_path().to_string_lossy().into_owned()
}

fn path_lookup_key(normalized_path: &str) -> String {
    normalized_path.to_lowercase()
}

/// 查找目录已绑定且仍然存在的目标分类：改名后保持绑定，只有分类被删才回退。
pub fn bound_category_for_path(db: &Connection, normalized_path: &str) -> Result<Option<i64>, AppError> {
    let key = path_lookup_key(normalized_path);
    let mut stmt = db.prepare("SELECT path, target_category_id FROM sync_sources WHERE source_type = 'qq_scan' AND target_category_id IS NOT NULL")?;
    let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (stored_path, category_id) in rows {
        if path_lookup_key(&normalize_input_path(&stored_path)) == key {
            if queries::find_category(db, category_id)?.is_some() {
                return Ok(Some(category_id));
            }
            return Ok(None);
        }
    }
    Ok(None)
}

/// 预先解析并幂等创建需要直接入精选主库的目录的目标分类：任何空名称 / 超长名称都在扫描前报错，避免部分目录先入库。
/// 缓存桶（接收缓存/商城/聊天图片/缩略图）只进淘金池，不创建精选分类，也不在此返回目标。
fn resolve_sync_targets(db: &Connection, paths: &[String], input: &QqSyncInput) -> Result<HashMap<String, ResolvedSyncTarget>, AppError> {
    if let Some(id) = input.category_id {
        if queries::find_category(db, id)?.is_none() {
            return Err(AppError::coded("category_not_found", "所选目标分类不存在，请重新选择"));
        }
        return Ok(paths.iter().map(|path| (path_lookup_key(path), ResolvedSyncTarget { category_id: id })).collect());
    }
    let mut explicit: HashMap<String, &QqSyncTarget> = HashMap::new();
    if let Some(targets) = &input.targets {
        for target in targets {
            let normalized = normalize_input_path(&target.path);
            if normalized.is_empty() { continue; }
            explicit.entry(path_lookup_key(&normalized)).or_insert(target);
        }
    }
    // 先校验全部目录的目标名称，全部合法后才写库创建，避免后面的无效输入留下半套分类。
    // 已绑定且存在的分类优先于本次界面里的默认名/用户改名建议。
    let mut planned: Vec<(String, Option<i64>, String, &'static str)> = Vec::with_capacity(paths.len());
    for raw in paths {
        let key = path_lookup_key(raw);
        if pool::pool_bucket_for_directory(raw).is_some() {
            continue;
        }
        if let Some(category_id) = bound_category_for_path(db, raw)? {
            planned.push((key, Some(category_id), String::new(), ""));
            continue;
        }
        let (category_name, icon) = match explicit.get(&path_lookup_key(raw)) {
            Some(target) => {
                let name = target.category_name.trim();
                if name.is_empty() {
                    return Err(AppError::coded("invalid_name", "目标分类名称不能为空"));
                }
                if name.chars().count() > 60 {
                    return Err(AppError::coded("invalid_name", "分类名称不能超过 60 个字符"));
                }
                let kind = target.category_kind.or_else(|| classify_cache_directory(raw)).unwrap_or(QqCategoryKind::Manual);
                (name.to_string(), kind.icon())
            }
            None => {
                let kind = classify_cache_directory(raw).unwrap_or(QqCategoryKind::Manual);
                (kind.suggested_category_name_for(extract_account_from_path(raw).as_deref()), kind.icon())
            }
        };
        planned.push((key, None, category_name, icon));
    }
    let mut resolved = HashMap::new();
    for (key, bound_id, category_name, icon) in planned {
        let category_id = match bound_id {
            Some(id) => id,
            None => queries::ensure_category_by_name(db, &category_name, icon)?,
        };
        resolved.insert(key, ResolvedSyncTarget { category_id });
    }
    Ok(resolved)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncProgress {
    pub operation_id: String,
    pub phase: String,
    pub dir_index: usize,
    pub dir_total: usize,
    pub current_path: String,
    pub scanned: usize,
    pub total: usize,
    pub imported: usize,
    pub duplicates: usize,
    pub filtered: usize,
    pub errors: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncLogDto {
    pub id: i64,
    pub source_id: Option<i64>,
    pub source_name: String,
    pub source_path: String,
    pub status: String,
    pub scanned_count: i64,
    pub imported_count: i64,
    pub skipped_dup_count: i64,
    pub error_count: i64,
    pub message: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncSourceDto {
    pub id: i64,
    pub name: String,
    pub source_type: String,
    pub path: String,
    pub enabled: bool,
    pub auto_watch: bool,
    pub min_size_kb: i64,
    pub min_dim_px: i64,
    pub last_scan_at: Option<i64>,
    pub target_category_id: Option<i64>,
}

/// QQ 同步来源的启用/自动监听开关；只改变后续同步策略，不触发扫描或修改任何表情。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncSourcePatch {
    pub enabled: Option<bool>,
    pub auto_watch: Option<bool>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QqSyncResult {
    pub report: ImportReport,
    pub logs: Vec<SyncLogDto>,
    /// 勾选「已存在重复项也按新选择更新分类」后实际改分类的已有 qq_scan 记录数。
    pub updated_categories: usize,
    /// 仅淘金池：本轮新索引/内容更新的缓存文件数（不计入精选库）。
    pub pool_indexed: usize,
    pub pool_updated: usize,
}

fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn new_operation_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    format!("qq-{}-{}", now_millis(), COUNTER.fetch_add(1, Ordering::Relaxed))
}

fn lock_db(conn: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn map_log(row: &Row<'_>) -> rusqlite::Result<SyncLogDto> {
    Ok(SyncLogDto {
        id: row.get(0)?,
        source_id: row.get(1)?,
        source_name: row.get(2)?,
        source_path: row.get(3)?,
        status: row.get(4)?,
        scanned_count: row.get(5)?,
        imported_count: row.get(6)?,
        skipped_dup_count: row.get(7)?,
        error_count: row.get(8)?,
        message: row.get(9)?,
        created_at: row.get(10)?,
    })
}

/// 同步历史：优先使用日志自带快照，旧日志没快照时回退 JOIN 来源表。
pub fn list_sync_logs(conn: &Connection, limit: Option<i64>) -> Result<Vec<SyncLogDto>, AppError> {
    let limit = limit.unwrap_or(50).clamp(1, 500);
    let mut stmt = conn.prepare_cached(
        "SELECT l.id, l.source_id, CASE WHEN l.source_name <> '' THEN l.source_name ELSE COALESCE(s.name, '') END, CASE WHEN l.source_path <> '' THEN l.source_path ELSE COALESCE(s.path, '') END, l.status, l.scanned_count, l.imported_count, l.skipped_dup_count, l.error_count, COALESCE(l.message, ''), l.created_at FROM sync_logs l LEFT JOIN sync_sources s ON s.id = l.source_id ORDER BY l.created_at DESC, l.id DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map(params![limit], map_log)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn list_sync_sources(conn: &Connection) -> Result<Vec<SyncSourceDto>, AppError> {
    let mut stmt = conn.prepare_cached("SELECT id, name, source_type, path, enabled, auto_watch, min_size_kb, min_dim_px, last_scan_at, target_category_id FROM sync_sources ORDER BY id")?;
    let rows = stmt.query_map([], |row| {
        Ok(SyncSourceDto {
            id: row.get(0)?,
            name: row.get(1)?,
            source_type: row.get(2)?,
            path: row.get(3)?,
            enabled: row.get::<_, i64>(4)? != 0,
            auto_watch: row.get::<_, i64>(5)? != 0,
            min_size_kb: row.get(6)?,
            min_dim_px: row.get(7)?,
            last_scan_at: row.get(8)?,
            target_category_id: row.get(9)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn update_sync_source(conn: &Connection, id: i64, patch: &SyncSourcePatch) -> Result<SyncSourceDto, AppError> {
    let current = list_sync_sources(conn)?.into_iter().find(|source| source.id == id)
        .ok_or_else(|| AppError::coded("sync_source_not_found", "同步来源不存在或已被移除，请刷新列表"))?;
    if current.source_type != "qq_scan" {
        return Err(AppError::coded("sync_source_unsupported", "当前仅 QQ 同步来源支持自动增量监听"));
    }
    let enabled = patch.enabled.unwrap_or(current.enabled);
    let auto_watch = patch.auto_watch.unwrap_or(current.auto_watch);
    if !enabled && auto_watch {
        return Err(AppError::coded("sync_source_disabled", "请先启用该来源，再开启自动监听"));
    }
    conn.execute("UPDATE sync_sources SET enabled = ?1, auto_watch = ?2 WHERE id = ?3", params![enabled as i64, auto_watch as i64, id])?;
    list_sync_sources(conn)?.into_iter().find(|source| source.id == id)
        .ok_or_else(|| AppError::coded("sync_source_not_found", "同步来源不存在或已被移除，请刷新列表"))
}

fn source_display_name(raw: &str, root: &Path) -> String {
    root.file_name().and_then(|n| n.to_str()).map(str::to_string).unwrap_or_else(|| raw.to_string())
}

/// 在一个或一批目录上执行 QQ 同步；`on_progress` 可把进度转成 Tauri 事件。
/// 返回统一 ImportReport（汇总所有目录）及本次产生的日志。
pub fn perform_qq_sync(
    conn: &Mutex<Connection>,
    data_root: &Path,
    input: &QqSyncInput,
    on_progress: &mut dyn FnMut(SyncProgress),
) -> Result<QqSyncResult, AppError> {
    let operation_id = input.operation_id.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(new_operation_id);
    let options = ImportOptions::folder_defaults(input.min_size_kb, input.min_dim_px);
    let mut paths: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for raw in &input.paths {
        // 用 Path 组件规范化尾部斜杠/重复分隔符（同时保留 C:\ 与 UNC 根），
        // 去重键忽略大小写，实际扫描与入库的来源路径也使用同一规范形式。
        let normalized = normalize_input_path(raw);
        if normalized.is_empty() { continue; }
        let key = path_lookup_key(&normalized);
        if seen.insert(key.clone()) { paths.push(normalized); }
    }
    if paths.is_empty() {
        return Err(AppError::coded("no_qq_paths", "请先至少选择一个要同步的 QQ 本地缓存目录"));
    }
    // 先解析/创建所有目标分类，再开始扫描入库。兼容显式 category_id、界面逐目录 targets 与旧调用自动分桶。
    let targets = {
        let db = lock_db(conn);
        resolve_sync_targets(&db, &paths, input)?
    };
    let dir_total = paths.len();
    let mut aggregate = ImportReport::default();
    let mut logs: Vec<SyncLogDto> = Vec::new();
    // 已入库或已由前面的目录认领的重复 ID：重复项改分类同样遵循「先选中的桶优先」。
    let mut claimed_ids: HashSet<i64> = HashSet::new();
    let mut updated_categories = 0usize;
    let mut aggregate_pool_indexed = 0usize;
    let mut aggregate_pool_updated = 0usize;

    for (idx, raw) in paths.iter().enumerate() {
        let dir_index = idx + 1;
        let root = Path::new(raw);
        let base_progress = |phase: &str, scanned: usize, total: usize, report: &ImportReport, current: &str, op: &str| SyncProgress {
            operation_id: op.to_string(),
            phase: phase.to_string(),
            dir_index,
            dir_total,
            current_path: current.to_string(),
            scanned,
            total,
            imported: report.imported.len(),
            duplicates: report.duplicates.len(),
            filtered: report.filtered.len(),
            errors: report.errors.len(),
        };
        on_progress(base_progress("scanning", aggregate.scanned, aggregate.scanned, &aggregate, raw, &operation_id));
        let name = source_display_name(raw, root);
        let pool_bucket = pool::pool_bucket_for_directory(raw);
        let mut dir_report = ImportReport::default();
        let mut dir_updated = 0usize;
        let mut source_id: Option<i64> = None;
        let mut pool_indexed = 0usize;
        let mut pool_updated = 0usize;
        let mut pool_unchanged = 0usize;
        let mut pool_marked_missing = 0usize;
        if let Some(bucket_kind) = pool_bucket {
            // 缓存桶：只读索引到淘金池。不建精选分类、不复制原图、不写 stickers、不解码缩略图。
            if !root.is_dir() {
                dir_report.errors.push(ImportFileError { path: raw.clone(), code: "directory_not_found".to_string(), message: "目录不存在、已移动或无权限访问".to_string() });
            } else {
                let now = now_millis();
                let db = lock_db(conn);
                // 新登记的缓存桶默认不自动监听；已存在的来源保留用户的 auto_watch 选择（ON CONFLICT 不覆写）。
                db.execute(
                    "INSERT INTO sync_sources (name, source_type, path, enabled, auto_watch, min_size_kb, min_dim_px, last_scan_at, target_category_id) VALUES (?1, 'qq_scan', ?2, 1, 0, ?3, ?4, ?5, NULL) ON CONFLICT(path) DO UPDATE SET name = excluded.name, source_type = 'qq_scan', enabled = 1, min_size_kb = excluded.min_size_kb, min_dim_px = excluded.min_dim_px, last_scan_at = excluded.last_scan_at, target_category_id = NULL",
                    params![name, raw, options.min_size_kb as i64, options.min_dim_px as i64, now],
                )?;
                source_id = db.query_row("SELECT id FROM sync_sources WHERE path = ?1", params![raw], |row| row.get::<_, i64>(0)).optional()?;
                drop(db);
                let indexed = pool::index_cache_directory(conn, source_id, root, bucket_kind)?;
                for message in indexed.errors {
                    dir_report.errors.push(ImportFileError { path: raw.clone(), code: "scan_error".to_string(), message });
                }
                dir_report.scanned = indexed.scanned;
                pool_indexed = indexed.indexed;
                pool_updated = indexed.updated;
                pool_unchanged = indexed.unchanged;
                pool_marked_missing = indexed.marked_missing;
                let scanned_total = aggregate.scanned + dir_report.scanned;
                on_progress(base_progress("progress", scanned_total, scanned_total, &aggregate, raw, &operation_id));
            }
        } else {
        let target_category = targets.get(&path_lookup_key(raw)).map(|target| target.category_id)
            .ok_or_else(|| AppError::internal("同步目标分类解析缺失"))?;
        if !root.is_dir() {
            dir_report.errors.push(ImportFileError { path: raw.clone(), code: "directory_not_found".to_string(), message: "目录不存在、已移动或无权限访问".to_string() });
        } else {
            let scan = collect_image_files(root, true);
            let scan_error_count = scan.errors.len();
            let candidate_total = scan.paths.len();
            let path_strings: Vec<String> = scan.paths.iter().map(|p| p.to_string_lossy().to_string()).collect();
            on_progress(base_progress("progress", aggregate.scanned, aggregate.scanned + candidate_total, &aggregate, raw, &operation_id));
            let base_scanned = aggregate.scanned;
            let imported_before = aggregate.imported.len();
            let duplicates_before = aggregate.duplicates.len();
            let filtered_before = aggregate.filtered.len();
            let errors_before = aggregate.errors.len();
            let mut report_import = importer::import_paths_with_progress(
                conn, data_root, &path_strings, Some(target_category), "qq_scan", options, &operation_id,
                &mut |p: importer::ImportProgress| {
                    // 当前目录的计数映射到全局累计；只有最后一段完成时才报告 done。
                    let phase = if p.phase == "done" { if dir_index < dir_total { "progress" } else { "done" } } else { p.phase.as_str() };
                    on_progress(SyncProgress {
                        operation_id: operation_id.clone(),
                        phase: phase.to_string(),
                        dir_index,
                        dir_total,
                        current_path: p.current_path.clone(),
                        scanned: base_scanned + p.scanned,
                        total: base_scanned + p.total,
                        imported: imported_before + p.imported,
                        duplicates: duplicates_before + p.duplicates,
                        filtered: filtered_before + p.filtered,
                        errors: errors_before + p.errors,
                    });
                },
            );
            for message in scan.errors {
                report_import.errors.push(ImportFileError { path: raw.clone(), code: "scan_error".to_string(), message });
            }
            report_import.scanned += scan_error_count;
            for sticker in &report_import.imported { claimed_ids.insert(sticker.id); }
            if input.update_duplicate_categories && !report_import.duplicates.is_empty() {
                let db = lock_db(conn);
                let now = now_millis();
                for duplicate in &report_import.duplicates {
                    // 本轮新导入的记录（包括同目录内的重复文件）保留首次入库的分类；
                    // 对其他来源或更早已认领的重复项也完全不改，避免误动用户手动分类。
                    if !claimed_ids.insert(duplicate.existing_id) { continue; }
                    // v7：重复项归类是「追加所选分类」，保留其原有其它分类，不再静默覆盖搬家；
                    // 只对 qq_scan 来源且尚未属于该分类的记录追加一次。
                    let existing_source: Option<String> = db
                        .query_row("SELECT source_type FROM stickers WHERE id = ?1", params![duplicate.existing_id], |row| row.get(0))
                        .optional()?;
                    if existing_source.as_deref() == Some("qq_scan") && queries::add_sticker_category(&db, duplicate.existing_id, target_category, now)? {
                        dir_updated += 1;
                    }
                }
                updated_categories += dir_updated;
            }
            dir_report = report_import;
            // 记录来源并回写 last_scan_at。
            let now = now_millis();
            // 只有个人收藏原图在新登记时默认开启自动监听；接收缓存/商城/聊天图片默认关闭，避免监听大量杂图。
            // 已存在的来源必须保留用户选择过的 auto_watch，重复同步绝不能把它重置。
            let auto_watch_default = classify_cache_directory(raw) == Some(QqCategoryKind::PersonalOriginal);
            let db = lock_db(conn);
            db.execute(
                "INSERT INTO sync_sources (name, source_type, path, enabled, auto_watch, min_size_kb, min_dim_px, last_scan_at, target_category_id) VALUES (?1, 'qq_scan', ?2, 1, ?3, ?4, ?5, ?6, ?7) ON CONFLICT(path) DO UPDATE SET name = excluded.name, source_type = 'qq_scan', enabled = 1, min_size_kb = excluded.min_size_kb, min_dim_px = excluded.min_dim_px, last_scan_at = excluded.last_scan_at, target_category_id = excluded.target_category_id",
                params![name, raw, auto_watch_default as i64, options.min_size_kb as i64, options.min_dim_px as i64, now, target_category],
            )?;
            source_id = db.query_row("SELECT id FROM sync_sources WHERE path = ?1", params![raw], |row| row.get::<_, i64>(0)).optional()?;
        }
        }
        let produced_anything = !dir_report.imported.is_empty() || pool_indexed > 0 || pool_updated > 0 || pool_marked_missing > 0 || (pool_bucket.is_some() && dir_report.scanned > 0);
        let status = if dir_report.errors.is_empty() { "success" } else if produced_anything { "partial" } else { "failed" };
        let mut message = if pool_bucket.is_some() {
            format!("仅零拷贝索引到淘金池（不复制原图、不计入精选库）：扫描 {} 张，新增索引 {} 张，更新 {} 张，未变跳过 {} 张，标记失效 {} 张，失败 {} 项", dir_report.scanned, pool_indexed, pool_updated, pool_unchanged, pool_marked_missing, dir_report.errors.len())
        } else {
            format!("新入库 {} 张，重复跳过 {} 张，过滤噪声 {} 张，失败 {} 项", dir_report.imported.len(), dir_report.duplicates.len(), dir_report.filtered.len(), dir_report.errors.len())
        };
        if dir_updated > 0 { message.push_str(&format!("；按新选择更新已有重复项分类 {dir_updated} 张")); }
        if let Some(first) = dir_report.errors.first() { message.push_str(&format!("；首项失败原因：{}", first.message)); }
        let created_at = now_millis();
        let log = {
            let db = lock_db(conn);
            db.execute(
                "INSERT INTO sync_logs (source_id, status, scanned_count, imported_count, skipped_dup_count, error_count, message, created_at, source_name, source_path) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![source_id, status, dir_report.scanned as i64, dir_report.imported.len() as i64, dir_report.duplicates.len() as i64, dir_report.errors.len() as i64, message, created_at, name, raw],
            )?;
            SyncLogDto { id: db.last_insert_rowid(), source_id, source_name: name.clone(), source_path: raw.clone(), status: status.to_string(), scanned_count: dir_report.scanned as i64, imported_count: dir_report.imported.len() as i64, skipped_dup_count: dir_report.duplicates.len() as i64, error_count: dir_report.errors.len() as i64, message, created_at }
        };
        aggregate.scanned += dir_report.scanned;
        aggregate.imported.extend(dir_report.imported);
        aggregate.duplicates.extend(dir_report.duplicates);
        aggregate.filtered.extend(dir_report.filtered);
        aggregate.errors.extend(dir_report.errors);
        aggregate_pool_indexed += pool_indexed;
        aggregate_pool_updated += pool_updated;
        logs.push(log);
    }
    on_progress(SyncProgress {
        operation_id, phase: "done".to_string(), dir_index: dir_total, dir_total, current_path: String::new(),
        scanned: aggregate.scanned, total: aggregate.scanned, imported: aggregate.imported.len(), duplicates: aggregate.duplicates.len(), filtered: aggregate.filtered.len(), errors: aggregate.errors.len(),
    });
    Ok(QqSyncResult { report: aggregate, logs, updated_categories, pool_indexed: aggregate_pool_indexed, pool_updated: aggregate_pool_updated })
}

#[cfg(test)]
mod tests;
