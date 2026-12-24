//! 旧库安全瘦身：把旧版直接同步进精选主库的 QQ 缓存桶记录（emoji_recv / marketface / chat_pic / personal_thumb）
//! 零拷贝迁移为淘金池索引，再从 stickers 移除并清理不再被引用的 library / thumbs 文件。
//! 任何写操作都必须由用户明确确认后调用 `apply_qq_slimming`；启动时绝不自动执行。
use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection};
use serde::Serialize;

use crate::core::format_detect;
use crate::core::pool;
use crate::error::AppError;
use crate::sync::qq_buckets::{classify_source_ref, QqCategoryKind};

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QqSlimPreview {
    /// 符合迁移条件（旧 qq_scan 缓存桶且未被保护）的总数 = migratable_count + orphan_count。
    pub eligible_count: i64,
    /// 原文件仍在磁盘、可零拷贝迁移的张数。
    pub migratable_count: i64,
    /// 原文件已消失的孤本张数；始终保留不动。
    pub orphan_count: i64,
    pub estimated_library_bytes: i64,
    pub estimated_thumbs_bytes: i64,
    pub migratable_library_bytes: i64,
    pub migratable_thumbs_bytes: i64,
    /// 预计可释放 = 仅原文件仍在磁盘、将迁移的条目所占空间。
    pub released_library_bytes: i64,
    pub released_thumbs_bytes: i64,
    pub orphan_library_bytes: i64,
    pub orphan_thumbs_bytes: i64,
    pub protected_favorite: i64,
    pub protected_used: i64,
    pub protected_customized: i64,
    pub protected_non_qq_scan: i64,
    pub protected_total: i64,
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QqSlimApplyResult {
    pub migrated: i64,
    pub kept_orphans: i64,
    pub library_files_removed: i64,
    pub thumb_files_removed: i64,
    pub released_bytes: i64,
    /// 与淘金池已有索引冲突（按规范化路径判重）而保守跳过的张数。
    pub skipped_conflicts: i64,
    pub cleanup_failures: Vec<String>,
    pub preview: QqSlimPreview,
}

struct SlimRow {
    id: i64,
    source_type: String,
    source_ref: String,
    file_path: String,
    thumb_path: String,
    db_file_size: i64,
    is_favorite: bool,
    use_count: i64,
    name: String,
    aliases: String,
    orig_filename: String,
    /// v7：所属分类 (id, name) 列表（多分类）。
    categories: Vec<(i64, String)>,
    has_tags: bool,
}

impl SlimRow {
    fn cache_bucket(&self) -> Option<&'static str> {
        if self.source_type != "qq_scan" {
            return None;
        }
        pool_bucket_for_source_ref(&self.source_ref)
    }

    fn customized(&self) -> bool {
        // 只要还属于任意一个「非旧桶默认名」的分类，就视为用户手工归类过，绝不自动瘦身搬走。
        let custom_category = self.categories.iter().any(|(id, name)| *id != 1 && !is_default_bucket_category_name(name));
        let default_stem = Path::new(&self.orig_filename).file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let name_custom = !self.name.trim().is_empty() && self.name.trim() != default_stem.trim();
        let aliases_custom = !self.aliases.trim().is_empty();
        custom_category || self.has_tags || name_custom || aliases_custom
    }

    fn is_protected(&self) -> bool {
        self.is_favorite || self.use_count > 0 || self.customized()
    }

    fn sizes(&self, data_root: &Path) -> (i64, i64) {
        let library = safe_join(data_root, &self.file_path)
            .and_then(|path| fs::metadata(path).ok())
            .map(|meta| meta.len() as i64)
            .unwrap_or(self.db_file_size.max(0));
        let thumbs = safe_join(data_root, &self.thumb_path)
            .and_then(|path| fs::metadata(path).ok())
            .map(|meta| meta.len() as i64)
            .unwrap_or(0);
        (library, thumbs)
    }
}

fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// 把缓存桶来源（文件路径或目录）映射为池的 bucket_kind；个人收藏原图等非缓存桶返回 None。
pub fn pool_bucket_for_source_ref(raw: &str) -> Option<&'static str> {
    match classify_source_ref(raw)? {
        QqCategoryKind::PersonalThumbnail => Some("personal_thumb"),
        QqCategoryKind::ReceivedCache => Some("emoji_recv"),
        QqCategoryKind::Marketface => Some("marketface"),
        QqCategoryKind::ChatImage => Some("chat_pic"),
        QqCategoryKind::PersonalOriginal | QqCategoryKind::Manual => None,
    }
}

/// 旧版自动创建的缓存桶分类与兜底分类属于“系统/旧桶”，不算用户手工归类。
fn is_default_bucket_category_name(name: &str) -> bool {
    const BASES: [&str; 5] = ["QQ个人收藏缩略图", "QQ接收表情缓存", "QQ商城表情", "QQ聊天图片缓存", "QQ漫游表情包"];
    BASES.iter().any(|base| name == *base || name.strip_prefix(base).is_some_and(|rest| rest.starts_with(" - ")))
}

fn safe_join(data_root: &Path, relative: &str) -> Option<PathBuf> {
    let trimmed = relative.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return None;
    }
    let mut out = data_root.to_path_buf();
    let mut any = false;
    for component in path.components() {
        match component {
            Component::Normal(segment) => {
                out.push(segment);
                any = true;
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    if any { Some(out) } else { None }
}

fn load_rows(conn: &Connection) -> Result<Vec<SlimRow>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT s.id, s.source_type, COALESCE(s.source_ref, ''), COALESCE(s.file_path, ''), COALESCE(s.thumb_path, ''), \
                s.file_size, s.is_favorite, s.use_count, COALESCE(s.name, ''), COALESCE(s.aliases, ''), COALESCE(s.orig_filename, ''), \
                EXISTS(SELECT 1 FROM sticker_tags st WHERE st.sticker_id = s.id) \
         FROM stickers s ORDER BY s.id",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok(SlimRow {
                id: row.get(0)?,
                source_type: row.get(1)?,
                source_ref: row.get(2)?,
                file_path: row.get(3)?,
                thumb_path: row.get(4)?,
                db_file_size: row.get(5)?,
                is_favorite: row.get(6)?,
                use_count: row.get(7)?,
                name: row.get(8)?,
                aliases: row.get(9)?,
                orig_filename: row.get(10)?,
                categories: Vec::new(),
                has_tags: row.get(11)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut by_sticker: std::collections::HashMap<i64, Vec<(i64, String)>> = std::collections::HashMap::new();
    {
        let mut cat_stmt = conn.prepare(
            "SELECT sc.sticker_id, c.id, c.name FROM sticker_categories sc JOIN categories c ON c.id = sc.category_id ORDER BY c.sort_order ASC, c.id ASC",
        )?;
        let cat_rows = cat_stmt.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, String>(2)?)))?;
        for row in cat_rows {
            let (sticker_id, id, name) = row?;
            by_sticker.entry(sticker_id).or_default().push((id, name));
        }
    }
    let mut rows = rows;
    for row in &mut rows {
        row.categories = by_sticker.remove(&row.id).unwrap_or_default();
    }
    Ok(rows)
}

fn summarize(rows: &[SlimRow], data_root: &Path) -> QqSlimPreview {
    let mut preview = QqSlimPreview::default();
    for row in rows {
        if row.source_type != "qq_scan" {
            preview.protected_non_qq_scan += 1;
            preview.protected_total += 1;
            continue;
        }
        if row.cache_bucket().is_none() {
            continue;
        }
        let favorite = row.is_favorite;
        let used = row.use_count > 0;
        let customized = row.customized();
        if favorite { preview.protected_favorite += 1; }
        if used { preview.protected_used += 1; }
        if customized { preview.protected_customized += 1; }
        if favorite || used || customized {
            preview.protected_total += 1;
            continue;
        }
        preview.eligible_count += 1;
        let (library_bytes, thumbs_bytes) = row.sizes(data_root);
        preview.estimated_library_bytes += library_bytes;
        preview.estimated_thumbs_bytes += thumbs_bytes;
        if Path::new(&pool::normalize_original_path(&row.source_ref)).is_file() {
            preview.migratable_count += 1;
            preview.migratable_library_bytes += library_bytes;
            preview.migratable_thumbs_bytes += thumbs_bytes;
            preview.released_library_bytes += library_bytes;
            preview.released_thumbs_bytes += thumbs_bytes;
        } else {
            preview.orphan_count += 1;
            preview.orphan_library_bytes += library_bytes;
            preview.orphan_thumbs_bytes += thumbs_bytes;
        }
    }
    preview
}

/// 只读试算：不创建分类、不改索引、不删除任何文件、不创建淘金池缩略图。
pub fn preview_qq_slimming(conn: &Mutex<Connection>, data_root: &Path) -> Result<QqSlimPreview, AppError> {
    let guard = conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let rows = load_rows(&guard)?;
    Ok(summarize(&rows, data_root))
}

fn mtime_ms(path: &Path) -> i64 {
    fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 用户确认后的受控迁移：
/// 1) 在一个 IMMEDIATE 事务内，只处理「旧 qq_scan 缓存桶且未被保护且原文件仍在磁盘」的条目：写入
///    cache_pool_items(status=pending)，再删除对应 stickers 行；任何一步失败整个事务回滚。
/// 2) 事务提交后再清理不再被任何 stickers 引用的 library 原图与 thumbs 缩略图（先查引用计数再删）。
/// 3) 原文件已消失的孤本始终保留在精选主库，不删除、不迁移。
pub fn apply_qq_slimming(conn: &Mutex<Connection>, data_root: &Path) -> Result<QqSlimApplyResult, AppError> {
    let now = now_millis();
    let mut result = QqSlimApplyResult::default();
    let mut deleted_relative: Vec<(String, bool)> = Vec::new();
    {
        let mut guard = conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let tx = guard.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let rows = load_rows(&tx)?;
        for row in rows {
            let Some(bucket_kind) = row.cache_bucket() else { continue; };
            if row.is_protected() {
                continue;
            }
            let original_path = pool::normalize_original_path(&row.source_ref);
            let source = Path::new(&original_path);
            let meta = match fs::metadata(source) {
                Ok(meta) if meta.is_file() => meta,
                _ => {
                    result.kept_orphans += 1;
                    continue;
                }
            };
            let format = match format_detect::detect_file(source).ok().flatten() {
                Some(format) => format,
                None => {
                    result.kept_orphans += 1;
                    continue;
                }
            };
            let inserted = tx.execute(
                "INSERT INTO cache_pool_items (source_id, bucket_kind, original_path, file_size, mtime_ms, format, is_animated, width, height, thumb_rel_path, status, promoted_sticker_id, last_seen_at, created_at) \
                 VALUES (NULL, ?1, ?2, ?3, ?4, ?5, NULL, NULL, NULL, NULL, 'pending', NULL, ?6, ?6) \
                 ON CONFLICT DO NOTHING",
                params![bucket_kind, original_path, meta.len() as i64, mtime_ms(source), format.as_str(), now],
            )?;
            if inserted == 0 {
                result.skipped_conflicts += 1;
                continue;
            }
            let deleted = tx.execute(
                "DELETE FROM stickers WHERE id = ?1 AND source_type = 'qq_scan' AND is_favorite = 0 AND use_count = 0",
                params![row.id],
            )?;
            if deleted != 1 {
                return Err(AppError::internal(format!("瘦身迁移已回滚：记录 {} 在事务中未能安全删除", row.id)));
            }
            result.migrated += 1;
            deleted_relative.push((row.file_path, false));
            deleted_relative.push((row.thumb_path, true));
        }
        tx.commit()?;
    }
    // 事务已提交：只清理不再被任何 stickers 行引用的主库文件。
    let mut handled: HashSet<String> = HashSet::new();
    for (relative, is_thumb) in deleted_relative {
        let rel = relative.trim().trim_start_matches(['/', '\\']).to_string();
        if rel.is_empty() || !handled.insert(rel.to_ascii_lowercase()) {
            continue;
        }
        let Some(path) = safe_join(data_root, &rel) else {
            result.cleanup_failures.push(format!("{rel}: 非法的相对路径，已跳过清理"));
            continue;
        };
        let still_referenced: i64 = {
            let guard = conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.query_row("SELECT COUNT(*) FROM stickers WHERE file_path = ?1 OR thumb_path = ?1", params![relative], |r| r.get(0))?
        };
        if still_referenced > 0 {
            continue;
        }
        match fs::metadata(&path) {
            Ok(meta) if meta.is_file() => {
                let bytes = meta.len() as i64;
                match fs::remove_file(&path) {
                    Ok(()) => {
                        result.released_bytes += bytes;
                        if is_thumb { result.thumb_files_removed += 1; } else { result.library_files_removed += 1; }
                    }
                    Err(err) => result.cleanup_failures.push(format!("{rel}: {err}")),
                }
            }
            _ => {}
        }
    }
    result.preview = preview_qq_slimming(conn, data_root)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Seeded {
        id: i64,
        library: PathBuf,
        thumb: PathBuf,
    }

    fn env() -> (tempfile::TempDir, PathBuf, Mutex<Connection>) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("data");
        fs::create_dir_all(root.join("library")).unwrap();
        fs::create_dir_all(root.join("thumbs")).unwrap();
        let conn = crate::db::open(&root.join("library.db")).unwrap();
        (tmp, root, Mutex::new(conn))
    }

    fn add_category(db: &Mutex<Connection>, name: &str) -> i64 {
        let guard = db.lock().unwrap();
        guard.execute(
            "INSERT INTO categories(name, icon, sort_order, is_system, created_at) VALUES(?1, '', 10, 0, 1)",
            params![name],
        ).unwrap();
        guard.last_insert_rowid()
    }

    fn touch_file(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    fn write_png(path: &Path, seed: u8) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let img = image::RgbaImage::from_pixel(36, 36, image::Rgba([seed, seed.wrapping_add(20), seed.wrapping_add(40), 255]));
        image::DynamicImage::ImageRgba8(img).save_with_format(path, image::ImageFormat::Png).unwrap();
    }

    struct Spec<'a> {
        sha: &'a str,
        source_type: &'a str,
        source_ref: &'a str,
        orig: &'a str,
        name: &'a str,
        alias: &'a str,
        category: Option<i64>,
        favorite: bool,
        use_count: i64,
        library_rel: &'a str,
        thumb_rel: &'a str,
        seed: u8,
    }

    fn seed_sticker(db: &Mutex<Connection>, root: &Path, spec: &Spec<'_>) -> Seeded {
        let library = root.join(spec.library_rel);
        let thumb = root.join(spec.thumb_rel);
        let library_bytes = vec![spec.seed; 128 + spec.seed as usize];
        let thumb_bytes = vec![spec.seed.wrapping_add(7); 40 + spec.seed as usize];
        touch_file(&library, &library_bytes);
        touch_file(&thumb, &thumb_bytes);
        let guard = db.lock().unwrap();
        guard.execute(
            "INSERT INTO stickers(sha256, file_path, thumb_path, orig_filename, format, file_size, name, aliases, source_type, source_ref, use_count, is_favorite, created_at, updated_at) \
             VALUES(?1, ?2, ?3, ?4, 'png', ?5, ?6, ?7, ?8, ?9, ?10, ?11, 1, 1)",
            params![spec.sha, spec.library_rel, spec.thumb_rel, spec.orig, library_bytes.len() as i64, spec.name, spec.alias, spec.source_type, spec.source_ref, spec.use_count, spec.favorite as i64],
        ).unwrap();
        let id = guard.last_insert_rowid();
        if let Some(category_id) = spec.category {
            guard.execute(
                "INSERT OR IGNORE INTO sticker_categories(sticker_id, category_id, created_at) SELECT ?1, id, 1 FROM categories WHERE id = ?2",
                params![id, category_id],
            ).unwrap();
        }
        Seeded { id, library, thumb }
    }

    fn file_size(path: &Path) -> i64 {
        fs::metadata(path).unwrap().len() as i64
    }

    fn relative_files(root: &Path) -> Vec<String> {
        fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
            let Ok(entries) = fs::read_dir(dir) else { return; };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(base, &path, out);
                } else {
                    out.push(path.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        let mut out = Vec::new();
        walk(root, root, &mut out);
        out.sort();
        out
    }

    fn snapshot(db: &Mutex<Connection>, root: &Path) -> (i64, i64, i64, Vec<String>) {
        let guard = db.lock().unwrap();
        let stickers = guard.query_row("SELECT COUNT(*) FROM stickers", [], |r| r.get(0)).unwrap();
        let pool = guard.query_row("SELECT COUNT(*) FROM cache_pool_items", [], |r| r.get(0)).unwrap();
        let cats = guard.query_row("SELECT COUNT(*) FROM categories", [], |r| r.get(0)).unwrap();
        (stickers, pool, cats, relative_files(root))
    }

    #[test]
    fn preview_is_read_only_and_protects_every_kind() {
        let (tmp, root, db) = env();
        let qq = tmp.path().join("qq");
        let recv = qq.join("nt_data/Emoji/emoji-recv/recv-ok.png");
        let market = qq.join("nt_data/Emoji/marketface/m.png");
        let chat = qq.join("nt_data/Pic/Image/Group2/chat-ok.png");
        let thumb = qq.join("123456/personal_emoji/Thumb/thumb-ok.png");
        let ori = qq.join("123456/personal_emoji/Ori/ori-keep.png");
        let fav_src = qq.join("nt_data/Emoji/emoji-recv/fav.png");
        for path in [&recv, &chat, &thumb, &ori, &fav_src] {
            touch_file(path, b"source-fixture");
        }
        let cat_recv = add_category(&db, "QQ接收表情缓存");
        let cat_market = add_category(&db, "QQ商城表情");
        let cat_thumb = add_category(&db, "QQ个人收藏缩略图 - 123456");
        let cat_ori = add_category(&db, "QQ个人收藏 - 123456");
        let cat_custom = add_category(&db, "奶龙");
        let recv_s = recv.to_string_lossy().to_string();
        let market_s = market.to_string_lossy().to_string();
        let chat_s = chat.to_string_lossy().to_string();
        let thumb_s = thumb.to_string_lossy().to_string();
        let ori_s = ori.to_string_lossy().to_string();
        let fav_s = fav_src.to_string_lossy().to_string();

        let eligible_recv = seed_sticker(&db, &root, &Spec { sha: "recv-ok", source_type: "qq_scan", source_ref: &recv_s, orig: "recv-ok.png", name: "recv-ok", alias: "", category: Some(cat_recv), favorite: false, use_count: 0, library_rel: "library/recv-ok.png", thumb_rel: "thumbs/recv-ok.webp", seed: 1 });
        let eligible_thumb = seed_sticker(&db, &root, &Spec { sha: "thumb-ok", source_type: "qq_scan", source_ref: &thumb_s, orig: "thumb-ok.png", name: "thumb-ok", alias: "", category: Some(cat_thumb), favorite: false, use_count: 0, library_rel: "library/thumb-ok.png", thumb_rel: "thumbs/thumb-ok.webp", seed: 2 });
        let eligible_chat = seed_sticker(&db, &root, &Spec { sha: "chat-ok", source_type: "qq_scan", source_ref: &chat_s, orig: "chat-ok.png", name: "chat-ok", alias: "", category: None, favorite: false, use_count: 0, library_rel: "library/chat-ok.png", thumb_rel: "thumbs/chat-ok.webp", seed: 3 });
        let eligible_fallback = seed_sticker(&db, &root, &Spec { sha: "fallback-ok", source_type: "qq_scan", source_ref: &recv_s, orig: "fallback-ok.png", name: "fallback-ok", alias: "", category: Some(cat_recv), favorite: false, use_count: 0, library_rel: "library/fallback-ok.png", thumb_rel: "thumbs/fallback-ok.webp", seed: 4 });
        let orphan = seed_sticker(&db, &root, &Spec { sha: "orphan", source_type: "qq_scan", source_ref: &market_s, orig: "m.png", name: "m", alias: "", category: Some(cat_market), favorite: false, use_count: 0, library_rel: "library/orphan.png", thumb_rel: "thumbs/orphan.webp", seed: 5 });
        let fav = seed_sticker(&db, &root, &Spec { sha: "fav", source_type: "qq_scan", source_ref: &fav_s, orig: "fav.png", name: "fav", alias: "", category: Some(cat_recv), favorite: true, use_count: 0, library_rel: "library/fav.png", thumb_rel: "thumbs/fav.webp", seed: 6 });
        let used = seed_sticker(&db, &root, &Spec { sha: "used", source_type: "qq_scan", source_ref: &fav_s, orig: "used.png", name: "used", alias: "", category: Some(cat_recv), favorite: false, use_count: 3, library_rel: "library/used.png", thumb_rel: "thumbs/used.webp", seed: 7 });
        let custom_cat = seed_sticker(&db, &root, &Spec { sha: "custom-cat", source_type: "qq_scan", source_ref: &fav_s, orig: "custom-cat.png", name: "custom-cat", alias: "", category: Some(cat_custom), favorite: false, use_count: 0, library_rel: "library/custom-cat.png", thumb_rel: "thumbs/custom-cat.webp", seed: 8 });
        let custom_name = seed_sticker(&db, &root, &Spec { sha: "custom-name", source_type: "qq_scan", source_ref: &fav_s, orig: "custom-name.png", name: "我的命名", alias: "", category: Some(cat_recv), favorite: false, use_count: 0, library_rel: "library/custom-name.png", thumb_rel: "thumbs/custom-name.webp", seed: 9 });
        let alias = seed_sticker(&db, &root, &Spec { sha: "alias", source_type: "qq_scan", source_ref: &fav_s, orig: "alias.png", name: "alias", alias: "别名", category: Some(cat_recv), favorite: false, use_count: 0, library_rel: "library/alias.png", thumb_rel: "thumbs/alias.webp", seed: 10 });
        let tagged = seed_sticker(&db, &root, &Spec { sha: "tagged", source_type: "qq_scan", source_ref: &fav_s, orig: "tagged.png", name: "tagged", alias: "", category: Some(cat_recv), favorite: false, use_count: 0, library_rel: "library/tagged.png", thumb_rel: "thumbs/tagged.webp", seed: 11 });
        {
            let guard = db.lock().unwrap();
            guard.execute("INSERT INTO tags(name, color) VALUES('重要', '')", []).unwrap();
            let tag_id = guard.last_insert_rowid();
            guard.execute("INSERT INTO sticker_tags(sticker_id, tag_id) VALUES(?1, ?2)", params![tagged.id, tag_id]).unwrap();
        }
        let manual = seed_sticker(&db, &root, &Spec { sha: "manual", source_type: "manual", source_ref: &recv_s, orig: "manual.png", name: "manual", alias: "", category: None, favorite: false, use_count: 0, library_rel: "library/manual.png", thumb_rel: "thumbs/manual.webp", seed: 12 });
        let drag = seed_sticker(&db, &root, &Spec { sha: "drag", source_type: "drag", source_ref: &recv_s, orig: "drag.png", name: "drag", alias: "", category: None, favorite: false, use_count: 0, library_rel: "library/drag.png", thumb_rel: "thumbs/drag.webp", seed: 13 });
        let ori_row = seed_sticker(&db, &root, &Spec { sha: "ori", source_type: "qq_scan", source_ref: &ori_s, orig: "ori-keep.png", name: "ori-keep", alias: "", category: Some(cat_ori), favorite: false, use_count: 0, library_rel: "library/ori.png", thumb_rel: "thumbs/ori.webp", seed: 14 });
        // source_type 不是 qq_scan 的旧记录即便处于缓存路径也绝不计入 eligible。
        assert_eq!(db.lock().unwrap().query_row("SELECT COUNT(*) FROM stickers", [], |r| r.get::<_, i64>(0)).unwrap(), 14);

        let before = snapshot(&db, &root);
        let preview = preview_qq_slimming(&db, &root).unwrap();
        let after = snapshot(&db, &root);
        assert_eq!(before, after, "只读试算不得改动数据库或任何文件");
        assert!(!root.join("pool_thumbs").exists(), "试算不得创建淘金池缩略图目录");

        let released_library = file_size(&eligible_recv.library) + file_size(&eligible_thumb.library) + file_size(&eligible_chat.library) + file_size(&eligible_fallback.library);
        let released_thumbs = file_size(&eligible_recv.thumb) + file_size(&eligible_thumb.thumb) + file_size(&eligible_chat.thumb) + file_size(&eligible_fallback.thumb);
        assert_eq!(preview.eligible_count, 5);
        assert_eq!(preview.migratable_count, 4);
        assert_eq!(preview.orphan_count, 1);
        assert_eq!(preview.released_library_bytes, released_library);
        assert_eq!(preview.released_thumbs_bytes, released_thumbs);
        assert_eq!(preview.estimated_library_bytes, released_library + file_size(&orphan.library));
        assert_eq!(preview.estimated_thumbs_bytes, released_thumbs + file_size(&orphan.thumb));
        assert_eq!(preview.orphan_library_bytes, file_size(&orphan.library));
        assert_eq!(preview.orphan_thumbs_bytes, file_size(&orphan.thumb));
        assert_eq!(preview.protected_favorite, 1);
        assert_eq!(preview.protected_used, 1);
        assert_eq!(preview.protected_customized, 4);
        assert_eq!(preview.protected_non_qq_scan, 2);
        assert_eq!(preview.protected_total, 8);
        // 显式引用变量避免误把受保护/排除记录算进去。
        let _ = (&fav, &used, &custom_cat, &custom_name, &alias, &tagged, &manual, &drag, &ori_row, &cat_custom);
        assert_eq!(pool_bucket_for_source_ref(&ori_s), None, "个人收藏原图不进淘金池");
        assert_eq!(pool_bucket_for_source_ref(&recv_s), Some("emoji_recv"));
        assert_eq!(pool_bucket_for_source_ref(&market_s), Some("marketface"));
        assert_eq!(pool_bucket_for_source_ref(&chat_s), Some("chat_pic"));
        assert_eq!(pool_bucket_for_source_ref(&thumb_s), Some("personal_thumb"));
    }

    #[test]
    fn apply_migrates_only_unprotected_existing_sources_and_keeps_orphans_shared_and_protected() {
        let (tmp, root, db) = env();
        let qq = tmp.path().join("qq");
        let recv = qq.join("nt_data/Emoji/emoji-recv/a.png");
        let chat = qq.join("nt_data/Pic/Image/Group2/b.png");
        let fav_src = qq.join("nt_data/Emoji/emoji-recv/fav.png");
        let missing = qq.join("nt_data/Emoji/marketface/gone.png");
        for (index, path) in [&recv, &chat, &fav_src].iter().enumerate() {
            write_png(path, 40 + index as u8);
        }
        let recv_s = recv.to_string_lossy().to_string();
        let chat_s = chat.to_string_lossy().to_string();
        let fav_s = fav_src.to_string_lossy().to_string();
        let missing_s = missing.to_string_lossy().to_string();
        let cat_recv = add_category(&db, "QQ接收表情缓存");
        let cat_chat = add_category(&db, "QQ聊天图片缓存");
        let cat_market = add_category(&db, "QQ商城表情");

        let a = seed_sticker(&db, &root, &Spec { sha: "a", source_type: "qq_scan", source_ref: &recv_s, orig: "a.png", name: "a", alias: "", category: Some(cat_recv), favorite: false, use_count: 0, library_rel: "library/a.png", thumb_rel: "thumbs/a.webp", seed: 21 });
        let b = seed_sticker(&db, &root, &Spec { sha: "b", source_type: "qq_scan", source_ref: &chat_s, orig: "b.png", name: "b", alias: "", category: Some(cat_chat), favorite: false, use_count: 0, library_rel: "library/b.png", thumb_rel: "thumbs/shared.webp", seed: 22 });
        let orphan = seed_sticker(&db, &root, &Spec { sha: "orphan", source_type: "qq_scan", source_ref: &missing_s, orig: "gone.png", name: "gone", alias: "", category: Some(cat_market), favorite: false, use_count: 0, library_rel: "library/orphan.png", thumb_rel: "thumbs/orphan.webp", seed: 23 });
        let fav = seed_sticker(&db, &root, &Spec { sha: "fav", source_type: "qq_scan", source_ref: &fav_s, orig: "fav.png", name: "fav", alias: "", category: Some(cat_recv), favorite: true, use_count: 0, library_rel: "library/fav.png", thumb_rel: "thumbs/fav.webp", seed: 24 });
        // 手动记录仍引用 thumbs/shared.webp：清理阶段必须保留它。
        let manual = seed_sticker(&db, &root, &Spec { sha: "manual", source_type: "manual", source_ref: "", orig: "manual.png", name: "manual", alias: "", category: None, favorite: false, use_count: 0, library_rel: "library/manual.png", thumb_rel: "thumbs/shared.webp", seed: 25 });
        let shared_thumb_size = file_size(&b.thumb);
        let expected_released_bytes = file_size(&a.library) + file_size(&a.thumb) + file_size(&b.library);

        let preview = preview_qq_slimming(&db, &root).unwrap();
        assert_eq!((preview.eligible_count, preview.migratable_count, preview.orphan_count), (3, 2, 1));
        assert_eq!(preview.released_library_bytes, file_size(&a.library) + file_size(&b.library));
        assert_eq!(preview.protected_total, 2);

        let result = apply_qq_slimming(&db, &root).unwrap();
        assert_eq!(result.migrated, 2);
        assert_eq!(result.kept_orphans, 1);
        assert_eq!(result.library_files_removed, 2);
        assert_eq!(result.thumb_files_removed, 1);
        assert_eq!(result.skipped_conflicts, 0);
        assert!(result.cleanup_failures.is_empty(), "{result:?}");
        assert_eq!(result.released_bytes, expected_released_bytes);
        assert!(file_size(&manual.library) > 0);
        let _ = shared_thumb_size;

        // 淘金池里有两条 pending 索引，原文件是零拷贝引用。
        {
            let guard = db.lock().unwrap();
            let rows: Vec<(String, String, String, String, Option<i64>, Option<String>)> = guard
                .prepare("SELECT bucket_kind, status, original_path, format, source_id, thumb_rel_path FROM cache_pool_items ORDER BY id").unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).unwrap()
                .map(|r| r.unwrap()).collect();
            assert_eq!(rows.len(), 2);
            assert_eq!((rows[0].0.as_str(), rows[0].1.as_str(), rows[0].2.as_str(), rows[0].3.as_str(), rows[0].4, rows[0].5.as_deref()), ("emoji_recv", "pending", pool::normalize_original_path(&recv_s).as_str(), "png", None, None));
            assert_eq!((rows[1].0.as_str(), rows[1].1.as_str(), rows[1].2.as_str(), rows[1].3.as_str()), ("chat_pic", "pending", pool::normalize_original_path(&chat_s).as_str(), "png"));
            let remaining: Vec<i64> = guard.prepare("SELECT id FROM stickers ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
            assert_eq!(remaining, vec![orphan.id, fav.id, manual.id]);
        }
        assert!(!a.library.exists() && !a.thumb.exists() && !b.library.exists(), "不再被引用的主库原图与缩略图应清理");
        assert!(b.thumb.exists(), "仍被 manual 引用的共享缩略图不得删除");
        assert!(orphan.library.exists() && orphan.thumb.exists(), "孤本原图与缩略图必须保留");
        assert!(fav.library.exists() && fav.thumb.exists() && manual.library.exists(), "受保护记录文件不得删除");
        assert!(recv.is_file() && chat.is_file() && fav_src.is_file(), "QQ 缓存源文件只读，绝不触碰");

        assert_eq!(result.preview.eligible_count, 1);
        assert_eq!(result.preview.migratable_count, 0);
        assert_eq!(result.preview.orphan_count, 1);
        assert_eq!(result.preview.protected_total, 2);
        assert_eq!(result.preview.protected_non_qq_scan, 1);
        assert_eq!(result.preview.protected_favorite, 1);
        assert_eq!(result.preview.released_library_bytes, 0);

        // 二次执行幂等：只剩孤本被跳过，不再迁移或删除任何东西。
        let again = apply_qq_slimming(&db, &root).unwrap();
        assert_eq!((again.migrated, again.kept_orphans, again.library_files_removed, again.thumb_files_removed, again.released_bytes), (0, 1, 0, 0, 0));
        {
            let guard = db.lock().unwrap();
            assert_eq!(guard.query_row("SELECT COUNT(*) FROM cache_pool_items", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
            assert_eq!(guard.query_row("SELECT COUNT(*) FROM stickers", [], |r| r.get::<_, i64>(0)).unwrap(), 3);
        }
        assert!(orphan.library.exists() && orphan.thumb.exists());
    }

    #[test]
    fn apply_skips_pool_path_conflicts_without_deleting_the_sticker() {
        let (tmp, root, db) = env();
        let qq = tmp.path().join("qq");
        let recv = qq.join("nt_data/Emoji/emoji-recv/dup.png");
        // 必须是真实可识别魔数的图片，池索引与迁移才会接收。
        let img = image::RgbaImage::from_pixel(36, 36, image::Rgba([10, 20, 30, 255]));
        if let Some(parent) = recv.parent() { fs::create_dir_all(parent).unwrap(); }
        image::DynamicImage::ImageRgba8(img).save_with_format(&recv, image::ImageFormat::Png).unwrap();
        let recv_s = recv.to_string_lossy().to_string();
        let cat_recv = add_category(&db, "QQ接收表情缓存");
        let row = seed_sticker(&db, &root, &Spec { sha: "dup", source_type: "qq_scan", source_ref: &recv_s, orig: "dup.png", name: "dup", alias: "", category: Some(cat_recv), favorite: false, use_count: 0, library_rel: "library/dup.png", thumb_rel: "thumbs/dup.webp", seed: 31 });
        let indexed = pool::index_cache_directory(&db, None, recv.parent().unwrap(), "emoji_recv").unwrap();
        assert_eq!(indexed.indexed, 1);
        let result = apply_qq_slimming(&db, &root).unwrap();
        assert_eq!((result.migrated, result.kept_orphans, result.skipped_conflicts), (0, 0, 1));
        assert!(row.library.exists() && row.thumb.exists(), "冲突跳过的记录不得被删除或失去文件");
        {
            let guard = db.lock().unwrap();
            let sticker_count: i64 = guard.query_row("SELECT COUNT(*) FROM stickers WHERE id = ?1", params![row.id], |r| r.get(0)).unwrap();
            assert_eq!(sticker_count, 1);
            let pool_count: i64 = guard.query_row("SELECT COUNT(*) FROM cache_pool_items", [], |r| r.get(0)).unwrap();
            assert_eq!(pool_count, 1);
        }
        assert!(recv.is_file());
    }
}
