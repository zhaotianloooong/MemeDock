//! 外部拖入导入：在同一套去重入库管线上做「按目标补挂」，不改变去重键、源文件只读或任何同步入口。
//!
//! 新图先走既有 importer（仅入库、不指定分类），随后以追加语义补上目标分类 / 标签 / 收藏；
//! 库内完全重复的图同样补挂，但回收站里的重复图一律保持原状并在结果里明确标出。

use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::core::importer::{self, ImportFileError, ImportReport};
use crate::db::queries;
use crate::error::AppError;

/// 本次拖放的目标：最多一个分类、任意多个标签、可选收藏；全缺省即仅收入主库。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DropImportTarget {
    pub category_id: Option<i64>,
    pub tag_ids: Vec<i64>,
    pub favorite: bool,
}

impl DropImportTarget {
    fn is_empty(&self) -> bool {
        self.category_id.is_none() && self.tag_ids.is_empty() && !self.favorite
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DropDuplicateStatus {
    /// 库内已有；本次成功补挂了至少一项新归属 / 收藏。
    Supplemented,
    /// 库内已有；原有状态已经满足目标（或本次仅入库），没有改动任何数据。
    Unchanged,
    /// 库内已有但仍在回收站：不改状态、不补挂，只提示。
    Trashed,
    /// 补挂时发生数据库错误，明细写在 report.errors。
    Failed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DropDuplicateDetail {
    pub path: String,
    pub existing_id: i64,
    pub existing_name: String,
    pub status: DropDuplicateStatus,
    pub added_category_ids: Vec<i64>,
    pub added_tag_ids: Vec<i64>,
    pub favorite_added: bool,
}

/// 对拖入命令返回的扩展报告；扁平保留 ImportReport 的全部字段，旧导入组件仍可正常消费。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DropImportReport {
    #[serde(flatten)]
    pub import: ImportReport,
    /// 归一化后的实际目标（标签 id 已去重），供前端准确描述结果。
    pub target: DropImportTarget,
    pub existing_supplemented: usize,
    pub existing_unchanged: usize,
    pub existing_trashed: usize,
    pub duplicate_details: Vec<DropDuplicateDetail>,
}

#[derive(Debug, Default)]
struct TargetDelta {
    added_category_ids: Vec<i64>,
    added_tag_ids: Vec<i64>,
    favorite_added: bool,
}

impl TargetDelta {
    fn changed(&self) -> bool {
        !self.added_category_ids.is_empty() || !self.added_tag_ids.is_empty() || self.favorite_added
    }
}

fn lock_db(conn: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    conn.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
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

/// 入库前一次性校验目标：目标已失效时整批拒绝，不产生半成品入库。
fn validate_target(conn: &Connection, target: &DropImportTarget) -> Result<(), AppError> {
    if let Some(category_id) = target.category_id {
        if queries::find_category(conn, category_id)?.is_none() {
            return Err(AppError::coded("category_not_found", "目标分类已不存在，本次未导入任何图片"));
        }
    }
    for tag_id in &target.tag_ids {
        let exists: Option<i64> = conn.query_row("SELECT id FROM tags WHERE id = ?1", [tag_id], |row| row.get(0)).optional()?;
        if exists.is_none() {
            return Err(AppError::coded("tag_not_found", "目标标签已不存在，本次未导入任何图片"));
        }
    }
    Ok(())
}

/// 以追加语义把目标写到一张表情上；绝不删除既有分类、标签或取消收藏，也绝不恢复 / 修改回收站记录。
fn apply_target(conn: &Connection, sticker_id: i64, target: &DropImportTarget, now: i64) -> Result<TargetDelta, AppError> {
    let tx = conn.unchecked_transaction()?;
    let state: Option<(i64, i64)> = tx
        .query_row("SELECT is_trashed, is_favorite FROM stickers WHERE id = ?1", [sticker_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((is_trashed, is_favorite)) = state else {
        return Err(AppError::coded("sticker_not_found", "库内已有记录不存在或已被删除"));
    };
    if is_trashed != 0 {
        return Ok(TargetDelta::default());
    }
    let mut delta = TargetDelta::default();
    if let Some(category_id) = target.category_id {
        let added = tx.execute(
            "INSERT OR IGNORE INTO sticker_categories (sticker_id, category_id, created_at) VALUES (?1, ?2, ?3)",
            params![sticker_id, category_id, now],
        )?;
        if added > 0 {
            delta.added_category_ids.push(category_id);
        }
    }
    for tag_id in &target.tag_ids {
        let added = tx.execute(
            "INSERT OR IGNORE INTO sticker_tags (sticker_id, tag_id) VALUES (?1, ?2)",
            params![sticker_id, tag_id],
        )?;
        if added > 0 {
            delta.added_tag_ids.push(*tag_id);
        }
    }
    if target.favorite && is_favorite == 0 {
        tx.execute("UPDATE stickers SET is_favorite = 1 WHERE id = ?1", [sticker_id])?;
        delta.favorite_added = true;
    }
    if delta.changed() {
        tx.execute("UPDATE stickers SET updated_at = ?1 WHERE id = ?2", params![now, sticker_id])?;
    }
    tx.commit()?;
    Ok(delta)
}

/// 拖入专用入口：保留 import_files 给其它调用方的原语义，新命令只在这里追加目标与详细结果。
pub fn import_dropped_files(
    conn: &Mutex<Connection>,
    data_root: &Path,
    paths: &[String],
    target: DropImportTarget,
) -> Result<DropImportReport, AppError> {
    let target = DropImportTarget {
        category_id: target.category_id,
        tag_ids: unique_ids(&target.tag_ids),
        favorite: target.favorite,
    };
    {
        let db = lock_db(conn);
        validate_target(&db, &target)?;
    }

    // 沿用统一管线：魔数 / 大小过滤、SHA-256 查重、缩略图与原子落盘都不变；不指定分类确保目标只追加一次。
    let mut import = importer::import_files(conn, data_root, paths, None, "drag");
    let target_active = !target.is_empty();
    let now = now_millis();
    let mut duplicate_details = Vec::new();

    if !paths.is_empty() {
        let db = lock_db(conn);
        // 新入库的表情：追加目标并刷新返回的 DTO，让前端 / 结果明细拿到最终归属。
        if target_active {
            for dto in import.imported.iter_mut() {
                match apply_target(&db, dto.id, &target, now) {
                    Ok(_) => {
                        if let Some(mut refreshed) = queries::find_by_id(&db, dto.id)? {
                            queries::fill_abs_paths(&mut refreshed, data_root);
                            *dto = refreshed;
                        }
                    }
                    Err(err) => import.errors.push(ImportFileError {
                        path: dto.orig_filename.clone(),
                        code: "target_update_failed".to_string(),
                        message: format!("新图已收入主库，但补充目标失败：{err}"),
                    }),
                }
            }
        }

        // 库内完全重复的图：逐个按同一目标补挂。先复制列表，避免与后面的错误明细可变借用冲突。
        let duplicates: Vec<(String, i64)> = import.duplicates.iter().map(|dup| (dup.path.clone(), dup.existing_id)).collect();
        for (path, existing_id) in duplicates {
            let existing = queries::find_by_id(&db, existing_id)?;
            let Some(existing) = existing else {
                let message = "库内重复记录已不存在，无法补充目标";
                import.errors.push(ImportFileError { path: path.clone(), code: "sticker_not_found".to_string(), message: message.to_string() });
                duplicate_details.push(DropDuplicateDetail {
                    path,
                    existing_id,
                    existing_name: String::new(),
                    status: DropDuplicateStatus::Failed,
                    added_category_ids: Vec::new(),
                    added_tag_ids: Vec::new(),
                    favorite_added: false,
                });
                continue;
            };
            let existing_name = if existing.name.trim().is_empty() { existing.orig_filename.clone() } else { existing.name.clone() };
            if existing.is_trashed {
                duplicate_details.push(DropDuplicateDetail {
                    path,
                    existing_id,
                    existing_name,
                    status: DropDuplicateStatus::Trashed,
                    added_category_ids: Vec::new(),
                    added_tag_ids: Vec::new(),
                    favorite_added: false,
                });
                continue;
            }
            if !target_active {
                duplicate_details.push(DropDuplicateDetail {
                    path,
                    existing_id,
                    existing_name,
                    status: DropDuplicateStatus::Unchanged,
                    added_category_ids: Vec::new(),
                    added_tag_ids: Vec::new(),
                    favorite_added: false,
                });
                continue;
            }
            match apply_target(&db, existing_id, &target, now) {
                Ok(delta) if delta.changed() => duplicate_details.push(DropDuplicateDetail {
                    path,
                    existing_id,
                    existing_name,
                    status: DropDuplicateStatus::Supplemented,
                    added_category_ids: delta.added_category_ids,
                    added_tag_ids: delta.added_tag_ids,
                    favorite_added: delta.favorite_added,
                }),
                Ok(_) => duplicate_details.push(DropDuplicateDetail {
                    path,
                    existing_id,
                    existing_name,
                    status: DropDuplicateStatus::Unchanged,
                    added_category_ids: Vec::new(),
                    added_tag_ids: Vec::new(),
                    favorite_added: false,
                }),
                Err(err) => {
                    import.errors.push(ImportFileError {
                        path: path.clone(),
                        code: "target_update_failed".to_string(),
                        message: format!("库内已有这张图，但补充目标失败：{err}"),
                    });
                    duplicate_details.push(DropDuplicateDetail {
                        path,
                        existing_id,
                        existing_name,
                        status: DropDuplicateStatus::Failed,
                        added_category_ids: Vec::new(),
                        added_tag_ids: Vec::new(),
                        favorite_added: false,
                    });
                }
            }
        }
    }

    let existing_supplemented = duplicate_details.iter().filter(|d| d.status == DropDuplicateStatus::Supplemented).count();
    let existing_unchanged = duplicate_details.iter().filter(|d| d.status == DropDuplicateStatus::Unchanged).count();
    let existing_trashed = duplicate_details.iter().filter(|d| d.status == DropDuplicateStatus::Trashed).count();

    Ok(DropImportReport { import, target, existing_supplemented, existing_unchanged, existing_trashed, duplicate_details })
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};

    struct DropEnv {
        _tmp: tempfile::TempDir,
        data_root: PathBuf,
        source_dir: PathBuf,
        db: Mutex<Connection>,
    }

    impl DropEnv {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let data_root = tmp.path().join("data");
            let source_dir = tmp.path().join("source");
            for dir in [data_root.join("library"), data_root.join("thumbs"), data_root.join("trash"), source_dir.clone()] {
                fs::create_dir_all(dir).unwrap();
            }
            let conn = crate::db::open(&data_root.join("library.db")).unwrap();
            Self { _tmp: tmp, data_root, source_dir, db: Mutex::new(conn) }
        }

        fn write_png(&self, name: &str, seed: u8) -> String {
            let path = self.source_dir.join(name);
            let img = RgbaImage::from_fn(24, 16, |x, y| {
                Rgba([seed.wrapping_add((x * 7) as u8), seed.wrapping_add((y * 11) as u8), seed.wrapping_mul(3), 255])
            });
            DynamicImage::ImageRgba8(img).save_with_format(&path, ImageFormat::Png).unwrap();
            path.to_string_lossy().into_owned()
        }

        fn category(&self, name: &str) -> i64 {
            let db = lock_db(&self.db);
            db.execute(
                "INSERT INTO categories (name, icon, sort_order, is_system, created_at) VALUES (?1, 'folder', 100, 0, 1000)",
                params![name],
            ).unwrap();
            db.last_insert_rowid()
        }

        fn tag(&self, name: &str) -> i64 {
            let db = lock_db(&self.db);
            db.execute("INSERT INTO tags (name, color) VALUES (?1, '#abcdef')", params![name]).unwrap();
            db.last_insert_rowid()
        }

        fn drop_paths(&self, paths: &[String], target: DropImportTarget) -> Result<DropImportReport, AppError> {
            import_dropped_files(&self.db, &self.data_root, paths, target)
        }

        fn sticker(&self, id: i64) -> queries::StickerDto {
            let mut dto = queries::find_by_id(&lock_db(&self.db), id).unwrap().expect("sticker must exist");
            queries::fill_abs_paths(&mut dto, &self.data_root);
            dto
        }

        fn tag_ids(&self, id: i64) -> Vec<i64> {
            let mut tags: Vec<i64> = self.sticker(id).tags.into_iter().map(|tag| tag.id).collect();
            tags.sort_unstable();
            tags
        }

        fn count(&self, sql: &str) -> i64 {
            lock_db(&self.db).query_row(sql, [], |row| row.get(0)).unwrap()
        }
    }

    #[test]
    fn new_drops_follow_each_target_and_never_force_a_category() {
        let env = DropEnv::new();
        let cat_a = env.category("猫咪");
        let cat_b = env.category("工作");
        let t1 = env.tag("开心");
        let t2 = env.tag("日常");
        let paths: Vec<String> = ["a.png", "b.png", "c.png", "d.png"].iter().enumerate().map(|(i, name)| env.write_png(name, (i + 1) as u8)).collect();

        // 自定义分类 + 多标签 + 收藏：三者同时生效。
        let report = env.drop_paths(&paths[..1], DropImportTarget { category_id: Some(cat_a), tag_ids: vec![t2, t1, t2], favorite: true }).unwrap();
        assert_eq!(report.import.imported.len(), 1);
        assert!(report.import.duplicates.is_empty());
        assert_eq!(report.target.tag_ids, vec![t2, t1], "重复的标签目标应归一化");
        let a = env.sticker(report.import.imported[0].id);
        assert_eq!(a.category_ids, vec![cat_a]);
        assert_eq!(env.tag_ids(a.id), vec![t1.min(t2), t1.max(t2)]);
        assert!(a.is_favorite);
        assert!(!a.is_trashed);
        assert!(Path::new(&a.file_abs_path).is_file(), "返回给前端的新图 DTO 应带可用的绝对路径");
        assert!(Path::new(&paths[0]).is_file(), "拖入只读取源图，不移动或删除原文件");

        // 收藏视图：标星但不塞进任何分类。
        let report = env.drop_paths(&paths[1..2], DropImportTarget { favorite: true, ..Default::default() }).unwrap();
        let b = env.sticker(report.import.imported[0].id);
        assert!(b.is_favorite);
        assert!(b.category_ids.is_empty());
        assert!(b.tags.is_empty());
        assert_eq!(b.category_name, "无分类");

        // 分类 + 单标签。
        let report = env.drop_paths(&paths[2..3], DropImportTarget { category_id: Some(cat_b), tag_ids: vec![t1], favorite: false }).unwrap();
        let c = env.sticker(report.import.imported[0].id);
        assert_eq!(c.category_ids, vec![cat_b]);
        assert_eq!(env.tag_ids(c.id), vec![t1]);
        assert!(!c.is_favorite);

        // 全部 / 最近 / 常用 / 淘金池的未指定目标：仅入库，无分类、无标签、不收藏。
        let report = env.drop_paths(&paths[3..4], DropImportTarget::default()).unwrap();
        let d = env.sticker(report.import.imported[0].id);
        assert!(d.category_ids.is_empty() && d.tags.is_empty() && !d.is_favorite && !d.is_trashed);
        assert_eq!(report.target, DropImportTarget::default());

        assert_eq!(env.count("SELECT COUNT(*) FROM sticker_categories"), 2);
        assert_eq!(env.count("SELECT COUNT(*) FROM sticker_tags"), 3);
        assert_eq!(env.count("SELECT COUNT(*) FROM stickers WHERE is_favorite = 1 AND is_trashed = 0"), 2);
    }

    #[test]
    fn duplicate_drop_supplements_categories_tags_and_favorite_without_losing_existing_data() {
        let env = DropEnv::new();
        let cat_a = env.category("旧分类");
        let cat_b = env.category("新分类");
        let t1 = env.tag("旧标签");
        let t2 = env.tag("新标签");
        let original = env.write_png("original.png", 21);
        let first = env.drop_paths(&[original.clone()], DropImportTarget { category_id: Some(cat_a), tag_ids: vec![t1], favorite: false }).unwrap();
        let id = first.import.imported[0].id;

        // 用户后来维护的别名、名称、使用次数等元数据不能被补挂触碰。
        {
            let db = lock_db(&env.db);
            db.execute("UPDATE stickers SET name = '我的猫猫', aliases = '咪咪,主子', ocr_text = '保留文字', use_count = 7, is_pinned = 1, last_used_at = 123456, updated_at = 5555 WHERE id = ?1", [id]).unwrap();
        }
        // 不同路径、相同字节的完全重复图。
        let copy = env.write_png("copy-with-other-name.png", 21);
        let report = env.drop_paths(&[copy.clone()], DropImportTarget { category_id: Some(cat_b), tag_ids: vec![t2, t1], favorite: true }).unwrap();
        assert!(report.import.imported.is_empty());
        assert_eq!(report.import.duplicates.len(), 1);
        assert_eq!(report.existing_supplemented, 1);
        assert_eq!(report.existing_unchanged, 0);
        assert_eq!(report.existing_trashed, 0);
        let detail = &report.duplicate_details[0];
        assert_eq!(detail.status, DropDuplicateStatus::Supplemented);
        assert_eq!((detail.existing_id, detail.existing_name.as_str()), (id, "我的猫猫"));
        assert_eq!(detail.added_category_ids, vec![cat_b]);
        assert_eq!(detail.added_tag_ids, vec![t2]);
        assert!(detail.favorite_added);

        let dto = env.sticker(id);
        assert_eq!(dto.category_ids, vec![cat_a, cat_b], "追加新分类，不顶掉旧分类");
        assert_eq!(env.tag_ids(id), vec![t1.min(t2), t1.max(t2)]);
        assert!(dto.is_favorite);
        assert_eq!((dto.name.as_str(), dto.aliases.as_str(), dto.ocr_text.as_str()), ("我的猫猫", "咪咪,主子", "保留文字"));
        assert_eq!((dto.use_count, dto.is_pinned, dto.last_used_at), (7, true, Some(123456)));
        assert!(dto.updated_at > 5555);
        assert_eq!(env.count("SELECT COUNT(*) FROM stickers"), 1, "重复图不生成第二条主库记录");
        assert!(Path::new(&copy).is_file(), "补挂不会移动或删除用户的重复源文件");

        // 再次拖入到已经满足的目标：报告为未改动，不重复补挂、不改 updated_at。
        let updated_at = dto.updated_at;
        let again = env.drop_paths(&[copy], DropImportTarget { category_id: Some(cat_b), tag_ids: vec![t2, t1], favorite: true }).unwrap();
        assert_eq!((again.existing_supplemented, again.existing_unchanged, again.existing_trashed), (0, 1, 0));
        assert_eq!(again.duplicate_details[0].status, DropDuplicateStatus::Unchanged);
        assert!(again.duplicate_details[0].added_category_ids.is_empty() && again.duplicate_details[0].added_tag_ids.is_empty());
        assert!(!again.duplicate_details[0].favorite_added);
        let after = env.sticker(id);
        assert_eq!(after.updated_at, updated_at);
        assert_eq!(after.category_ids, vec![cat_a, cat_b]);
    }

    #[test]
    fn duplicate_in_trash_is_explicitly_reported_and_never_resurrected_or_modified() {
        let env = DropEnv::new();
        let cat_a = env.category("原分类");
        let cat_b = env.category("目标分类");
        let t1 = env.tag("原有标签");
        let t2 = env.tag("新标签");
        let original = env.write_png("trashed.png", 33);
        let first = env.drop_paths(&[original.clone()], DropImportTarget { category_id: Some(cat_a), tag_ids: vec![t1], favorite: true }).unwrap();
        let id = first.import.imported[0].id;
        {
            let db = lock_db(&env.db);
            db.execute("UPDATE stickers SET is_trashed = 1, updated_at = 8888 WHERE id = ?1", [id]).unwrap();
        }
        let before = env.sticker(id);
        let copy = env.write_png("trashed-copy.png", 33);
        let report = env.drop_paths(&[copy.clone()], DropImportTarget { category_id: Some(cat_b), tag_ids: vec![t2], favorite: true }).unwrap();
        assert_eq!((report.existing_supplemented, report.existing_unchanged, report.existing_trashed), (0, 0, 1));
        assert_eq!(report.duplicate_details.len(), 1);
        assert_eq!(report.duplicate_details[0].status, DropDuplicateStatus::Trashed);
        assert_eq!(report.duplicate_details[0].existing_id, id);
        assert!(report.duplicate_details[0].added_category_ids.is_empty() && report.duplicate_details[0].added_tag_ids.is_empty());
        assert!(!report.duplicate_details[0].favorite_added);
        assert!(report.import.imported.is_empty() && report.import.errors.is_empty());
        let after = env.sticker(id);
        assert!(after.is_trashed, "回收站里的重复图不会被静默恢复");
        assert_eq!(after.category_ids, before.category_ids, "不补挂新分类");
        assert_eq!(env.tag_ids(id), before.tags.iter().map(|t| t.id).collect::<Vec<_>>(), "不补挂新标签");
        assert_eq!((after.is_favorite, after.updated_at), (before.is_favorite, before.updated_at));
        assert_eq!(env.count("SELECT COUNT(*) FROM stickers"), 1);
        assert!(Path::new(&copy).is_file());
    }

    #[test]
    fn mixed_batch_uses_one_target_for_every_file_and_reports_filtered_and_existing_counts() {
        let env = DropEnv::new();
        let cat_a = env.category("目标");
        let cat_b = env.category("目标（不应被替换掉）");
        let t1 = env.tag("甲");
        let t2 = env.tag("乙");
        let old_path = env.write_png("old.png", 41);
        let old_report = env.drop_paths(&[old_path], DropImportTarget { category_id: Some(cat_b), ..Default::default() }).unwrap();
        let old_id = old_report.import.imported[0].id;
        let new_one = env.write_png("new-one.png", 42);
        let new_two = env.write_png("new-two.png", 43);
        let duplicate = env.write_png("old-copy.png", 41);
        let not_image = env.source_dir.join("readme.txt");
        fs::write(&not_image, "not an image").unwrap();
        let target = DropImportTarget { category_id: Some(cat_a), tag_ids: vec![t1, t2], favorite: true };
        let paths = vec![new_one.clone(), not_image.to_string_lossy().into_owned(), duplicate.clone(), new_two.clone()];
        let report = env.drop_paths(&paths, target.clone()).unwrap();
        assert_eq!(report.import.imported.len(), 2);
        assert_eq!(report.import.duplicates.len(), 1);
        assert_eq!(report.import.errors.len(), 1, "非图片沿用既有的不支持格式提示");
        assert_eq!(report.import.errors[0].code, "unsupported_format");
        assert!(report.import.filtered.is_empty());
        assert_eq!((report.existing_supplemented, report.existing_unchanged, report.existing_trashed), (1, 0, 0));
        for item in &report.import.imported {
            let saved = env.sticker(item.id);
            assert_eq!(saved.category_ids, vec![cat_a]);
            assert_eq!(env.tag_ids(item.id), vec![t1.min(t2), t1.max(t2)]);
            assert!(saved.is_favorite && !saved.is_trashed);
            let source = if saved.orig_filename.contains("one") { &new_one } else { &new_two };
            assert!(Path::new(source).is_file());
        }
        let old = env.sticker(old_id);
        let mut expected_categories = vec![cat_a, cat_b];
        expected_categories.sort_unstable();
        assert_eq!(old.category_ids, expected_categories);
        assert_eq!(env.tag_ids(old_id), vec![t1.min(t2), t1.max(t2)]);
        assert!(old.is_favorite);
        assert!(Path::new(&duplicate).is_file());
        assert_eq!(env.count("SELECT COUNT(*) FROM stickers"), 3);

        // 新命令的 JSON 形状：camelCase、扁平合并 ImportReport、目标与补挂计数都可供前端直接读取。
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["existingSupplemented"], 1);
        assert_eq!(json["existingTrashed"], 0);
        assert_eq!(json["imported"].as_array().unwrap().len(), 2);
        assert_eq!(json["duplicateDetails"][0]["status"], "supplemented");
        assert_eq!(json["target"]["favorite"], true);
        assert_eq!(json["target"]["categoryId"], cat_a);
        assert_eq!(json["target"]["tagIds"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn stale_category_or_tag_target_is_rejected_before_any_import_or_mutation() {
        let env = DropEnv::new();
        let cat_a = env.category("已删除前");
        let t1 = env.tag("待删除");
        let existing = env.write_png("existing.png", 51);
        let first = env.drop_paths(&[existing.clone()], DropImportTarget { category_id: Some(cat_a), tag_ids: vec![t1], ..Default::default() }).unwrap();
        let id = first.import.imported[0].id;
        let fresh = env.write_png("fresh.png", 52);
        let copy = env.write_png("copy.png", 51);

        let err = env.drop_paths(&[fresh.clone(), copy.clone()], DropImportTarget { category_id: Some(999_999), tag_ids: vec![t1], favorite: true }).unwrap_err();
        assert_eq!(err.code(), "category_not_found");
        let err = env.drop_paths(&[fresh.clone(), copy.clone()], DropImportTarget { category_id: Some(cat_a), tag_ids: vec![t1, 999_999], favorite: true }).unwrap_err();
        assert_eq!(err.code(), "tag_not_found");

        assert_eq!(env.count("SELECT COUNT(*) FROM stickers"), 1, "目标失效时整批拒绝，连新图也不入库");
        let saved = env.sticker(id);
        assert_eq!(saved.category_ids, vec![cat_a]);
        assert_eq!(env.tag_ids(id), vec![t1]);
        assert!(!saved.is_favorite);
        assert!(Path::new(&fresh).is_file());
    }

    #[test]
    fn unmatched_plain_drop_still_records_duplicate_as_unchanged_without_touching_it() {
        let env = DropEnv::new();
        let cat = env.category("保持");
        let path = env.write_png("plain.png", 61);
        let first = env.drop_paths(&[path.clone()], DropImportTarget { category_id: Some(cat), favorite: true, ..Default::default() }).unwrap();
        let id = first.import.imported[0].id;
        let before = env.sticker(id);
        let report = env.drop_paths(&[path], DropImportTarget::default()).unwrap();
        assert_eq!((report.existing_supplemented, report.existing_unchanged, report.existing_trashed), (0, 1, 0));
        let after = env.sticker(id);
        assert!(after.is_favorite, "仅入库目标不会取消已有收藏");
        assert_eq!(after.category_ids, before.category_ids);
        assert_eq!(after.updated_at, before.updated_at);
    }
}
