//! 普通导出：只导出已收入主库且不在回收站的表情原图，可选附带脱敏清单。
//! 不触碰 QQ 缓存，也不修改主库记录。清单只记录相对路径和必要的元数据，不写来源路径/QQ号。

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::data_root;
use crate::error::AppError;

pub const TIME_BASIS: &str = "入库时间 created_at";
pub const EXPORT_MANIFEST_PREFIX: &str = "MemeDock-导出清单";
const MAX_NAME_CHARS: usize = 80;
const MAX_ISSUES: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportScope {
    All,
    Favorites,
    Category,
    Selected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportTimeFilter {
    All,
    Recent2,
    Recent7,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportLayout {
    ByCategory,
    Flat,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportFilter {
    pub scope: ExportScope,
    #[serde(default)]
    pub category_id: Option<i64>,
    #[serde(default)]
    pub sticker_ids: Vec<i64>,
    pub time_filter: ExportTimeFilter,
    #[serde(default)]
    pub custom_since_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    pub filter: ExportFilter,
    pub destination: String,
    pub layout: ExportLayout,
    #[serde(default = "default_true")]
    pub include_manifest: bool,
    pub operation_id: String,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportPreview {
    pub sticker_count: usize,
    pub available_sticker_count: usize,
    pub copy_count: usize,
    pub available_copy_count: usize,
    pub missing_count: usize,
    pub total_bytes: u64,
    pub category_name: Option<String>,
    pub cutoff_ms: Option<i64>,
    pub time_basis: &'static str,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportIssue {
    pub sticker_id: i64,
    pub label: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportReport {
    pub total_stickers: usize,
    pub exported: usize,
    pub missing: usize,
    pub failed: usize,
    pub exported_files: usize,
    pub planned_files: usize,
    pub total_bytes: u64,
    pub elapsed_ms: u64,
    pub destination: String,
    pub cancelled: bool,
    pub manifest_written: bool,
    pub manifest_file_name: Option<String>,
    pub issues: Vec<ExportIssue>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportProgress {
    pub operation_id: String,
    pub phase: &'static str,
    pub processed: usize,
    pub total: usize,
    pub exported: usize,
    pub missing: usize,
    pub failed: usize,
}

#[derive(Debug, Clone)]
struct RawSticker {
    id: i64,
    name: String,
    aliases_raw: String,
    format: String,
    sha256: String,
    file_path: String,
    is_favorite: bool,
    created_at: i64,
}

#[derive(Debug, Clone)]
struct PlannedCopy {
    /// 相对导出根目录的路径（使用系统分隔符），仅由清洗后的名称组成。
    rel_path: PathBuf,
    rel_manifest: String,
    category_name: Option<String>,
}

#[derive(Debug, Clone)]
struct PlannedSticker {
    raw: RawSticker,
    aliases: Vec<String>,
    tags: Vec<String>,
    categories: Vec<String>,
    source_abs: Option<PathBuf>,
    source_size: u64,
    copies: Vec<PlannedCopy>,
}

#[derive(Debug)]
struct ExportPlan {
    filter: ExportFilter,
    layout: ExportLayout,
    category_name: Option<String>,
    now_ms: i64,
    cutoff_ms: Option<i64>,
    stickers: Vec<PlannedSticker>,
    manifest_file_name: String,
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn parse_aliases(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// 解析并校验时间筛选；最近 N 天按“从现在向前滚动 N×24 小时”计算。
pub fn resolve_cutoff(filter: &ExportFilter, now_ms: i64) -> Result<Option<i64>, AppError> {
    match filter.time_filter {
        ExportTimeFilter::All => Ok(None),
        ExportTimeFilter::Recent2 => Ok(Some(now_ms.saturating_sub(2 * 86_400_000))),
        ExportTimeFilter::Recent7 => Ok(Some(now_ms.saturating_sub(7 * 86_400_000))),
        ExportTimeFilter::Custom => match filter.custom_since_ms {
            Some(ms) if ms > 0 => Ok(Some(ms)),
            _ => Err(AppError::coded("invalid_export_filter", "请选择有效的自定义起始日期")),
        },
    }
}

pub(crate) fn validate_relative_path(raw: &str) -> Option<PathBuf> {
    if raw.trim().is_empty() {
        return None;
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        return None;
    }
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => out.push(part),
            _ => return None,
        }
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

fn load_labels(conn: &Connection, sql: &str) -> Result<HashMap<i64, Vec<String>>, AppError> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut map: HashMap<i64, Vec<String>> = HashMap::new();
    for row in rows {
        let (id, name) = row?;
        map.entry(id).or_default().push(name);
    }
    Ok(map)
}

fn load_categories(conn: &Connection) -> Result<Vec<(i64, String)>, AppError> {
    let mut stmt = conn.prepare("SELECT id, name FROM categories ORDER BY sort_order ASC, id ASC")?;
    let rows = stmt.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn is_reserved_stem(stem: &str) -> bool {
    let upper = stem.trim_end_matches([' ', '.']).to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let bytes = upper.as_bytes();
    bytes.len() == 4
        && (upper.starts_with("COM") || upper.starts_with("LPT"))
        && (b'1'..=b'9').contains(&bytes[3])
}

/// Windows 文件名/文件夹名清洗：非法字符替换为下划线，去控制字符与尾点/空格，避开保留设备名。
pub fn sanitize_component(raw: &str, fallback: &str, max_chars: usize) -> String {
    let mut cleaned = String::new();
    for ch in raw.chars() {
        let bad = ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*');
        cleaned.push(if bad { '_' } else { ch });
    }
    let mut cleaned: String = cleaned.trim().trim_end_matches([' ', '.']).chars().take(max_chars).collect();
    cleaned = cleaned.trim_end_matches([' ', '.']).to_string();
    if cleaned.is_empty() {
        cleaned = fallback.to_string();
    }
    // 设备名即使带扩展名（如 CON.txt）在 Windows 也不可用，统一在基名前加下划线。
    let first_segment = cleaned.split('.').next().unwrap_or("");
    if is_reserved_stem(first_segment) || is_reserved_stem(&cleaned) {
        cleaned = format!("_{cleaned}");
    }
    cleaned
}

fn extract_extension(raw: &RawSticker) -> String {
    let from_path = Path::new(&raw.file_path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
        .trim_start_matches('.');
    let candidate = if from_path.is_empty() { raw.format.trim().trim_start_matches('.') } else { from_path };
    let valid = !candidate.is_empty()
        && candidate.len() <= 12
        && candidate.chars().all(|c| c.is_ascii_alphanumeric());
    if valid {
        candidate.to_string()
    } else {
        "bin".to_string()
    }
}

/// 对已存在的目标目录预置占用名，保证重名时自动加序号而不覆盖任何已有文件。
fn seed_existing_names(
    dest: &Path,
    root_exists: bool,
    category_names: &[String],
    used: &mut HashMap<String, HashSet<String>>,
) {
    if root_exists {
        seed_dir_names(dest, "", used);
    }
    for folder in category_names {
        if root_exists {
            seed_dir_names(&dest.join(folder), &format!("cat:{}", folder.to_lowercase()), used);
        }
    }
}

fn seed_dir_names(dir: &Path, key: &str, used: &mut HashMap<String, HashSet<String>>) {
    let Some(set) = used.get_mut(key) else { return };
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        if let Some(name) = entry.file_name().to_str() {
            set.insert(name.to_lowercase());
        }
    }
}

fn allocate_unique_name(
    base: &str,
    ext: &str,
    target_keys: &[String],
    used: &mut HashMap<String, HashSet<String>>,
) -> String {
    let mut seq: u64 = 1;
    loop {
        let candidate = if seq == 1 {
            if ext.is_empty() { base.to_string() } else { format!("{base}.{ext}") }
        } else if ext.is_empty() {
            format!("{base} ({seq})")
        } else {
            format!("{base} ({seq}).{ext}")
        };
        let lower = candidate.to_lowercase();
        if target_keys.iter().all(|key| !used.get(key).is_some_and(|set| set.contains(&lower))) {
            for key in target_keys {
                used.entry(key.clone()).or_default().insert(lower.clone());
            }
            return candidate;
        }
        seq += 1;
    }
}

fn query_stickers(
    conn: &Connection,
    filter: &ExportFilter,
    cutoff_ms: Option<i64>,
) -> Result<(Option<String>, Vec<RawSticker>), AppError> {
    let mut category_name = None;
    let mut sql = String::from(
        "SELECT id, name, aliases, format, sha256, file_path, is_favorite, created_at \
         FROM stickers WHERE is_trashed = 0",
    );
    let mut params: Vec<SqlValue> = Vec::new();
    match filter.scope {
        ExportScope::All => {}
        ExportScope::Favorites => sql.push_str(" AND is_favorite = 1"),
        ExportScope::Category => {
            let cid = filter.category_id.ok_or_else(|| AppError::coded("invalid_export_filter", "请选择要导出的分类"))?;
            let name: Option<String> = conn
                .query_row("SELECT name FROM categories WHERE id = ?1", [cid], |row| row.get(0))
                .optional()?;
            let Some(name) = name else {
                return Err(AppError::coded("invalid_export_filter", "所选分类已不存在，请重新选择"));
            };
            category_name = Some(name);
            sql.push_str(" AND EXISTS (SELECT 1 FROM sticker_categories sc WHERE sc.sticker_id = stickers.id AND sc.category_id = ?)");
            params.push(SqlValue::Integer(cid));
        }
        ExportScope::Selected => {
            let mut ids: Vec<i64> = Vec::new();
            let mut seen = HashSet::new();
            for id in &filter.sticker_ids {
                if seen.insert(*id) {
                    ids.push(*id);
                }
            }
            if ids.is_empty() {
                return Err(AppError::coded("invalid_export_filter", "请先选择要导出的表情"));
            }
            let marks = vec!["?"; ids.len()].join(",");
            sql.push_str(&format!(" AND id IN ({marks})"));
            params.extend(ids.into_iter().map(SqlValue::Integer));
        }
    }
    if let Some(cutoff) = cutoff_ms {
        sql.push_str(" AND created_at >= ?");
        params.push(SqlValue::Integer(cutoff));
    }
    sql.push_str(" ORDER BY id ASC");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |row| {
        Ok(RawSticker {
            id: row.get(0)?,
            name: row.get(1)?,
            aliases_raw: row.get(2)?,
            format: row.get(3)?,
            sha256: row.get(4)?,
            file_path: row.get(5)?,
            is_favorite: row.get::<_, i64>(6)? != 0,
            created_at: row.get(7)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok((category_name, out))
}

fn build_plan(
    conn: &Connection,
    data_root: &Path,
    filter: &ExportFilter,
    layout: ExportLayout,
    now_ms: i64,
    destination: Option<&Path>,
) -> Result<ExportPlan, AppError> {
    let cutoff_ms = resolve_cutoff(filter, now_ms)?;
    let (scope_category_name, raw_stickers) = query_stickers(conn, filter, cutoff_ms)?;
    let all_categories = load_categories(conn)?;
    let category_names: HashMap<i64, String> = all_categories.iter().cloned().collect();
    let tags_map = load_labels(
        conn,
        "SELECT st.sticker_id, t.name FROM sticker_tags st JOIN tags t ON t.id = st.tag_id \
         ORDER BY st.sticker_id ASC, t.sort_order ASC, t.id ASC",
    )?;
    let cats_map = load_labels(
        conn,
        "SELECT sc.sticker_id, c.name FROM sticker_categories sc JOIN categories c ON c.id = sc.category_id \
         ORDER BY sc.sticker_id ASC, c.sort_order ASC, c.id ASC",
    )?;
    let sticker_cat_ids: HashMap<i64, Vec<i64>> = {
        let mut stmt = conn.prepare(
            "SELECT sc.sticker_id, sc.category_id FROM sticker_categories sc JOIN categories c ON c.id = sc.category_id \
             ORDER BY sc.sticker_id ASC, c.sort_order ASC, c.id ASC",
        )?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?;
        let mut map: HashMap<i64, Vec<i64>> = HashMap::new();
        for row in rows {
            let (sid, cid) = row?;
            map.entry(sid).or_default().push(cid);
        }
        map
    };

    // 分类目录名按分类 ID 稳定分配，即使两个分类清洗后同名也互不覆盖。
    let mut folder_names: HashMap<i64, String> = HashMap::new();
    let mut used_folders: HashSet<String> = HashSet::new();
    for (cid, name) in &all_categories {
        let base = sanitize_component(name, &format!("category-{cid}"), MAX_NAME_CHARS);
        let mut seq = 1u64;
        let folder = loop {
            let candidate = if seq == 1 { base.clone() } else { format!("{base} ({seq})") };
            if used_folders.insert(candidate.to_lowercase()) {
                break candidate;
            }
            seq += 1;
        };
        folder_names.insert(*cid, folder);
    }

    let mut used_names: HashMap<String, HashSet<String>> = HashMap::new();
    used_names.insert(String::new(), HashSet::new());
    let folder_keys: Vec<String> = folder_names
        .values()
        .map(|f| format!("cat:{}", f.to_lowercase()))
        .collect();
    for key in folder_keys {
        used_names.insert(key, HashSet::new());
    }
    if let Some(dest) = destination {
        let existing_folders: Vec<String> = folder_names.values().cloned().collect();
        seed_existing_names(dest, dest.is_dir(), &existing_folders, &mut used_names);
    }

    let mut stickers: Vec<PlannedSticker> = Vec::with_capacity(raw_stickers.len());
    for raw in raw_stickers {
        let targets: Vec<(String, Option<String>)> = match layout {
            ExportLayout::Flat => vec![(String::new(), None)],
            ExportLayout::ByCategory => {
                let ids = sticker_cat_ids.get(&raw.id).cloned().unwrap_or_default();
                if ids.is_empty() {
                    vec![(String::new(), None)]
                } else {
                    ids.into_iter()
                        .filter_map(|cid| {
                            let name = category_names.get(&cid)?.clone();
                            let folder = folder_names.get(&cid)?.clone();
                            Some((format!("cat:{}", folder.to_lowercase()), Some(name)))
                        })
                        .collect()
                }
            }
        };
        let target_keys: Vec<String> = targets.iter().map(|(key, _)| key.clone()).collect();
        let ext = extract_extension(&raw);
        let clean_name = sanitize_component(&raw.name, "", MAX_NAME_CHARS);
        let base = if clean_name.is_empty() { format!("sticker-{:06}", raw.id) } else { clean_name };
        let file_name = allocate_unique_name(&base, &ext, &target_keys, &mut used_names);

        let mut copies = Vec::with_capacity(targets.len());
        for (key, category_name) in &targets {
            let rel_path = match key.as_str() {
                "" => PathBuf::from(&file_name),
                _ => {
                    let folder = folder_names
                        .iter()
                        .find(|(_, folder)| format!("cat:{}", folder.to_lowercase()) == *key)
                        .map(|(_, folder)| folder.clone())
                        .unwrap_or_default();
                    Path::new(&folder).join(&file_name)
                }
            };
            let rel_manifest = rel_path.components()
                .filter_map(|c| c.as_os_str().to_str().map(str::to_string))
                .collect::<Vec<_>>()
                .join("/");
            copies.push(PlannedCopy { rel_path, rel_manifest, category_name: category_name.clone() });
        }

        let mut source_abs = None;
        let mut source_size = 0u64;
        if let Some(rel) = validate_relative_path(&raw.file_path) {
            let abs = data_root.join(rel);
            if let Ok(meta) = fs::metadata(&abs) {
                if meta.is_file() {
                    source_size = meta.len();
                    source_abs = Some(abs);
                }
            }
        }
        stickers.push(PlannedSticker {
            aliases: parse_aliases(&raw.aliases_raw),
            tags: tags_map.get(&raw.id).cloned().unwrap_or_default(),
            categories: cats_map.get(&raw.id).cloned().unwrap_or_default(),
            raw,
            source_abs,
            source_size,
            copies,
        });
    }

    let manifest_base = format!("{EXPORT_MANIFEST_PREFIX}.json");
    let manifest_lower = manifest_base.to_lowercase();
    let mut manifest_seq = 1u64;
    let manifest_file_name = loop {
        let candidate = if manifest_seq == 1 {
            manifest_base.clone()
        } else {
            format!("{EXPORT_MANIFEST_PREFIX} ({manifest_seq}).json")
        };
        if !used_names.get("").is_some_and(|set| set.contains(&candidate.to_lowercase())) {
            let _ = manifest_lower.len();
            break candidate;
        }
        manifest_seq += 1;
    };

    Ok(ExportPlan {
        filter: filter.clone(),
        layout,
        category_name: scope_category_name,
        now_ms,
        cutoff_ms,
        stickers,
        manifest_file_name,
    })
}

/// 导出预览与真实导出共用同一套筛选与命名规划；预览不写磁盘。
pub fn preview_export(
    conn: &Connection,
    data_root: &Path,
    filter: &ExportFilter,
    layout: ExportLayout,
    now_ms: i64,
) -> Result<ExportPreview, AppError> {
    let plan = build_plan(conn, data_root, filter, layout, now_ms, None)?;
    let sticker_count = plan.stickers.len();
    let copy_count: usize = plan.stickers.iter().map(|s| s.copies.len()).sum();
    let missing_count = plan.stickers.iter().filter(|s| s.source_abs.is_none()).count();
    let mut available_sticker_count = 0usize;
    let mut available_copy_count = 0usize;
    let mut total_bytes = 0u64;
    for sticker in &plan.stickers {
        if sticker.source_abs.is_some() {
            available_sticker_count += 1;
            available_copy_count += sticker.copies.len();
            total_bytes = total_bytes.saturating_add(sticker.source_size.saturating_mul(sticker.copies.len() as u64));
        }
    }
    Ok(ExportPreview {
        sticker_count,
        available_sticker_count,
        copy_count,
        available_copy_count,
        missing_count,
        total_bytes,
        category_name: plan.category_name,
        cutoff_ms: plan.cutoff_ms,
        time_basis: TIME_BASIS,
    })
}

/// 把目标路径解析为绝对路径，并尽量规范化已存在的最深祖先，避免经 .. 或符号链接绕过目录保护。
pub fn canonical_for_check(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    if let Ok(canon) = fs::canonicalize(&absolute) {
        return canon;
    }
    let mut missing: Vec<std::ffi::OsString> = Vec::new();
    let mut current = absolute.as_path();
    loop {
        if let Ok(canon) = fs::canonicalize(current) {
            let mut rebuilt = canon;
            for part in missing.iter().rev() {
                rebuilt.push(part);
            }
            return rebuilt;
        }
        let Some(name) = current.file_name() else { return absolute };
        missing.push(name.to_os_string());
        match current.parent() {
            Some(parent) if parent != current => current = parent,
            _ => return absolute,
        }
    }
}

fn validate_directory_argument(raw_path: &str, label: &str) -> Result<PathBuf, AppError> {
    let raw = raw_path.trim();
    if raw.is_empty() {
        return Err(AppError::coded("invalid_destination", format!("请选择{label}")));
    }
    let path = PathBuf::from(raw);
    if !path.is_absolute() {
        return Err(AppError::coded("invalid_destination", format!("{label}必须是绝对路径")));
    }
    Ok(std::path::absolute(&path)?)
}

fn validate_export_destination(data_root: &Path, raw_path: &str) -> Result<PathBuf, AppError> {
    let dest = validate_directory_argument(raw_path, "导出文件夹")?;
    let check_dest = canonical_for_check(&dest);
    let check_root = canonical_for_check(data_root);
    if data_root::same_path(&check_dest, &check_root) || data_root::is_nested(&check_dest, &check_root) {
        return Err(AppError::coded(
            "destination_inside_data_root",
            "为了主库安全，不能导出到 MemeDock 数据目录或其子目录，请选择其他文件夹",
        ));
    }
    if data_root::is_nested(&check_root, &check_dest) {
        return Err(AppError::coded(
            "destination_contains_data_root",
            "导出文件夹不能包含 MemeDock 数据目录，请选择其他文件夹",
        ));
    }
    Ok(dest)
}

/// 逐级创建目录并记录本次实际新建的目录，取消时可只撤销本次创建的空目录。
fn ensure_dir_tracked(path: &Path, created_dirs: &mut Vec<PathBuf>) -> Result<(), AppError> {
    let mut missing: Vec<PathBuf> = Vec::new();
    let mut current = Some(path);
    while let Some(dir) = current {
        if dir.is_dir() {
            break;
        }
        if dir.exists() {
            return Err(AppError::coded(
                "destination_not_directory",
                format!("目标位置已存在同名文件，无法创建文件夹：{}", dir.file_name().and_then(|s| s.to_str()).unwrap_or("未知")),
            ));
        }
        missing.push(dir.to_path_buf());
        current = dir.parent();
    }
    for dir in missing.into_iter().rev() {
        match fs::create_dir(&dir) {
            Ok(()) => created_dirs.push(dir),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => {}
            Err(err) => return Err(map_write_error(err, "无法创建导出文件夹")),
        }
    }
    Ok(())
}

fn map_write_error(err: io::Error, context: &str) -> AppError {
    let hint = match err.raw_os_error() {
        Some(112) => "（磁盘空间不足）",
        Some(28) => "（存储空间不足）",
        Some(5) => "（没有写入权限或被安全软件拦截）",
        _ => "",
    };
    AppError::coded("export_write_failed", format!("{context}{hint}：{err}"))
}

fn rollback_created(created_files: &[PathBuf], created_dirs: &[PathBuf]) {
    for file in created_files.iter().rev() {
        let _ = fs::remove_file(file);
    }
    for dir in created_dirs.iter().rev() {
        let _ = fs::remove_dir(dir);
    }
}

fn copy_file_new(source: &Path, target: &Path) -> io::Result<u64> {
    let mut src = File::open(source)?;
    let mut dst = OpenOptions::new().write(true).create_new(true).open(target)?;
    let result = io::copy(&mut src, &mut dst);
    match result {
        Ok(bytes) => {
            if let Err(err) = dst.flush() {
                drop(dst);
                let _ = fs::remove_file(target);
                return Err(err);
            }
            Ok(bytes)
        }
        Err(err) => {
            drop(dst);
            let _ = fs::remove_file(target);
            Err(err)
        }
    }
}

fn push_issue(issues: &mut Vec<ExportIssue>, sticker_id: i64, name: &str, reason: String) {
    if issues.len() >= MAX_ISSUES {
        return;
    }
    let label = if name.trim().is_empty() { format!("表情 #{sticker_id}") } else { name.trim().to_string() };
    issues.push(ExportIssue { sticker_id, label, reason });
}

fn write_manifest(
    dest: &Path,
    file_name: &str,
    plan: &ExportPlan,
    manifest_items: Vec<ManifestItem>,
    created_files: &mut Vec<PathBuf>,
) -> Result<(), AppError> {
    let manifest = ExportManifest {
        format: "memedock-export",
        version: 1,
        app_version: env!("CARGO_PKG_VERSION"),
        exported_at_ms: now_millis(),
        destination: ".",
        filter: ManifestFilter {
            scope: plan.filter.scope,
            category_id: if plan.filter.scope == ExportScope::Category { plan.filter.category_id } else { None },
            category_name: plan.category_name.clone(),
            time_filter: plan.filter.time_filter,
            time_basis: TIME_BASIS,
            cutoff_ms: plan.cutoff_ms,
            now_ms: plan.now_ms,
            layout: plan.layout,
            include_trashed: false,
            excluded_pool: true,
            uncategorized_location: if plan.layout == ExportLayout::ByCategory { "export_root" } else { "flat_root" },
        },
        items: manifest_items,
    };
    let bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|err| AppError::internal(format!("生成导出清单失败：{err}")))?;
    let target = dest.join(file_name);
    let mut file = match OpenOptions::new().write(true).create_new(true).open(&target) {
        Ok(file) => file,
        Err(err) => return Err(map_write_error(err, "无法写入导出清单")),
    };
    created_files.push(target.clone());
    if let Err(err) = file.write_all(&bytes).and_then(|_| file.flush()) {
        drop(file);
        return Err(map_write_error(err, "写入导出清单失败"));
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportManifest {
    format: &'static str,
    version: u32,
    app_version: &'static str,
    exported_at_ms: i64,
    destination: &'static str,
    filter: ManifestFilter,
    items: Vec<ManifestItem>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestFilter {
    scope: ExportScope,
    category_id: Option<i64>,
    category_name: Option<String>,
    time_filter: ExportTimeFilter,
    time_basis: &'static str,
    cutoff_ms: Option<i64>,
    now_ms: i64,
    layout: ExportLayout,
    include_trashed: bool,
    excluded_pool: bool,
    uncategorized_location: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestItem {
    id: i64,
    name: String,
    aliases: Vec<String>,
    tags: Vec<String>,
    categories: Vec<String>,
    favorite: bool,
    created_at_ms: i64,
    format: String,
    sha256: String,
    exported_files: Vec<ManifestFile>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestFile {
    path: String,
    category: Option<String>,
}

/// 执行导出。取消或清单写入失败会撤销本次创建的文件/空目录，绝不动目标目录里原有的文件。
pub fn execute_export(
    conn: &Connection,
    data_root: &Path,
    request: &ExportRequest,
    now_ms: i64,
    should_cancel: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(ExportProgress),
) -> Result<ExportReport, AppError> {
    let started = Instant::now();
    let dest = validate_export_destination(data_root, &request.destination)?;
    let total_planned_initial = build_plan(conn, data_root, &request.filter, request.layout, now_ms, None)?.stickers.len();
    if total_planned_initial == 0 {
        return Err(AppError::coded("export_empty", "没有符合筛选条件的已入库表情可导出"));
    }
    if should_cancel() {
        return Ok(ExportReport {
            total_stickers: total_planned_initial,
            exported: 0,
            missing: 0,
            failed: 0,
            exported_files: 0,
            planned_files: build_plan(conn, data_root, &request.filter, request.layout, now_ms, None)?
                .stickers.iter().map(|s| s.copies.len()).sum(),
            total_bytes: 0,
            elapsed_ms: started.elapsed().as_millis() as u64,
            destination: dest.to_string_lossy().into_owned(),
            cancelled: true,
            manifest_written: false,
            manifest_file_name: None,
            issues: Vec::new(),
        });
    }

    let mut created_files: Vec<PathBuf> = Vec::new();
    let mut created_dirs: Vec<PathBuf> = Vec::new();
    if let Err(err) = ensure_dir_tracked(&dest, &mut created_dirs) {
        rollback_created(&created_files, &created_dirs);
        return Err(err);
    }

    let outcome = (|| -> Result<ExportReport, AppError> {
        let plan = build_plan(conn, data_root, &request.filter, request.layout, now_ms, Some(&dest))?;
        let total = plan.stickers.len();
        let planned_files: usize = plan.stickers.iter().map(|s| s.copies.len()).sum();
        let operation_id = request.operation_id.clone();
        let mut exported = 0usize;
        let mut missing = 0usize;
        let mut failed = 0usize;
        let mut exported_files = 0usize;
        let mut total_bytes = 0u64;
        let mut issues: Vec<ExportIssue> = Vec::new();
        let mut manifest_items: Vec<ManifestItem> = Vec::with_capacity(total);
        let mut last_emit = Instant::now() - std::time::Duration::from_secs(1);
        progress(ExportProgress {
            operation_id: operation_id.clone(),
            phase: "exporting",
            processed: 0,
            total,
            exported,
            missing,
            failed,
        });
        let mut cancelled = false;

        for sticker in &plan.stickers {
            if should_cancel() {
                cancelled = true;
                break;
            }
            let Some(source_abs) = sticker.source_abs.as_ref() else {
                missing += 1;
                push_issue(&mut issues, sticker.raw.id, &sticker.raw.name, "源文件缺失或路径无效，已跳过".to_string());
                let processed = exported + missing + failed;
                if last_emit.elapsed().as_millis() >= 100 || processed == total {
                    progress(ExportProgress { operation_id: operation_id.clone(), phase: "exporting", processed, total, exported, missing, failed });
                    last_emit = Instant::now();
                }
                continue;
            };
            let mut sticker_files: Vec<PathBuf> = Vec::new();
            let mut sticker_bytes = 0u64;
            let mut failure: Option<String> = None;
            for copy in &sticker.copies {
                let target = dest.join(&copy.rel_path);
                let Some(parent) = target.parent() else {
                    failure = Some("目标路径无效".to_string());
                    break;
                };
                if let Err(err) = ensure_dir_tracked(parent, &mut created_dirs) {
                    failure = Some(format!("无法创建分类文件夹：{err}"));
                    break;
                }
                match copy_file_new(source_abs, &target) {
                    Ok(bytes) => {
                        created_files.push(target.clone());
                        sticker_files.push(target);
                        sticker_bytes = sticker_bytes.saturating_add(bytes);
                    }
                    Err(err) => {
                        failure = Some(format!("写入原图失败：{err}"));
                        break;
                    }
                }
            }
            if let Some(reason) = failure {
                // 同一张表情若已有部分分类副本写出，一并撤销，避免半成品。
                for path in sticker_files.iter().rev() {
                    let _ = fs::remove_file(path);
                    if let Some(pos) = created_files.iter().position(|p| p == path) {
                        created_files.remove(pos);
                    }
                }
                failed += 1;
                push_issue(&mut issues, sticker.raw.id, &sticker.raw.name, reason);
            } else {
                exported += 1;
                exported_files += sticker_files.len();
                total_bytes = total_bytes.saturating_add(sticker_bytes);
                manifest_items.push(ManifestItem {
                    id: sticker.raw.id,
                    name: sticker.raw.name.clone(),
                    aliases: sticker.aliases.clone(),
                    tags: sticker.tags.clone(),
                    categories: sticker.categories.clone(),
                    favorite: sticker.raw.is_favorite,
                    created_at_ms: sticker.raw.created_at,
                    format: sticker.raw.format.clone(),
                    sha256: sticker.raw.sha256.clone(),
                    exported_files: sticker.copies.iter().map(|c| ManifestFile {
                        path: c.rel_manifest.clone(),
                        category: c.category_name.clone(),
                    }).collect(),
                });
            }
            let processed = exported + missing + failed;
            if last_emit.elapsed().as_millis() >= 100 || processed == total {
                progress(ExportProgress { operation_id: operation_id.clone(), phase: "exporting", processed, total, exported, missing, failed });
                last_emit = Instant::now();
            }
        }

        if !cancelled && should_cancel() {
            cancelled = true;
        }
        if cancelled {
            rollback_created(&created_files, &created_dirs);
            let report = ExportReport {
                total_stickers: total,
                exported: 0,
                missing,
                failed,
                exported_files: 0,
                planned_files,
                total_bytes: 0,
                elapsed_ms: started.elapsed().as_millis() as u64,
                destination: dest.to_string_lossy().into_owned(),
                cancelled: true,
                manifest_written: false,
                manifest_file_name: None,
                issues,
            };
            progress(ExportProgress {
                operation_id: operation_id.clone(),
                phase: "cancelled",
                processed: exported + missing + failed,
                total,
                exported: 0,
                missing,
                failed,
            });
            return Ok(report);
        }

        let manifest_written = if request.include_manifest {
            write_manifest(&dest, &plan.manifest_file_name, &plan, manifest_items, &mut created_files)?;
            true
        } else {
            false
        };
        let report = ExportReport {
            total_stickers: total,
            exported,
            missing,
            failed,
            exported_files,
            planned_files,
            total_bytes,
            elapsed_ms: started.elapsed().as_millis() as u64,
            destination: dest.to_string_lossy().into_owned(),
            cancelled: false,
            manifest_written,
            manifest_file_name: if manifest_written { Some(plan.manifest_file_name.clone()) } else { None },
            issues,
        };
        progress(ExportProgress {
            operation_id,
            phase: "completed",
            processed: total,
            total,
            exported,
            missing,
            failed,
        });
        Ok(report)
    })();

    if outcome.is_err() {
        rollback_created(&created_files, &created_dirs);
    } else {
        // 写入失败的贴子可能留下刚创建的空分类目录；只移除本次创建且仍为空目录的部分。
        for dir in created_dirs.iter().rev() {
            let _ = fs::remove_dir(dir);
        }
    }
    outcome
}

#[cfg(test)]
#[path = "library_export_tests.rs"]
mod tests;
