use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, OnceLock};
use std::fs;
use std::path::{Component, Path};

use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use crate::core::importer::ImportFileError;
use crate::core::pinyin_util::{compute_pinyin, compute_sticker_pinyin, normalize_aliases};
use crate::error::AppError;

/// 与 SELECT 列顺序严格对应（25 列）。v7 起分类归属存于 sticker_categories 关联表，由 fill_categories 批量填充。
const STICKER_COLUMNS: &str = "stickers.id, stickers.sha256, stickers.dhash, stickers.file_path, stickers.thumb_path, stickers.orig_filename, stickers.format, stickers.is_animated, stickers.width, stickers.height, stickers.file_size, stickers.name, stickers.aliases, stickers.pinyin_full, stickers.pinyin_abbr, stickers.ocr_text, stickers.source_type, stickers.source_ref, stickers.use_count, stickers.is_pinned, stickers.is_favorite, stickers.is_trashed, stickers.last_used_at, stickers.created_at, stickers.updated_at";

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagDto {
    pub id: i64,
    pub name: String,
    pub color: String,
    pub count: i64,
    /// 用户在迷你窗/标签管理中手动保存的展示顺序；新标签追加在末尾。
    pub sort_order: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StickerDto {
    pub id: i64,
    pub sha256: String,
    pub dhash: String,
    pub file_path: String,
    pub thumb_path: String,
    pub orig_filename: String,
    pub format: String,
    pub is_animated: bool,
    pub width: i64,
    pub height: i64,
    pub file_size: i64,
    pub name: String,
    pub aliases: String,
    pub pinyin_full: String,
    pub pinyin_abbr: String,
    pub ocr_text: String,
    /// 兼容字段：所属分类中的第一个（按分类排序），无分类时为 None。
    pub category_id: Option<i64>,
    /// v7：表情可同时属于多个分类；无分类为空数组。
    pub category_ids: Vec<i64>,
    pub source_type: String,
    pub source_ref: String,
    pub use_count: i64,
    pub is_pinned: bool,
    pub is_favorite: bool,
    pub is_trashed: bool,
    pub last_used_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    /// 非持久化字段：由 data_root + 相对路径计算，供前端 convertFileSrc 使用。
    pub file_abs_path: String,
    pub thumb_abs_path: String,
    /// 兼容字段：第一个分类名称，无分类时为「无分类」。
    pub category_name: String,
    /// 与 category_ids 一一对应的分类名称（按分类排序）。
    pub category_names: Vec<String>,
    pub tags: Vec<TagDto>,
}

fn map_sticker(row: &Row<'_>) -> rusqlite::Result<StickerDto> {
    Ok(StickerDto {
        id: row.get(0)?,
        sha256: row.get(1)?,
        dhash: row.get(2)?,
        file_path: row.get(3)?,
        thumb_path: row.get(4)?,
        orig_filename: row.get(5)?,
        format: row.get(6)?,
        is_animated: row.get::<_, i64>(7)? != 0,
        width: row.get(8)?,
        height: row.get(9)?,
        file_size: row.get(10)?,
        name: row.get(11)?,
        aliases: row.get(12)?,
        pinyin_full: row.get(13)?,
        pinyin_abbr: row.get(14)?,
        ocr_text: row.get(15)?,
        category_id: None,
        category_ids: Vec::new(),
        source_type: row.get(16)?,
        source_ref: row.get(17)?,
        use_count: row.get(18)?,
        is_pinned: row.get::<_, i64>(19)? != 0,
        is_favorite: row.get::<_, i64>(20)? != 0,
        is_trashed: row.get::<_, i64>(21)? != 0,
        last_used_at: row.get(22)?,
        created_at: row.get(23)?,
        updated_at: row.get(24)?,
        file_abs_path: String::new(),
        thumb_abs_path: String::new(),
        category_name: "无分类".to_string(),
        category_names: Vec::new(),
        tags: Vec::new(),
    })
}

fn abs_path(data_root: &Path, relative: &str) -> String {
    let normalized = relative.replace('/', std::path::MAIN_SEPARATOR_STR);
    data_root.join(normalized).to_string_lossy().into_owned()
}

/// 填充前端加载 asset 协议所需的绝对路径。
pub fn fill_abs_paths(dto: &mut StickerDto, data_root: &Path) {
    dto.file_abs_path = abs_path(data_root, &dto.file_path);
    dto.thumb_abs_path = abs_path(data_root, &dto.thumb_path);
}

/// 一次查询批量填充标签，避免列表检索产生 N+1 查询。
fn fill_tags(conn: &Connection, items: &mut [StickerDto]) -> Result<(), AppError> {
    if items.is_empty() {
        return Ok(());
    }
    let placeholders = std::iter::repeat("?").take(items.len()).collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT st.sticker_id, t.id, t.name, COALESCE(t.color, ''), \
         (SELECT COUNT(*) FROM sticker_tags st2 JOIN stickers s2 ON s2.id = st2.sticker_id WHERE st2.tag_id = t.id AND s2.is_trashed = 0), t.sort_order \
         FROM sticker_tags st JOIN tags t ON t.id = st.tag_id WHERE st.sticker_id IN ({placeholders}) ORDER BY t.sort_order ASC, t.name COLLATE NOCASE, t.id"
    );
    let mut stmt = conn.prepare(&sql)?;
    let ids = items.iter().map(|item| item.id);
    let rows = stmt.query_map(params_from_iter(ids), |row| {
        Ok((
            row.get::<_, i64>(0)?,
            TagDto {
                id: row.get(1)?,
                name: row.get(2)?,
                color: row.get(3)?,
                count: row.get(4)?,
                sort_order: row.get(5)?,
            },
        ))
    })?;
    for row in rows {
        let (sticker_id, tag) = row?;
        if let Some(item) = items.iter_mut().find(|item| item.id == sticker_id) {
            item.tags.push(tag);
        }
    }
    Ok(())
}

/// v7：一次查询批量填充多分类归属，避免 N+1。排序与分类列表一致（sort_order, id）。
pub fn fill_categories(conn: &Connection, items: &mut [StickerDto]) -> Result<(), AppError> {
    if items.is_empty() {
        return Ok(());
    }
    let placeholders = std::iter::repeat("?").take(items.len()).collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT sc.sticker_id, c.id, c.name FROM sticker_categories sc JOIN categories c ON c.id = sc.category_id \
         WHERE sc.sticker_id IN ({placeholders}) ORDER BY c.sort_order ASC, c.id ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let ids = items.iter().map(|item| item.id);
    let rows = stmt.query_map(params_from_iter(ids), |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, String>(2)?))
    })?;
    for row in rows {
        let (sticker_id, category_id, category_name) = row?;
        if let Some(item) = items.iter_mut().find(|item| item.id == sticker_id) {
            item.category_ids.push(category_id);
            item.category_names.push(category_name);
        }
    }
    for item in items.iter_mut() {
        item.category_id = item.category_ids.first().copied();
        if let Some(first) = item.category_names.first() {
            item.category_name = first.clone();
        } else {
            item.category_name = "无分类".to_string();
        }
    }
    Ok(())
}

fn find_by_id_raw(conn: &Connection, id: i64) -> Result<Option<StickerDto>, AppError> {
    let sql = format!("SELECT {STICKER_COLUMNS} FROM stickers WHERE stickers.id = ?1 LIMIT 1");
    Ok(conn.query_row(&sql, [id], map_sticker).optional()?)
}

pub fn find_by_id(conn: &Connection, id: i64) -> Result<Option<StickerDto>, AppError> {
    let Some(mut dto) = find_by_id_raw(conn, id)? else {
        return Ok(None);
    };
    fill_tags(conn, std::slice::from_mut(&mut dto))?;
    fill_categories(conn, std::slice::from_mut(&mut dto))?;
    Ok(Some(dto))
}

pub fn find_by_sha256(conn: &Connection, sha256: &str) -> Result<Option<StickerDto>, AppError> {
    let sql = format!("SELECT {STICKER_COLUMNS} FROM stickers WHERE stickers.sha256 = ?1 LIMIT 1");
    let Some(mut dto) = conn.query_row(&sql, [sha256], map_sticker).optional()? else {
        return Ok(None);
    };
    fill_tags(conn, std::slice::from_mut(&mut dto))?;
    fill_categories(conn, std::slice::from_mut(&mut dto))?;
    Ok(Some(dto))
}

/// 记录一次“使用表情”（use_sticker）：使用次数 +1、更新 last_used_at 与 updated_at。
pub fn record_sticker_use(conn: &Connection, id: i64, now_ms: i64) -> Result<bool, AppError> {
    let changed = conn.execute(
        "UPDATE stickers SET use_count = use_count + 1, last_used_at = ?1, updated_at = ?2 \
         WHERE id = ?3 AND is_trashed = 0",
        params![now_ms, now_ms, id],
    )?;
    Ok(changed > 0)
}

/// 老库回填：已有名称/别名但拼音为空的记录自动补齐（启动时执行，幂等）。
pub fn backfill_pinyin(conn: &Connection) -> Result<usize, AppError> {
    let mut stmt = conn.prepare(
        "SELECT id, name, aliases FROM stickers \
         WHERE (TRIM(name) <> '' OR TRIM(aliases) <> '') AND (pinyin_full = '' OR pinyin_abbr = '')",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut updated = 0;
    for (id, name, aliases) in rows {
        let (full, abbr) = compute_sticker_pinyin(&name, &aliases);
        if full.is_empty() && abbr.is_empty() {
            continue;
        }
        updated += conn.execute(
            "UPDATE stickers SET pinyin_full = ?1, pinyin_abbr = ?2 WHERE id = ?3",
            params![full, abbr, id],
        )?;
    }
    Ok(updated)
}

/// 入库所需的最小字段集（复用借用值，避免无意义 clone）。
pub struct NewSticker<'a> {
    pub sha256: &'a str,
    pub file_path: &'a str,
    pub thumb_path: &'a str,
    pub orig_filename: &'a str,
    pub format: &'a str,
    pub is_animated: bool,
    pub width: i64,
    pub height: i64,
    pub file_size: i64,
    pub name: &'a str,
    pub source_type: &'a str,
    pub source_ref: &'a str,
    pub category_id: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

pub fn insert_sticker(conn: &Connection, new: &NewSticker<'_>) -> Result<StickerDto, AppError> {
    let (pinyin_full, pinyin_abbr) = compute_sticker_pinyin(new.name, "");
    // 防止调用方传入已删除或不存在的分类；None 表示直接进入"无分类"状态（主库全部/最近可见）。
    let category_id = resolve_category_id(conn, new.category_id);
    conn.execute(
        "INSERT INTO stickers (sha256, file_path, thumb_path, orig_filename, format, is_animated, width, height, file_size, name, pinyin_full, pinyin_abbr, source_type, source_ref, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        params![
            new.sha256,
            new.file_path,
            new.thumb_path,
            new.orig_filename,
            new.format,
            i64::from(new.is_animated),
            new.width,
            new.height,
            new.file_size,
            new.name,
            pinyin_full,
            pinyin_abbr,
            new.source_type,
            new.source_ref,
            new.created_at,
            new.updated_at,
        ],
    )?;
    let id = conn.last_insert_rowid();
    if let Some(category_id) = category_id {
        conn.execute(
            "INSERT OR IGNORE INTO sticker_categories (sticker_id, category_id, created_at) VALUES (?1, ?2, ?3)",
            params![id, category_id, new.created_at],
        )?;
    }
    find_by_id(conn, id)?.ok_or_else(|| AppError::internal("插入表情后无法读回记录"))
}

/// 仅接受数据库中真实存在的分类；已删除/不存在的 id 归为无分类（None），避免外键失败产生落盘垃圾。
pub fn resolve_category_id(conn: &Connection, category_id: Option<i64>) -> Option<i64> {
    let id = category_id?;
    conn.query_row("SELECT 1 FROM categories WHERE id = ?1", [id], |_| Ok(()))
        .optional()
        .ok()
        .flatten()
        .map(|_| id)
}

#[derive(Debug, Clone)]
pub struct SearchFilter {
    pub query: Option<String>,
    pub smart_view: Option<String>,
    pub category_id: Option<i64>,
    /// 「全部」视图里的轻量筛选：仅看没有任何分类归属的表情。
    pub uncategorized_only: bool,
    pub tag_ids: Vec<i64>,
    pub animated_only: bool,
    pub format: Option<String>,
    pub sort: Option<String>,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub items: Vec<StickerDto>,
    pub total: i64,
    /// 本次响应所基于的库数据版本；前端只用于缓存校验，不参与持久化。
    pub library_revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CountCacheKey {
    database: String,
    filter: String,
}

/// 仅缓存 COUNT(*)（不含 OFFSET/LIMIT），以数据库标识 + WHERE 指纹 + 库版本校验。
/// 任何 stickers/categories/tags/sticker_tags 写入都会经触发器推进版本，使旧计数立即失效。
static SEARCH_COUNT_CACHE: OnceLock<Mutex<HashMap<CountCacheKey, (String, i64)>>> = OnceLock::new();

/// 库版本由 SQLite 触发器在同一事务内推进，跨连接/重启单调递增（v6+）。
pub fn library_revision(conn: &Connection) -> Result<String, AppError> {
    let revision: i64 = conn.query_row("SELECT revision FROM library_revision WHERE id = 1", [], |row| row.get(0))?;
    Ok(revision.to_string())
}

fn database_identity(conn: &Connection) -> Result<String, AppError> {
    let path: String = conn.query_row("PRAGMA database_list", [], |row| row.get(2))?;
    // 以具体连接句柄为边界：不同连接不共享内存计数（避免测试/临时库串计数），同一连接的连续请求仍命中缓存。
    Ok(format!("{path}#{:?}", unsafe { conn.handle() }))
}

fn cached_count(conn: &Connection, where_sql: &str, values: &[Value], revision: &str) -> Result<(i64, bool), AppError> {
    let key = CountCacheKey {
        database: database_identity(conn)?,
        filter: format!("{where_sql}|{values:?}"),
    };
    let cache = SEARCH_COUNT_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some((cached_revision, total)) = cache.lock().unwrap_or_else(|poison| poison.into_inner()).get(&key) {
        if cached_revision == revision {
            return Ok((*total, true));
        }
    }
    let total: i64 = conn.query_row(
        &format!("SELECT COUNT(*) FROM stickers WHERE {where_sql}"),
        params_from_iter(values.iter()),
        |row| row.get(0),
    )?;
    cache.lock().unwrap_or_else(|poison| poison.into_inner()).insert(key, (revision.to_string(), total));
    Ok((total, false))
}

/// 综合检索：智能视图 + 分类（多对多，任一归属匹配）+ 仅看无分类 + 标签（多标签 AND）+ 动图/格式 + 名称/别名/拼音/文件名/分类名/标签名的子串匹配。
/// v7 起「未分类」不再是一个分类：没有任何 sticker_categories 关联行的表情即无分类。
pub fn search(conn: &Connection, filter: &SearchFilter, data_root: &Path) -> Result<SearchResult, AppError> {
    let view = filter.smart_view.as_deref().unwrap_or("all").trim();
    let mut clauses: Vec<String> = Vec::new();
    let mut values: Vec<Value> = Vec::new();

    if view == "trashed" {
        clauses.push("stickers.is_trashed = 1".to_string());
    } else {
        clauses.push("stickers.is_trashed = 0".to_string());
    }
    match view {
        "favorite" => clauses.push("stickers.is_favorite = 1".to_string()),
        _ => {}
    }
    if let Some(category_id) = filter.category_id {
        // 多对多：任一关联行命中即属于该分类，复用 idx_sticker_categories_cat_sticker。
        clauses.push("EXISTS (SELECT 1 FROM sticker_categories sc WHERE sc.sticker_id = stickers.id AND sc.category_id = ?)".to_string());
        values.push(Value::Integer(category_id));
    }
    if filter.uncategorized_only {
        clauses.push("NOT EXISTS (SELECT 1 FROM sticker_categories uc WHERE uc.sticker_id = stickers.id)".to_string());
    }
    if filter.animated_only {
        clauses.push("stickers.is_animated = 1".to_string());
    }
    if let Some(format) = filter.format.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
        clauses.push("stickers.format = ?".to_string());
        values.push(Value::Text(format.to_ascii_lowercase()));
    }
    for tag_id in &filter.tag_ids {
        clauses.push("EXISTS (SELECT 1 FROM sticker_tags sf WHERE sf.sticker_id = stickers.id AND sf.tag_id = ?)".to_string());
        values.push(Value::Integer(*tag_id));
    }
    if let Some(raw) = filter.query.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
        let lowered = raw.to_lowercase();
        let escaped = lowered
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{escaped}%");
        clauses.push(
            "(stickers.name LIKE ? ESCAPE '\\' OR stickers.aliases LIKE ? ESCAPE '\\' OR stickers.orig_filename LIKE ? ESCAPE '\\' OR stickers.format LIKE ? ESCAPE '\\' OR stickers.pinyin_full LIKE ? ESCAPE '\\' OR stickers.pinyin_abbr LIKE ? ESCAPE '\\' OR EXISTS (SELECT 1 FROM sticker_categories sqc JOIN categories cq ON cq.id = sqc.category_id WHERE sqc.sticker_id = stickers.id AND cq.name LIKE ? ESCAPE '\\') OR EXISTS (SELECT 1 FROM sticker_tags sq JOIN tags tq ON tq.id = sq.tag_id WHERE sq.sticker_id = stickers.id AND tq.name LIKE ? ESCAPE '\\'))"
                .to_string(),
        );
        for _ in 0..8 {
            values.push(Value::Text(pattern.clone()));
        }
    }

    let where_sql = clauses.join(" AND ");
    // 设为 MEMEDOCK_MINI_TRACE=1 才输出；测量的是同线程的各 SQLite 阶段，不包含前端 IPC 与图片解码。
    let trace = std::env::var_os("MEMEDOCK_MINI_TRACE").is_some();
    let timing = std::time::Instant::now();
    let library_revision = library_revision(conn)?;
    let revision_done = timing.elapsed();
    let (total, count_cached) = cached_count(conn, &where_sql, &values, &library_revision)?;
    let count_done = timing.elapsed();

    let explicit_sort = filter.sort.as_deref().unwrap_or("default").trim();
    let order_sql = match explicit_sort {
        "frequent" => "stickers.use_count DESC, stickers.is_pinned DESC, stickers.created_at DESC, stickers.id DESC",
        "recent" => "stickers.last_used_at IS NULL ASC, stickers.last_used_at DESC, stickers.created_at DESC, stickers.id DESC",
        "name" => "COALESCE(NULLIF(stickers.name, ''), stickers.orig_filename) COLLATE NOCASE ASC, stickers.id DESC",
        "created" => "stickers.created_at DESC, stickers.id DESC",
        "default" => match view {
            "frequent" => "stickers.use_count DESC, stickers.is_pinned DESC, stickers.created_at DESC, stickers.id DESC",
            "recent" => "stickers.last_used_at IS NULL ASC, stickers.last_used_at DESC, stickers.created_at DESC, stickers.id DESC",
            "trashed" => "stickers.updated_at DESC, stickers.id DESC",
            _ => "stickers.is_pinned DESC, stickers.created_at DESC, stickers.id DESC",
        },
        _ => "stickers.is_pinned DESC, stickers.created_at DESC, stickers.id DESC",
    };
    let limit = filter.limit.clamp(1, 200);
    let offset = filter.offset.max(0);
    // 两阶段覆盖索引分页：先只取有序主键，再按主键批量取宽行并恢复原顺序。
    // 逻辑仍是 LIMIT/OFFSET，任意深页可直跳；不引入游标分页或前后页依赖。
    let mut item_values = values.clone();
    item_values.push(Value::Integer(limit));
    item_values.push(Value::Integer(offset));
    let id_sql = format!(
        "SELECT stickers.id FROM stickers WHERE {where_sql} ORDER BY {order_sql} LIMIT ? OFFSET ?"
    );
    let ids_started = std::time::Instant::now();
    let page_ids: Vec<i64> = {
        let mut stmt = conn.prepare(&id_sql)?;
        let rows = stmt.query_map(params_from_iter(item_values.iter()), |row| row.get(0))?;
        rows.collect::<Result<Vec<i64>, _>>()?
    };
    let ids_done = ids_started.elapsed();
    if page_ids.is_empty() {
        if trace {
            // 拆行保持每行紧凑，避免窄终端/测试捕获把关键字段从行尾截断。
            eprintln!("[mini-query] view={view} offset={offset} limit={limit} rows={}", page_ids.len());
            eprintln!("[mini-query] revision_us={} count_us={} count_cached={count_cached} ids_us={}", revision_done.as_micros(), (count_done - revision_done).as_micros(), ids_done.as_micros());
            eprintln!("[mini-query] wide_us=0 tags_us=0 total_us={}", timing.elapsed().as_micros());
        }
        return Ok(SearchResult { items: Vec::new(), total, library_revision });
    }
    let wide_started = std::time::Instant::now();
    let placeholders = std::iter::repeat("?").take(page_ids.len()).collect::<Vec<_>>().join(",");
    let wide_sql = format!("SELECT {STICKER_COLUMNS} FROM stickers WHERE stickers.id IN ({placeholders})");
    let mut by_id: HashMap<i64, StickerDto> = HashMap::with_capacity(page_ids.len());
    {
        let mut stmt = conn.prepare(&wide_sql)?;
        let rows = stmt.query_map(params_from_iter(page_ids.iter()), map_sticker)?;
        for row in rows {
            let dto = row?;
            by_id.insert(dto.id, dto);
        }
    }
    let wide_done = wide_started.elapsed();
    let mut items = Vec::with_capacity(page_ids.len());
    for id in page_ids {
        if let Some(mut dto) = by_id.remove(&id) {
            fill_abs_paths(&mut dto, data_root);
            items.push(dto);
        }
    }
    let tags_started = std::time::Instant::now();
    fill_tags(conn, &mut items)?;
    fill_categories(conn, &mut items)?;
    let tags_done = tags_started.elapsed();
    if trace {
        eprintln!("[mini-query] view={view} offset={offset} limit={limit} rows={}", items.len());
        eprintln!("[mini-query] revision_us={} count_us={} count_cached={count_cached} ids_us={}", revision_done.as_micros(), (count_done - revision_done).as_micros(), ids_done.as_micros());
        eprintln!("[mini-query] wide_us={} tags_us={} total_us={}", wide_done.as_micros(), tags_done.as_micros(), timing.elapsed().as_micros());
    }
    Ok(SearchResult { items, total, library_revision })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryStats {
    pub total: i64,
    pub animated: i64,
    pub total_bytes: i64,
    pub data_root: String,
    pub formats: BTreeMap<String, i64>,
}

pub fn library_stats(conn: &Connection, data_root: &Path) -> Result<LibraryStats, AppError> {
    let (total, animated, total_bytes): (i64, i64, i64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(is_animated), 0), COALESCE(SUM(file_size), 0) FROM stickers WHERE is_trashed = 0",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let mut stmt = conn.prepare(
        "SELECT format, COUNT(*) FROM stickers WHERE is_trashed = 0 GROUP BY format ORDER BY format",
    )?;
    let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?;
    let mut formats = BTreeMap::new();
    for row in rows {
        let (format, count) = row?;
        formats.insert(format, count);
    }
    Ok(LibraryStats {
        total,
        animated,
        total_bytes,
        data_root: data_root.to_string_lossy().into_owned(),
        formats,
    })
}

pub fn preview_pinyin(text: &str) -> (String, String) {
    compute_pinyin(text)
}

// ============================== 分类 ==============================

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryDto {
    pub id: i64,
    pub name: String,
    pub icon: String,
    pub sort_order: i64,
    pub is_hidden: bool,
    pub is_system: bool,
    pub count: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertCategoryInput {
    pub id: Option<i64>,
    pub name: String,
    pub icon: Option<String>,
}

fn map_category(row: &Row<'_>) -> rusqlite::Result<CategoryDto> {
    Ok(CategoryDto {
        id: row.get(0)?,
        name: row.get(1)?,
        icon: row.get(2)?,
        sort_order: row.get(3)?,
        is_hidden: row.get::<_, i64>(4)? != 0,
        is_system: row.get::<_, i64>(5)? != 0,
        count: row.get(6)?,
    })
}

const CATEGORY_SELECT: &str = "SELECT c.id, c.name, COALESCE(c.icon, ''), c.sort_order, c.is_hidden, c.is_system, \
    (SELECT COUNT(*) FROM sticker_categories sc JOIN stickers s ON s.id = sc.sticker_id WHERE sc.category_id = c.id AND s.is_trashed = 0) \
    FROM categories c";

pub fn list_categories(conn: &Connection) -> Result<Vec<CategoryDto>, AppError> {
    let mut stmt = conn.prepare(&format!("{CATEGORY_SELECT} ORDER BY c.sort_order ASC, c.id ASC"))?;
    let rows = stmt.query_map([], map_category)?;
    let mut result = Vec::new();
    for row in rows {
        result.push(row?);
    }
    Ok(result)
}

pub fn find_category(conn: &Connection, id: i64) -> Result<Option<CategoryDto>, AppError> {
    Ok(conn
        .query_row(&format!("{CATEGORY_SELECT} WHERE c.id = ?1 LIMIT 1"), [id], map_category)
        .optional()?)
}

pub fn find_category_by_name(conn: &Connection, name: &str) -> Result<Option<CategoryDto>, AppError> {
    Ok(conn
        .query_row(&format!("{CATEGORY_SELECT} WHERE c.name = ?1 LIMIT 1"), [name], map_category)
        .optional()?)
}

/// 按界面提交的分类名解析或幂等创建自定义分类（用于 QQ 同步 / 重分拣）。
/// 名称校验与新建分类接口保持一致；已存在同名分类（包括系统分类）时直接复用，不改名或图标。
pub fn ensure_category_by_name(conn: &Connection, raw_name: &str, raw_icon: &str) -> Result<i64, AppError> {
    let name = raw_name.trim();
    if name.is_empty() {
        return Err(AppError::coded("invalid_name", "目标分类名称不能为空"));
    }
    if name.chars().count() > 60 {
        return Err(AppError::coded("invalid_name", "分类名称不能超过 60 个字符"));
    }
    if let Some(existing) = find_category_by_name(conn, name)? {
        return Ok(existing.id);
    }
    let icon = raw_icon.trim();
    let icon = if icon.is_empty() { "folder" } else { icon };
    let sort_order: i64 = conn.query_row("SELECT COALESCE(MAX(sort_order), 0) + 1 FROM categories", [], |row| row.get(0))?;
    conn.execute(
        "INSERT INTO categories (name, icon, sort_order, is_system, created_at) VALUES (?1, ?2, ?3, 0, ?4)",
        params![name, icon, sort_order, now_millis()],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn upsert_category(conn: &Connection, input: &UpsertCategoryInput, now: i64) -> Result<CategoryDto, AppError> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(AppError::coded("invalid_name", "分类名称不能为空"));
    }
    if name.chars().count() > 60 {
        return Err(AppError::coded("invalid_name", "分类名称不能超过 60 个字符"));
    }
    if let Some(existing) = find_category_by_name(conn, name)? {
        if input.id != Some(existing.id) {
            return Err(AppError::coded("category_exists", format!("分类「{name}」已存在")));
        }
    }
    match input.id {
        Some(id) => {
            let current = find_category(conn, id)?
                .ok_or_else(|| AppError::coded("category_not_found", "分类不存在或已被删除"))?;
            // v7 起不存在任何受保护的分类：包括历史 id=1 在内，一律可以像普通分类一样改名、换图标。
            // 归属始终以 id 为准，不依赖分类名称。
            let icon = input.icon.as_deref().map(str::trim).unwrap_or(&current.icon);
            conn.execute("UPDATE categories SET name = ?1, icon = ?2 WHERE id = ?3", params![name, icon, id])?;
            find_category(conn, id)?.ok_or_else(|| AppError::internal("更新分类后无法读回"))
        }
        None => {
            let sort_order: i64 = conn.query_row("SELECT COALESCE(MAX(sort_order), 0) + 1 FROM categories", [], |row| row.get(0))?;
            let icon = input.icon.as_deref().unwrap_or("").trim();
            conn.execute(
                "INSERT INTO categories (name, icon, sort_order, is_system, created_at) VALUES (?1, ?2, ?3, 0, ?4)",
                params![name, icon, sort_order, now],
            )?;
            find_category(conn, conn.last_insert_rowid())?.ok_or_else(|| AppError::internal("新增分类后无法读回"))
        }
    }
}

/// 重设分类展示顺序：必须提交当前全部分类 ID 的一个排列，避免并发新增/删除时漏项。
pub fn reorder_categories(conn: &Connection, ids: &[i64]) -> Result<Vec<CategoryDto>, AppError> {
    let tx = conn.unchecked_transaction()?;
    let mut existing: Vec<i64> = tx.prepare("SELECT id FROM categories")?.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut submitted = ids.to_vec();
    existing.sort_unstable();
    submitted.sort_unstable();
    submitted.dedup();
    if submitted.len() != ids.len() || submitted != existing {
        return Err(AppError::coded("invalid_category_order", "分类列表已变化，请刷新后重试排序"));
    }
    for (index, id) in ids.iter().enumerate() {
        tx.execute("UPDATE categories SET sort_order = ?1 WHERE id = ?2", params![index as i64, id])?;
    }
    tx.commit()?;
    list_categories(conn)
}

/// v7 删除分类时非空分类的去向（旧客户端不传时按 uncategorize 处理，保留表情）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteCategoryMode {
    /// 迁移到另一个指定分类（保留原分类之外的全部归属；已在新分类中的去重不重复计数）。
    Migrate,
    /// 仅取消本分类归属，表情保留在主库，仍可在全部/最近/常用/收藏/回收站中访问。
    Uncategorize,
    /// 把仍在本分类中的未删除表情移入回收站，再删除分类。
    Trash,
}

impl DeleteCategoryMode {
    pub fn parse(raw: Option<&str>) -> Result<Self, AppError> {
        match raw.map(str::trim).unwrap_or("uncategorize") {
            "" | "uncategorize" | "cancel" => Ok(Self::Uncategorize),
            "migrate" | "move" | "transfer" => Ok(Self::Migrate),
            "trash" | "recycle" => Ok(Self::Trash),
            _ => Err(AppError::coded("invalid_delete_mode", "不支持的分类删除方式")),
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Migrate => "migrate",
            Self::Uncategorize => "uncategorize",
            Self::Trash => "trash",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteCategoryResult {
    pub mode: String,
    /// 受本次删除影响的表情数量（迁移：新增到目标分类的张数；取消分类/移入回收站：原属于该分类的张数）。
    pub affected_stickers: usize,
    /// 迁移成功（新加入目标分类）的张数；其它模式为 0。
    pub moved_stickers: usize,
    /// 本次被移入回收站的张数（Trash 模式下原本未在回收站的张数）。
    pub trashed_stickers: usize,
}

/// v7：删除任意分类（无锁定项、不存在兜底分类）。非空分类的去向由调用方明确选择：
/// - migrate：把成员加入目标分类并保留其原有的其它分类归属，绝不静默覆盖；
/// - uncategorize：只移除本分类归属（表情留在主库，无分类时可在「全部 → 仅看无分类」找回）；
/// - trash：成员移入回收站后删除本分类。
/// 所有模式都会解绑 sync_sources 中的目标分类引用；名称可编辑、is_system 不再是业务判断依据。
pub fn delete_category(
    conn: &Connection,
    id: i64,
    mode: DeleteCategoryMode,
    target_category_id: Option<i64>,
    now: i64,
) -> Result<DeleteCategoryResult, AppError> {
    if find_category(conn, id)?.is_none() {
        return Err(AppError::coded("category_not_found", "分类不存在或已被删除"));
    }
    let tx = conn.unchecked_transaction()?;
    let member_count: usize = tx.query_row("SELECT COUNT(*) FROM sticker_categories WHERE category_id = ?1", [id], |row| row.get::<_, i64>(0))? as usize;
    let mut moved = 0usize;
    let mut trashed = 0usize;
    match mode {
        DeleteCategoryMode::Migrate => {
            let target = target_category_id.ok_or_else(|| AppError::coded("target_category_required", "请选择要迁移到的目标分类"))?;
            if target == id {
                return Err(AppError::coded("invalid_target_category", "不能把表情迁移到正在删除的分类"));
            }
            if find_category(&tx, target)?.is_none() {
                return Err(AppError::coded("category_not_found", "目标分类不存在或已被删除，请重新选择"));
            }
            moved = tx.execute(
                "INSERT OR IGNORE INTO sticker_categories (sticker_id, category_id, created_at) SELECT sticker_id, ?1, ?2 FROM sticker_categories WHERE category_id = ?3",
                params![target, now, id],
            )?;
            tx.execute("UPDATE stickers SET updated_at = ?1 WHERE id IN (SELECT sticker_id FROM sticker_categories WHERE category_id = ?2)", params![now, id])?;
        }
        DeleteCategoryMode::Uncategorize => {}
        DeleteCategoryMode::Trash => {
            trashed = tx.execute(
                "UPDATE stickers SET is_trashed = 1, updated_at = ?1 WHERE is_trashed = 0 AND id IN (SELECT sticker_id FROM sticker_categories WHERE category_id = ?2)",
                params![now, id],
            )?;
            tx.execute("UPDATE stickers SET updated_at = ?1 WHERE id IN (SELECT sticker_id FROM sticker_categories WHERE category_id = ?2)", params![now, id])?;
        }
    }
    // 显式解绑来源与清空关联行，不依赖连接是否开启外键级联。
    tx.execute("UPDATE sync_sources SET target_category_id = NULL WHERE target_category_id = ?1", [id])?;
    tx.execute("DELETE FROM sticker_categories WHERE category_id = ?1", [id])?;
    tx.execute("DELETE FROM categories WHERE id = ?1", [id])?;
    tx.commit()?;
    Ok(DeleteCategoryResult {
        mode: mode.as_str().to_string(),
        affected_stickers: if mode == DeleteCategoryMode::Migrate { moved } else { member_count },
        moved_stickers: moved,
        trashed_stickers: trashed,
    })
}

/// 为表情追加一个分类归属（幂等：已属于该分类时返回 false），不影响其它分类归属。
/// 只接受真实存在的分类；用于同步重复项归类、重分拣与淘金池 ⭐。
pub fn add_sticker_category(conn: &Connection, sticker_id: i64, category_id: i64, now: i64) -> Result<bool, AppError> {
    if find_category(conn, category_id)?.is_none() {
        return Err(AppError::coded("category_not_found", "目标分类不存在或已被删除"));
    }
    let changed = conn.execute(
        "INSERT OR IGNORE INTO sticker_categories (sticker_id, category_id, created_at) SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM stickers WHERE id = ?1)",
        params![sticker_id, category_id, now],
    )?;
    if changed > 0 {
        conn.execute("UPDATE stickers SET updated_at = ?1 WHERE id = ?2", params![now, sticker_id])?;
    }
    Ok(changed > 0)
}

/// 从指定分类移出表情（其它分类归属保持不变），返回是否实际移除了一行关联。
pub fn remove_sticker_category(conn: &Connection, sticker_id: i64, category_id: i64, now: i64) -> Result<bool, AppError> {
    let changed = conn.execute("DELETE FROM sticker_categories WHERE sticker_id = ?1 AND category_id = ?2", params![sticker_id, category_id])?;
    if changed > 0 {
        conn.execute("UPDATE stickers SET updated_at = ?1 WHERE id = ?2", params![now, sticker_id])?;
    }
    Ok(changed > 0)
}

/// 返回表情当前所属的全部分类 id（按分类排序）。
pub fn sticker_category_ids(conn: &Connection, sticker_id: i64) -> Result<Vec<i64>, AppError> {
    let mut stmt = conn.prepare("SELECT sc.category_id FROM sticker_categories sc JOIN categories c ON c.id = sc.category_id WHERE sc.sticker_id = ?1 ORDER BY c.sort_order ASC, c.id ASC")?;
    let rows = stmt.query_map([sticker_id], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<Vec<i64>>>()?)
}

/// 整体替换表情的分类集合（用于编辑单个表情）；会校验每个目标分类都存在。
pub fn replace_sticker_categories(conn: &Connection, sticker_id: i64, category_ids: &[i64], now: i64) -> Result<(), AppError> {
    let ids = unique_ids(category_ids);
    for id in &ids {
        if find_category(conn, *id)?.is_none() {
            return Err(AppError::coded("category_not_found", "目标分类不存在或已被删除"));
        }
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM sticker_categories WHERE sticker_id = ?1", [sticker_id])?;
    for id in ids {
        tx.execute("INSERT OR IGNORE INTO sticker_categories (sticker_id, category_id, created_at) VALUES (?1, ?2, ?3)", params![sticker_id, id, now])?;
    }
    tx.commit()?;
    Ok(())
}

// ============================== 标签 ==============================

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertTagInput {
    pub id: Option<i64>,
    pub name: String,
    pub color: Option<String>,
}

pub fn list_tags(conn: &Connection) -> Result<Vec<TagDto>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.name, COALESCE(t.color, ''), \
         (SELECT COUNT(*) FROM sticker_tags st JOIN stickers s ON s.id = st.sticker_id WHERE st.tag_id = t.id AND s.is_trashed = 0), t.sort_order \
         FROM tags t ORDER BY t.sort_order ASC, t.name COLLATE NOCASE ASC, t.id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(TagDto { id: row.get(0)?, name: row.get(1)?, color: row.get(2)?, count: row.get(3)?, sort_order: row.get(4)? })
    })?;
    let mut result = Vec::new();
    for row in rows {
        result.push(row?);
    }
    Ok(result)
}

pub fn upsert_tag(conn: &Connection, input: &UpsertTagInput) -> Result<TagDto, AppError> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(AppError::coded("invalid_name", "标签名称不能为空"));
    }
    if name.chars().count() > 40 {
        return Err(AppError::coded("invalid_name", "标签名称不能超过 40 个字符"));
    }
    let duplicate: Option<i64> = conn.query_row("SELECT id FROM tags WHERE name = ?1 LIMIT 1", [name], |row| row.get(0)).optional()?;
    if let Some(duplicate) = duplicate {
        if input.id != Some(duplicate) {
            return Err(AppError::coded("tag_exists", format!("标签「{name}」已存在")));
        }
    }
    match input.id {
        Some(id) => {
            let current: Option<String> = conn.query_row("SELECT COALESCE(color, '') FROM tags WHERE id = ?1", [id], |row| row.get(0)).optional()?;
            let Some(current_color) = current else {
                return Err(AppError::coded("tag_not_found", "标签不存在或已被删除"));
            };
            let color = input.color.as_deref().map(str::trim).unwrap_or(current_color.as_str());
            conn.execute("UPDATE tags SET name = ?1, color = ?2 WHERE id = ?3", params![name, color, id])?;
        }
        None => {
            let color = input.color.as_deref().unwrap_or("#6366f1").trim();
            let sort_order: i64 = conn.query_row("SELECT COALESCE(MAX(sort_order), -1) + 1 FROM tags", [], |row| row.get(0))?;
            conn.execute("INSERT INTO tags (name, color, sort_order) VALUES (?1, ?2, ?3)", params![name, color, sort_order])?;
        }
    }
    let id = input.id.unwrap_or_else(|| conn.last_insert_rowid());
    let tag = list_tags(conn)?.into_iter().find(|tag| tag.id == id);
    tag.ok_or_else(|| AppError::internal("更新标签后无法读回"))
}

/// 重设标签展示顺序：必须提交当前全部标签 ID 的一个排列，避免并发新增/删除时漏项或错位。
pub fn reorder_tags(conn: &Connection, ids: &[i64]) -> Result<Vec<TagDto>, AppError> {
    let tx = conn.unchecked_transaction()?;
    let mut existing: Vec<i64> = tx.prepare("SELECT id FROM tags")?.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut submitted = ids.to_vec();
    existing.sort_unstable();
    submitted.sort_unstable();
    submitted.dedup();
    if submitted.len() != ids.len() || submitted != existing {
        return Err(AppError::coded("invalid_tag_order", "标签列表已变化，请刷新后重试排序"));
    }
    for (index, id) in ids.iter().enumerate() {
        tx.execute("UPDATE tags SET sort_order = ?1 WHERE id = ?2", params![index as i64, id])?;
    }
    tx.commit()?;
    list_tags(conn)
}

pub fn delete_tag(conn: &Connection, id: i64) -> Result<usize, AppError> {
    Ok(conn.execute("DELETE FROM tags WHERE id = ?1", [id])?)
}

// ============================== 表情编辑 / 批量 / 回收站 ==============================

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStickerInput {
    pub id: i64,
    pub name: Option<String>,
    pub aliases: Option<String>,
    /// v7：编辑表情时整体替换其分类集合（空数组 = 取消全部分类，进入无分类状态）；None = 不修改归属。
    pub category_ids: Option<Vec<i64>>,
    pub tag_ids: Option<Vec<i64>>,
    pub is_pinned: Option<bool>,
    pub is_favorite: Option<bool>,
}

pub fn get_sticker_detail(conn: &Connection, id: i64) -> Result<StickerDto, AppError> {
    find_by_id(conn, id)?.ok_or_else(|| AppError::coded("sticker_not_found", "表情不存在或已被彻底删除"))
}

pub fn update_sticker(conn: &Connection, input: &UpdateStickerInput, now: i64) -> Result<StickerDto, AppError> {
    let tx = conn.unchecked_transaction()?;
    let current = find_by_id(&tx, input.id)?
        .ok_or_else(|| AppError::coded("sticker_not_found", "表情不存在或已被彻底删除"))?;
    let name = input.name.as_deref().map(str::trim).unwrap_or(current.name.as_str()).to_string();
    let aliases = input.aliases.as_deref().map(normalize_aliases).unwrap_or_else(|| current.aliases.clone());
    let (pinyin_full, pinyin_abbr) = compute_sticker_pinyin(&name, &aliases);
    let new_category_ids: Option<Vec<i64>> = match &input.category_ids {
        Some(ids) => {
            let ids = unique_ids(ids);
            for id in &ids {
                if find_category(&tx, *id)?.is_none() {
                    return Err(AppError::coded("category_not_found", "目标分类不存在或已被删除"));
                }
            }
            Some(ids)
        }
        None => None,
    };
    let is_pinned = input.is_pinned.unwrap_or(current.is_pinned);
    let is_favorite = input.is_favorite.unwrap_or(current.is_favorite);
    tx.execute(
        "UPDATE stickers SET name = ?1, aliases = ?2, pinyin_full = ?3, pinyin_abbr = ?4, is_pinned = ?5, is_favorite = ?6, updated_at = ?7 WHERE id = ?8",
        params![name, aliases, pinyin_full, pinyin_abbr, i64::from(is_pinned), i64::from(is_favorite), now, input.id],
    )?;
    if let Some(ids) = new_category_ids {
        tx.execute("DELETE FROM sticker_categories WHERE sticker_id = ?1", [input.id])?;
        for id in ids {
            tx.execute("INSERT OR IGNORE INTO sticker_categories (sticker_id, category_id, created_at) VALUES (?1, ?2, ?3)", params![input.id, id, now])?;
        }
    }
    if let Some(tag_ids) = &input.tag_ids {
        tx.execute("DELETE FROM sticker_tags WHERE sticker_id = ?1", [input.id])?;
        for tag_id in tag_ids {
            tx.execute(
                "INSERT OR IGNORE INTO sticker_tags (sticker_id, tag_id) SELECT ?1, id FROM tags WHERE id = ?2",
                params![input.id, tag_id],
            )?;
        }
    }
    tx.commit()?;
    get_sticker_detail(conn, input.id)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchUpdateInput {
    pub ids: Vec<i64>,
    /// v7：批量「加入所选分类」——追加归属，不覆盖表情已有的其它分类；None/空数组表示不改分类。
    pub category_ids: Option<Vec<i64>>,
    pub add_tag_ids: Option<Vec<i64>>,
    pub remove_tag_ids: Option<Vec<i64>>,
    pub move_to_trash: Option<bool>,
}

fn unique_ids(ids: &[i64]) -> Vec<i64> {
    let mut result = Vec::new();
    for id in ids {
        if !result.contains(id) {
            result.push(*id);
        }
    }
    result
}

pub fn batch_update_stickers(conn: &Connection, input: &BatchUpdateInput, now: i64) -> Result<usize, AppError> {
    let ids = unique_ids(&input.ids);
    if ids.is_empty() {
        return Ok(0);
    }
    let add_categories: Vec<i64> = match &input.category_ids {
        Some(ids) => {
            let ids = unique_ids(ids);
            for category_id in &ids {
                if find_category(conn, *category_id)?.is_none() {
                    return Err(AppError::coded("category_not_found", "目标分类不存在或已被删除"));
                }
            }
            ids
        }
        None => Vec::new(),
    };
    let tx = conn.unchecked_transaction()?;
    let mut changed = 0usize;
    for id in ids {
        let exists: Option<i64> = tx.query_row("SELECT id FROM stickers WHERE id = ?1", [id], |row| row.get(0)).optional()?;
        if exists.is_none() {
            continue;
        }
        changed += 1;
        for category_id in &add_categories {
            // 追加式归类：同一张图可同时属于多个分类，互不顶掉。
            tx.execute("INSERT OR IGNORE INTO sticker_categories (sticker_id, category_id, created_at) VALUES (?1, ?2, ?3)", params![id, category_id, now])?;
        }
        if !add_categories.is_empty() {
            tx.execute("UPDATE stickers SET updated_at = ?1 WHERE id = ?2", params![now, id])?;
        }
        if let Some(add_tags) = &input.add_tag_ids {
            for tag_id in unique_ids(add_tags) {
                tx.execute("INSERT OR IGNORE INTO sticker_tags (sticker_id, tag_id) SELECT ?1, id FROM tags WHERE id = ?2", params![id, tag_id])?;
            }
        }
        if let Some(remove_tags) = &input.remove_tag_ids {
            for tag_id in unique_ids(remove_tags) {
                tx.execute("DELETE FROM sticker_tags WHERE sticker_id = ?1 AND tag_id = ?2", params![id, tag_id])?;
            }
        }
        if input.move_to_trash == Some(true) {
            tx.execute("UPDATE stickers SET is_trashed = 1, updated_at = ?1 WHERE id = ?2", params![now, id])?;
        }
    }
    tx.commit()?;
    Ok(changed)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteStickersResult {
    pub deleted: usize,
    pub errors: Vec<ImportFileError>,
}

fn remove_relative_file(data_root: &Path, relative: &str) -> Result<(), String> {
    if relative.trim().is_empty() {
        return Ok(());
    }
    let rel = Path::new(relative);
    if rel.is_absolute() || rel.components().any(|component| !matches!(component, Component::Normal(_))) {
        return Err("数据库中的相对路径不安全，已拒绝删除".to_string());
    }
    let absolute = data_root.join(rel);
    match fs::remove_file(&absolute) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("{}：{err}", absolute.display())),
    }
}

/// soft delete 只改数据库；permanent 先删原图与缩略图（不存在视为已删除），文件删除失败则保留 DB 记录供重试。
pub fn delete_stickers(conn: &Connection, data_root: &Path, ids: &[i64], permanent: bool, now: i64) -> Result<DeleteStickersResult, AppError> {
    let ids = unique_ids(ids);
    if !permanent {
        let mut deleted = 0;
        for id in ids {
            deleted += conn.execute("UPDATE stickers SET is_trashed = 1, updated_at = ?1 WHERE id = ?2 AND is_trashed = 0", params![now, id])?;
        }
        return Ok(DeleteStickersResult { deleted, errors: Vec::new() });
    }
    let mut result = DeleteStickersResult { deleted: 0, errors: Vec::new() };
    for id in ids {
        let Some(sticker) = find_by_id_raw(conn, id)? else { continue; };
        let mut failed = false;
        for relative in [sticker.file_path.as_str(), sticker.thumb_path.as_str()] {
            if let Err(message) = remove_relative_file(data_root, relative) {
                failed = true;
                result.errors.push(ImportFileError {
                    path: data_root.join(relative).to_string_lossy().into_owned(),
                    code: "delete_failed".to_string(),
                    message,
                });
            }
        }
        if failed {
            continue;
        }
        conn.execute("DELETE FROM stickers WHERE id = ?1", [id])?;
        result.deleted += 1;
    }
    Ok(result)
}

pub fn restore_stickers(conn: &Connection, ids: &[i64], now: i64) -> Result<usize, AppError> {
    let mut restored = 0;
    for id in unique_ids(ids) {
        restored += conn.execute("UPDATE stickers SET is_trashed = 0, updated_at = ?1 WHERE id = ?2 AND is_trashed = 1", params![now, id])?;
    }
    Ok(restored)
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use tempfile::tempdir;

    fn open_test_db() -> (tempfile::TempDir, Connection) {
        let dir = tempdir().expect("tempdir");
        let conn = db::open(&dir.path().join("library.db")).expect("open db");
        (dir, conn)
    }

    fn insert_test_sticker(conn: &Connection, sha: &str) -> i64 {
        conn.execute(
            "INSERT INTO stickers(sha256, file_path, format, use_count, is_trashed, created_at, updated_at) VALUES (?1, 'library/test.gif', 'gif', 0, 0, 100, 100)",
            params![sha],
        ).expect("insert sticker");
        conn.last_insert_rowid()
    }

    fn filter(view: &str) -> SearchFilter {
        SearchFilter { query: None, smart_view: Some(view.to_string()), category_id: None, uncategorized_only: false, tag_ids: vec![], animated_only: false, format: None, sort: None, limit: 50, offset: 0 }
    }

    fn ids(result: &SearchResult) -> Vec<i64> {
        result.items.iter().map(|s| s.id).collect()
    }

    fn read_usage(conn: &Connection, id: i64) -> (i64, Option<i64>, i64, i64) {
        conn.query_row("SELECT use_count, last_used_at, updated_at, is_trashed FROM stickers WHERE id = ?1", [id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))).expect("read usage")
    }

    #[test]
    fn record_sticker_use_increments_count_and_updates_timestamps() {
        let (_dir, conn) = open_test_db();
        let id = insert_test_sticker(&conn, "sha-use-1");
        assert_eq!(read_usage(&conn, id), (0, None, 100, 0));
        assert!(record_sticker_use(&conn, id, 5_000).unwrap());
        assert_eq!(read_usage(&conn, id), (1, Some(5_000), 5_000, 0));
        assert!(record_sticker_use(&conn, id, 6_000).unwrap());
        assert_eq!(read_usage(&conn, id), (2, Some(6_000), 6_000, 0));
    }

    #[test]
    fn record_sticker_use_ignores_trashed_and_missing_stickers() {
        let (_dir, conn) = open_test_db();
        let id = insert_test_sticker(&conn, "sha-use-trashed");
        conn.execute("UPDATE stickers SET is_trashed = 1, use_count = 7, last_used_at = 777 WHERE id = ?1", [id]).unwrap();
        assert!(!record_sticker_use(&conn, id, 9_000).unwrap());
        assert_eq!(read_usage(&conn, id), (7, Some(777), 100, 1));
        assert!(!record_sticker_use(&conn, 999_999, 9_000).unwrap());
    }

    #[test]
    fn fresh_library_has_no_builtin_categories_and_reapply_is_idempotent() {
        let (dir, conn) = open_test_db();
        assert!(list_categories(&conn).unwrap().is_empty(), "不再内置「未分类」或任何锁定分类");
        assert!(conn.prepare("SELECT category_id FROM stickers").is_err(), "旧单分类列确实已移除");
        let custom = ensure_category_by_name(&conn, "我的旧收藏", "heart").unwrap();
        assert_ne!(custom, 1, "旧的内置未分类 ID=1 已不存在，不会复活");
        let id = insert_test_sticker(&conn, "preserved-across-reapply");
        assert!(add_sticker_category(&conn, id, custom, 10).unwrap());
        crate::db::migrations::apply(&conn).unwrap();
        crate::db::migrations::apply(&conn).unwrap();
        assert_eq!(conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), crate::db::migrations::SCHEMA_VERSION);
        assert_eq!(conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), crate::db::migrations::SCHEMA_VERSION);
        let cats = list_categories(&conn).unwrap();
        assert_eq!(cats.iter().map(|c| c.id).collect::<Vec<_>>(), vec![custom]);
        assert_eq!(cats[0].name, "我的旧收藏");
        assert_eq!(cats[0].count, 1);
        let dto = find_by_id(&conn, id).unwrap().unwrap();
        assert_eq!(dto.category_id, Some(custom));
        assert_eq!(dto.category_ids, vec![custom]);
        assert_eq!(dto.category_name, "我的旧收藏");
        assert!(dto.name.is_empty(), "其他字段也不应被迁移重写");
        drop(conn);
        let reopened = crate::db::open(&dir.path().join("library.db")).unwrap();
        assert_eq!(list_categories(&reopened).unwrap().len(), 1);
        assert_eq!(find_by_id(&reopened, id).unwrap().unwrap().category_ids, vec![custom]);
    }

    #[test]
    fn uncategorized_stickers_work_in_every_smart_view_and_category_filter() {
        let (dir, conn) = open_test_db();
        // 历史残留的无分类表情（旧 NULL / 旧未分类）在 v7 下没有任何关联行。
        let old = insert_test_sticker(&conn, "legacy-null");
        let fresh = insert_test_sticker(&conn, "new-null");
        let dto = find_by_id(&conn, old).unwrap().unwrap();
        assert_eq!(dto.category_id, None);
        assert_eq!(dto.category_name, "无分类");
        assert!(dto.category_ids.is_empty());
        assert!(dto.category_names.is_empty());
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM sticker_categories", [], |r| r.get::<_, i64>(0)).unwrap(), 0);

        // 收藏 + 使用过：全部 / 最近 / 常用 / 收藏 四个智能视图都正常出现。
        let fav = update_sticker(&conn, &UpdateStickerInput { id: old, name: None, aliases: None, category_ids: None, tag_ids: None, is_pinned: None, is_favorite: Some(true) }, 200).unwrap();
        assert!(fav.is_favorite);
        assert_eq!(fav.category_id, None, "收藏不会把无分类表情硬塞进任何分类");
        assert_eq!(find_by_id(&conn, fresh).unwrap().unwrap().is_favorite, false);
        assert!(record_sticker_use(&conn, fresh, 300).unwrap());
        assert!(record_sticker_use(&conn, old, 301).unwrap());
        for view in ["all", "recent", "frequent", "favorite"] {
            let mut f = filter(view);
            f.uncategorized_only = true;
            let res = search(&conn, &f, dir.path()).unwrap();
            let mut got = ids(&res);
            got.sort();
            let mut want = if view == "favorite" { vec![old] } else { vec![old, fresh] };
            want.sort();
            assert_eq!(got, want, "无分类表情应出现在 {view} 视图（仅看无分类筛选下）");
            let unfiltered = search(&conn, &filter(view), dir.path()).unwrap();
            assert!(unfiltered.total >= if view == "favorite" { 1 } else { 2 }, "取消筛选后也可见: {view}");
        }
        // 「最近」按最近使用时间排序，刚用过的 old 在前。
        let mut recent = filter("recent");
        recent.uncategorized_only = true;
        assert_eq!(ids(&search(&conn, &recent, dir.path()).unwrap()), vec![old, fresh]);
        // 搜索（名称/别名/拼音）同样覆盖无分类表情。
        update_sticker(&conn, &UpdateStickerInput { id: fresh, name: Some("无家可归的猫".into()), aliases: Some("maomao".into()), category_ids: None, tag_ids: None, is_pinned: None, is_favorite: None }, 302).unwrap();
        let mut q = filter("all");
        q.query = Some("maomao".into());
        assert_eq!(ids(&search(&conn, &q, dir.path()).unwrap()), vec![fresh]);
        q.query = Some("猫".into());
        assert_eq!(ids(&search(&conn, &q, dir.path()).unwrap()), vec![fresh]);

        // 一旦归属某个分类：按分类筛选只返回成员；「仅看无分类」不再包含它。
        let custom = upsert_category(&conn, &UpsertCategoryInput { id: None, name: "我的表情".into(), icon: None }, 1).unwrap();
        assert!(add_sticker_category(&conn, fresh, custom.id, 400).unwrap());
        assert!(!add_sticker_category(&conn, fresh, custom.id, 401).unwrap(), "重复加入同一分类幂等");
        let mut by_cat = filter("all");
        by_cat.category_id = Some(custom.id);
        assert_eq!(ids(&search(&conn, &by_cat, dir.path()).unwrap()), vec![fresh]);
        let mut only_uncat = filter("all");
        only_uncat.uncategorized_only = true;
        assert_eq!(ids(&search(&conn, &only_uncat, dir.path()).unwrap()), vec![old]);
        assert_eq!(custom.count, 0, "upsert 返回的是加入归属之前的快照");
        assert_eq!(find_category(&conn, custom.id).unwrap().unwrap().count, 1);
        assert_eq!(list_categories(&conn).unwrap()[0].count, 1);
        // 按分类名称也能搜到其中表情
        let mut by_cat_name = filter("all");
        by_cat_name.query = Some("我的表情".into());
        assert_eq!(ids(&search(&conn, &by_cat_name, dir.path()).unwrap()), vec![fresh]);
    }

    #[test]
    fn sticker_can_belong_to_multiple_categories_and_toggling_one_keeps_the_others() {
        let (_dir, conn) = open_test_db();
        let id = insert_test_sticker(&conn, "multi-member");
        let a = upsert_category(&conn, &UpsertCategoryInput { id: None, name: "⭐QQ商城表情".into(), icon: Some("star".into()) }, 1).unwrap();
        let b = upsert_category(&conn, &UpsertCategoryInput { id: None, name: "❤️QQ个人收藏".into(), icon: Some("heart".into()) }, 2).unwrap();
        let c = upsert_category(&conn, &UpsertCategoryInput { id: None, name: "宠物".into(), icon: None }, 3).unwrap();
        assert!(add_sticker_category(&conn, id, a.id, 10).unwrap());
        assert!(add_sticker_category(&conn, id, b.id, 11).unwrap());
        assert!(add_sticker_category(&conn, id, c.id, 12).unwrap());
        let dto = find_by_id(&conn, id).unwrap().unwrap();
        assert_eq!(dto.category_ids, vec![a.id, b.id, c.id]);
        assert_eq!(dto.category_names, vec!["⭐QQ商城表情".to_string(), "❤️QQ个人收藏".to_string(), "宠物".to_string()]);
        assert_eq!(dto.category_id, Some(a.id), "兼容字段取排序最靠前的分类");
        assert_eq!(dto.category_name, "⭐QQ商城表情");
        assert!(!dto.is_favorite, "加入名字带 ❤️ 的分类不会变成收藏");
        for cat in [&a, &b, &c] {
            let mut f = filter("all");
            f.category_id = Some(cat.id);
            assert_eq!(ids(&search(&conn, &f, std::path::Path::new(".")).unwrap()), vec![id]);
        }
        // 从中间的分类移出：其它分类原样保留，绝不会被“搬家”覆盖。
        assert!(remove_sticker_category(&conn, id, b.id, 20).unwrap());
        assert!(!remove_sticker_category(&conn, id, b.id, 21).unwrap());
        let dto = find_by_id(&conn, id).unwrap().unwrap();
        assert_eq!(dto.category_ids, vec![a.id, c.id]);
        assert_eq!(dto.category_names, vec!["⭐QQ商城表情".to_string(), "宠物".to_string()]);
        // 重新加入 b 仍可点亮
        assert!(add_sticker_category(&conn, id, b.id, 22).unwrap());
        assert_eq!(sticker_category_ids(&conn, id).unwrap(), vec![a.id, b.id, c.id]);
        // 不存在的分类 / 不存在的表情：报 category_not_found 或返回 false，不产生脏关联
        let missing_cat = add_sticker_category(&conn, id, 999_999, 23);
        assert_eq!(missing_cat.unwrap_err().code(), "category_not_found");
        assert!(!add_sticker_category(&conn, 999_999, a.id, 24).unwrap());
        assert_eq!(sticker_category_ids(&conn, id).unwrap(), vec![a.id, b.id, c.id]);
        // 相关计数实时正确
        let counts: Vec<(i64, i64)> = list_categories(&conn).unwrap().iter().map(|c| (c.id, c.count)).collect();
        assert_eq!(counts, vec![(a.id, 1), (b.id, 1), (c.id, 1)]);
    }

    #[test]
    fn update_sticker_replaces_whole_category_set_or_keeps_it_and_is_atomic() {
        let (_dir, conn) = open_test_db();
        let id = insert_test_sticker(&conn, "update-cats");
        let a = upsert_category(&conn, &UpsertCategoryInput { id: None, name: "甲类".into(), icon: None }, 1).unwrap();
        let b = upsert_category(&conn, &UpsertCategoryInput { id: None, name: "乙类".into(), icon: None }, 2).unwrap();
        let c = upsert_category(&conn, &UpsertCategoryInput { id: None, name: "丙类".into(), icon: None }, 3).unwrap();
        add_sticker_category(&conn, id, a.id, 10).unwrap();
        add_sticker_category(&conn, id, b.id, 11).unwrap();
        let input = |cats: Option<Vec<i64>>, name: Option<&str>| UpdateStickerInput { id, name: name.map(|s| s.to_string()), aliases: None, category_ids: cats, tag_ids: None, is_pinned: None, is_favorite: None };
        // None：保持原有多分类
        let kept = update_sticker(&conn, &input(None, Some("只改名")), 20).unwrap();
        assert_eq!(kept.category_ids, vec![a.id, b.id]);
        // Some：整体替换为新的集合（含多个分类、乱序去重）
        let replaced = update_sticker(&conn, &input(Some(vec![c.id, a.id, c.id]), None), 30).unwrap();
        assert_eq!(replaced.category_ids, vec![a.id, c.id]);
        assert_eq!(replaced.category_names, vec!["甲类".to_string(), "丙类".to_string()]);
        // Some(vec![])：清空为无分类，表情本身保留
        let cleared = update_sticker(&conn, &input(Some(vec![]), None), 40).unwrap();
        assert!(cleared.category_ids.is_empty());
        assert_eq!(cleared.category_id, None);
        assert_eq!(cleared.category_name, "无分类");
        assert!(find_by_id(&conn, id).unwrap().is_some());
        // 含不存在分类：整体回滚，原归属与名称不变
        add_sticker_category(&conn, id, b.id, 50).unwrap();
        let err = update_sticker(&conn, &input(Some(vec![a.id, 999_999]), Some("不应写入")), 60).unwrap_err();
        assert_eq!(err.code(), "category_not_found");
        let unchanged = find_by_id(&conn, id).unwrap().unwrap();
        assert_eq!(unchanged.name, "只改名");
        assert_eq!(unchanged.category_ids, vec![b.id]);
        assert_eq!(unchanged.updated_at, 50);
        // 批量“加入所选分类”是追加语义：互不顶掉
        let other = insert_test_sticker(&conn, "batch-cat");
        let batch = BatchUpdateInput { ids: vec![id, other], category_ids: Some(vec![a.id, c.id]), add_tag_ids: None, remove_tag_ids: None, move_to_trash: None };
        assert_eq!(batch_update_stickers(&conn, &batch, 70).unwrap(), 2);
        assert_eq!(find_by_id(&conn, id).unwrap().unwrap().category_ids, vec![a.id, b.id, c.id]);
        assert_eq!(find_by_id(&conn, other).unwrap().unwrap().category_ids, vec![a.id, c.id]);
        assert_eq!(list_categories(&conn).unwrap().iter().map(|c| (c.id, c.count)).collect::<Vec<_>>(), vec![(a.id, 2), (b.id, 1), (c.id, 2)]);
        let bad_batch = BatchUpdateInput { ids: vec![other], category_ids: Some(vec![777_777]), add_tag_ids: None, remove_tag_ids: None, move_to_trash: None };
        assert_eq!(batch_update_stickers(&conn, &bad_batch, 80).unwrap_err().code(), "category_not_found");
        assert_eq!(find_by_id(&conn, other).unwrap().unwrap().category_ids, vec![a.id, c.id]);
    }

    #[test]
    fn deleting_category_supports_migrate_uncategorize_and_trash_for_any_category() {
        let (_dir, conn) = open_test_db();
        let a = upsert_category(&conn, &UpsertCategoryInput { id: None, name: "待删分类".into(), icon: None }, 1).unwrap();
        let b = upsert_category(&conn, &UpsertCategoryInput { id: None, name: "目标分类".into(), icon: None }, 2).unwrap();
        let active_in_a = insert_test_sticker(&conn, "active-a");
        let both = insert_test_sticker(&conn, "both-a-b");
        let trashed_in_a = insert_test_sticker(&conn, "trashed-a");
        let active_in_b = insert_test_sticker(&conn, "active-b");
        for id in [active_in_a, both, trashed_in_a] { add_sticker_category(&conn, id, a.id, 10).unwrap(); }
        add_sticker_category(&conn, both, b.id, 10).unwrap();
        add_sticker_category(&conn, active_in_b, b.id, 10).unwrap();
        conn.execute("UPDATE stickers SET is_trashed=1, name='回收站里的' WHERE id=?1", [trashed_in_a]).unwrap();
        conn.execute("INSERT INTO sync_sources(name,source_type,path,target_category_id) VALUES('绑定源','qq_scan','C:/QQ/x',?1)", [a.id]).unwrap();
        conn.execute("UPDATE stickers SET is_favorite=1, use_count=9, aliases='keep alias' WHERE id=?1", [active_in_a]).unwrap();
        assert_eq!(find_category(&conn, a.id).unwrap().unwrap().count, 2, "计数不含回收站");

        // 参数校验：不存在的分类 / 未知方式 / 缺少目标 / 迁移到自己
        assert_eq!(delete_category(&conn, 999_999, DeleteCategoryMode::Uncategorize, None, 20).unwrap_err().code(), "category_not_found");
        assert_eq!(DeleteCategoryMode::parse(Some("explode")).unwrap_err().code(), "invalid_delete_mode");
        assert_eq!(delete_category(&conn, a.id, DeleteCategoryMode::Migrate, None, 20).unwrap_err().code(), "target_category_required");
        assert_eq!(delete_category(&conn, a.id, DeleteCategoryMode::Migrate, Some(a.id), 20).unwrap_err().code(), "invalid_target_category");
        assert_eq!(delete_category(&conn, a.id, DeleteCategoryMode::Migrate, Some(888_888), 20).unwrap_err().code(), "category_not_found");
        assert_eq!(find_category(&conn, a.id).unwrap().unwrap().count, 2, "失败的删除不能改动任何数据");
        // 解析兼容别名
        assert_eq!(DeleteCategoryMode::parse(None).unwrap().as_str(), "uncategorize");
        assert_eq!(DeleteCategoryMode::parse(Some("move")).unwrap().as_str(), "migrate");
        assert_eq!(DeleteCategoryMode::parse(Some("recycle")).unwrap().as_str(), "trash");

        // 1) 迁移到指定分类：三张（含回收站、已在目标分类的）都不丢；已在目标的 both 不产生重复、不重复计数；其他分类归属保留。
        let res = delete_category(&conn, a.id, DeleteCategoryMode::Migrate, Some(b.id), 100).unwrap();
        assert_eq!((res.mode.as_str(), res.moved_stickers, res.trashed_stickers), ("migrate", 2, 0));
        assert_eq!(res.affected_stickers, 2, "只有原本不在目标分类中的两张需要迁移");
        assert!(find_category(&conn, a.id).unwrap().is_none());
        assert_eq!(sticker_category_ids(&conn, active_in_a).unwrap(), vec![b.id]);
        assert_eq!(sticker_category_ids(&conn, both).unwrap(), vec![b.id]);
        assert_eq!(sticker_category_ids(&conn, trashed_in_a).unwrap(), vec![b.id]);
        assert_eq!(conn.query_row("SELECT is_trashed FROM stickers WHERE id=?1", [trashed_in_a], |r| r.get::<_, i64>(0)).unwrap(), 1, "迁移不改变回收站状态");
        let kept = find_by_id(&conn, active_in_a).unwrap().unwrap();
        assert!(kept.is_favorite);
        assert_eq!((kept.use_count, kept.aliases.as_str()), (9, "keep alias"));
        assert_eq!(conn.query_row("SELECT target_category_id FROM sync_sources WHERE name='绑定源'", [], |r| r.get::<_, Option<i64>>(0)).unwrap(), None);
        assert_eq!(find_category(&conn, b.id).unwrap().unwrap().count, 3);

        // 2) 取消分类：表情保留在主库，不进回收站，也不自动塞进别的分类
        let res = delete_category(&conn, b.id, DeleteCategoryMode::Uncategorize, None, 200).unwrap();
        assert_eq!((res.mode.as_str(), res.affected_stickers, res.trashed_stickers), ("uncategorize", 4, 0));
        assert!(list_categories(&conn).unwrap().is_empty(), "最后一个自定义分类也可以删除");
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM stickers", [], |r| r.get::<_, i64>(0)).unwrap(), 4);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM stickers WHERE is_trashed=0", [], |r| r.get::<_, i64>(0)).unwrap(), 3);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM sticker_categories", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        let dto = find_by_id(&conn, active_in_b).unwrap().unwrap();
        assert_eq!((dto.category_id, dto.category_name.as_str()), (None, "无分类"));
        assert_eq!(dto.category_ids.len(), 0);

        // 3) 移入回收站：只影响该分类下的成员，且分类本身被删除
        let x = upsert_category(&conn, &UpsertCategoryInput { id: None, name: "要回收的分类".into(), icon: None }, 300).unwrap();
        let y = upsert_category(&conn, &UpsertCategoryInput { id: None, name: "保留的分类".into(), icon: None }, 301).unwrap();
        let p = insert_test_sticker(&conn, "trash-mode-p");
        let q = insert_test_sticker(&conn, "trash-mode-q");
        add_sticker_category(&conn, p, x.id, 310).unwrap();
        add_sticker_category(&conn, q, x.id, 310).unwrap();
        add_sticker_category(&conn, q, y.id, 310).unwrap();
        let res = delete_category(&conn, x.id, DeleteCategoryMode::Trash, None, 320).unwrap();
        assert_eq!((res.mode.as_str(), res.trashed_stickers, res.affected_stickers), ("trash", 2, 2));
        assert!(find_category(&conn, x.id).unwrap().is_none());
        assert_eq!(conn.query_row("SELECT is_trashed FROM stickers WHERE id=?1", [p], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(conn.query_row("SELECT is_trashed FROM stickers WHERE id=?1", [q], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(sticker_category_ids(&conn, q).unwrap(), vec![y.id], "其他分类归属不受影响");
        assert_eq!(find_category(&conn, y.id).unwrap().unwrap().count, 0);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM stickers", [], |r| r.get::<_, i64>(0)).unwrap(), 6, "移入回收站不删除文件记录");
        assert_eq!(restore_stickers(&conn, &[p, q], 400).unwrap(), 2);
        // 删除最后剩下的分类 y（包含已恢复的 q）：仍允许，正常取消分类，表情留在主库。
        let res = delete_category(&conn, y.id, DeleteCategoryMode::Uncategorize, None, 500).unwrap();
        assert_eq!(res.affected_stickers, 1);
        assert_eq!(sticker_category_ids(&conn, q).unwrap(), Vec::<i64>::new());
        assert_eq!(find_by_id(&conn, q).unwrap().unwrap().category_name, "无分类");
        assert!(list_categories(&conn).unwrap().is_empty());
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM stickers WHERE is_trashed=0", [], |r| r.get::<_, i64>(0)).unwrap(), 5);
    }

    #[test]
    fn legacy_roaming_bucket_loses_protection_and_deletes_without_foreign_key_errors() {
        let (_dir, conn) = open_test_db();
        conn.execute("INSERT INTO categories(name,icon,sort_order,is_system,created_at) VALUES('QQ漫游表情包','cloud',1,1,42)", []).unwrap();
        let legacy = conn.last_insert_rowid();
        let sticker = insert_test_sticker(&conn, "legacy-roaming-owned");
        assert!(add_sticker_category(&conn, sticker, legacy, 10).unwrap());
        conn.execute("INSERT INTO sync_sources(name,source_type,path,target_category_id) VALUES('旧漫游','qq_scan','D:/QQ/legacy',?1)", [legacy]).unwrap();
        crate::db::migrations::apply(&conn).unwrap();
        let c = find_category(&conn, legacy).unwrap().unwrap();
        assert_eq!(c.name, "QQ漫游表情包");
        assert!(!c.is_system, "仍有关联数据的旧桶解除硬保护且不被删除");
        let edited = upsert_category(&conn, &UpsertCategoryInput { id: Some(legacy), name: "旧收藏手动整理".into(), icon: Some("heart".into()) }, 43).unwrap();
        assert_eq!(edited.name, "旧收藏手动整理");
        assert_eq!(edited.icon, "heart");
        let deleted = delete_category(&conn, legacy, DeleteCategoryMode::Uncategorize, None, 44).unwrap();
        assert_eq!((deleted.mode.as_str(), deleted.affected_stickers), ("uncategorize", 1));
        assert!(find_category(&conn, legacy).unwrap().is_none());
        let dto = find_by_id(&conn, sticker).unwrap().unwrap();
        assert_eq!((dto.category_id, dto.category_name.as_str()), (None, "无分类"));
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM stickers WHERE id=?1", [sticker], |r| r.get::<_, i64>(0)).unwrap(), 1);
        let target: Option<i64> = conn.query_row("SELECT target_category_id FROM sync_sources WHERE name='旧漫游'", [], |r| r.get(0)).unwrap();
        assert_eq!(target, None, "删除时显式解绑来源");
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }

    #[test]
    fn category_reorder_validates_full_permutation_without_any_locked_category() {
        let (_dir, conn) = open_test_db();
        let a = ensure_category_by_name(&conn, "甲", "folder").unwrap();
        let b = ensure_category_by_name(&conn, "乙", "heart").unwrap();
        let c = ensure_category_by_name(&conn, "丙", "star").unwrap();
        assert_eq!(list_categories(&conn).unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), vec![a, b, c]);
        let ordered = reorder_categories(&conn, &[c, a, b]).unwrap();
        assert_eq!(ordered.iter().map(|c| c.id).collect::<Vec<_>>(), vec![c, a, b]);
        assert_eq!(ordered.iter().map(|c| c.sort_order).collect::<Vec<_>>(), vec![0, 1, 2]);
        assert!(reorder_categories(&conn, &[c, a]).is_err());
        assert!(reorder_categories(&conn, &[c, c, a]).is_err());
        assert!(reorder_categories(&conn, &[c, a, b, 9999]).is_err());
        assert_eq!(list_categories(&conn).unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), vec![c, a, b], "无效排序不能部分写入");
        // 每一条分类都可以重命名
        let renamed = upsert_category(&conn, &UpsertCategoryInput { id: Some(c), name: "丙已改名".into(), icon: Some("image".into()) }, 5).unwrap();
        assert_eq!((renamed.id, renamed.name.as_str(), renamed.sort_order), (c, "丙已改名", 0));
    }

    #[test]
    fn pinyin_search_tags_and_soft_delete_restore() {
        let (dir, conn) = open_test_db();
        let id = insert_test_sticker(&conn, "pinyin-row");
        let other = insert_test_sticker(&conn, "other-row");
        let tag = upsert_tag(&conn, &UpsertTagInput { id: None, name: "开心".into(), color: None }).unwrap();
        let cat = ensure_category_by_name(&conn, "批量归档", "folder").unwrap();
        let edited = update_sticker(&conn, &UpdateStickerInput { id, name: Some("滑稽狗头".into()), aliases: Some("doge，搞笑".into()), category_ids: None, tag_ids: Some(vec![tag.id]), is_pinned: None, is_favorite: Some(true) }, 200).unwrap();
        assert!(edited.pinyin_full.contains("huaji"));
        assert!(edited.pinyin_abbr.contains("hj"));
        assert_eq!(edited.tags.len(), 1);
        let mut q = filter("all");
        q.query = Some("hj".into());
        assert_eq!(search(&conn, &q, dir.path()).unwrap().items[0].id, id);
        q.query = Some("gaoxiao".into());
        assert_eq!(search(&conn, &q, dir.path()).unwrap().total, 1);
        let mut tagged = filter("all");
        tagged.tag_ids = vec![tag.id];
        assert_eq!(search(&conn, &tagged, dir.path()).unwrap().total, 1);
        assert_eq!(search(&conn, &filter("favorite"), dir.path()).unwrap().total, 1);

        let soft = delete_stickers(&conn, dir.path(), &[id], false, 300).unwrap();
        assert_eq!(soft.deleted, 1);
        assert_eq!(search(&conn, &filter("all"), dir.path()).unwrap().total, 1);
        assert_eq!(search(&conn, &filter("trashed"), dir.path()).unwrap().total, 1);
        assert_eq!(restore_stickers(&conn, &[id], 400).unwrap(), 1);
        assert_eq!(restore_stickers(&conn, &[id], 500).unwrap(), 0);
        assert_eq!(batch_update_stickers(&conn, &BatchUpdateInput { ids: vec![id, other], category_ids: Some(vec![cat]), add_tag_ids: None, remove_tag_ids: None, move_to_trash: Some(true) }, 600).unwrap(), 2);
        assert_eq!(search(&conn, &filter("trashed"), dir.path()).unwrap().total, 2);
        assert_eq!(sticker_category_ids(&conn, id).unwrap(), vec![cat]);
        assert_eq!(sticker_category_ids(&conn, other).unwrap(), vec![cat]);
        assert_eq!(find_category(&conn, cat).unwrap().unwrap().count, 0, "回收站中的表情不计入分类数量，但归属仍保留，恢复后回到原分类");
        assert_eq!(restore_stickers(&conn, &[id, other], 700).unwrap(), 2);
        assert_eq!(find_category(&conn, cat).unwrap().unwrap().count, 2);
        assert_eq!(find_by_id(&conn, id).unwrap().unwrap().category_ids, vec![cat]);
    }

    #[test]
    fn backfill_and_permanent_delete_remove_files() {
        let (dir, conn) = open_test_db();
        let id = insert_test_sticker(&conn, "backfill");
        conn.execute("UPDATE stickers SET name = '猫猫', aliases = 'mao', pinyin_full = '', pinyin_abbr = '' WHERE id = ?1", [id]).unwrap();
        assert!(backfill_pinyin(&conn).unwrap() >= 1);
        let dto = find_by_id(&conn, id).unwrap().unwrap();
        assert_eq!(dto.pinyin_full, "maomaomao");
        assert_eq!(dto.pinyin_abbr, "mmmao");
        fs::create_dir_all(dir.path().join("library")).unwrap();
        fs::write(dir.path().join("library/test.gif"), b"x").unwrap();
        let deleted = delete_stickers(&conn, dir.path(), &[id], true, 700).unwrap();
        assert_eq!(deleted.deleted, 1);
        assert!(deleted.errors.is_empty());
        assert!(find_by_id(&conn, id).unwrap().is_none());
        assert!(!dir.path().join("library/test.gif").exists());
    }

    #[test]
    fn favorite_only_update_preserves_metadata_and_rejects_invalid_writes_atomically() {
        let (dir, conn) = open_test_db();
        let cat = ensure_category_by_name(&conn, "收藏测试分类", "heart").unwrap();
        let id = insert_test_sticker(&conn, "favorite-target");
        let untouched = insert_test_sticker(&conn, "favorite-neighbor");
        let tag = upsert_tag(&conn, &UpsertTagInput { id: None, name: "收藏测试".into(), color: Some("#ff0000".into()) }).unwrap();
        conn.execute("UPDATE stickers SET name='原名称', aliases='old alias', is_pinned=1, is_favorite=0, updated_at=111 WHERE id=?1", [id]).unwrap();
        assert!(add_sticker_category(&conn, id, cat, 112).unwrap());
        conn.execute("INSERT INTO sticker_tags(sticker_id, tag_id) VALUES(?1, ?2)", params![id, tag.id]).unwrap();
        let input = |favorite: Option<bool>| UpdateStickerInput { id, name: None, aliases: None, category_ids: None, tag_ids: None, is_pinned: None, is_favorite: favorite };
        let before = find_by_id(&conn, id).unwrap().unwrap();
        assert!(!before.is_favorite);
        assert!(search(&conn, &filter("favorite"), dir.path()).unwrap().items.is_empty());

        let starred = update_sticker(&conn, &input(Some(true)), 222).unwrap();
        assert!(starred.is_favorite);
        assert_eq!(starred.updated_at, 222);
        assert_eq!((starred.name.as_str(), starred.aliases.as_str()), ("原名称", "old alias"));
        assert_eq!(starred.category_id, Some(cat));
        assert_eq!(starred.category_ids, vec![cat]);
        assert_eq!(starred.category_name, "收藏测试分类");
        assert!(starred.is_pinned);
        assert_eq!(starred.tags.iter().map(|t| t.id).collect::<Vec<_>>(), vec![tag.id]);
        assert_eq!(starred.sha256, before.sha256);
        assert_eq!(starred.file_path, before.file_path);
        let favorites = search(&conn, &filter("favorite"), dir.path()).unwrap();
        assert_eq!(favorites.items.iter().map(|s| s.id).collect::<Vec<_>>(), vec![id]);
        assert_eq!(find_by_id(&conn, untouched).unwrap().unwrap().is_favorite, false);

        // 省略 is_favorite 的编辑不会误取消收藏；其他字段仍保持原值。
        let renamed = update_sticker(&conn, &UpdateStickerInput { name: Some("新名称".into()), ..input(None) }, 333).unwrap();
        assert!(renamed.is_favorite);
        assert_eq!(renamed.name, "新名称");
        assert_eq!(renamed.category_id, Some(cat));
        assert_eq!(renamed.category_ids, vec![cat]);
        assert_eq!(renamed.tags.len(), 1);
        assert_eq!(renamed.updated_at, 333);

        // 失败的更新整体回滚，不能把上一行的收藏状态先写入。
        let bad_category = update_sticker(&conn, &UpdateStickerInput { category_ids: Some(vec![999_999]), ..input(Some(false)) }, 444);
        assert!(bad_category.is_err());
        assert_eq!(bad_category.unwrap_err().code(), "category_not_found");
        let unchanged = find_by_id(&conn, id).unwrap().unwrap();
        assert!(unchanged.is_favorite);
        assert_eq!(unchanged.category_id, Some(cat));
        assert_eq!(unchanged.updated_at, 333);
        let missing = update_sticker(&conn, &UpdateStickerInput { id: 999_999, ..input(Some(true)) }, 445);
        assert!(missing.is_err());

        let unstarred = update_sticker(&conn, &input(Some(false)), 555).unwrap();
        assert!(!unstarred.is_favorite);
        assert_eq!(unstarred.updated_at, 555);
        assert_eq!(unstarred.name, "新名称");
        assert!(search(&conn, &filter("favorite"), dir.path()).unwrap().items.is_empty());
        assert!(search(&conn, &filter("all"), dir.path()).unwrap().items.iter().any(|s| s.id == id));
        assert_eq!(find_by_id(&conn, untouched).unwrap().unwrap().updated_at, 100);
        // 重复设为相同状态是幂等的；收藏未变化且不破坏已有标签与分类。
        let again = update_sticker(&conn, &input(Some(false)), 555).unwrap();
        assert!(!again.is_favorite);
        assert_eq!(again.tags.len(), 1);
        assert_eq!(again.category_ids, vec![cat]);
    }

    #[test]
    fn reordered_categories_keep_order_when_reused_and_new_categories_append_at_max_plus_one() {
        let (_dir, conn) = open_test_db();
        let a = ensure_category_by_name(&conn, "甲", "folder").unwrap();
        let b = ensure_category_by_name(&conn, "乙", "heart").unwrap();
        let c = ensure_category_by_name(&conn, "丙", "folder").unwrap();
        assert_eq!(list_categories(&conn).unwrap().iter().map(|c| (c.id, c.sort_order)).collect::<Vec<_>>(), vec![(a, 1), (b, 2), (c, 3)]);
        let reordered = reorder_categories(&conn, &[c, b, a]).unwrap();
        let orders: Vec<(i64, i64)> = reordered.iter().map(|c| (c.id, c.sort_order)).collect();
        assert_eq!(orders, vec![(c, 0), (b, 1), (a, 2)]);
        assert_eq!(ensure_category_by_name(&conn, " 甲 ", "other").unwrap(), a);
        assert_eq!(ensure_category_by_name(&conn, "丙", "other").unwrap(), c);
        let edited = upsert_category(&conn, &UpsertCategoryInput { id: Some(b), name: "乙已改名".into(), icon: Some("image".into()) }, 1).unwrap();
        assert_eq!((edited.sort_order, edited.name.as_str()), (1, "乙已改名"));
        assert_eq!(list_categories(&conn).unwrap().iter().map(|c| (c.id, c.sort_order)).collect::<Vec<_>>(), orders);
        let appended_ensure = ensure_category_by_name(&conn, "丁", "folder").unwrap();
        let appended_upsert = upsert_category(&conn, &UpsertCategoryInput { id: None, name: "戊".into(), icon: None }, 2).unwrap();
        let final_order: Vec<(i64, i64)> = list_categories(&conn).unwrap().iter().map(|c| (c.id, c.sort_order)).collect();
        assert_eq!(final_order, vec![(c, 0), (b, 1), (a, 2), (appended_ensure, 3), (appended_upsert.id, 4)]);
        conn.execute("UPDATE categories SET sort_order = 41 WHERE id = ?1", [c]).unwrap();
        let appended_after_gap = ensure_category_by_name(&conn, "己", "folder").unwrap();
        assert_eq!(find_category(&conn, appended_after_gap).unwrap().unwrap().sort_order, 42);
        assert_eq!(find_category(&conn, c).unwrap().unwrap().sort_order, 41, "重用已有分类不得覆写其 sort_order");
    }

    #[test]
    fn tag_order_survives_restart_keeps_links_and_new_tags_append() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("library.db");
        let (a, b, c, sticker) = {
            let conn = db::open(&path).expect("open db");
            let a = upsert_tag(&conn, &UpsertTagInput { id: None, name: "甲".into(), color: Some("#111111".into()) }).unwrap();
            let b = upsert_tag(&conn, &UpsertTagInput { id: None, name: "乙".into(), color: None }).unwrap();
            let c = upsert_tag(&conn, &UpsertTagInput { id: None, name: "丙".into(), color: Some("#333333".into()) }).unwrap();
            let sticker = insert_test_sticker(&conn, "tag-order-row");
            conn.execute("INSERT INTO sticker_tags(sticker_id, tag_id) VALUES (?1, ?2)", params![sticker, a.id]).unwrap();
            assert_eq!(list_tags(&conn).unwrap().iter().map(|t| (t.id, t.sort_order)).collect::<Vec<_>>(), vec![(a.id, 0), (b.id, 1), (c.id, 2)]);
            let ordered = reorder_tags(&conn, &[c.id, a.id, b.id]).unwrap();
            assert_eq!(ordered.iter().map(|t| (t.id, t.sort_order)).collect::<Vec<_>>(), vec![(c.id, 0), (a.id, 1), (b.id, 2)]);
            for invalid in [vec![c.id, a.id], vec![c.id, c.id, a.id], vec![c.id, a.id, b.id, 999_999], vec![]] {
                let err = reorder_tags(&conn, &invalid).unwrap_err();
                assert_eq!(err.code(), "invalid_tag_order");
            }
            assert_eq!(list_tags(&conn).unwrap().iter().map(|t| t.id).collect::<Vec<_>>(), vec![c.id, a.id, b.id], "无效排序必须整批拒绝，不能部分写入");
            (a, b, c, sticker)
        };
        // 模拟关闭后重开：顺序来自 SQLite，不依赖内存态或名称排序。
        let conn = db::open(&path).expect("reopen db");
        assert_eq!(list_tags(&conn).unwrap().iter().map(|t| (t.id, t.sort_order)).collect::<Vec<_>>(), vec![(c.id, 0), (a.id, 1), (b.id, 2)]);
        let dto = find_by_id(&conn, sticker).unwrap().unwrap();
        assert_eq!(dto.tags.iter().map(|t| t.id).collect::<Vec<_>>(), vec![a.id], "重排标签不能改动表情的标签关联");
        assert_eq!(dto.tags[0].name, "甲");
        let renamed = upsert_tag(&conn, &UpsertTagInput { id: Some(a.id), name: "甲改".into(), color: Some("#222222".into()) }).unwrap();
        assert_eq!((renamed.id, renamed.sort_order, renamed.color.as_str()), (a.id, 1, "#222222"));
        assert_eq!(list_tags(&conn).unwrap().iter().map(|t| t.id).collect::<Vec<_>>(), vec![c.id, a.id, b.id], "编辑已有标签不得重置顺序");
        let d = upsert_tag(&conn, &UpsertTagInput { id: None, name: "丁".into(), color: None }).unwrap();
        assert_eq!(d.sort_order, 3, "新标签应追加在手动排序末尾");
        assert_eq!(list_tags(&conn).unwrap().iter().map(|t| t.id).collect::<Vec<_>>(), vec![c.id, a.id, b.id, d.id]);
        assert_eq!(delete_tag(&conn, b.id).unwrap(), 1);
        let after_delete = reorder_tags(&conn, &[d.id, c.id, a.id]).unwrap();
        assert_eq!(after_delete.iter().map(|t| t.id).collect::<Vec<_>>(), vec![d.id, c.id, a.id]);
        drop(conn);
        let reopened = db::open(&path).expect("reopen after delete");
        assert_eq!(list_tags(&reopened).unwrap().iter().map(|t| t.id).collect::<Vec<_>>(), vec![d.id, c.id, a.id]);
    }

    #[test]
    fn category_and_tag_order_share_the_same_reopen_persistence_path() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("library.db");
        let (a, b, c, tag_a, tag_b, sticker) = {
            let conn = db::open(&path).expect("open db");
            let a = ensure_category_by_name(&conn, "工作", "folder").unwrap();
            let b = ensure_category_by_name(&conn, "朋友", "heart").unwrap();
            let c = ensure_category_by_name(&conn, "宠物", "star").unwrap();
            let tag_a = upsert_tag(&conn, &UpsertTagInput { id: None, name: "日常".into(), color: None }).unwrap();
            let tag_b = upsert_tag(&conn, &UpsertTagInput { id: None, name: "高能".into(), color: None }).unwrap();
            let sticker = insert_test_sticker(&conn, "order-shared-row");
            replace_sticker_categories(&conn, sticker, &[a, b, c], 200).unwrap();
            reorder_categories(&conn, &[c, a, b]).unwrap();
            reorder_tags(&conn, &[tag_b.id, tag_a.id]).unwrap();
            assert_eq!(sticker_category_ids(&conn, sticker).unwrap(), vec![c, a, b], "表情所属分类也遵循新顺序");
            (a, b, c, tag_a.id, tag_b.id, sticker)
        };
        let conn = db::open(&path).expect("reopen db");
        assert_eq!(list_categories(&conn).unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), vec![c, a, b]);
        assert_eq!(list_tags(&conn).unwrap().iter().map(|t| t.id).collect::<Vec<_>>(), vec![tag_b, tag_a]);
        let dto = find_by_id(&conn, sticker).unwrap().unwrap();
        assert_eq!(dto.category_ids, vec![c, a, b]);
        assert_eq!(dto.category_id, Some(c));
    }

    #[test]
    fn revised_revision_reuses_count_only_until_the_library_changes() {
        let (_dir, conn) = open_test_db();
        insert_test_sticker(&conn, "count-a");
        insert_test_sticker(&conn, "count-b");
        let where_sql = "stickers.is_trashed = 0";
        let values: Vec<Value> = Vec::new();
        let revision = library_revision(&conn).unwrap();
        assert_eq!(cached_count(&conn, where_sql, &values, &revision).unwrap(), (2, false));
        assert_eq!(cached_count(&conn, where_sql, &values, &revision).unwrap(), (2, true), "同连接/修订/条件的重复 COUNT 命中缓存");
        let id = insert_test_sticker(&conn, "count-c");
        let next_revision = library_revision(&conn).unwrap();
        assert_ne!(revision, next_revision);
        assert_eq!(cached_count(&conn, where_sql, &values, &next_revision).unwrap(), (3, false), "库内容变化必须重算");
        assert_eq!(cached_count(&conn, where_sql, &values, &next_revision).unwrap(), (3, true));
        let other: Vec<Value> = vec![Value::Integer(id)];
        assert_eq!(cached_count(&conn, "stickers.id = ?", &other, &next_revision).unwrap(), (1, false));
        assert_eq!(cached_count(&conn, "stickers.id = ?", &other, &next_revision).unwrap(), (1, true));
        assert_eq!(cached_count(&conn, where_sql, &values, &next_revision).unwrap(), (3, true), "不同条件互不串缓存");
    }

    fn page_oracle(conn: &Connection, data_root: &Path, where_sql: &str, values: &[Value], order_sql: &str, limit: i64, offset: i64) -> Vec<StickerDto> {
        let sql = format!("SELECT {STICKER_COLUMNS} FROM stickers WHERE {where_sql} ORDER BY {order_sql} LIMIT ? OFFSET ?");
        let mut params_owned = values.to_vec();
        params_owned.push(Value::Integer(limit));
        params_owned.push(Value::Integer(offset));
        let mut stmt = conn.prepare(&sql).unwrap();
        let mut items: Vec<StickerDto> = stmt.query_map(params_from_iter(params_owned.iter()), map_sticker).unwrap().map(Result::unwrap).collect();
        for dto in &mut items { fill_abs_paths(dto, data_root); }
        fill_tags(conn, &mut items).unwrap();
        fill_categories(conn, &mut items).unwrap();
        items
    }

    #[test]
    fn two_phase_index_paging_matches_ordinary_wide_query_in_exact_order_for_all_views() {
        let (dir, conn) = open_test_db();
        let custom = ensure_category_by_name(&conn, "分页专用", "folder").unwrap();
        let general = ensure_category_by_name(&conn, "普通分类", "star").unwrap();
        // 足够多的数据让稀有的收藏/回收站/无分类筛选也能跨过深页 OFFSET，同时覆盖多种排序键。
        for i in 1_i64..=247 {
            let padded = format!("item-{i:03}");
            conn.execute(
                "INSERT INTO stickers(sha256,file_path,thumb_path,format,is_animated,name,use_count,is_pinned,is_favorite,is_trashed,last_used_at,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                params![format!("paging-{i}"), format!("library/item-{i}.png"), format!("thumbs/item-{i}.webp"), if i % 2 == 0 { "gif" } else { "png" }, i64::from(i % 2 == 0), padded, (i * 13) % 17, i64::from(i % 4 == 0), i64::from(i % 3 == 0), i64::from(i % 11 == 0), if i % 5 == 0 { None } else { Some((i * 23) % 41 * 100) }, 1_000 + (i * 7) % 19, 2_000 + (i % 5) * 100],
            ).unwrap();
            let sid = conn.last_insert_rowid();
            // 每 4 张留 1 张无分类；其余交替归入两个不同分类，验证多对多表上的完整分页。
            if i % 4 != 0 {
                let cat = if i % 2 == 0 { custom } else { general };
                conn.execute("INSERT INTO sticker_categories(sticker_id,category_id,created_at) VALUES(?1,?2,?3)", params![sid, cat, 1_000 + i]).unwrap();
            }
            if i % 8 == 0 {
                conn.execute("INSERT INTO sticker_categories(sticker_id,category_id,created_at) VALUES(?1,?2,?3)", params![sid, general, 1_000 + i]).unwrap();
            }
        }
        let neutral_order = "stickers.is_pinned DESC, stickers.created_at DESC, stickers.id DESC";
        let freq_order = "stickers.use_count DESC, stickers.is_pinned DESC, stickers.created_at DESC, stickers.id DESC";
        let recent_order = "stickers.last_used_at IS NULL ASC, stickers.last_used_at DESC, stickers.created_at DESC, stickers.id DESC";
        let cases: Vec<(SearchFilter, &str, Vec<Value>)> = vec![
            (filter("all"), neutral_order, vec![]),
            (SearchFilter { smart_view: Some("frequent".into()), ..filter("all") }, freq_order, vec![]),
            (SearchFilter { smart_view: Some("recent".into()), ..filter("all") }, recent_order, vec![]),
            (SearchFilter { smart_view: Some("favorite".into()), ..filter("all") }, neutral_order, vec![]),
            (SearchFilter { uncategorized_only: true, ..filter("all") }, neutral_order, vec![]),
            (SearchFilter { smart_view: Some("trashed".into()), ..filter("all") }, "stickers.updated_at DESC, stickers.id DESC", vec![]),
            (SearchFilter { category_id: Some(custom), ..filter("all") }, neutral_order, vec![Value::Integer(custom)]),
            (SearchFilter { category_id: Some(general), ..filter("all") }, neutral_order, vec![Value::Integer(general)]),
            (SearchFilter { category_id: Some(general), uncategorized_only: true, ..filter("all") }, neutral_order, vec![Value::Integer(general)]),
            (SearchFilter { uncategorized_only: true, smart_view: Some("favorite".into()), ..filter("all") }, neutral_order, vec![]),
            (SearchFilter { uncategorized_only: true, query: Some("item".into()), ..filter("all") }, neutral_order, vec![]),
            (SearchFilter { sort: Some("name".into()), ..filter("all") }, "COALESCE(NULLIF(stickers.name, ''), stickers.orig_filename) COLLATE NOCASE ASC, stickers.id DESC", vec![]),
            (SearchFilter { sort: Some("created".into()), ..filter("all") }, "stickers.created_at DESC, stickers.id DESC", vec![]),
        ];
        for (mut case, order, custom_values) in cases {
            let view = case.smart_view.clone().unwrap_or_else(|| "all".to_string());
            let label = format!("view={view} category={:?} uncat={} query={:?} sort={:?}", case.category_id, case.uncategorized_only, case.query, case.sort);
            let base = match view.as_str() {
                "favorite" => "stickers.is_trashed = 0 AND stickers.is_favorite = 1",
                "trashed" => "stickers.is_trashed = 1",
                _ => "stickers.is_trashed = 0",
            };
            let mut where_sql = base.to_string();
            let mut values = Vec::new();
            if let Some(cid) = case.category_id {
                where_sql.push_str(" AND EXISTS (SELECT 1 FROM sticker_categories sc WHERE sc.sticker_id = stickers.id AND sc.category_id = ?)");
                values.push(Value::Integer(cid));
            }
            if case.uncategorized_only {
                where_sql.push_str(" AND NOT EXISTS (SELECT 1 FROM sticker_categories sc WHERE sc.sticker_id = stickers.id)");
            }
            if let Some(q) = case.query.clone() {
                where_sql.push_str(" AND (stickers.name LIKE ? ESCAPE '\\' OR stickers.aliases LIKE ? ESCAPE '\\' OR stickers.orig_filename LIKE ? ESCAPE '\\' OR stickers.format LIKE ? ESCAPE '\\' OR stickers.pinyin_full LIKE ? ESCAPE '\\' OR stickers.pinyin_abbr LIKE ? ESCAPE '\\' OR EXISTS (SELECT 1 FROM sticker_categories sqc JOIN categories cq ON cq.id = sqc.category_id WHERE sqc.sticker_id = stickers.id AND cq.name LIKE ? ESCAPE '\\') OR EXISTS (SELECT 1 FROM sticker_tags sq JOIN tags tq ON tq.id = sq.tag_id WHERE sq.sticker_id = stickers.id AND tq.name LIKE ? ESCAPE '\\'))");
                for _ in 0..8 { values.push(Value::Text(format!("%{q}%"))); }
            } else {
                assert_eq!(values, custom_values, "oracle 参数应和被测筛选一致: {label}");
            }
            case.limit = 9;
            let impossible = case.category_id.is_some() && case.uncategorized_only;
            let sparse = impossible || case.uncategorized_only || case.smart_view.as_deref() == Some("favorite") || case.query.is_some() && case.category_id.is_some();
            case.offset = if sparse { 1 } else { 15 };
            let expected = page_oracle(&conn, dir.path(), &where_sql, &values, order, case.limit, case.offset);
            if impossible { assert!(expected.is_empty(), "分类筛选与仅看无分类互斥: {label}"); }
            else if case.category_id.is_some() && case.query.is_some() { assert!(expected.len() >= 1, "按分类名搜索应命中: {label}"); }
            else { assert!(expected.len() > 1, "测试数据应足够深: {label}"); }
            let actual = search(&conn, &case, dir.path()).unwrap();
            assert_eq!(actual.items.iter().map(|s| s.id).collect::<Vec<_>>(), expected.iter().map(|s| s.id).collect::<Vec<_>>(), "顺序不同: {label}");
            assert_eq!(actual.items, expected, "完整宽行/标签/分类/路径应一致: {label}");
            assert_eq!(actual.total as usize >= actual.items.len(), true);
        }
    }
}
