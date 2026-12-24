//! 零拷贝淘金池（`cache_pool_items`）：为 QQ 缓存桶建立轻量索引，只读原目录、绝不移动/改名/删除源文件。
//!
//! - 扫盘只读路径、大小、mtime 与前 16 字节魔数头，不复制原图、不解码图片、不写入 `stickers`；
//! - 缩略图按需生成（`ensure_pool_thumbs`），落在 `data_root/pool_thumbs/`，文件名取自
//!   「规范化路径 + file_size + mtime_ms」的 SHA-256，源文件被 QQ 更新后自然换名不复用旧图；
//! - 只有用户显式 `promote_pool_items` 才复用 `importer` 管线复制进 `library/` 并写入 `stickers`。

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::core::format_detect;
use crate::core::importer::{self, PoolIngestOutcome};
use crate::core::thumbnail;
use crate::db::queries;
use crate::error::AppError;
use crate::sync::qq_buckets::{classify_cache_directory, QqCategoryKind};

/// 池缩略图相对 `data_root` 的目录名（assetProtocol 只放行这一个子目录，而不是整个盘符）。
pub const POOL_THUMBS_DIR: &str = "pool_thumbs";
/// 按需生成缩略图时的有界并发 worker 数（只在缩略图未生成时解码，不参与扫盘）。
const POOL_THUMB_WORKERS: usize = 3;
const POOL_STATUSES: [&str; 4] = ["pending", "promoted", "ignored", "missing"];
const POOL_COLUMNS: &str = "id, source_id, bucket_kind, original_path, file_size, mtime_ms, format, is_animated, width, height, thumb_rel_path, status, promoted_sticker_id, last_seen_at, created_at";

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn lock_db(conn: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 把同步来源目录映射为淘金池桶；个人收藏原图与用途未知的手动目录返回 `None`（继续直接入精选主库）。
pub fn pool_bucket_for_directory(raw: &str) -> Option<&'static str> {
    match classify_cache_directory(raw)? {
        QqCategoryKind::PersonalOriginal | QqCategoryKind::Manual => None,
        QqCategoryKind::PersonalThumbnail => Some("personal_thumb"),
        QqCategoryKind::ReceivedCache => Some("emoji_recv"),
        QqCategoryKind::Marketface => Some("marketface"),
        QqCategoryKind::ChatImage => Some("chat_pic"),
    }
}

/// 按 Windows 语义做词法规范化：统一反斜杠、盘符大写、去除重复分隔符、折叠 `.` 与 `..`、去掉 `\\?\\` 前缀。
/// 不访问文件系统，不改变路径指向。
pub fn normalize_original_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return String::new();
    }
    let unified = trimmed.replace('/', "\\");
    let stripped = unified.strip_prefix("\\\\?\\").unwrap_or(&unified);
    let mut prefix = String::new();
    let mut rest: &str = stripped;
    let bytes = stripped.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        prefix.push((bytes[0] as char).to_ascii_uppercase());
        prefix.push(':');
        rest = &stripped[2..];
    } else if let Some(unc) = stripped.strip_prefix("\\\\") {
        let mut parts = unc.splitn(3, '\\');
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        prefix = format!("\\\\{}\\{}", server, share);
        rest = parts.next().unwrap_or("");
    }
    let absolute = rest.starts_with('\\') || (!prefix.is_empty() && prefix.starts_with("\\\\"));
    let mut segments: Vec<&str> = Vec::new();
    for segment in rest.split('\\') {
        match segment {
            "" | "." => {}
            ".." => {
                if let Some(last) = segments.last() {
                    if *last != ".." {
                        segments.pop();
                        continue;
                    }
                }
                if !absolute && prefix.is_empty() {
                    segments.push("..");
                }
            }
            other => segments.push(other),
        }
    }
    let body = segments.join("\\");
    if prefix.is_empty() {
        body
    } else if absolute {
        format!("{}\\{}", prefix, body)
    } else {
        format!("{}{}", prefix, body)
    }
}

/// 去重键：规范化后再做 ASCII 小写，和 SQLite `lower(original_path)` 的判定保持一致。
pub fn pool_path_key(raw: &str) -> String {
    normalize_original_path(raw).to_ascii_lowercase()
}

fn escape_like(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 4);
    for ch in raw.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn is_thumbnail_dir(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "thumb" | "thumbs" | "thumbnail" | "thumbnails" | "缩略图")
}

fn is_cache_or_lock_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if matches!(ext.as_str(), "db" | "db-wal" | "db-shm" | "sqlite" | "sqlite3" | "sqlite-wal" | "sqlite-shm" | "ldb" | "lock" | "lck" | "tmp" | "ini" | "cfg" | "json" | "log") {
        return true;
    }
    name.ends_with(".db-wal") || name.ends_with(".db-shm") || name.ends_with("-wal") || name.ends_with("-shm") || name.ends_with(".lock")
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolIndexResult {
    /// 魔数合法、进入池视野的图片数。
    pub scanned: usize,
    /// 新插入索引的记录数。
    pub indexed: usize,
    /// (file_size, mtime_ms) 变化或 missing 复现而刷新元数据的记录数。
    pub updated: usize,
    /// 路径已存在且大小、mtime 未变，直接跳过的记录数。
    pub unchanged: usize,
    /// 本轮在原路径消失而被标记为 missing 的 pending 记录数。
    pub marked_missing: usize,
    pub errors: Vec<String>,
}

const MAX_SCAN_ERRORS: usize = 50;

struct PoolHeaderHit {
    path: std::path::PathBuf,
    size: i64,
    mtime_ms: i64,
    format: &'static str,
}

/// 极速建索引：只读路径、大小、mtime 和前 16 字节魔数头；不解码、不复制、不触碰源文件。
/// `source_id` 写入每条新索引作为来源元信息；`bucket_kind` 取自 `pool_bucket_for_directory`。
pub fn index_cache_directory(
    conn: &Mutex<Connection>,
    source_id: Option<i64>,
    root: &Path,
    bucket_kind: &str,
) -> Result<PoolIndexResult, AppError> {
    let mut result = PoolIndexResult::default();
    if !root.is_dir() {
        return Ok(result);
    }
    let now = now_millis();
    let mut seen: HashSet<String> = HashSet::new();
    let mut hits: Vec<PoolHeaderHit> = Vec::new();
    let walker = WalkDir::new(root).follow_links(false).sort_by_file_name().into_iter().filter_entry(|entry| {
        if entry.depth() == 0 {
            return true;
        }
        if entry.file_type().is_dir() && entry.file_name().to_str().is_some_and(is_thumbnail_dir) {
            return false;
        }
        !(entry.file_type().is_dir() && entry.file_name().to_str().is_some_and(|n| n.starts_with('.')))
    });
    for item in walker {
        match item {
            Ok(entry) => {
                if !entry.file_type().is_file() {
                    continue;
                }
                let path = entry.into_path();
                if is_cache_or_lock_file(&path) {
                    continue;
                }
                let meta = match entry_metadata(&path) {
                    Ok(meta) => meta,
                    Err(err) => {
                        push_scan_error(&mut result.errors, format!("无法读取 {}: {err}", path.display()));
                        continue;
                    }
                };
                if !meta.is_file() {
                    continue;
                }
                let mut head = [0u8; 16];
                let n = match read_head(&path, &mut head) {
                    Ok(n) => n,
                    Err(err) => {
                        push_scan_error(&mut result.errors, format!("无法读取 {}: {err}", path.display()));
                        continue;
                    }
                };
                let Some(format) = format_detect::detect(&head[..n]) else {
                    continue;
                };
                let mtime_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                let normalized = normalize_original_path(&path.to_string_lossy());
                seen.insert(normalized.to_ascii_lowercase());
                hits.push(PoolHeaderHit { path: std::path::PathBuf::from(normalized), size: meta.len() as i64, mtime_ms, format: format.as_str() });
            }
            Err(err) => push_scan_error(&mut result.errors, format!("目录扫描失败: {err}")),
        }
    }
    result.scanned = hits.len();

    for hit in &hits {
        let raw_path = hit.path.to_string_lossy().into_owned();
        let key = raw_path.to_ascii_lowercase();
        let db = lock_db(conn);
        let existing: Option<(i64, i64, i64, String)> = db
            .query_row(
                "SELECT id, file_size, mtime_ms, status FROM cache_pool_items WHERE lower(original_path) = ?1",
                params![key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        match existing {
            Some((id, file_size, mtime_ms, status)) => {
                let same = file_size == hit.size && mtime_ms == hit.mtime_ms;
                if same && (status == "pending" || status == "promoted" || status == "ignored") {
                    // 大小与 mtime 未变：不重读魔数以外的任何内容，只刷新 last_seen_at / 来源绑定；
                    // ignored / promoted 的原状态绝不被覆盖。
                    db.execute(
                        "UPDATE cache_pool_items SET last_seen_at = ?1, source_id = COALESCE(?2, source_id) WHERE id = ?3",
                        params![now, source_id, id],
                    )?;
                    result.unchanged += 1;
                } else if status == "missing" && same {
                    // 原文件又出现了（内容未变）：恢复到 pending，等待重新挑选。
                    db.execute(
                        "UPDATE cache_pool_items SET status = 'pending', last_seen_at = ?1, source_id = COALESCE(?2, source_id) WHERE id = ?3 AND status = 'missing'",
                        params![now, source_id, id],
                    )?;
                    result.updated += 1;
                } else if status == "promoted" || status == "ignored" {
                    // 状态保持原样；只刷新元数据并让旧缩略图/尺寸失效（下次浏览按需重生成）。
                    db.execute(
                        "UPDATE cache_pool_items SET file_size = ?1, mtime_ms = ?2, format = ?3, last_seen_at = ?4, source_id = COALESCE(?5, source_id), width = NULL, height = NULL, is_animated = NULL, thumb_rel_path = NULL WHERE id = ?6",
                        params![hit.size, hit.mtime_ms, hit.format, now, source_id, id],
                    )?;
                    result.updated += 1;
                } else {
                    // pending / missing 但内容已变：回到 pending，刷新元数据，清掉旧尺寸与旧缩略图引用。
                    db.execute(
                        "UPDATE cache_pool_items SET file_size = ?1, mtime_ms = ?2, format = ?3, bucket_kind = ?4, last_seen_at = ?5, source_id = COALESCE(?6, source_id), status = 'pending', width = NULL, height = NULL, is_animated = NULL, thumb_rel_path = NULL WHERE id = ?7",
                        params![hit.size, hit.mtime_ms, hit.format, bucket_kind, now, source_id, id],
                    )?;
                    result.updated += 1;
                }
            }
            None => {
                let inserted = db.execute(
                    "INSERT INTO cache_pool_items (source_id, bucket_kind, original_path, file_size, mtime_ms, format, is_animated, width, height, thumb_rel_path, status, promoted_sticker_id, last_seen_at, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, NULL, NULL, NULL, 'pending', NULL, ?7, ?7) ON CONFLICT DO NOTHING",
                    params![source_id, bucket_kind, raw_path, hit.size, hit.mtime_ms, hit.format, now],
                )?;
                if inserted > 0 {
                    result.indexed += 1;
                } else {
                    result.unchanged += 1;
                }
            }
        }
    }

    // 失效检测：只把本目录范围内「当前仍为 pending 且磁盘上确实不存在」的索引行标为 missing。
    // promoted / ignored 一律不动；扫描出错的目录不在此列（目录不可用时不误伤）。
    let root_key = pool_path_key(&root.to_string_lossy());
    let prefix = format!("{}\\", root_key.trim_end_matches('\\'));
    if prefix.len() > 1 {
        let candidates: Vec<(i64, String)> = {
            let db = lock_db(conn);
            let mut stmt = db.prepare("SELECT id, original_path FROM cache_pool_items WHERE status = 'pending' AND lower(original_path) LIKE ?1 ESCAPE '\\'")?;
            let rows = stmt
                .query_map(params![format!("{}%", escape_like(&prefix))], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        for (id, original_path) in candidates {
            if seen.contains(&original_path.to_ascii_lowercase()) {
                continue;
            }
            if !Path::new(&original_path).exists() {
                let db = lock_db(conn);
                let changed = db.execute("UPDATE cache_pool_items SET status = 'missing', last_seen_at = ?1 WHERE id = ?2 AND status = 'pending'", params![now, id])?;
                if changed > 0 {
                    result.marked_missing += 1;
                }
            }
        }
    }
    Ok(result)
}

fn push_scan_error(errors: &mut Vec<String>, message: String) {
    if errors.len() < MAX_SCAN_ERRORS {
        errors.push(message);
    }
}

fn entry_metadata(path: &Path) -> std::io::Result<fs::Metadata> {
    fs::metadata(path)
}

fn read_head(path: &Path, head: &mut [u8; 16]) -> std::io::Result<usize> {
    let mut file = File::open(path)?;
    let mut n = 0usize;
    loop {
        match file.read(&mut head[n..]) {
            Ok(0) => break,
            Ok(k) => {
                n += k;
                if n == head.len() {
                    break;
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(n)
}

// ───────────────────────────── 列表查询 ─────────────────────────────

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ListPoolInput {
    /// pending（默认）/ promoted / ignored / missing
    pub status: Option<String>,
    /// emoji_recv / marketface / chat_pic / personal_thumb；None 或 "all" 表示全部来源
    pub bucket_kind: Option<String>,
    /// 只看某一种格式（gif/png/jpg/webp/bmp）
    pub format: Option<String>,
    /// 排除若干格式（如默认开启的「隐藏 BMP」传 ["bmp"]）
    pub exclude_formats: Option<Vec<String>>,
    pub animated_only: Option<bool>,
    pub min_width: Option<i64>,
    pub min_height: Option<i64>,
    /// 时间窗：最近 N 天（按 mtime_ms）
    pub max_days: Option<i64>,
    /// 原图路径子串搜索（大小写不敏感，/ 与 \\ 等价）
    pub search_path: Option<String>,
    /// mtime_desc（默认）/ size_asc / size_desc
    pub sort_by: Option<String>,
    /// 隐藏超大截图：长边 > 1080 或 长边/短边 > 2.5
    pub hide_large_screenshots: Option<bool>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolItemDto {
    pub id: i64,
    pub source_id: Option<i64>,
    pub bucket_kind: String,
    pub original_path: String,
    pub file_size: i64,
    pub mtime_ms: i64,
    pub format: String,
    pub is_animated: Option<bool>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub thumb_rel_path: Option<String>,
    pub thumb_abs_path: Option<String>,
    pub status: String,
    pub promoted_sticker_id: Option<i64>,
    /// v7：关联主库表情当前是否仍在主库且未进回收站（决定 ⭐/❤️ 的亮暗）。
    pub promoted_in_library: bool,
    /// v7：关联主库表情是否已收藏（只对应智能视图「收藏」，与分类名无关）。
    pub promoted_is_favorite: bool,
    /// v7：关联主库表情所属的全部分类 id（一张图可同时属于多个分类）。
    pub promoted_category_ids: Vec<i64>,
    pub last_seen_at: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PoolBucketCount {
    pub bucket_kind: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PoolSummary {
    pub pending: i64,
    pub promoted: i64,
    pub ignored: i64,
    pub missing: i64,
    pub total: i64,
    /// 当前状态筛选下，各来源桶的计数（供来源筛选条显示角标）。
    pub by_bucket: Vec<PoolBucketCount>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolPage {
    pub items: Vec<PoolItemDto>,
    pub total: i64,
    pub summary: PoolSummary,
}

fn map_pool_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PoolItemDto> {
    let raw_thumb_rel: Option<String> = row.get(10)?;
    Ok(PoolItemDto {
        id: row.get(0)?,
        source_id: row.get(1)?,
        bucket_kind: row.get(2)?,
        original_path: row.get(3)?,
        file_size: row.get(4)?,
        mtime_ms: row.get(5)?,
        format: row.get(6)?,
        is_animated: row.get::<_, Option<i64>>(7)?.map(|value| value != 0),
        width: row.get(8)?,
        height: row.get(9)?,
        thumb_rel_path: normalized_pool_thumb_rel(raw_thumb_rel.as_deref()),
        thumb_abs_path: None,
        status: row.get(11)?,
        promoted_sticker_id: row.get(12)?,
        promoted_in_library: false,
        promoted_is_favorite: false,
        promoted_category_ids: Vec::new(),
        last_seen_at: row.get(13)?,
        created_at: row.get(14)?,
    })
}

/// 为当前页的池条目批量补全其关联主库表情的收藏/分类状态，供前端 ⭐/❤️ 角标实时亮暗。
fn fill_promoted_state(db: &Connection, items: &mut [PoolItemDto]) -> Result<(), AppError> {
    let ids: Vec<i64> = items.iter().filter_map(|item| item.promoted_sticker_id).collect();
    if ids.is_empty() {
        return Ok(());
    }
    let mut active: std::collections::HashMap<i64, (bool, bool)> = std::collections::HashMap::new();
    let mut categories: std::collections::HashMap<i64, Vec<i64>> = std::collections::HashMap::new();
    {
        let placeholders = vec!["?"; ids.len()].join(",");
        let sql = format!("SELECT id, is_favorite, is_trashed FROM stickers WHERE id IN ({placeholders})");
        let mut stmt = db.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(ids.iter()), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)? != 0, row.get::<_, i64>(2)? != 0))
        })?;
        for row in rows {
            let (id, fav, trashed) = row?;
            active.insert(id, (fav, !trashed));
        }
    }
    {
        let placeholders = vec!["?"; ids.len()].join(",");
        let sql = format!(
            "SELECT sc.sticker_id, sc.category_id FROM sticker_categories sc JOIN categories c ON c.id = sc.category_id WHERE sc.sticker_id IN ({placeholders}) ORDER BY c.sort_order ASC, c.id ASC"
        );
        let mut stmt = db.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(ids.iter()), |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?;
        for row in rows {
            let (sticker_id, category_id) = row?;
            categories.entry(sticker_id).or_default().push(category_id);
        }
    }
    for item in items.iter_mut() {
        if let Some(sticker_id) = item.promoted_sticker_id {
            if let Some((fav, active_ok)) = active.get(&sticker_id) {
                item.promoted_in_library = *active_ok;
                item.promoted_is_favorite = *fav && *active_ok;
                item.promoted_category_ids = if *active_ok { categories.remove(&sticker_id).unwrap_or_default() } else { Vec::new() };
            }
        }
    }
    Ok(())
}

fn normalized_status(raw: Option<&str>) -> &'static str {
    match raw {
        Some(value) if POOL_STATUSES.contains(&value) => POOL_STATUSES.iter().copied().find(|s| *s == value).unwrap_or("pending"),
        _ => "pending",
    }
}

/// 组装 WHERE 子句与排序。`resolve = true` 时把「尚未按需探测尺寸/动画」的行先放行，
/// 由 `list_pool_items` 的解析循环生成缩略图后再按严格条件重查，保证过滤结果与 total 准确。
fn build_pool_where(input: &ListPoolInput, now: i64, resolve: bool) -> (String, String, Vec<Value>) {
    let mut clauses: Vec<String> = Vec::new();
    let mut args: Vec<Value> = Vec::new();
    clauses.push("status = ?".to_string());
    args.push(Value::Text(normalized_status(input.status.as_deref()).to_string()));
    if let Some(bucket) = input.bucket_kind.as_deref().filter(|b| !b.is_empty() && *b != "all") {
        clauses.push("bucket_kind = ?".to_string());
        args.push(Value::Text(bucket.to_string()));
    }
    if let Some(format) = input.format.as_deref().filter(|f| !f.is_empty() && *f != "all") {
        clauses.push("format = ?".to_string());
        args.push(Value::Text(format.to_ascii_lowercase()));
    }
    if let Some(excludes) = &input.exclude_formats {
        let list: Vec<String> = excludes.iter().map(|f| f.trim().to_ascii_lowercase()).filter(|f| !f.is_empty()).collect();
        if !list.is_empty() {
            let placeholders = vec!["?"; list.len()].join(", ");
            clauses.push(format!("format NOT IN ({placeholders})"));
            for format in list {
                args.push(Value::Text(format));
            }
        }
    }
    if input.animated_only.unwrap_or(false) {
        clauses.push(if resolve { "(is_animated IS NULL OR is_animated = 1)".to_string() } else { "is_animated = 1".to_string() });
    }
    if let Some(min_w) = input.min_width.filter(|v| *v > 0) {
        clauses.push(if resolve { "(width IS NULL OR width >= ?)".to_string() } else { "width >= ?".to_string() });
        args.push(Value::Integer(min_w));
    }
    if let Some(min_h) = input.min_height.filter(|v| *v > 0) {
        clauses.push(if resolve { "(height IS NULL OR height >= ?)".to_string() } else { "height >= ?".to_string() });
        args.push(Value::Integer(min_h));
    }
    if input.hide_large_screenshots.unwrap_or(false) {
        // 长边 > 1080 或 长边/短边 > 2.5 视为超大截图；探测失败(width=0)的行没有尺寸信息，保留显示。
        let small = "NOT (CASE WHEN width IS NULL OR height IS NULL OR width <= 0 OR height <= 0 THEN 0 WHEN MAX(width, height) > 1080 THEN 1 WHEN MAX(width, height) * 10 > MIN(width, height) * 25 THEN 1 ELSE 0 END = 1)";
        if resolve {
            clauses.push(format!("(width IS NULL OR is_animated IS NULL OR ({small}))"));
        } else {
            clauses.push(small.to_string());
        }
    }
    if let Some(days) = input.max_days.filter(|d| *d > 0) {
        clauses.push("mtime_ms >= ?".to_string());
        args.push(Value::Integer(now.saturating_sub(days.saturating_mul(86_400_000))));
    }
    if let Some(raw) = input.search_path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let needle = raw.replace('/', "\\").to_ascii_lowercase();
        clauses.push("lower(original_path) LIKE ? ESCAPE '\\'".to_string());
        args.push(Value::Text(format!("%{}%", escape_like(&needle))));
    }
    let order = match input.sort_by.as_deref() {
        Some("size_asc") => "file_size ASC, id ASC",
        Some("size_desc") => "file_size DESC, id DESC",
        _ => "mtime_ms DESC, id DESC",
    };
    (format!("WHERE {}", clauses.join(" AND ")), order.to_string(), args)
}

fn pool_summary(db: &Connection, input: &ListPoolInput) -> Result<PoolSummary, AppError> {
    let mut summary = PoolSummary::default();
    {
        let mut stmt = db.prepare("SELECT status, COUNT(*) FROM cache_pool_items GROUP BY status")?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for (status, count) in rows {
            match status.as_str() {
                "pending" => summary.pending = count,
                "promoted" => summary.promoted = count,
                "ignored" => summary.ignored = count,
                "missing" => summary.missing = count,
                _ => {}
            }
        }
    }
    summary.total = summary.pending + summary.promoted + summary.ignored + summary.missing;
    let status = normalized_status(input.status.as_deref());
    let mut stmt = db.prepare("SELECT bucket_kind, COUNT(*) FROM cache_pool_items WHERE status = ?1 GROUP BY bucket_kind ORDER BY bucket_kind")?;
    let rows = stmt.query_map(params![status], |row| Ok(PoolBucketCount { bucket_kind: row.get(0)?, count: row.get(1)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    summary.by_bucket = rows;
    Ok(summary)
}

/// 分页查询淘金池。带维度/动画/超大截图过滤时，会先对落入当前页的未探测条目按需生成缩略图，
/// 再按严格条件重查（上限 16 轮），因此 total 与过滤结果始终一致；不带这些过滤时立即返回，
/// 缩略图由前端随后调用 `ensure_pool_thumbs(ids)` 异步补全。
pub fn list_pool_items(conn: &Mutex<Connection>, data_root: &Path, input: &ListPoolInput) -> Result<PoolPage, AppError> {
    let now = now_millis();
    let limit = input.limit.unwrap_or(80).clamp(1, 400);
    let offset = input.offset.unwrap_or(0).max(0);
    let needs_resolve = input.animated_only.unwrap_or(false)
        || input.min_width.filter(|v| *v > 0).is_some()
        || input.min_height.filter(|v| *v > 0).is_some()
        || input.hide_large_screenshots.unwrap_or(false);

    let mut final_items: Vec<PoolItemDto> = Vec::new();
    let mut rounds = 0usize;
    loop {
        let (where_sql, order_sql, args) = build_pool_where(input, now, needs_resolve);
        let mut items: Vec<PoolItemDto> = {
            let db = lock_db(conn);
            let sql = format!(
                "SELECT {POOL_COLUMNS} FROM cache_pool_items {where_sql} ORDER BY {order_sql} LIMIT ?{} OFFSET ?{}",
                args.len() + 1,
                args.len() + 2
            );
            let mut all_args: Vec<Value> = args.clone();
            all_args.push(Value::Integer(limit));
            all_args.push(Value::Integer(offset));
            let mut stmt = db.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(all_args.iter()), map_pool_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        for item in &mut items {
            // 只把真实存在且格式有效的池缩略图交给前端；空串/空白/越界/缺失/损坏文件都视为无缩略图，
            // 由前端按需调用 ensure_pool_thumbs 从只读原缓存重建，绝不把 data_root 目录本身拼成图片路径。
            item.thumb_abs_path = item
                .thumb_rel_path
                .as_deref()
                .filter(|rel| is_valid_pool_thumb(data_root, rel))
                .and_then(|rel| pool_thumb_abs_path(data_root, rel))
                .map(|abs| abs.to_string_lossy().into_owned());
        }
        if needs_resolve {
            let unresolved: Vec<i64> = items
                .iter()
                .filter(|item| item.width.is_none() || item.height.is_none() || item.is_animated.is_none())
                .map(|item| item.id)
                .collect();
            if !unresolved.is_empty() && rounds < 16 {
                rounds += 1;
                let _ = ensure_pool_thumbs(conn, data_root, &unresolved, false)?;
                continue;
            }
        }
        final_items = items;
        break;
    }

    let (where_sql, _order_sql, args) = build_pool_where(input, now, false);
    let db = lock_db(conn);
    fill_promoted_state(&db, &mut final_items)?;
    let total: i64 = db.query_row(&format!("SELECT COUNT(*) FROM cache_pool_items {where_sql}"), params_from_iter(args.iter()), |row| row.get(0))?;
    let summary = pool_summary(&db, input)?;
    drop(db);
    Ok(PoolPage { items: final_items, total, summary })
}

// ───────────────────────────── 发送取路径（只读） ─────────────────────────────

/// 按池条目 id 读取 `original_path`（原样返回，不做规范化、不拼接 data_root）；条目不存在时返回 `None`。
/// 只读查询：不触碰源文件、不修改池行与主库，供 `use_pool_item` 与单测复用。
pub fn pool_original_path(conn: &Connection, id: i64) -> Result<Option<String>, AppError> {
    let path: Option<String> = conn
        .query_row("SELECT original_path FROM cache_pool_items WHERE id = ?1", params![id], |row| row.get(0))
        .optional()?;
    Ok(path)
}

/// 原图失效时尽力把池条目改为 `missing`：仅 `pending` / `ignored` 允许迁移，绝不覆盖 `promoted`
/// （已收入主库的记录保持原状），已 `missing` 的行无需重复写。返回是否实际发生状态变化。
pub fn mark_pool_item_missing(conn: &Connection, id: i64) -> Result<bool, AppError> {
    let changed = conn.execute(
        "UPDATE cache_pool_items SET status = 'missing' WHERE id = ?1 AND status IN ('pending', 'ignored')",
        params![id],
    )?;
    Ok(changed > 0)
}

// ───────────────────────────── 按需缩略图 ─────────────────────────────

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnsurePoolThumbsResult {
    pub generated: usize,
    pub failed: usize,
}

struct ThumbTask {
    id: i64,
    original_path: String,
    file_size: i64,
    mtime_ms: i64,
}

struct PoolThumbRow {
    id: i64,
    original_path: String,
    file_size: i64,
    mtime_ms: i64,
    thumb_rel_path: Option<String>,
    width: Option<i64>,
    height: Option<i64>,
    is_animated: Option<i64>,
}

/// 数据库里的池缩略图相对路径归一化：NULL、空串、纯空白都视为「无缩略图」。
fn normalized_pool_thumb_rel(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// 池缩略图只允许位于 `data_root/pool_thumbs/` 之下；拒绝绝对路径、盘符、`..` 与其它目录。
fn pool_thumb_abs_path(data_root: &Path, rel: &str) -> Option<PathBuf> {
    let trimmed = rel.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut parts = Path::new(trimmed).components();
    let first = match parts.next() {
        Some(Component::Normal(name)) => name,
        _ => return None,
    };
    if !first.to_str().is_some_and(|name| name.eq_ignore_ascii_case(POOL_THUMBS_DIR)) {
        return None;
    }
    if !parts.all(|part| matches!(part, Component::Normal(_))) {
        return None;
    }
    Some(data_root.join(trimmed))
}

/// 池缩略图固定由 `thumbnail::generate_thumbnail` 落盘为 WebP：
/// 校验真实路径在 `data_root/pool_thumbs` 内、是普通文件（非符号链接/目录）、非空且含 RIFF/WEBP 头。
fn is_valid_pool_thumb(data_root: &Path, rel: &str) -> bool {
    let Some(abs) = pool_thumb_abs_path(data_root, rel) else {
        return false;
    };
    let Ok(pool_root) = fs::canonicalize(data_root.join(POOL_THUMBS_DIR)) else {
        return false;
    };
    let Ok(canonical) = fs::canonicalize(&abs) else {
        return false;
    };
    if !canonical.starts_with(&pool_root) {
        return false;
    }
    let Ok(entry_meta) = fs::symlink_metadata(&abs) else {
        return false;
    };
    if !entry_meta.file_type().is_file() || entry_meta.len() < 12 {
        return false;
    }
    let Ok(mut file) = File::open(&canonical) else {
        return false;
    };
    let mut head = [0u8; 12];
    if file.read_exact(&mut head).is_err() {
        return false;
    }
    &head[..4] == b"RIFF" && &head[8..12] == b"WEBP"
}

/// 池缩略图文件名：SHA-256(规范化路径 + file_size + mtime_ms)。
pub fn pool_thumb_hash(normalized_path: &str, file_size: i64, mtime_ms: i64) -> String {
    let mut hasher = Sha256::new();
    hasher.update(normalized_path.as_bytes());
    hasher.update(b"\0");
    hasher.update(file_size.to_string().as_bytes());
    hasher.update(b"\0");
    hasher.update(mtime_ms.to_string().as_bytes());
    hex::encode(hasher.finalize())
}

fn write_bytes_atomic(dest: &Path, bytes: &[u8]) -> Result<(), AppError> {
    let parent = dest.parent().ok_or_else(|| AppError::coded("write_failed", "目标路径缺少父目录"))?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file_mut().flush()?;
    tmp.persist(dest).map_err(|err| AppError::Io(err.error))?;
    Ok(())
}

/// 在 worker 线程里执行：解码一张源图 → 生成 ≤160px 的轻量 WebP → 原子写入 pool_thumbs。
fn build_pool_thumb(data_root: &Path, task: &ThumbTask) -> Result<(String, u32, u32, bool), String> {
    let path = Path::new(&task.original_path);
    let thumb = thumbnail::generate_thumbnail(path).map_err(|err| err.to_string())?;
    let format = format_detect::detect_file(path).ok().flatten();
    let is_animated = format.map(|detected| format_detect::is_animated(path, detected)).unwrap_or(false);
    let hash = pool_thumb_hash(&task.original_path, task.file_size, task.mtime_ms);
    let prefix = &hash[..2];
    let rel = format!("{POOL_THUMBS_DIR}/{prefix}/{hash}.webp");
    let abs = data_root.join(POOL_THUMBS_DIR).join(prefix).join(format!("{hash}.webp"));
    write_bytes_atomic(&abs, &thumb.thumb_webp).map_err(|err| err.to_string())?;
    Ok((rel, thumb.width, thumb.height, is_animated))
}

/// 只为请求到的当前页 `ids` 补全/修复缩略图并写回 `thumb_rel_path/width/height/is_animated`。
/// - 仅按主键查询传入的 ids（不扫全表）；`NULL`/空串/空白、越界、缺失、0 字节或非 RIFF/WEBP 头的缓存都需重建；
/// - `width = 0` 的历史失败行默认跳过，只有用户显式刷新传 `force_retry = true` 才重试；
/// - 使用不超过 3 个并发 worker；解码/编码不持 DB 锁，仅在写回时短暂加锁。源文件缺失或解码失败不会报错崩溃。
pub fn ensure_pool_thumbs(
    conn: &Mutex<Connection>,
    data_root: &Path,
    ids: &[i64],
    force_retry: bool,
) -> Result<EnsurePoolThumbsResult, AppError> {
    if ids.is_empty() {
        return Ok(EnsurePoolThumbsResult::default());
    }
    let rows: Vec<PoolThumbRow> = {
        let db = lock_db(conn);
        let mut stmt = db.prepare(
            "SELECT id, original_path, file_size, mtime_ms, thumb_rel_path, width, height, is_animated \
             FROM cache_pool_items WHERE id = ?1 AND status <> 'missing'",
        )?;
        let mut seen: HashSet<i64> = HashSet::new();
        let mut rows: Vec<PoolThumbRow> = Vec::new();
        for id in ids {
            if !seen.insert(*id) {
                continue;
            }
            if let Some(row) = stmt
                .query_row(params![id], |row| {
                    Ok(PoolThumbRow {
                        id: row.get(0)?,
                        original_path: row.get(1)?,
                        file_size: row.get(2)?,
                        mtime_ms: row.get(3)?,
                        thumb_rel_path: row.get(4)?,
                        width: row.get(5)?,
                        height: row.get(6)?,
                        is_animated: row.get(7)?,
                    })
                })
                .optional()?
            {
                rows.push(row);
            }
        }
        rows
    };
    let mut tasks: Vec<ThumbTask> = Vec::new();
    for row in rows {
        // 历史失败行：默认加载不自动重试；只有显式 forceRetry（用户点刷新）才重新解码。
        if row.width == Some(0) && !force_retry {
            continue;
        }
        let rel = normalized_pool_thumb_rel(row.thumb_rel_path.as_deref());
        let thumb_valid = rel.as_deref().is_some_and(|rel| is_valid_pool_thumb(data_root, rel));
        let metadata_complete = row.width.is_some_and(|width| width > 0)
            && row.height.is_some_and(|height| height > 0)
            && row.is_animated.is_some();
        if thumb_valid && metadata_complete {
            continue;
        }
        tasks.push(ThumbTask {
            id: row.id,
            original_path: row.original_path,
            file_size: row.file_size,
            mtime_ms: row.mtime_ms,
        });
    }
    if tasks.is_empty() {
        return Ok(EnsurePoolThumbsResult::default());
    }
    let generated = AtomicUsize::new(0);
    let failed = AtomicUsize::new(0);
    let next = AtomicUsize::new(0);
    let workers = POOL_THUMB_WORKERS.min(tasks.len());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::SeqCst);
                if index >= tasks.len() {
                    break;
                }
                let task = &tasks[index];
                match build_pool_thumb(data_root, task) {
                    Ok((rel, width, height, is_animated)) => {
                        let db = lock_db(conn);
                        let changed = db
                            .execute(
                                "UPDATE cache_pool_items SET thumb_rel_path = ?1, width = ?2, height = ?3, is_animated = ?4 WHERE id = ?5 AND file_size = ?6 AND mtime_ms = ?7",
                                params![rel, i64::from(width), i64::from(height), if is_animated { 1 } else { 0 }, task.id, task.file_size, task.mtime_ms],
                            )
                            .unwrap_or(0);
                        drop(db);
                        if changed > 0 {
                            generated.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                    Err(_) => {
                        // 解码失败：记录 width=0/height=0/is_animated=0 作为「已探测但不可解码」的标记，
                        // 避免每次列表都重复解码坏文件；缩略图保持 NULL，前端显示占位。
                        let db = lock_db(conn);
                        let _ = db.execute(
                            "UPDATE cache_pool_items SET width = 0, height = 0, is_animated = 0, thumb_rel_path = NULL WHERE id = ?1 AND file_size = ?2 AND mtime_ms = ?3",
                            params![task.id, task.file_size, task.mtime_ms],
                        );
                        drop(db);
                        failed.fetch_add(1, Ordering::SeqCst);
                    }
                }
            });
        }
    });
    Ok(EnsurePoolThumbsResult { generated: generated.load(Ordering::SeqCst), failed: failed.load(Ordering::SeqCst) })
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromotePoolResult {
    pub promoted: usize,
    pub already_existed: usize,
    pub missing: usize,
    pub failed: usize,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolToggleResult {
    /// 实际发生状态变化的数量（新收入主库、收藏翻转、分类加入/移出、从回收站恢复等）。
    pub changed: usize,
    pub promoted: usize,
    pub already_existed: usize,
    pub missing: usize,
    pub failed: usize,
}

enum PoolEnsure {
    Ready { sticker_id: i64, newly_promoted: bool },
    Missing,
    Failed,
    NotFound,
}

/// 确保池条目对应的表情已在主库中：未入库则复用导入管线入库（不指定分类，进入无分类状态），
/// 已入库直接复用原记录（即使当前在回收站，由调用方决定是否恢复）。只读 QQ 源目录，绝不移动/删除源文件。
fn ensure_pool_sticker(conn: &Mutex<Connection>, data_root: &Path, id: i64) -> Result<PoolEnsure, AppError> {
    let row: Option<(String, String, Option<i64>)> = {
        let db = lock_db(conn);
        db.query_row(
            "SELECT original_path, status, promoted_sticker_id FROM cache_pool_items WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?
    };
    let Some((original_path, status, promoted_sticker_id)) = row else {
        return Ok(PoolEnsure::NotFound);
    };
    // 已收入精选且主库记录仍在：复用原记录；若主库记录已被永久删除
    // （外键 ON DELETE SET NULL 清掉了 promoted_sticker_id），允许从原缓存重新入库。
    if status == "promoted" {
        if let Some(sticker_id) = promoted_sticker_id {
            let db = lock_db(conn);
            let exists: Option<i64> = db.query_row("SELECT id FROM stickers WHERE id = ?1", params![sticker_id], |row| row.get(0)).optional()?;
            if exists.is_some() {
                return Ok(PoolEnsure::Ready { sticker_id, newly_promoted: false });
            }
        }
    }
    let path = Path::new(&original_path);
    if !path.is_file() {
        let db = lock_db(conn);
        db.execute("UPDATE cache_pool_items SET status = 'missing' WHERE id = ?1 AND status <> 'promoted'", params![id])?;
        return Ok(PoolEnsure::Missing);
    }
    match importer::ingest_pool_source(conn, data_root, path, None, false) {
        PoolIngestOutcome::Imported(dto) => {
            let db = lock_db(conn);
            db.execute(
                "UPDATE cache_pool_items SET status = 'promoted', promoted_sticker_id = ?1, last_seen_at = ?2 WHERE id = ?3",
                params![dto.id, now_millis(), id],
            )?;
            drop(db);
            Ok(PoolEnsure::Ready { sticker_id: dto.id, newly_promoted: true })
        }
        PoolIngestOutcome::AlreadyExisted(sticker_id) => {
            let db = lock_db(conn);
            db.execute(
                "UPDATE cache_pool_items SET status = 'promoted', promoted_sticker_id = ?1, last_seen_at = ?2 WHERE id = ?3",
                params![sticker_id, now_millis(), id],
            )?;
            drop(db);
            Ok(PoolEnsure::Ready { sticker_id, newly_promoted: false })
        }
        PoolIngestOutcome::Failed { code, message } => {
            // 校验前文件刚被 QQ 清理：归为 missing 而不是 failed，提醒用户原缓存已不存在。
            if code == "file_unreadable" || code == "not_a_file" || !path.exists() {
                let db = lock_db(conn);
                db.execute("UPDATE cache_pool_items SET status = 'missing' WHERE id = ?1 AND status <> 'promoted'", params![id])?;
                Ok(PoolEnsure::Missing)
            } else {
                let _ = message;
                Ok(PoolEnsure::Failed)
            }
        }
    }
}

/// 收入主库（可附选一个分类与收藏标记）：逐条校验原文件存在 → 复用 `importer::ingest_pool_source`（魔数 → SHA-256
/// → 去重复用 → 复制进 `library/` 与主库缩略图 → 写 stickers）。v7 起 `target_category_id = None` 表示
/// 「不指定分类」：仅收入主库进入全部/最近，不再回退到任何兜底分类。`mark_favorite = true` 才点亮收藏；
/// 传入分类/收藏时采用追加语义：只补挂该分类或收藏，不覆盖表情原有其它分类，也不改名称/标签/别名。
/// 本函数不改动 QQ 源目录，也不删除池内已生成的缩略图。
pub fn promote_pool_items(
    conn: &Mutex<Connection>,
    data_root: &Path,
    ids: &[i64],
    target_category_id: Option<i64>,
    mark_favorite: bool,
) -> Result<PromotePoolResult, AppError> {
    if let Some(id) = target_category_id {
        let db = lock_db(conn);
        if queries::find_category(&db, id)?.is_none() {
            return Err(AppError::coded("category_not_found", format!("目标分类不存在（id={id}），请重新选择默认收入分类")));
        }
    }
    let mut result = PromotePoolResult::default();
    let mut seen: HashSet<i64> = HashSet::new();
    for id in ids {
        if !seen.insert(*id) {
            continue;
        }
        match ensure_pool_sticker(conn, data_root, *id)? {
            PoolEnsure::NotFound | PoolEnsure::Failed => result.failed += 1,
            PoolEnsure::Missing => result.missing += 1,
            PoolEnsure::Ready { sticker_id, newly_promoted } => {
                let now = now_millis();
                if newly_promoted {
                    result.promoted += 1;
                } else {
                    result.already_existed += 1;
                }
                let _ = sticker_id;
                if let Some(category_id) = target_category_id {
                    {
                        let db = lock_db(conn);
                        let _ = db.execute("UPDATE stickers SET is_trashed = 0, updated_at = ?1 WHERE id = ?2 AND is_trashed <> 0", params![now, sticker_id])?;
                    }
                    let db = lock_db(conn);
                    queries::add_sticker_category(&db, sticker_id, category_id, now)?;
                }
                if mark_favorite {
                    let db = lock_db(conn);
                    db.execute(
                        "UPDATE stickers SET is_favorite = 1, is_trashed = 0, updated_at = ?1 WHERE id = ?2 AND (is_favorite = 0 OR is_trashed <> 0)",
                        params![now, sticker_id],
                    )?;
                }
            }
        }
    }
    Ok(result)
}

/// ⭐/❤️ 角标目标：Favorite = 智能视图「收藏」；Category(None) = 不指定分类（仅收入主库）；Category(Some(id)) = 指定分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolFlag {
    Favorite,
    Category(Option<i64>),
}

/// 读取某池条目的角标当前是否点亮：只有关联主库表情存在、未进回收站时才算「已在主库」。
fn pool_flag_is_lit(db: &Connection, pool_id: i64, flag: PoolFlag) -> Result<bool, AppError> {
    let lit: i64 = match flag {
        PoolFlag::Favorite => db.query_row(
            "SELECT COALESCE((SELECT CASE WHEN s.is_favorite <> 0 AND s.is_trashed = 0 THEN 1 ELSE 0 END FROM cache_pool_items p JOIN stickers s ON s.id = p.promoted_sticker_id WHERE p.id = ?1), 0)",
            params![pool_id],
            |row| row.get(0),
        )?,
        PoolFlag::Category(None) => db.query_row(
            "SELECT COALESCE((SELECT CASE WHEN s.is_trashed = 0 THEN 1 ELSE 0 END FROM cache_pool_items p JOIN stickers s ON s.id = p.promoted_sticker_id WHERE p.id = ?1), 0)",
            params![pool_id],
            |row| row.get(0),
        )?,
        PoolFlag::Category(Some(category_id)) => db.query_row(
            "SELECT EXISTS(SELECT 1 FROM cache_pool_items p JOIN sticker_categories sc ON sc.sticker_id = p.promoted_sticker_id JOIN stickers s ON s.id = p.promoted_sticker_id WHERE p.id = ?1 AND sc.category_id = ?2 AND s.is_trashed = 0)",
            params![pool_id, category_id],
            |row| row.get(0),
        )?,
    };
    Ok(lit != 0)
}

/// ⭐/❤️ 开关的统一实现：`included = None` 时按当前亮暗取反；显式传 true/false 可幂等点亮/熄灭。
/// - Favorite 点亮：未入库则收入主库（不指定分类）并设收藏；已入库则仅恢复/设置收藏位，不动分类。
/// - Favorite 熄灭：只取消收藏，表情仍保留在主库及其分类中。
/// - Category(Some(cid)) 点亮：未入库则收入主库并加入 cid；已入库则追加 cid；熄灭只移出 cid，其它分类保持不变。
/// - Category(None) 点亮：仅确保在主库（全部/最近可见）；已在主库时保持点亮；熄灭不会把表情从主库删除。
pub fn toggle_pool_flag(
    conn: &Mutex<Connection>,
    data_root: &Path,
    ids: &[i64],
    flag: PoolFlag,
    included: Option<bool>,
) -> Result<PoolToggleResult, AppError> {
    if let PoolFlag::Category(Some(category_id)) = flag {
        let db = lock_db(conn);
        if queries::find_category(&db, category_id)?.is_none() {
            return Err(AppError::coded("category_not_found", "默认收入分类不存在或已被删除，请重新选择"));
        }
    }
    let mut result = PoolToggleResult::default();
    let mut seen: HashSet<i64> = HashSet::new();
    for id in ids {
        if !seen.insert(*id) {
            continue;
        }
        let want = match included {
            Some(value) => value,
            None => {
                let db = lock_db(conn);
                !pool_flag_is_lit(&db, *id, flag)?
            }
        };
        if !want {
            let now = now_millis();
            match flag {
                PoolFlag::Favorite => {
                    let db = lock_db(conn);
                    result.changed += db.execute(
                        "UPDATE stickers SET is_favorite = 0, updated_at = ?1 WHERE id = (SELECT promoted_sticker_id FROM cache_pool_items WHERE id = ?2) AND is_favorite <> 0",
                        params![now, id],
                    )?;
                }
                PoolFlag::Category(Some(category_id)) => {
                    let sticker_id: Option<i64> = {
                        let db = lock_db(conn);
                        db.query_row("SELECT promoted_sticker_id FROM cache_pool_items WHERE id = ?1", params![id], |row| row.get(0)).optional()?.flatten()
                    };
                    if let Some(sticker_id) = sticker_id {
                        let removed = {
                            let db = lock_db(conn);
                            queries::remove_sticker_category(&db, sticker_id, category_id, now)?
                        };
                        if removed {
                            result.changed += 1;
                        }
                    }
                }
                PoolFlag::Category(None) => {}
            }
            continue;
        }
        match ensure_pool_sticker(conn, data_root, *id)? {
            PoolEnsure::NotFound | PoolEnsure::Failed => result.failed += 1,
            PoolEnsure::Missing => result.missing += 1,
            PoolEnsure::Ready { sticker_id, newly_promoted } => {
                let now = now_millis();
                if newly_promoted {
                    result.promoted += 1;
                } else {
                    result.already_existed += 1;
                }
                // 此前进了回收站的关联表情：点亮角标时恢复到主库，让「点亮」与「在全部/最近/收藏可见」保持一致。
                {
                    let db = lock_db(conn);
                    result.changed += db.execute("UPDATE stickers SET is_trashed = 0, updated_at = ?1 WHERE id = ?2 AND is_trashed <> 0", params![now, sticker_id])?;
                }
                if newly_promoted {
                    result.changed += 1;
                }
                match flag {
                    PoolFlag::Favorite => {
                        let db = lock_db(conn);
                        result.changed += db.execute(
                            "UPDATE stickers SET is_favorite = 1, updated_at = ?1 WHERE id = ?2 AND is_favorite = 0",
                            params![now, sticker_id],
                        )?;
                    }
                    PoolFlag::Category(Some(category_id)) => {
                        let added = {
                            let db = lock_db(conn);
                            queries::add_sticker_category(&db, sticker_id, category_id, now)?
                        };
                        if added {
                            result.changed += 1;
                        }
                    }
                    PoolFlag::Category(None) => {}
                }
            }
        }
    }
    Ok(result)
}
/// 淘金池 → 标签 的拖放目标结果。
#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolTagResult {
    /// 实际发生状态变化的数量（新收入主库、从回收站恢复、新增标签关联）。
    pub changed: usize,
    pub promoted: usize,
    pub already_existed: usize,
    /// 主库中本就有这张表情且已经带有目标标签，本次没有改变任何状态。
    pub already_tagged: usize,
    pub missing: usize,
    pub failed: usize,
    pub sticker_id: Option<i64>,
}

/// 淘金池条目拖到标签胶囊：未入库则收入主库并追加该标签；已入库则追加（不顶掉其已有标签/分类/收藏）。
/// 重复拖到同一标签为幂等空操作；此前在回收站的关联表情会恢复到主库。只读 QQ 缓存，不删除池卡片或源文件。
pub fn tag_pool_items(conn: &Mutex<Connection>, data_root: &Path, id: i64, tag_id: i64) -> Result<PoolTagResult, AppError> {
    {
        let db = lock_db(conn);
        let exists: Option<i64> = db.query_row("SELECT id FROM tags WHERE id = ?1", params![tag_id], |row| row.get(0)).optional()?;
        if exists.is_none() {
            return Err(AppError::coded("tag_not_found", "目标标签不存在或已被删除"));
        }
    }
    let mut result = PoolTagResult::default();
    match ensure_pool_sticker(conn, data_root, id)? {
        PoolEnsure::NotFound | PoolEnsure::Failed => result.failed += 1,
        PoolEnsure::Missing => result.missing += 1,
        PoolEnsure::Ready { sticker_id, newly_promoted } => {
            let now = now_millis();
            if newly_promoted { result.promoted += 1; result.changed += 1; } else { result.already_existed += 1; }
            let restored = {
                let db = lock_db(conn);
                db.execute("UPDATE stickers SET is_trashed = 0, updated_at = ?1 WHERE id = ?2 AND is_trashed <> 0", params![now, sticker_id])?
            };
            result.changed += restored;
            let added = {
                let db = lock_db(conn);
                db.execute("INSERT OR IGNORE INTO sticker_tags (sticker_id, tag_id) SELECT ?1, id FROM tags WHERE id = ?2", params![sticker_id, tag_id])?
            };
            result.changed += added;
            if added == 0 && !newly_promoted && restored == 0 {
                result.already_tagged += 1;
            }
            result.sticker_id = Some(sticker_id);
        }
    }
    Ok(result)
}

/// 忽略：只把 pending / missing 的池条目状态改为 ignored，不删除、不移动任何 QQ 源文件，也不碰主库。
pub fn ignore_pool_items(conn: &Mutex<Connection>, ids: &[i64]) -> Result<usize, AppError> {
    let db = lock_db(conn);
    let mut stmt = db.prepare("UPDATE cache_pool_items SET status = 'ignored' WHERE id = ?1 AND status IN ('pending', 'missing')")?;
    let mut changed = 0usize;
    for id in ids {
        changed += stmt.execute(params![id])?;
    }
    Ok(changed)
}

/// 恢复待挑：只把 ignored 的池条目状态改回 pending，不触碰源文件与主库。
pub fn restore_pool_items(conn: &Mutex<Connection>, ids: &[i64]) -> Result<usize, AppError> {
    let db = lock_db(conn);
    let mut stmt = db.prepare("UPDATE cache_pool_items SET status = 'pending' WHERE id = ?1 AND status = 'ignored'")?;
    let mut changed = 0usize;
    for id in ids {
        changed += stmt.execute(params![id])?;
    }
    Ok(changed)
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupPoolResult {
    pub removed: usize,
    pub thumbs_removed: usize,
}

/// 清理失效索引：删除全部 status='missing' 的池索引行，并清掉 `pool_thumbs\\` 下不再被任何池条目引用的孤儿缩略图。
/// 只动 MemeDock 自己的索引与缩略图，绝不触碰 QQ 缓存目录。
pub fn cleanup_missing_pool_items(conn: &Mutex<Connection>, data_root: &Path) -> Result<CleanupPoolResult, AppError> {
    let mut result = CleanupPoolResult::default();
    let referenced: HashSet<String>;
    {
        let db = lock_db(conn);
        result.removed = db.execute("DELETE FROM cache_pool_items WHERE status = 'missing'", [])?;
        let mut stmt = db.prepare("SELECT thumb_rel_path FROM cache_pool_items WHERE thumb_rel_path IS NOT NULL")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        referenced = rows.into_iter().map(|rel| rel.replace('\\', "/").to_ascii_lowercase()).collect();
    }
    let dir = data_root.join(POOL_THUMBS_DIR);
    if dir.is_dir() {
        let mut orphans = Vec::new();
        for entry in WalkDir::new(&dir).follow_links(false).into_iter().filter_map(|item| item.ok()) {
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = entry.path().strip_prefix(data_root).ok().map(|p| p.to_string_lossy().replace('\\', "/").to_ascii_lowercase());
            if let Some(rel) = rel {
                if !referenced.contains(&rel) {
                    orphans.push(entry.path().to_path_buf());
                }
            }
        }
        for path in orphans {
            if fs::remove_file(&path).is_ok() {
                result.thumbs_removed += 1;
            }
        }
    }
    Ok(result)
}

// ───────────────────────────── 轻量忽略哈希黑名单（基础读写接口） ─────────────────────────────

/// 记录一个用户显式忽略过的内容哈希（表已建好；是否参与自动回流由后续策略决定，当前仅提供读写）。
pub fn add_ignored_hash(conn: &Connection, sha256: &str, reason: Option<&str>) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO sync_ignored_hashes (sha256, reason, created_at) VALUES (?1, ?2, ?3) ON CONFLICT(sha256) DO UPDATE SET reason = excluded.reason, created_at = excluded.created_at",
        params![sha256.to_ascii_lowercase(), reason, now_millis()],
    )?;
    Ok(())
}

pub fn remove_ignored_hash(conn: &Connection, sha256: &str) -> Result<bool, AppError> {
    let changed = conn.execute("DELETE FROM sync_ignored_hashes WHERE sha256 = ?1", params![sha256.to_ascii_lowercase()])?;
    Ok(changed > 0)
}

pub fn is_hash_ignored(conn: &Connection, sha256: &str) -> Result<bool, AppError> {
    let found: Option<i64> = conn
        .query_row("SELECT 1 FROM sync_ignored_hashes WHERE sha256 = ?1", params![sha256.to_ascii_lowercase()], |row| row.get(0))
        .optional()?;
    Ok(found.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::hash;
    use image::{ImageFormat, RgbaImage};
    use std::path::PathBuf;

    fn write_png(path: &Path, size: u32, seed: u32) {
        let mut state = seed.wrapping_mul(747796405).wrapping_add(2891336453);
        let img = RgbaImage::from_fn(size, size, |_, _| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            image::Rgba([(state >> 24) as u8, (state >> 16) as u8, (state >> 8) as u8, 255])
        });
        image::DynamicImage::ImageRgba8(img).save_with_format(path, ImageFormat::Png).unwrap();
    }

    fn pool_env() -> (tempfile::TempDir, PathBuf, Mutex<Connection>) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("data");
        fs::create_dir_all(root.join("library")).unwrap();
        fs::create_dir_all(root.join("thumbs")).unwrap();
        let conn = crate::db::open(&root.join("library.db")).unwrap();
        (tmp, root, Mutex::new(conn))
    }

    fn pool_id(db: &Mutex<Connection>, name: &str) -> i64 {
        let db = lock_db(db);
        db.query_row("SELECT id FROM cache_pool_items WHERE original_path LIKE ?1 ORDER BY id LIMIT 1", params![format!("%{name}")], |row| row.get(0)).unwrap()
    }

    fn count_stickers(db: &Mutex<Connection>) -> i64 {
        lock_db(db).query_row("SELECT COUNT(*) FROM stickers", [], |row| row.get(0)).unwrap()
    }

    fn count_files(dir: &Path) -> usize {
        if !dir.is_dir() { return 0; }
        WalkDir::new(dir).into_iter().filter_map(|e| e.ok()).filter(|e| e.file_type().is_file()).count()
    }

    #[test]
    fn promote_copies_into_library_dedupes_sha_and_honors_category_and_favorite() {
        let (_tmp, root, db) = pool_env();
        let cache = root.join("qq_cache");
        fs::create_dir_all(&cache).unwrap();
        let a = cache.join("a.png");
        write_png(&a, 48, 1);
        let copy = cache.join("copy.png");
        fs::copy(&a, &copy).unwrap();
        let c = cache.join("c.png");
        write_png(&c, 48, 2);
        let index = index_cache_directory(&db, None, &cache, "emoji_recv").unwrap();
        assert_eq!((index.scanned, index.indexed), (3, 3));
        assert_eq!(count_stickers(&db), 0, "扫盘只建池索引，不进主库");
        let cat = {
            let guard = lock_db(&db);
            queries::upsert_category(&guard, &queries::UpsertCategoryInput { id: None, name: "精选收藏".into(), icon: None }, now_millis()).unwrap()
        };
        let (id_a, id_copy, id_c) = (pool_id(&db, "a.png"), pool_id(&db, "copy.png"), pool_id(&db, "c.png"));
        let res = promote_pool_items(&db, &root, &[id_a], Some(cat.id), true).unwrap();
        assert_eq!((res.promoted, res.already_existed, res.missing, res.failed), (1, 0, 0, 0));
        let sha_a = hash::sha256_file(&a).unwrap();
        let mut sticker = { queries::find_by_sha256(&lock_db(&db), &sha_a).unwrap().unwrap() };
        queries::fill_abs_paths(&mut sticker, &root);
        assert_eq!(sticker.category_id, Some(cat.id));
        assert!(sticker.is_favorite, "mark_favorite 应点亮新入库记录");
        let abs_file = Path::new(&sticker.file_abs_path);
        let abs_thumb = Path::new(&sticker.thumb_abs_path);
        assert!(abs_file.starts_with(root.join("library")) && abs_file.is_file(), "主库原图应复制进 data_root/library");
        assert!(abs_thumb.starts_with(root.join("thumbs")) && abs_thumb.is_file(), "主库缩略图应生成在 data_root/thumbs");
        assert_eq!(count_files(&root.join("library")), 1);
        assert!(a.is_file() && copy.is_file() && c.is_file(), "QQ 缓存源文件保持原样");

        // 同 SHA-256：不重复拷文件；显式指定另一个分类时追加归属（不是覆盖搬家），收藏等已有标记不丢失。
        let cat2 = {
            let guard = lock_db(&db);
            queries::upsert_category(&guard, &queries::UpsertCategoryInput { id: None, name: "宠物".into(), icon: None }, now_millis()).unwrap()
        };
        let res = promote_pool_items(&db, &root, &[id_copy, id_a, id_copy], Some(cat2.id), false).unwrap();
        assert_eq!((res.promoted, res.already_existed, res.missing, res.failed), (0, 2, 0, 0), "重复 ids 只处理一次，已入库条目无害返回 alreadyExisted");
        assert_eq!(count_stickers(&db), 1);
        assert_eq!(count_files(&root.join("library")), 1, "同哈希不得重复落盘");
        let after = { queries::find_by_id(&lock_db(&db), sticker.id).unwrap().unwrap() };
        assert_eq!((after.id, after.is_favorite), (sticker.id, true), "已有表情的收藏不得被清除");
        assert_eq!(after.category_ids, vec![cat.id, cat2.id], "追加第二个分类且保留原分类，不搬家");
        // 不指定分类的再次收入：已入库则幂等保持原样，不改归属与收藏。
        let res = promote_pool_items(&db, &root, &[id_a, id_copy], None, false).unwrap();
        assert_eq!((res.promoted, res.already_existed, res.missing, res.failed), (0, 2, 0, 0));
        let after = { queries::find_by_id(&lock_db(&db), sticker.id).unwrap().unwrap() };
        assert_eq!(after.category_ids, vec![cat.id, cat2.id]);
        assert!(after.is_favorite);
        {
            let guard = lock_db(&db);
            let linked: Vec<(String, Option<i64>, Option<String>)> = guard
                .prepare("SELECT status, promoted_sticker_id, thumb_rel_path FROM cache_pool_items WHERE id IN (?1, ?2) ORDER BY id").unwrap()
                .query_map(params![id_a, id_copy], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap().map(|r| r.unwrap()).collect();
            assert_eq!(linked.len(), 2);
            assert!(linked.iter().all(|row| row.0 == "promoted" && row.1 == Some(sticker.id)), "两条池索引都关联同一主库记录: {linked:?}");
        }

        // 新条目：不指定分类即无分类（不落任何兜底分类），mark_favorite=false 不点亮收藏。
        let res = promote_pool_items(&db, &root, &[id_c], None, false).unwrap();
        assert_eq!(res.promoted, 1);
        let sha_c = hash::sha256_file(&c).unwrap();
        let sticker_c = { queries::find_by_sha256(&lock_db(&db), &sha_c).unwrap().unwrap() };
        let sticker_c = { queries::find_by_id(&lock_db(&db), sticker_c.id).unwrap().unwrap() };
        assert_eq!((sticker_c.category_id, sticker_c.category_name.as_str()), (None, "无分类"));
        assert!(sticker_c.category_ids.is_empty());
        assert!(!sticker_c.is_favorite);
        assert_eq!(count_files(&root.join("library")), 2);
        let err = promote_pool_items(&db, &root, &[id_c], Some(999_999), false).unwrap_err();
        assert_eq!(err.code(), "category_not_found");
    }

    #[test]
    fn pool_badges_toggle_favorite_and_each_category_independently() {
        let (_tmp, root, db) = pool_env();
        let cache = root.join("qq_cache_badges");
        fs::create_dir_all(&cache).unwrap();
        let a = cache.join("a.png");
        let b = cache.join("b.png");
        write_png(&a, 48, 7);
        write_png(&b, 48, 8);
        index_cache_directory(&db, None, &cache, "emoji_recv").unwrap();
        let cat_star = {
            let guard = lock_db(&db);
            queries::upsert_category(&guard, &queries::UpsertCategoryInput { id: None, name: "⭐QQ商城表情".into(), icon: Some("star".into()) }, now_millis()).unwrap()
        };
        let cat_heart = {
            let guard = lock_db(&db);
            queries::upsert_category(&guard, &queries::UpsertCategoryInput { id: None, name: "❤️QQ个人收藏".into(), icon: Some("heart".into()) }, now_millis()).unwrap()
        };
        let cat_pet = {
            let guard = lock_db(&db);
            queries::upsert_category(&guard, &queries::UpsertCategoryInput { id: None, name: "宠物".into(), icon: None }, now_millis()).unwrap()
        };
        let (id_a, id_b) = (pool_id(&db, "a.png"), pool_id(&db, "b.png"));
        let source_before = fs::read(&a).unwrap();
        let item = |pool_item_id: i64| -> PoolItemDto {
            list_pool_items(&db, &root, &ListPoolInput { status: Some("promoted".into()), ..Default::default() }).unwrap().items.into_iter().find(|i| i.id == pool_item_id).expect("池条目应处于 promoted 列表")
        };
        let sticker_id = |pool_item_id: i64| -> i64 {
            lock_db(&db).query_row("SELECT promoted_sticker_id FROM cache_pool_items WHERE id = ?1", params![pool_item_id], |r| r.get::<_, Option<i64>>(0)).unwrap().expect("应已关联主库记录")
        };
        let toggle = |pool_item_id: i64, flag: PoolFlag| toggle_pool_flag(&db, &root, &[pool_item_id], flag, None).unwrap();

        // 1) ❤️ 点亮未入库的条目：直接收进主库、设收藏，但不属于任何分类（绝不绑定名字带红心的分类）。
        let res = toggle(id_a, PoolFlag::Favorite);
        assert_eq!((res.promoted, res.changed), (1, 2), "新入库 +1、点亮收藏 +1");
        let first = item(id_a);
        assert!(first.promoted_in_library && first.promoted_is_favorite);
        assert!(first.promoted_category_ids.is_empty());
        let sid_a = sticker_id(id_a);
        let dto = { queries::find_by_id(&lock_db(&db), sid_a).unwrap().unwrap() };
        assert!(dto.is_favorite);
        assert!(dto.category_ids.is_empty());
        // 再点 ❤️ 只取消收藏，仍在主库、仍不属于任何分类。
        let res = toggle(id_a, PoolFlag::Favorite);
        assert!(res.changed >= 1 && res.promoted == 0);
        let second = item(id_a);
        assert!(second.promoted_in_library && !second.promoted_is_favorite);
        assert!(second.promoted_category_ids.is_empty());
        assert!({ queries::find_by_id(&lock_db(&db), sid_a).unwrap().unwrap().is_favorite == false });
        // 再点亮 ❤️：已入库不再复制文件。
        let res = toggle(id_a, PoolFlag::Favorite);
        assert!(res.promoted == 0 && res.already_existed == 1 && res.changed >= 1);
        assert!(item(id_a).promoted_is_favorite);
        assert_eq!(count_files(&root.join("library")), 1);

        // 2) ⭐ 只跟随传入的选中分类：先选「⭐QQ商城表情」，再加「❤️QQ个人收藏」→ 两者同时点亮，互不顶掉。
        assert!(!item(id_a).promoted_category_ids.contains(&cat_star.id));
        assert_eq!(toggle(id_a, PoolFlag::Category(Some(cat_star.id))).changed, 1);
        assert_eq!(item(id_a).promoted_category_ids, vec![cat_star.id]);
        assert_eq!(toggle(id_a, PoolFlag::Category(Some(cat_heart.id))).changed, 1);
        assert_eq!(item(id_a).promoted_category_ids, vec![cat_star.id, cat_heart.id]);
        // 顶栏切到第三个分类「宠物」：该条目的 ⭐ 此时应未点亮，点击后加入；原来两个仍亮。
        assert!(!item(id_a).promoted_category_ids.contains(&cat_pet.id));
        assert_eq!(toggle(id_a, PoolFlag::Category(Some(cat_pet.id))).changed, 1);
        assert_eq!(item(id_a).promoted_category_ids, vec![cat_star.id, cat_heart.id, cat_pet.id]);
        // 在「宠物」再点一次 ⭐：只移出宠物；重新选回商城/个人收藏分类时它们仍各自点亮，❤️ 收藏也不受影响。
        assert!(toggle(id_a, PoolFlag::Category(Some(cat_pet.id))).changed >= 1);
        assert_eq!(item(id_a).promoted_category_ids, vec![cat_star.id, cat_heart.id]);
        let still = item(id_a);
        assert!(still.promoted_is_favorite, "取消分类不影响收藏");
        assert!(still.promoted_category_ids.contains(&cat_star.id));
        assert!(still.promoted_category_ids.contains(&cat_heart.id));
        // 取消收藏也不影响任何分类。
        let res = toggle(id_a, PoolFlag::Favorite);
        assert!(res.changed >= 1);
        assert!(!item(id_a).promoted_is_favorite);
        assert_eq!(item(id_a).promoted_category_ids, vec![cat_star.id, cat_heart.id]);
        assert_eq!(count_files(&root.join("library")), 1);

        // 3) 选「不指定分类」：未入库的 b 点 ⭐ 只收入主库（无分类），已在主库的条目视为已点亮且再点不会移除。
        assert_eq!(toggle(id_b, PoolFlag::Category(None)).promoted, 1);
        let b_after = item(id_b);
        assert!(b_after.promoted_in_library && b_after.promoted_category_ids.is_empty() && !b_after.promoted_is_favorite);
        let res = toggle(id_b, PoolFlag::Category(None));
        assert_eq!((res.changed, res.promoted, res.already_existed), (0, 0, 0), "不指定分类时已在主库即保持点亮，不会把表情移出主库");
        assert!(item(id_b).promoted_in_library);
        // b 加「❤️QQ个人收藏」分类：点亮的是分类星标，不会把 ❤️ 收藏点亮。
        assert_eq!(toggle(id_b, PoolFlag::Category(Some(cat_heart.id))).changed, 1);
        assert_eq!(item(id_b).promoted_category_ids, vec![cat_heart.id]);
        assert!(!item(id_b).promoted_is_favorite);
        // 无效分类目标应报错且不改数据。
        let err = toggle_pool_flag(&db, &root, &[id_b], PoolFlag::Category(Some(999_999)), None).unwrap_err();
        assert_eq!(err.code(), "category_not_found");
        assert_eq!(item(id_b).promoted_category_ids, vec![cat_heart.id]);
        // 4) 关联表情在回收站：两枚角标都视为未点亮；点亮任意一个会恢复到主库。
        let sid_b = sticker_id(id_b);
        lock_db(&db).execute("UPDATE stickers SET is_trashed = 1 WHERE id = ?1", [sid_b]).unwrap();
        let trashed = item(id_b);
        assert!(!trashed.promoted_in_library && !trashed.promoted_is_favorite && trashed.promoted_category_ids.is_empty());
        let res = toggle(id_b, PoolFlag::Category(Some(cat_pet.id)));
        assert!(res.promoted == 0 && res.changed >= 1);
        let restored = item(id_b);
        assert!(restored.promoted_in_library);
        assert_eq!(restored.promoted_category_ids, vec![cat_heart.id, cat_pet.id]);

        // 5) 全程只读 QQ 源缓存。
        assert!(a.is_file() && b.is_file());
        assert_eq!(fs::read(&a).unwrap(), source_before);
        assert_eq!(count_files(&root.join("library")), 2);
    }

    #[test]
    fn promote_marks_missing_source_and_marks_undecodable_as_failed_without_copying() {
        let (_tmp, root, db) = pool_env();
        let cache = root.join("cache");
        fs::create_dir_all(&cache).unwrap();
        let gone = cache.join("gone.png");
        write_png(&gone, 48, 3);
        let bad = cache.join("bad.png");
        write_png(&bad, 48, 4);
        index_cache_directory(&db, None, &cache, "marketface").unwrap();
        let (id_gone, id_bad) = (pool_id(&db, "gone.png"), pool_id(&db, "bad.png"));
        fs::remove_file(&gone).unwrap();
        fs::write(&bad, b"not an image anymore").unwrap();
        let res = promote_pool_items(&db, &root, &[id_gone, id_bad, 999_999], None, false).unwrap();
        assert_eq!((res.promoted, res.already_existed, res.missing, res.failed), (0, 0, 1, 2));
        let guard = lock_db(&db);
        let gone_status: String = guard.query_row("SELECT status FROM cache_pool_items WHERE id = ?1", params![id_gone], |r| r.get(0)).unwrap();
        let bad_status: String = guard.query_row("SELECT status FROM cache_pool_items WHERE id = ?1", params![id_bad], |r| r.get(0)).unwrap();
        assert_eq!(gone_status, "missing", "源文件被 QQ 清理后应标 missing");
        assert_eq!(bad_status, "pending", "内容不合法只计 failed，不误标 missing");
        drop(guard);
        assert_eq!(count_stickers(&db), 0);
        assert_eq!(count_files(&root.join("library")), 0, "失败/缺失都不得写入主库原图");
        assert!(bad.is_file(), "promote 只读源缓存，不改写源文件");
    }

    #[test]
    fn ignore_survives_rescan_and_never_touches_source_files() {
        let (_tmp, root, db) = pool_env();
        let cache = root.join("emoji-recv");
        fs::create_dir_all(&cache).unwrap();
        let a = cache.join("a.png");
        write_png(&a, 48, 5);
        index_cache_directory(&db, None, &cache, "emoji_recv").unwrap();
        let id = pool_id(&db, "a.png");
        assert_eq!(ignore_pool_items(&db, &[id, 12_345]).unwrap(), 1);
        assert!(a.is_file(), "忽略绝不能删除 QQ 源文件");
        let status = |db: &Mutex<Connection>| -> String { lock_db(db).query_row("SELECT status FROM cache_pool_items WHERE id = ?1", params![id], |r| r.get(0)).unwrap() };
        assert_eq!(status(&db), "ignored");
        // 大小与 mtime 未变的重扫：unchanged，不重置状态。
        let same = index_cache_directory(&db, None, &cache, "emoji_recv").unwrap();
        assert_eq!(same.unchanged, 1);
        assert_eq!(status(&db), "ignored");
        // 源文件内容/大小变化后的重扫：metadata 更新，但 ignored 仍保持 ignored，绝不回流 pending。
        write_png(&a, 56, 6);
        let before = fs::read(&a).unwrap();
        let changed = index_cache_directory(&db, None, &cache, "emoji_recv").unwrap();
        assert_eq!(changed.updated, 1);
        assert_eq!(status(&db), "ignored");
        assert!(a.is_file() && fs::read(&a).unwrap() == before, "重扫后源文件内容字节不变");
        // 恢复待挑只改池状态，不动源文件。
        assert_eq!(restore_pool_items(&db, &[id]).unwrap(), 1);
        assert_eq!(status(&db), "pending");
        assert!(a.is_file() && fs::read(&a).unwrap() == before);
        assert_eq!(restore_pool_items(&db, &[id]).unwrap(), 0, "非 ignored 条目恢复为无害 0 条");
    }

    #[test]
    fn thumbs_are_generated_lazily_and_cleanup_removes_missing_rows_and_orphans() {
        let (_tmp, root, db) = pool_env();
        let cache = root.join("chat_pic");
        fs::create_dir_all(&cache).unwrap();
        let a = cache.join("a.png");
        let b = cache.join("b.png");
        write_png(&a, 48, 7);
        write_png(&b, 48, 8);
        index_cache_directory(&db, None, &cache, "chat_pic").unwrap();
        assert!(!root.join(POOL_THUMBS_DIR).exists(), "扫盘阶段不得解码/生成缩略图");
        let page = list_pool_items(&db, &root, &ListPoolInput::default()).unwrap();
        assert_eq!(page.total, 2);
        assert!(page.items.iter().all(|item| item.thumb_rel_path.is_none() && item.width.is_none() && item.height.is_none() && item.is_animated.is_none()));
        assert_eq!(page.summary.pending, 2);
        let (id_a, id_b) = (pool_id(&db, "a.png"), pool_id(&db, "b.png"));
        let ensured = ensure_pool_thumbs(&db, &root, &[id_a, id_a], false).unwrap();
        assert_eq!((ensured.generated, ensured.failed), (1, 0));
        let page = list_pool_items(&db, &root, &ListPoolInput::default()).unwrap();
        let item_a = page.items.iter().find(|item| item.id == id_a).unwrap();
        assert_eq!((item_a.width, item_a.height, item_a.is_animated), (Some(48), Some(48), Some(false)));
        let rel = item_a.thumb_rel_path.clone().unwrap();
        assert!(rel.starts_with("pool_thumbs/"));
        let abs = root.join(&rel);
        let bytes = fs::read(&abs).unwrap();
        assert_eq!(&bytes[..4], b"RIFF", "应写出 WebP 缩略图");
        assert_eq!(ensure_pool_thumbs(&db, &root, &[id_a], false).unwrap().generated, 0, "已有完整缩略图/探测信息的条目不得重复解码");
        // 过滤条件遇到未探测条目时按需补全再判定；没有满足项也不能死循环。
        let animated_only = list_pool_items(&db, &root, &ListPoolInput { animated_only: Some(true), ..Default::default() }).unwrap();
        assert_eq!(animated_only.total, 0);
        assert!(animated_only.items.is_empty());
        // 源文件消失：重扫标 missing；清理只删索引行与孤儿池缩略图，保留其余源文件。
        fs::remove_file(&a).unwrap();
        let rescanned = index_cache_directory(&db, None, &cache, "chat_pic").unwrap();
        assert_eq!(rescanned.marked_missing, 1);
        let missing = list_pool_items(&db, &root, &ListPoolInput { status: Some("missing".into()), ..Default::default() }).unwrap();
        assert_eq!(missing.total, 1);
        let cleanup = cleanup_missing_pool_items(&db, &root).unwrap();
        assert_eq!((cleanup.removed, cleanup.thumbs_removed), (1, 1));
        assert!(!abs.exists(), "失效条目的池缩略图应作为孤儿清理");
        assert!(b.is_file(), "清理绝不触碰 QQ 缓存原文件");
        let remaining = list_pool_items(&db, &root, &ListPoolInput::default()).unwrap();
        assert_eq!(remaining.items.iter().map(|i| i.id).collect::<Vec<_>>(), vec![id_b]);
    }

    #[test]
    fn pool_thumb_validation_repairs_blank_corrupt_zero_and_outside_paths_only_for_requested_ids() {
        let (_tmp, root, db) = pool_env();
        let cache = root.join("chat_pic_validation");
        fs::create_dir_all(&cache).unwrap();
        for (name, seed) in [("blank.png", 41), ("spaces.png", 42), ("zero.png", 43), ("corrupt.png", 44), ("outside.png", 45), ("untouched.png", 46)] {
            write_png(&cache.join(name), 48, seed);
        }
        index_cache_directory(&db, None, &cache, "chat_pic").unwrap();
        let id_blank = pool_id(&db, "blank.png");
        let id_spaces = pool_id(&db, "spaces.png");
        let id_zero = pool_id(&db, "zero.png");
        let id_corrupt = pool_id(&db, "corrupt.png");
        let id_outside = pool_id(&db, "outside.png");
        let id_untouched = pool_id(&db, "untouched.png");
        let set_legacy = |id: i64, rel: Option<&str>, width: Option<i64>| {
            lock_db(&db)
                .execute(
                    "UPDATE cache_pool_items SET thumb_rel_path = ?1, width = ?2, height = ?2, is_animated = 0 WHERE id = ?3",
                    params![rel, width, id],
                )
                .unwrap();
        };
        set_legacy(id_blank, Some(""), Some(64));
        set_legacy(id_spaces, Some("  \t "), Some(64));

        // DTO：NULL/空串/纯空白统一返回空，绝不拼成 data_root 目录。
        let page = list_pool_items(&db, &root, &ListPoolInput::default()).unwrap();
        for id in [id_blank, id_spaces, id_untouched] {
            let item = page.items.iter().find(|item| item.id == id).unwrap();
            assert_eq!((item.thumb_rel_path.as_deref(), item.thumb_abs_path.as_deref()), (None, None), "空/空白路径在 DTO 必须为空: {id}");
        }

        // 只处理传入的当前页条目：空串即使 width/height 完整也重建；未传入的空白行保持原样。
        let rebuilt_blank = ensure_pool_thumbs(&db, &root, &[id_blank], false).unwrap();
        assert_eq!((rebuilt_blank.generated, rebuilt_blank.failed), (1, 0));
        let (spaces_rel, spaces_width): (Option<String>, Option<i64>) = lock_db(&db)
            .query_row("SELECT thumb_rel_path, width FROM cache_pool_items WHERE id = ?1", [id_spaces], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap();
        assert_eq!((spaces_rel.as_deref(), spaces_width), (Some("  \t "), Some(64)), "未传入的条目不得被扫描或重建");
        assert_eq!(ensure_pool_thumbs(&db, &root, &[id_spaces], false).unwrap().generated, 1);
        let page = list_pool_items(&db, &root, &ListPoolInput::default()).unwrap();
        for id in [id_blank, id_spaces] {
            let item = page.items.iter().find(|item| item.id == id).unwrap();
            let rel = item.thumb_rel_path.as_deref().expect("空白路径应已重建");
            assert!(rel.starts_with("pool_thumbs/") && rel.ends_with(".webp"));
            assert!(item.thumb_abs_path.as_deref().is_some_and(|abs| abs.starts_with(&root.to_string_lossy().to_string())));
        }

        // 先生成有效缩略图，再把缓存文件分别改成 0 字节、坏 RIFF/WEBP 头、以及 pool_thumbs 之外的路径。
        let valid_thumb_bytes = {
            assert_eq!(ensure_pool_thumbs(&db, &root, &[id_zero], false).unwrap().generated, 1);
            let rel: String = lock_db(&db).query_row("SELECT thumb_rel_path FROM cache_pool_items WHERE id = ?1", [id_zero], |row| row.get(0)).unwrap();
            let abs = root.join(&rel);
            fs::write(&abs, b"").unwrap();
            assert_eq!(ensure_pool_thumbs(&db, &root, &[id_zero], false).unwrap().generated, 1, "0 字节缩略图必须重建");
            let bytes = fs::read(&abs).unwrap();
            assert!(bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP");
            bytes
        };

        assert_eq!(ensure_pool_thumbs(&db, &root, &[id_corrupt], false).unwrap().generated, 1);
        let corrupt_rel: String = lock_db(&db).query_row("SELECT thumb_rel_path FROM cache_pool_items WHERE id = ?1", [id_corrupt], |row| row.get(0)).unwrap();
        let corrupt_abs = root.join(&corrupt_rel);
        fs::write(&corrupt_abs, b"RIFFxxxxNOPE-not-webp").unwrap();
        assert_eq!(ensure_pool_thumbs(&db, &root, &[id_corrupt], false).unwrap().generated, 1, "坏 RIFF/WEBP 头必须重建");
        let rebuilt = fs::read(&corrupt_abs).unwrap();
        assert!(rebuilt.len() > 12 && &rebuilt[..4] == b"RIFF" && &rebuilt[8..12] == b"WEBP");

        // 即使文件头本身像 WebP，只要不在 pool_thumbs 内（这里放到 library/）也不算有效池缩略图。
        let foreign = root.join("library").join("outside.webp");
        fs::write(&foreign, &valid_thumb_bytes).unwrap();
        set_legacy(id_outside, Some("library/outside.webp"), Some(64));
        let page = list_pool_items(&db, &root, &ListPoolInput::default()).unwrap();
        let outside_dto = page.items.iter().find(|item| item.id == id_outside).unwrap();
        assert!(outside_dto.thumb_abs_path.is_none(), "越出 pool_thumbs 的路径不得交给前端加载");
        assert_eq!(ensure_pool_thumbs(&db, &root, &[id_outside], false).unwrap().generated, 1);
        let outside_rel: String = lock_db(&db).query_row("SELECT thumb_rel_path FROM cache_pool_items WHERE id = ?1", [id_outside], |row| row.get(0)).unwrap();
        assert!(outside_rel.starts_with("pool_thumbs/") && root.join(&outside_rel).is_file());

        // 从未传入的普通行仍保持未探测；证明 ensure 没做全表补全。
        let untouched: (Option<String>, Option<i64>, Option<i64>) = lock_db(&db)
            .query_row("SELECT thumb_rel_path, width, height FROM cache_pool_items WHERE id = ?1", [id_untouched], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap();
        assert_eq!(untouched, (None, None, None));
    }

    #[test]
    fn zero_width_pool_thumb_skips_default_but_rebuilds_on_explicit_retry_and_reports_failed() {
        let (_tmp, root, db) = pool_env();
        let cache = root.join("chat_pic_retry");
        fs::create_dir_all(&cache).unwrap();
        let good = cache.join("recoverable.png");
        let bad = cache.join("undecodable.png");
        write_png(&good, 48, 51);
        write_png(&bad, 48, 52);
        index_cache_directory(&db, None, &cache, "chat_pic").unwrap();
        let id_good = pool_id(&db, "recoverable.png");
        let id_bad = pool_id(&db, "undecodable.png");
        let set_failed = |id: i64| {
            lock_db(&db)
                .execute("UPDATE cache_pool_items SET width = 0, height = 0, is_animated = 0, thumb_rel_path = NULL WHERE id = ?1", [id])
                .unwrap();
        };
        let get_row = |id: i64| -> (Option<i64>, Option<i64>, Option<i64>, Option<String>) {
            lock_db(&db)
                .query_row("SELECT width, height, is_animated, thumb_rel_path FROM cache_pool_items WHERE id = ?1", [id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
                .unwrap()
        };
        set_failed(id_good);
        // width=0 历史失败行：默认加载/重复加载都不自动尝试解码。
        assert_eq!((ensure_pool_thumbs(&db, &root, &[id_good], false).unwrap().generated, ensure_pool_thumbs(&db, &root, &[id_good], false).unwrap().failed), (0, 0));
        assert_eq!(get_row(id_good), (Some(0), Some(0), Some(0), None));
        assert!(!root.join(POOL_THUMBS_DIR).exists(), "默认加载不得为 width=0 的历史失败行生成缩略图");
        // 用户显式刷新 forceRetry=true：可恢复的源图重试成功并写回新元数据。
        let retried = ensure_pool_thumbs(&db, &root, &[id_good], true).unwrap();
        assert_eq!((retried.generated, retried.failed), (1, 0));
        let (width, height, animated, rel) = get_row(id_good);
        assert_eq!((width, height, animated), (Some(48), Some(48), Some(0)));
        assert!(rel.as_deref().is_some_and(|rel| rel.starts_with("pool_thumbs/") && root.join(rel).is_file()));
        // 已修复后默认调用不会重复解码。
        assert_eq!(ensure_pool_thumbs(&db, &root, &[id_good], false).unwrap().generated, 0);

        // 仍无法解码：显式刷新也失败并保持 width=0；之后默认加载仍不循环重试。
        fs::write(&bad, b"not-an-image-anymore").unwrap();
        set_failed(id_bad);
        let forced = ensure_pool_thumbs(&db, &root, &[id_bad], true).unwrap();
        assert_eq!((forced.generated, forced.failed), (0, 1));
        assert_eq!(get_row(id_bad), (Some(0), Some(0), Some(0), None), "失败后前端可识别 width=0 并提示无法解码预览");
        let automatic = ensure_pool_thumbs(&db, &root, &[id_bad], false).unwrap();
        assert_eq!((automatic.generated, automatic.failed), (0, 0));
    }

    #[test]
    fn tag_drop_promotes_from_pool_then_appends_tags_idempotently_without_losing_metadata() {
        let (_tmp, root, db) = pool_env();
        let cache = root.join("qq_cache_readonly");
        fs::create_dir_all(&cache).unwrap();
        let a = cache.join("a.png");
        let b = cache.join("b.png");
        let copy = cache.join("copy.png");
        write_png(&a, 48, 21);
        write_png(&b, 48, 22);
        fs::copy(&a, &copy).unwrap();
        let a_before = fs::read(&a).unwrap();
        let b_before = fs::read(&b).unwrap();
        let copy_before = fs::read(&copy).unwrap();
        let index = index_cache_directory(&db, None, &cache, "emoji_recv").unwrap();
        assert_eq!((index.scanned, index.indexed), (3, 3));
        let (id_a, id_b, id_copy) = (pool_id(&db, "a.png"), pool_id(&db, "b.png"), pool_id(&db, "copy.png"));
        let (tag_happy, tag_extra, tag_new, cat_one, cat_two) = {
            let guard = lock_db(&db);
            let happy = queries::upsert_tag(&guard, &queries::UpsertTagInput { id: None, name: "开心".into(), color: Some("#ff8fab".into()) }).unwrap();
            let extra = queries::upsert_tag(&guard, &queries::UpsertTagInput { id: None, name: "日常".into(), color: None }).unwrap();
            let new = queries::upsert_tag(&guard, &queries::UpsertTagInput { id: None, name: "新标签".into(), color: None }).unwrap();
            let one = queries::upsert_category(&guard, &queries::UpsertCategoryInput { id: None, name: "甲".into(), icon: None }, now_millis()).unwrap();
            let two = queries::upsert_category(&guard, &queries::UpsertCategoryInput { id: None, name: "乙".into(), icon: None }, now_millis()).unwrap();
            (happy, extra, new, one, two)
        };

        // 首次从池拖到标签：收入主库并追加该标签，不强制分类/收藏，原池卡与 QQ 源文件仍在。
        let first = tag_pool_items(&db, &root, id_a, tag_happy.id).unwrap();
        assert_eq!((first.promoted, first.already_existed, first.already_tagged, first.changed, first.missing, first.failed), (1, 0, 0, 2, 0, 0));
        let sid = first.sticker_id.expect("应返回收入后的主库表情 id");
        let dto = { queries::find_by_id(&lock_db(&db), sid).unwrap().unwrap() };
        assert!(dto.tags.iter().any(|t| t.id == tag_happy.id && t.color == "#ff8fab"));
        assert!(dto.category_ids.is_empty(), "标签拖放不擅自归入任何自定义分类");
        assert!(!dto.is_favorite);
        {
            let guard = lock_db(&db);
            let (status, linked): (String, Option<i64>) = guard.query_row("SELECT status, promoted_sticker_id FROM cache_pool_items WHERE id = ?1", [id_a], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            assert_eq!((status.as_str(), linked), ("promoted", Some(sid)));
            assert_eq!(guard.query_row("SELECT COUNT(*) FROM cache_pool_items", [], |r| r.get::<_, i64>(0)).unwrap(), 3, "入库不得删除池索引卡片");
        }
        assert_eq!(count_files(&root.join("library")), 1);
        assert_eq!(fs::read(&a).unwrap(), a_before);

        // 给主库表情设置其它标签、两个分类、收藏、置顶和名称，后续拖放只能追加标签，不能顶掉这些状态。
        let prepared = {
            let guard = lock_db(&db);
            queries::update_sticker(&guard, &queries::UpdateStickerInput {
                id: sid, name: Some("手工命名".into()), aliases: None,
                category_ids: Some(vec![cat_one.id, cat_two.id]),
                tag_ids: Some(vec![tag_happy.id, tag_extra.id]),
                is_pinned: Some(true), is_favorite: Some(true),
            }, 1_000).unwrap()
        };
        assert!(prepared.is_favorite && prepared.is_pinned && !prepared.is_trashed);
        assert_eq!(prepared.category_ids, vec![cat_one.id, cat_two.id]);
        assert_eq!(prepared.tags.iter().map(|t| t.id).collect::<Vec<_>>(), vec![tag_happy.id, tag_extra.id]);

        // 已属于该标签：幂等空操作，不重复入库/不重复关联，并明确告知 alreadyTagged。
        let repeated = tag_pool_items(&db, &root, id_a, tag_happy.id).unwrap();
        assert_eq!((repeated.promoted, repeated.already_existed, repeated.already_tagged, repeated.changed, repeated.missing, repeated.failed), (0, 1, 1, 0, 0, 0));
        assert_eq!(repeated.sticker_id, Some(sid));
        assert_eq!(count_stickers(&db), 1);
        assert_eq!(count_files(&root.join("library")), 1);
        {
            let guard = lock_db(&db);
            assert_eq!(guard.query_row("SELECT COUNT(*) FROM sticker_tags WHERE sticker_id = ?1 AND tag_id = ?2", params![sid, tag_happy.id], |r| r.get::<_, i64>(0)).unwrap(), 1);
        }

        // 已在主库拖到新标签：只追加，其余标签/分类/收藏/置顶/名称全部保留。
        let appended = tag_pool_items(&db, &root, id_a, tag_new.id).unwrap();
        assert_eq!((appended.promoted, appended.already_existed, appended.already_tagged, appended.changed, appended.sticker_id), (0, 1, 0, 1, Some(sid)));
        let after = { queries::find_by_id(&lock_db(&db), sid).unwrap().unwrap() };
        assert_eq!(after.tags.iter().map(|t| t.id).collect::<Vec<_>>(), vec![tag_happy.id, tag_extra.id, tag_new.id]);
        assert_eq!(after.category_ids, vec![cat_one.id, cat_two.id]);
        assert_eq!((after.name.as_str(), after.is_favorite, after.is_pinned, after.is_trashed), ("手工命名", true, true, false));
        assert_eq!(count_stickers(&db), 1);
        assert_eq!(count_files(&root.join("library")), 1);

        // 同 SHA 的另一张池卡 / 已有主库记录：复用原记录，不新增副本，池卡关联到同一 id。
        let duplicate = tag_pool_items(&db, &root, id_copy, tag_happy.id).unwrap();
        assert_eq!((duplicate.promoted, duplicate.already_existed, duplicate.already_tagged, duplicate.changed, duplicate.sticker_id), (0, 1, 1, 0, Some(sid)));
        assert_eq!(count_stickers(&db), 1);
        assert_eq!(count_files(&root.join("library")), 1);
        {
            let guard = lock_db(&db);
            let (status, linked): (String, Option<i64>) = guard.query_row("SELECT status, promoted_sticker_id FROM cache_pool_items WHERE id = ?1", [id_copy], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            assert_eq!((status.as_str(), linked), ("promoted", Some(sid)));
            let untouched: String = guard.query_row("SELECT status FROM cache_pool_items WHERE id = ?1", [id_b], |r| r.get(0)).unwrap();
            assert_eq!(untouched, "pending", "只处理被拖放的那张池卡");
        }

        // 关联主库表情进回收站后再拖到已有标签：恢复原记录，保留原标签/收藏等，不新建记录。
        {
            let guard = lock_db(&db);
            let trashed = queries::delete_stickers(&guard, &root, &[sid], false, 2_000).unwrap();
            assert_eq!(trashed.deleted, 1);
            assert!(queries::find_by_id(&guard, sid).unwrap().unwrap().is_trashed);
        }
        let restored = tag_pool_items(&db, &root, id_a, tag_happy.id).unwrap();
        assert_eq!((restored.promoted, restored.already_existed, restored.already_tagged, restored.changed, restored.sticker_id), (0, 1, 0, 1, Some(sid)));
        let final_dto = { queries::find_by_id(&lock_db(&db), sid).unwrap().unwrap() };
        assert!(!final_dto.is_trashed);
        assert!(final_dto.is_favorite);
        assert_eq!(final_dto.tags.iter().map(|t| t.id).collect::<Vec<_>>(), vec![tag_happy.id, tag_extra.id, tag_new.id]);
        assert_eq!(final_dto.category_ids, vec![cat_one.id, cat_two.id]);
        assert_eq!(count_stickers(&db), 1);
        assert_eq!(count_files(&root.join("library")), 1);

        // 全程只读模拟缓存：原文件路径、字节内容保持不变，池卡未删除。
        assert!(a.is_file() && b.is_file() && copy.is_file());
        assert_eq!(fs::read(&a).unwrap(), a_before);
        assert_eq!(fs::read(&b).unwrap(), b_before);
        assert_eq!(fs::read(&copy).unwrap(), copy_before);
    }

    #[test]
    fn tag_drop_reports_missing_failed_and_deleted_tag_without_partial_writes() {
        let (_tmp, root, db) = pool_env();
        let cache = root.join("qq_cache_tag_errors");
        fs::create_dir_all(&cache).unwrap();
        let gone = cache.join("gone.png");
        let bad = cache.join("bad.png");
        let safe = cache.join("safe.png");
        write_png(&gone, 48, 31);
        write_png(&bad, 48, 32);
        write_png(&safe, 48, 33);
        let safe_before = fs::read(&safe).unwrap();
        index_cache_directory(&db, None, &cache, "emoji_recv").unwrap();
        let (id_gone, id_bad, id_safe) = (pool_id(&db, "gone.png"), pool_id(&db, "bad.png"), pool_id(&db, "safe.png"));
        let tag = {
            let guard = lock_db(&db);
            queries::upsert_tag(&guard, &queries::UpsertTagInput { id: None, name: "开心".into(), color: None }).unwrap()
        };
        fs::remove_file(&gone).unwrap();
        fs::write(&bad, b"not an image anymore").unwrap();
        let bad_before = fs::read(&bad).unwrap();

        let missing = tag_pool_items(&db, &root, id_gone, tag.id).unwrap();
        assert_eq!((missing.missing, missing.failed, missing.promoted, missing.changed, missing.sticker_id), (1, 0, 0, 0, None));
        let failed = tag_pool_items(&db, &root, id_bad, tag.id).unwrap();
        assert_eq!((failed.missing, failed.failed, failed.promoted, failed.changed, failed.sticker_id), (0, 1, 0, 0, None));
        let unknown = tag_pool_items(&db, &root, 999_999, tag.id).unwrap();
        assert_eq!((unknown.missing, unknown.failed, unknown.promoted, unknown.changed, unknown.sticker_id), (0, 1, 0, 0, None));
        let invalid_tag = tag_pool_items(&db, &root, id_safe, 999_999).unwrap_err();
        assert_eq!(invalid_tag.code(), "tag_not_found");

        assert_eq!(count_stickers(&db), 0, "缺失/损坏/无效目标均不得创建或收入主记录");
        assert_eq!(count_files(&root.join("library")), 0, "失败路径不向主库写入文件");
        let guard = lock_db(&db);
        assert_eq!(guard.query_row("SELECT COUNT(*) FROM sticker_tags", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(guard.query_row("SELECT COUNT(*) FROM cache_pool_items", [], |r| r.get::<_, i64>(0)).unwrap(), 3, "出错不得移除任何池卡");
        let status = |id: i64| -> String { guard.query_row("SELECT status FROM cache_pool_items WHERE id = ?1", [id], |r| r.get(0)).unwrap() };
        assert_eq!(status(id_gone), "missing");
        assert_eq!(status(id_bad), "pending");
        assert_eq!(status(id_safe), "pending", "目标标签已不存在时不得先入库");
        drop(guard);
        assert_eq!(fs::read(&bad).unwrap(), bad_before);
        assert_eq!(fs::read(&safe).unwrap(), safe_before);
        assert!(safe.is_file());
    }
}
