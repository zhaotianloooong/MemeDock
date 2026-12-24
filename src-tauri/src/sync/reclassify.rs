//! 旧库 `qq_scan` 表情的一键来源重分拣：只读 `source_ref` 试算，确认后只追加目标分类归属 / `updated_at`（v7 多分类，不覆盖其它分类）。
//! 不删除文件、不解码图片、不改来源路径；无法识别的目录与缺少来源的记录保留原位。
use std::collections::HashMap;

use rusqlite::Connection;
use serde::Serialize;

use super::qq_buckets::{classify_source_ref, extract_account_from_path, QqCategoryKind};
use crate::db::queries;
use crate::error::AppError;

const BUCKETS: [QqCategoryKind; 5] = [
    QqCategoryKind::PersonalOriginal,
    QqCategoryKind::PersonalThumbnail,
    QqCategoryKind::ReceivedCache,
    QqCategoryKind::Marketface,
    QqCategoryKind::ChatImage,
];
const SAMPLE_LIMIT: usize = 8;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReclassifyBucketDto {
    /// 稳定且唯一的桶键：优先绑定分类 ID，否则按来源类别/QQ 号区分。
    pub bucket_key: String,
    pub category_kind: QqCategoryKind,
    pub account: Option<String>,
    pub target_category_name: String,
    pub icon: String,
    /// 预览只读，不创建分类；为 None 表示确认执行时会自动创建。
    pub existing_category_id: Option<i64>,
    pub matched_count: usize,
    pub move_count: usize,
    pub already_in_place_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReclassifySampleDto {
    pub id: i64,
    pub source_ref: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QqReclassifyPreviewDto {
    pub total_qq_stickers: usize,
    pub with_source_ref: usize,
    pub missing_source_ref: usize,
    pub matched_count: usize,
    pub movable_count: usize,
    pub already_in_place_count: usize,
    /// 无法判定来源（含缺少 source_ref）而保留原位的数量。
    pub retained_count: usize,
    pub buckets: Vec<ReclassifyBucketDto>,
    pub retained_samples: Vec<ReclassifySampleDto>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReclassifyCreatedCategoryDto {
    pub id: i64,
    pub name: String,
    pub icon: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QqReclassifyApplyResult {
    pub moved_count: usize,
    pub created_categories: Vec<ReclassifyCreatedCategoryDto>,
    /// 应用后的最新试算：应显示 0 张待移动，其余进入原位/保留。
    pub preview: QqReclassifyPreviewDto,
}

fn bucket_index(kind: QqCategoryKind) -> Option<usize> {
    BUCKETS.iter().position(|candidate| *candidate == kind)
}

fn path_compare_key(raw: &str) -> String {
    raw.trim().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

fn load_bindings(conn: &Connection) -> Result<Vec<(String, i64)>, AppError> {
    let mut stmt = conn.prepare("SELECT path, target_category_id FROM sync_sources WHERE source_type = 'qq_scan' AND target_category_id IS NOT NULL ORDER BY id ASC")?;
    let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// 对某条已入库来源路径计算重分拣桶。绑定分类仍存在时优先沿用（即使已改名）；
/// 只有目标分类被删或该源从未绑定时才按目录类别 + QQ 号生成默认建议名。
fn resolve_bucket(conn: &Connection, bindings: &[(String, i64)], source_ref: &str) -> Result<Option<ReclassifyBucketDto>, AppError> {
    let Some(kind) = classify_source_ref(source_ref).and_then(bucket_index).map(|index| BUCKETS[index]) else { return Ok(None); };
    let account = if kind.is_personal() { extract_account_from_path(source_ref) } else { None };
    let ref_key = path_compare_key(source_ref);
    let mut bound: Option<(usize, i64)> = None;
    for (stored_path, category_id) in bindings {
        let dir_key = path_compare_key(stored_path);
        if dir_key.is_empty() { continue; }
        let inside = ref_key == dir_key || ref_key.strip_prefix(&dir_key).is_some_and(|rest| rest.starts_with('\\'));
        if inside && bound.map_or(true, |(best_len, _)| dir_key.len() > best_len) {
            bound = Some((dir_key.len(), *category_id));
        }
    }
    if let Some((_, category_id)) = bound {
        if let Some(category) = queries::find_category(conn, category_id)? {
            let icon = if category.icon.trim().is_empty() { kind.icon().to_string() } else { category.icon };
            return Ok(Some(ReclassifyBucketDto {
                bucket_key: format!("bound:{category_id}"),
                category_kind: kind,
                account,
                target_category_name: category.name,
                icon,
                existing_category_id: Some(category.id),
                matched_count: 0,
                move_count: 0,
                already_in_place_count: 0,
            }));
        }
    }
    let target_category_name = kind.suggested_category_name_for(account.as_deref());
    let existing_category_id = queries::find_category_by_name(conn, &target_category_name)?.map(|category| category.id);
    let bucket_key = format!("unbound:{kind:?}:{}", account.as_deref().unwrap_or(""));
    let bucket = ReclassifyBucketDto {
        bucket_key,
        category_kind: kind,
        account,
        target_category_name,
        icon: kind.icon().to_string(),
        existing_category_id,
        matched_count: 0,
        move_count: 0,
        already_in_place_count: 0,
    };
    Ok(Some(bucket))
}

/// 返回 (sticker_id, 当前所属分类 id 列表, source_ref)。
fn load_qq_rows(conn: &Connection) -> Result<Vec<(i64, Vec<i64>, String)>, AppError> {
    let mut stmt = conn.prepare("SELECT id, COALESCE(source_ref, '') FROM stickers WHERE source_type = 'qq_scan' ORDER BY id ASC")?;
    let rows = stmt.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Vec::with_capacity(rows.len());
    for (id, source_ref) in rows {
        out.push((id, queries::sticker_category_ids(conn, id)?, source_ref));
    }
    Ok(out)
}

/// 只读试算。不会创建分类、修改表情或接触原文件。
pub fn preview_qq_reclassify(conn: &Connection) -> Result<QqReclassifyPreviewDto, AppError> {
    let bindings = load_bindings(conn)?;
    let mut buckets: Vec<ReclassifyBucketDto> = Vec::new();
    let rows = load_qq_rows(conn)?;
    let mut total_qq_stickers = 0usize;
    let mut with_source_ref = 0usize;
    let mut missing_source_ref = 0usize;
    let mut matched_count = 0usize;
    let mut movable_count = 0usize;
    let mut already_in_place_count = 0usize;
    let mut retained_count = 0usize;
    let mut retained_samples = Vec::new();
    for (id, category_ids, source_ref) in &rows {
        let _ = category_ids;
        total_qq_stickers += 1;
        let mut keep_sample = |reason: &str| {
            if retained_samples.len() < SAMPLE_LIMIT {
                retained_samples.push(ReclassifySampleDto { id: *id, source_ref: source_ref.clone(), reason: reason.to_string() });
            }
        };
        if source_ref.trim().is_empty() {
            missing_source_ref += 1;
            retained_count += 1;
            keep_sample("缺少 source_ref，保留在原分类");
            continue;
        }
        with_source_ref += 1;
        match resolve_bucket(conn, &bindings, source_ref)? {
            Some(candidate) => {
                let index = match buckets.iter().position(|bucket| bucket.bucket_key == candidate.bucket_key) {
                    Some(index) => index,
                    None => { buckets.push(candidate); buckets.len() - 1 }
                };
                let bucket = &mut buckets[index];
                matched_count += 1;
                bucket.matched_count += 1;
                if bucket.existing_category_id.is_some_and(|target| category_ids.contains(&target)) {
                    bucket.already_in_place_count += 1;
                    already_in_place_count += 1;
                } else {
                    bucket.move_count += 1;
                    movable_count += 1;
                }
            }
            None => {
                retained_count += 1;
                keep_sample("无法识别来源目录，保留在原分类");
            }
        }
    }
    let mut warnings = Vec::new();
    if total_qq_stickers == 0 {
        warnings.push("当前库中没有 qq_scan 来源的表情，无需重分拣。".to_string());
    }
    if missing_source_ref > 0 {
        warnings.push(format!("{missing_source_ref} 张 QQ 表情缺少 source_ref，无法推断原目录，将保留原位；下次同步时可勾选「已存在重复项也按新选择更新分类」补分。"));
    }
    if with_source_ref == 0 && total_qq_stickers > 0 {
        warnings.push("现有 QQ 表情全部没有保留原始路径 source_ref，无法自动重分拣；请在下次同步时勾选「已存在重复项也按新选择更新分类」，无需重新导入文件。".to_string());
    } else if missing_source_ref * 2 > total_qq_stickers {
        warnings.push("大部分 QQ 表情缺少可用的 source_ref，本次只能整理有路径记录的部分；其余请在下一次同步时勾选重复项更新分类。".to_string());
    }
    let unrecognized = retained_count - missing_source_ref;
    if unrecognized > 0 {
        warnings.push(format!("{unrecognized} 张的来源不是已识别的 QQ 缓存目录（例如手动添加的目录），将保留原位。"));
    }
    Ok(QqReclassifyPreviewDto {
        total_qq_stickers,
        with_source_ref,
        missing_source_ref,
        matched_count,
        movable_count,
        already_in_place_count,
        retained_count,
        buckets,
        retained_samples,
        warnings,
    })
}

fn now_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// 确认执行：一个事务内创建缺失的目标分类并更新需要移动的 `qq_scan` 行。
/// 已在目标分类的行不会写库；不改变文件、缩略图、哈希、名称、标签或其它来源类型。
pub fn apply_qq_reclassify(conn: &Connection) -> Result<QqReclassifyApplyResult, AppError> {
    let before = preview_qq_reclassify(conn)?;
    let tx = conn.unchecked_transaction()?;
    let mut targets: HashMap<String, i64> = HashMap::new();
    let mut created_categories = Vec::new();
    for bucket in &before.buckets {
        if bucket.move_count == 0 { continue; }
        // 只在实际有表情要移入时创建目标分类；空桶不产生空分类。
        let bound_existing = match bucket.existing_category_id {
            Some(id) => queries::find_category(&tx, id)?,
            None => None,
        };
        let id = match bound_existing {
            Some(existing) => existing.id,
            None => match queries::find_category_by_name(&tx, &bucket.target_category_name)? {
            Some(existing) => existing.id,
            None => {
                let id = queries::ensure_category_by_name(&tx, &bucket.target_category_name, &bucket.icon)?;
                created_categories.push(ReclassifyCreatedCategoryDto { id, name: bucket.target_category_name.clone(), icon: bucket.icon.clone() });
                id
            }
            },
        };
        targets.insert(bucket.bucket_key.clone(), id);
    }
    let now = now_millis();
    let mut moved_count = 0usize;
    let bindings = load_bindings(&tx)?;
    let rows = load_qq_rows(&tx)?;
    for (id, category_ids, source_ref) in rows {
        let Some(bucket) = resolve_bucket(&tx, &bindings, &source_ref)? else { continue; };
        let Some(target_id) = targets.get(&bucket.bucket_key).copied() else { continue; };
        if category_ids.contains(&target_id) { continue; }
        // v7：只追加目标分类归属与更新时间，表情原有的其它分类（含用户手动归入的）保持不变。无文件 IO、无重新解码。
        if queries::add_sticker_category(&tx, id, target_id, now)? {
            moved_count += 1;
        }
    }
    tx.commit()?;
    let preview = preview_qq_reclassify(conn)?;
    Ok(QqReclassifyApplyResult { moved_count, created_categories, preview })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::qq_buckets::QqCategoryKind::*;

    fn setup() -> (tempfile::TempDir, Connection) {
        let tmp = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&tmp.path().join("library.db")).unwrap();
        // 旧库常见的非系统普通桶，仅作保留原位的历史数据夹具；新库默认不再创建 QQ 漫游桶。
        queries::ensure_category_by_name(&conn, "旧库保留分类", "cloud").unwrap();
        (tmp, conn)
    }

    fn insert(conn: &Connection, tag: &str, source_type: &str, source_ref: &str, category_id: Option<i64>) -> i64 {
        conn.execute(
            "INSERT INTO stickers(sha256, file_path, thumb_path, format, source_type, source_ref, created_at, updated_at) VALUES (?1, ?2, 'thumbs/test.webp', 'png', ?3, ?4, 100, 100)",
            rusqlite::params![tag, format!("library/{tag}.png"), source_type, source_ref],
        ).unwrap();
        let id = conn.last_insert_rowid();
        if let Some(category_id) = category_id {
            conn.execute(
                "INSERT OR IGNORE INTO sticker_categories(sticker_id, category_id, created_at) SELECT ?1, id, 100 FROM categories WHERE id = ?2",
                rusqlite::params![id, category_id],
            ).unwrap();
        }
        id
    }

    fn read_row(conn: &Connection, id: i64) -> (Option<i64>, String, String, String, i64) {
        conn.query_row(
            "SELECT (SELECT sc.category_id FROM sticker_categories sc JOIN categories c ON c.id = sc.category_id WHERE sc.sticker_id = stickers.id ORDER BY c.sort_order DESC, c.id DESC LIMIT 1), source_ref, file_path, thumb_path, updated_at FROM stickers WHERE id = ?1",
            [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        ).unwrap()
    }

    fn membership_snapshot(conn: &Connection) -> Vec<(i64, i64, i64, String, i64)> {
        conn.prepare("SELECT s.id, s.is_favorite, s.use_count, COALESCE((SELECT group_concat(sc.category_id) FROM (SELECT category_id FROM sticker_categories WHERE sticker_id = s.id ORDER BY category_id) sc), ''), s.updated_at FROM stickers s ORDER BY s.id").unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap()
    }

    #[test]
    fn preview_is_read_only_and_counts_moves_in_place_missing_and_unrecognized() {
        let (_tmp, conn) = setup();
        let favorite_id = queries::ensure_category_by_name(&conn, "QQ个人收藏", "heart").unwrap();
        let legacy_category = queries::ensure_category_by_name(&conn, "旧版自定义","folder").unwrap();
        let ori = insert(&conn, "ori", "qq_scan", r"D:\QQ\123456\nt_qq\nt_data\Emoji\personal_emoji\Ori\a.gif", Some(favorite_id));
        let thumb = insert(&conn, "thumb", "qq_scan", r"D:\QQ\123456\nt_qq\nt_data\Emoji\personal_emoji\Thumb\a.gif", Some(2));
        let recv = insert(&conn, "recv", "qq_scan", r"D:\QQ\123456\nt_qq\nt_data\Emoji\emoji-recv\b.jpg", Some(1));
        let market = insert(&conn, "market", "qq_scan", r"D:\QQ\123456\nt_qq\nt_data\Emoji\marketface\c.gif", Some(2));
        let group = insert(&conn, "group", "qq_scan", r"D:\QQ\123456\Image\Group2\d.jpg", None);
        let _pic = insert(&conn, "pic", "qq_scan", r"D:\QQ\123456\Pic\e.png", Some(2));
        let _custom = insert(&conn, "custom", "qq_scan", r"D:\my own emojis\manual.gif", Some(legacy_category));
        let missing = insert(&conn, "missing", "qq_scan", "", Some(2));
        let _nullref = insert(&conn, "nullref", "qq_scan", "", Some(legacy_category));
        conn.execute("UPDATE stickers SET source_ref = NULL WHERE id = ?1", [missing]).unwrap();
        let manual = insert(&conn, "manual", "manual", r"D:\QQ\123456\nt_qq\nt_data\Emoji\personal_emoji\Ori\ignored.gif", Some(2));
        let before_rows = membership_snapshot(&conn);

        let preview = preview_qq_reclassify(&conn).unwrap();
        assert_eq!((preview.total_qq_stickers, preview.with_source_ref, preview.missing_source_ref), (9, 7, 2));
        // 已识别 6 张：账号独立分类尚未建立，旧合并分类不算到位，6 张全部待移动；未知目录 1 + 空/NULL 路径 2 保留原位。
        assert_eq!((preview.matched_count, preview.movable_count, preview.already_in_place_count, preview.retained_count), (6, 6, 0, 3));
        let count = |kind| preview.buckets.iter().find(|b| b.category_kind == kind).unwrap();
        assert_eq!(count(PersonalOriginal).target_category_name, "QQ个人收藏 - 123456");
        assert_eq!((count(PersonalOriginal).matched_count, count(PersonalOriginal).move_count, count(PersonalOriginal).already_in_place_count), (1, 1, 0));
        assert_eq!(count(PersonalOriginal).account.as_deref(), Some("123456"));
        for kind in [PersonalThumbnail, ReceivedCache, Marketface, ChatImage] {
            let b = count(kind);
            assert_eq!(b.matched_count, b.move_count);
            assert_eq!(b.already_in_place_count, 0);
            assert!(b.existing_category_id.is_none());
            let expected = if kind == PersonalThumbnail { "QQ个人收藏缩略图 - 123456" } else { kind.suggested_category_name() };
            assert_eq!(b.target_category_name, expected);
        }
        assert_eq!(count(ChatImage).matched_count, 2);
        assert_eq!(preview.retained_samples.len(), 3);
        assert_eq!(preview.retained_samples.iter().filter(|s| s.id == missing || s.id == _nullref).count(), 2);
        assert!(preview.retained_samples.iter().all(|s| s.source_ref.is_empty() || s.id == _custom));
        assert!(preview.warnings.iter().any(|w| w.contains("缺少 source_ref")));
        // 试算前后数据库逐行相同，不自动建分类。
        let after_rows = membership_snapshot(&conn);
        assert_eq!(before_rows, after_rows);
        assert!(queries::find_category_by_name(&conn, "QQ接收表情缓存").unwrap().is_none());
        let _ = (ori, thumb, recv, market, group, manual);
    }

    #[test]
    fn apply_moves_only_qq_rows_creates_missing_targets_and_leaves_files_and_other_sources_untouched() {
        let (_tmp, conn) = setup();
        let legacy_category = queries::ensure_category_by_name(&conn, "旧版自定义", "folder").unwrap();
        let ori = insert(&conn, "ori", "qq_scan", r"D:\QQ\123456\CustomFace\Ori\a.gif", Some(2));
        let thumb = insert(&conn, "thumb", "qq_scan", r"D:\QQ\123456\CustomFace\Thumb\a.gif", Some(2));
        let recv = insert(&conn, "recv", "qq_scan", r"D:\QQ\123456\nt_qq\nt_data\Emoji\emoji-recv\b.jpg", Some(2));
        let market = insert(&conn, "market", "qq_scan", r"D:\QQ\123456\marketface\c.gif", Some(2));
        let chat = insert(&conn, "chat", "qq_scan", r"D:\QQ\123456\nt_qq\nt_data\Image\C2C\d.jpg", Some(1));
        let custom = insert(&conn, "custom", "qq_scan", r"E:\收藏\custom.png", Some(legacy_category));
        let missing = insert(&conn, "missing", "qq_scan", "", Some(legacy_category));
        let manual = insert(&conn, "manual", "manual", r"D:\QQ\123456\nt_qq\nt_data\Emoji\personal_emoji\Thumb\manual.gif", Some(legacy_category));
        let favorite_id = queries::ensure_category_by_name(&conn, "QQ个人收藏", "heart").unwrap();
        let untouched: Vec<_> = [&ori, &thumb, &recv, &market, &chat, &custom, &missing, &manual].iter().map(|id| { let row = read_row(&conn, **id); (row.0, row.1, row.2, row.3) }).collect();

        let result = apply_qq_reclassify(&conn).unwrap();
        assert_eq!(result.moved_count, 5);
        assert_eq!(result.created_categories.len(), 5, "两个个人收藏类别按账号命名，其余三个合并缓存类别各建一个");
        assert!(!result.created_categories.iter().any(|c| c.name == "QQ个人收藏"));
        assert_eq!(queries::find_category_by_name(&conn, "QQ个人收藏").unwrap().unwrap().id, favorite_id);
        for (id, kind, name) in [(ori, PersonalOriginal, "QQ个人收藏 - 123456"), (thumb, PersonalThumbnail, "QQ个人收藏缩略图 - 123456"), (recv, ReceivedCache, "QQ接收表情缓存"), (market, Marketface, "QQ商城表情"), (chat, ChatImage, "QQ聊天图片缓存")] {
            let category = queries::find_category_by_name(&conn, name).unwrap().unwrap();
            let row = read_row(&conn, id);
            assert_eq!(row.0, Some(category.id), "{kind:?}");
            assert!(row.4 > 100, "这次真实改动应刷新 updated_at");
        }
        // 文件路径、缩略图路径、source_ref 全部保持；其它来源与未知目录原位。
        for (index, id) in [ori, thumb, recv, market, chat, custom, missing, manual].iter().enumerate() {
            let row = read_row(&conn, *id);
            assert_eq!((&row.1, &row.2, &row.3), (&untouched[index].1, &untouched[index].2, &untouched[index].3));
        }
        assert_eq!(read_row(&conn, custom).0, Some(legacy_category));
        assert_eq!(read_row(&conn, missing).0, Some(legacy_category));
        assert_eq!(read_row(&conn, manual).0, Some(legacy_category));
        assert_eq!(result.preview.movable_count, 0);
        assert_eq!(result.preview.already_in_place_count, 5);
        assert_eq!(result.preview.retained_count, 2);
        assert!(result.preview.buckets.iter().all(|b| b.existing_category_id.is_some()));

        // 再次执行是幂等的：不新建分类、不再写任何行。
        let again = apply_qq_reclassify(&conn).unwrap();
        assert_eq!(again.moved_count, 0);
        assert!(again.created_categories.is_empty());
        assert!(again.preview.buckets.iter().all(|b| b.existing_category_id.is_some()));
    }

    #[test]
    fn old_database_without_refs_or_without_qq_rows_reports_honestly_and_skips_empty_categories() {
        let (_tmp, conn) = setup();
        let empty = apply_qq_reclassify(&conn).unwrap();
        assert_eq!(empty.moved_count, 0);
        assert!(empty.created_categories.is_empty());
        assert_eq!(empty.preview.total_qq_stickers, 0);
        assert!(empty.preview.warnings.iter().any(|w| w.contains("没有 qq_scan")));
        assert!(queries::find_category_by_name(&conn, "QQ接收表情缓存").unwrap().is_none());

        // 旧版库：有 qq_scan 行但多数/全部 source_ref 为空或 NULL，不能猜测，也不能创建空分类。
        insert(&conn, "old-a", "qq_scan", "", Some(2));
        insert(&conn, "old-b", "qq_scan", "   ", Some(2));
        let preview = preview_qq_reclassify(&conn).unwrap();
        assert_eq!((preview.total_qq_stickers, preview.with_source_ref, preview.missing_source_ref), (2, 0, 2));
        assert_eq!((preview.matched_count, preview.movable_count, preview.retained_count), (0, 0, 2));
        assert_eq!(preview.retained_samples.len(), 2);
        assert!(preview.warnings.iter().any(|w| w.contains("全部没有保留") && w.contains("已存在重复项也按新选择更新分类")));
        assert!(preview.buckets.iter().all(|b| b.existing_category_id.is_none()));
        let applied = apply_qq_reclassify(&conn).unwrap();
        assert_eq!(applied.moved_count, 0);
        assert!(applied.created_categories.is_empty());
        assert!(queries::find_category_by_name(&conn, "QQ个人收藏").unwrap().is_none());
    }

    #[test]
    fn missing_refs_in_minority_warn_and_never_block_sorting_known_rows() {
        let (_tmp, conn) = setup();
        let ori = insert(&conn, "ori", "qq_scan", r"D:\QQ\123456\nt_qq\nt_data\Emoji\personal_emoji\Ori\a.gif", Some(2));
        insert(&conn, "ori2", "qq_scan", r"D:\QQ\123456\nt_qq\nt_data\Emoji\personal_emoji\Ori\b.gif", Some(2));
        let no_ref = insert(&conn, "noref", "qq_scan", "", Some(2));
        insert(&conn, "manual", "manual", r"D:\QQ\123456\nt_qq\nt_data\Emoji\personal_emoji\Ori\c.gif", Some(2));
        assert!(preview_qq_reclassify(&conn).unwrap().warnings.iter().any(|w| w.contains("已存在重复项也按新选择更新分类")));
        let result = apply_qq_reclassify(&conn).unwrap();
        assert_eq!(result.moved_count, 2);
        assert_eq!(result.created_categories.len(), 1);
        let favorite_id = queries::find_category_by_name(&conn, "QQ个人收藏 - 123456").unwrap().unwrap().id;
        assert_eq!(read_row(&conn, ori).0, Some(favorite_id));
        assert_eq!(read_row(&conn, no_ref).0, Some(2));
    }

    #[test]
    fn reclassify_splits_personal_originals_and_thumbnails_by_account_with_unknown_fallback_and_merges_caches() {
        let (_tmp, conn) = setup();
        let base = |account: &str| format!("D:\\QQ\\{account}\\nt_qq\\nt_data\\Emoji");
        let mut labels = Vec::new();
        let mut ids = Vec::new();
        // 两个真实账号 + 无法提取账号的便携目录，原图/旧版/缩略图均应各归各桶。
        let originals = [
            ("ori-a", format!("{}\\personal_emoji\\Ori\\a.gif", base("12345")), Some("12345")),
            ("ori-b", format!("{}\\CustomFace\\Ori\\b.gif", base("67890")), Some("67890")),
            ("ori-unknown", r"D:\Portable\personal_emoji\Ori\c.gif".to_string(), None),
        ];
        let thumbs = [
            ("thumb-a", format!("{}\\personal_emoji\\Thumb\\a.jpg", base("12345")), Some("12345")),
            ("thumb-b", format!("{}\\CustomFace\\Thumb\\b.jpg", base("67890")), Some("67890")),
            ("thumb-unknown", r"D:\Portable\personal_emoji\Thumb\c.jpg".to_string(), None),
        ];
        for (label, path, account) in originals.iter().chain(thumbs.iter()) {
            labels.push((*label, *account));
            ids.push(insert(&conn, label, "qq_scan", path, Some(2)));
        }
        let caches = [
            ("recv-a", format!("{}\\emoji-recv\\a.gif", base("12345"))),
            ("recv-b", format!("{}\\emoji_recv\\b.gif", base("67890"))),
            ("market-a", format!("{}\\marketface\\a.gif", base("12345"))),
            ("market-b", format!("{}\\marketface\\b.gif", base("67890"))),
            ("chat-a", format!("{}\\..\\Image\\Group2\\a.jpg", base("12345"))),
            ("chat-b", format!("{}\\..\\Image\\C2C\\b.jpg", base("67890"))),
        ];
        for (label, path) in &caches {
            ids.push(insert(&conn, label, "qq_scan", path, Some(2)));
        }
        // 手动来源与未知普通目录即便长得像 QQ 收藏也不能被重分拣。
        let manual = insert(&conn, "manual", "manual", &originals[0].1, Some(2));
        let custom = insert(&conn, "custom", "qq_scan", r"D:\MyStickers\Cute\a.gif", Some(2));

        let preview = preview_qq_reclassify(&conn).unwrap();
        assert_eq!(preview.buckets.len(), 9, "原图/缩略图各 3 个账号桶，加 3 个合并缓存桶");
        assert_eq!((preview.total_qq_stickers, preview.matched_count, preview.movable_count, preview.retained_count), (13, 12, 12, 1));
        for (kind, expected_names) in [
            (PersonalOriginal, vec![Some("12345"), Some("67890"), None]),
            (PersonalThumbnail, vec![Some("12345"), Some("67890"), None]),
        ] {
            let buckets: Vec<_> = preview.buckets.iter().filter(|b| b.category_kind == kind).collect();
            assert_eq!(buckets.len(), 3);
            for (bucket, expected) in buckets.iter().zip(expected_names) {
                let suffix = expected.unwrap_or("未知账号");
                assert_eq!(bucket.account.as_deref(), expected);
                assert_eq!(bucket.target_category_name, format!("{} - {suffix}", kind.suggested_category_name()));
                assert_eq!((bucket.matched_count, bucket.move_count, bucket.already_in_place_count), (1, 1, 0));
                assert_eq!(bucket.existing_category_id, None);
            }
        }
        let result = apply_qq_reclassify(&conn).unwrap();
        assert_eq!(result.moved_count, 12);
        assert_eq!(result.created_categories.len(), 9);
        assert_eq!(result.preview.movable_count, 0);
        assert_eq!(result.preview.already_in_place_count, 12);
        let mut personal_ids = std::collections::HashSet::new();
        for (index, (label, account)) in labels.iter().enumerate() {
            let kind = if index < 3 { PersonalOriginal } else { PersonalThumbnail };
            let suffix = account.unwrap_or("未知账号");
            let expected = queries::find_category_by_name(&conn, &format!("{} - {suffix}", kind.suggested_category_name())).unwrap().expect(label);
            assert_eq!(read_row(&conn, ids[index]).0, Some(expected.id), "{label}");
            assert!(personal_ids.insert(expected.id), "同账号同用途归同一分类，不同账号/用途不混");
        }
        assert_eq!(personal_ids.len(), 6);
        for (kind, label, index) in [(ReceivedCache, "QQ接收表情缓存", 6), (Marketface, "QQ商城表情", 8), (ChatImage, "QQ聊天图片缓存", 10)] {
            let merged = queries::find_category_by_name(&conn, label).unwrap().unwrap();
            assert_eq!(queries::list_categories(&conn).unwrap().iter().filter(|c| c.name == label).count(), 1, "合并缓存只建一次");
            assert_eq!(read_row(&conn, ids[index]).0, Some(merged.id));
            assert_eq!(read_row(&conn, ids[index + 1]).0, Some(merged.id), "{kind:?} 两个账号共用合并分类");
            assert!(!personal_ids.contains(&merged.id));
        }
        assert!(queries::find_category_by_name(&conn, "QQ个人收藏").unwrap().is_none());
        assert!(queries::find_category_by_name(&conn, "QQ个人收藏缩略图").unwrap().is_none());
        assert_eq!(read_row(&conn, manual).0, Some(2));
        assert_eq!(read_row(&conn, custom).0, Some(2));
        let again = apply_qq_reclassify(&conn).unwrap();
        assert_eq!(again.moved_count, 0);
        assert!(again.created_categories.is_empty());
        assert_eq!(again.preview.already_in_place_count, 12);
    }

    #[test]
    fn existing_renamed_binding_wins_over_account_default_and_deleted_binding_falls_back_without_duplicates() {
        let (_tmp, conn) = setup();
        let base_a = r"D:\QQ\123456\nt_qq\nt_data\Emoji\personal_emoji\Ori";
        let ref_a = r"d:/qq/123456/nt_qq/nt_data/emoji/personal_emoji/ori/a.gif";
        let renamed_a = queries::ensure_category_by_name(&conn, "大号收藏", "heart").unwrap();
        conn.execute("UPDATE categories SET icon='star' WHERE id=?1", [renamed_a]).unwrap();
        let default_a = queries::ensure_category_by_name(&conn, "QQ个人收藏 - 123456", "heart").unwrap();
        conn.execute("INSERT INTO sync_sources(name,source_type,path,enabled,auto_watch,target_category_id) VALUES('Ori','qq_scan',?1,1,1,?2)", rusqlite::params![format!("{base_a}/"), renamed_a]).unwrap();
        let row_a = insert(&conn, "ori-a", "qq_scan", ref_a, Some(default_a));

        // 绑定优先：即使账号默认名分类已经存在，也沿用用户改过名的绑定分类与图标。
        let preview = preview_qq_reclassify(&conn).unwrap();
        assert_eq!(preview.buckets.len(), 1);
        let bound = &preview.buckets[0];
        assert_eq!(bound.bucket_key, format!("bound:{}", renamed_a));
        assert_eq!(bound.target_category_name, "大号收藏");
        assert_eq!(bound.existing_category_id, Some(renamed_a));
        assert_eq!(bound.account.as_deref(), Some("123456"));
        assert_eq!(bound.icon, "star");
        assert_eq!((bound.matched_count, preview.movable_count, preview.retained_count), (1, 1, 0));
        let applied = apply_qq_reclassify(&conn).unwrap();
        assert_eq!((applied.moved_count, applied.created_categories.len()), (1, 0));
        assert!(queries::sticker_category_ids(&conn, row_a).unwrap().contains(&renamed_a), "绑定优先：追加到用户改过名的绑定分类");
        assert!(queries::sticker_category_ids(&conn, row_a).unwrap().contains(&default_a), "v7 追加归属，不会把原有的账号默认分类归属顶掉");
        assert_eq!(read_row(&conn, row_a).1, ref_a, "只改归属，不改写 source_ref 原始大小写/分隔符");
        let category_count: i64 = conn.query_row("SELECT COUNT(*) FROM categories", [], |r| r.get(0)).unwrap();
        assert_eq!(category_count, 3, "仅保留既有分类（旧库保留/大号改名/默认名），不再内置未分类，重分拣未新建任何分类");

        // 绑定目标被删：外键置空映射；回退账号规则，已有同名分类可复用且不会造出重复分类。
        conn.execute("DELETE FROM categories WHERE id=?1", [renamed_a]).unwrap();
        let source_binding: Option<i64> = conn.query_row("SELECT target_category_id FROM sync_sources WHERE path=?1", [format!("{base_a}/")], |r| r.get(0)).unwrap();
        assert_eq!(source_binding, None);
        let fallback = preview_qq_reclassify(&conn).unwrap();
        assert_eq!(fallback.buckets.len(), 1);
        assert_eq!(fallback.buckets[0].target_category_name, "QQ个人收藏 - 123456");
        assert_eq!(fallback.buckets[0].existing_category_id, Some(default_a));
        assert_eq!(fallback.movable_count, 0, "原来的账号默认分类归属仍在，回退后无需再搬动");
        let recovered = apply_qq_reclassify(&conn).unwrap();
        assert_eq!((recovered.moved_count, recovered.created_categories.len()), (0, 0));
        assert_eq!(read_row(&conn, row_a).0, Some(default_a));

        // 另一个账号：绑定改名后沿用；删除且不存在同名回退分类时，只在确认执行时按账号名重建。
        let renamed_b = queries::ensure_category_by_name(&conn, "小号收藏", "heart").unwrap();
        conn.execute("INSERT INTO sync_sources(name,source_type,path,enabled,auto_watch,target_category_id) VALUES('Ori2','qq_scan',?1,1,1,?2)", rusqlite::params![r"D:\QQ\789012\nt_qq\nt_data\Emoji\personal_emoji\Ori", renamed_b]).unwrap();
        let row_b = insert(&conn, "ori-b", "qq_scan", r"D:\QQ\789012\nt_qq\nt_data\Emoji\personal_emoji\Ori\b.gif", Some(2));
        let both = preview_qq_reclassify(&conn).unwrap();
        let second = both.buckets.iter().find(|b| b.account.as_deref() == Some("789012")).unwrap();
        assert_eq!((second.target_category_name.as_str(), second.existing_category_id), ("小号收藏", Some(renamed_b)));
        assert_eq!(both.movable_count, 1);
        let renamed_result = apply_qq_reclassify(&conn).unwrap();
        assert_eq!((renamed_result.moved_count, renamed_result.created_categories.len()), (1, 0));
        assert_eq!(read_row(&conn, row_b).0, Some(renamed_b));

        conn.execute("DELETE FROM categories WHERE id=?1", [renamed_b]).unwrap();
        let after_delete = preview_qq_reclassify(&conn).unwrap();
        let fallback_b = after_delete.buckets.iter().find(|b| b.account.as_deref() == Some("789012")).unwrap();
        assert_eq!(fallback_b.target_category_name, "QQ个人收藏 - 789012");
        assert_eq!(fallback_b.existing_category_id, None);
        assert!(queries::find_category_by_name(&conn, "QQ个人收藏 - 789012").unwrap().is_none(), "预览阶段不创建分类");
        let rebuilt = apply_qq_reclassify(&conn).unwrap();
        assert_eq!((rebuilt.moved_count, rebuilt.created_categories.len()), (1, 1));
        let new_default = queries::find_category_by_name(&conn, "QQ个人收藏 - 789012").unwrap().unwrap();
        assert_eq!(read_row(&conn, row_b).0, Some(new_default.id));
        assert!(queries::find_category_by_name(&conn, "小号收藏").unwrap().is_none());
        assert_eq!(read_row(&conn, row_a).0, Some(default_a), "另一账号的归属不被这次重建影响");
    }
}
