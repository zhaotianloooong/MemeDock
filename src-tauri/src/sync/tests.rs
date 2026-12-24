//! QQ 同步分流测试：个人收藏原图直接进精选主库；缓存桶只零拷贝索引进淘金池。
use super::*;
use std::fs;
use std::path::{Path, PathBuf};
use image::{ImageFormat, RgbaImage};

fn write_test_png(path: &Path, size: u32, seed: u32) {
    let mut state = seed.wrapping_mul(747796405).wrapping_add(2891336453);
    let img = RgbaImage::from_fn(size, size, |_, _| {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        image::Rgba([(state >> 24) as u8, (state >> 16) as u8, (state >> 8) as u8, 255])
    });
    image::DynamicImage::ImageRgba8(img).save_with_format(path, ImageFormat::Png).unwrap();
}

struct SyncEnv {
    tmp: tempfile::TempDir,
    data_root: PathBuf,
    db: Mutex<Connection>,
}

impl SyncEnv {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let data_root = tmp.path().join("data");
        fs::create_dir_all(data_root.join("library")).unwrap();
        fs::create_dir_all(data_root.join("thumbs")).unwrap();
        let conn = crate::db::open(&data_root.join("library.db")).unwrap();
        Self { tmp, data_root, db: Mutex::new(conn) }
    }
}

fn input(paths: Vec<String>) -> QqSyncInput {
    QqSyncInput { paths, category_id: None, targets: None, update_duplicate_categories: false, min_size_kb: Some(1), min_dim_px: Some(32), operation_id: Some("sync-test".into()) }
}

fn emoji_root(env: &SyncEnv) -> PathBuf {
    env.tmp.path().join("123456").join("nt_qq").join("nt_data").join("Emoji")
}

#[test]
fn qq_sync_splits_personal_originals_to_library_and_cache_buckets_to_zero_copy_pool() {
    let env = SyncEnv::new();
    let emoji = emoji_root(&env);
    let ori = emoji.join("personal_emoji").join("Ori");
    let thumb = emoji.join("personal_emoji").join("Thumb");
    let market = emoji.join("marketface");
    for dir in [&ori, &thumb, &market] { fs::create_dir_all(dir).unwrap(); }
    let original = ori.join("favorite.cache");
    write_test_png(&original, 48, 1);
    fs::copy(&original, ori.join("duplicate.png")).unwrap();
    write_test_png(&ori.join("tiny.png"), 4, 7);
    fs::write(ori.join("notes.txt"), b"not an image").unwrap();
    write_test_png(&thumb.join("thumbnail.png"), 48, 3);
    write_test_png(&market.join("other.png"), 48, 2);

    let raw_ori = ori.to_string_lossy().into_owned();
    let raw_thumb = thumb.to_string_lossy().into_owned();
    let raw_market = market.to_string_lossy().into_owned();
    let request = input(vec![format!("{raw_ori}/\\"), raw_ori.clone(), raw_thumb.clone(), raw_market.clone()]);
    let mut events = Vec::new();
    let result = perform_qq_sync(&env.db, &env.data_root, &request, &mut |event| events.push(event)).unwrap();

    // 只有个人收藏原图进入精选主库。
    assert_eq!(result.report.imported.len(), 1, "缓存桶与缩略图不得写入 stickers");
    assert_eq!(result.report.duplicates.len(), 1);
    assert_eq!(result.report.filtered.len(), 1);
    assert!(result.report.errors.is_empty(), "errors: {:?}", result.report.errors);
    let favorite = &result.report.imported[0];
    // 目录按文件名排序扫描：duplicate.png 先于 favorite.cache 入库，后者作为同哈希重复跳过。
    assert_eq!(favorite.orig_filename, "duplicate.png");
    assert_eq!(result.report.duplicates[0].path, original.to_string_lossy());
    assert!(Path::new(&favorite.source_ref).starts_with(&ori));
    assert_eq!(favorite.category_name, "QQ个人收藏 - 123456");
    assert!(favorite.category_id.is_some() && favorite.category_id != Some(1));
    assert_eq!(favorite.source_type, "qq_scan");
    assert_eq!(result.updated_categories, 0);
    assert!(result.report.imported.iter().all(|s| s.orig_filename != "thumbnail.png" && s.orig_filename != "notes.txt" && s.orig_filename != "other.png"));

    // 缓存桶：只零拷贝索引进淘金池，不建精选分类、不写 stickers、不落盘原图、不解码缩略图。
    {
        let db = env.db.lock().unwrap();
        let sticker_count: i64 = db.query_row("SELECT COUNT(*) FROM stickers", [], |r| r.get(0)).unwrap();
        assert_eq!(sticker_count, 1, "精选主库只增加个人收藏原图 1 张");
        assert!(queries::find_category_by_name(&db, "QQ漫游表情包").unwrap().is_none(), "同步不能创建旧的单一漫游桶");
        assert!(queries::find_category_by_name(&db, "QQ商城表情").unwrap().is_none(), "商城缓存桶不应创建精选分类");
        assert!(queries::find_category_by_name(&db, "QQ个人收藏缩略图").unwrap().is_none(), "缩略图桶不应创建精选分类");
        let mut stmt = db.prepare("SELECT bucket_kind, status, original_path, width, height, format, thumb_rel_path, is_animated, source_id, promoted_sticker_id FROM cache_pool_items ORDER BY bucket_kind").unwrap();
        let rows: Vec<(String, String, String, Option<i64>, Option<i64>, String, Option<String>, Option<i64>, Option<i64>, Option<i64>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?)))
            .unwrap().map(|r| r.unwrap()).collect();
        assert_eq!(rows.len(), 2, "缩略图与商城缓存各索引 1 条");
        let market_row = rows.iter().find(|r| r.0 == "marketface").expect("商城图应进入 marketface 桶");
        let thumb_row = rows.iter().find(|r| r.0 == "personal_thumb").expect("缩略图应进入 personal_thumb 桶");
        assert!(market_row.2.ends_with("other.png"));
        assert_eq!(market_row.1, "pending");
        assert_eq!(market_row.5, "png");
        assert_eq!((market_row.3, market_row.4, market_row.7, market_row.6.clone(), market_row.9), (None, None, None, None, None), "扫盘阶段只读大小/mtime/魔数，不解码不生成缩略图");
        assert!(market_row.8.is_some(), "池记录应关联来源 sync_sources");
        assert!(thumb_row.2.ends_with("thumbnail.png"));
        assert_eq!(thumb_row.1, "pending");
        let pool_sources: Vec<String> = {
            let mut s = db.prepare("SELECT COALESCE(c.name, \"(none)\") FROM cache_pool_items p LEFT JOIN categories c ON c.id = (SELECT target_category_id FROM sync_sources s WHERE s.id = p.source_id)").unwrap();
            s.query_map([], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        assert!(pool_sources.iter().all(|s| s == "(none)"), "池内条目不得挂到任何精选分类: {pool_sources:?}");
    }
    // library 中只落盘了 1 份主库原图；池的原图仍只在 QQ 缓存目录里，绝不被移动/改名/删除。
    let library_files: Vec<PathBuf> = walkdir::WalkDir::new(env.data_root.join("library")).into_iter().filter_map(|e| e.ok()).filter(|e| e.file_type().is_file()).map(|e| e.into_path()).collect();
    assert_eq!(library_files.len(), 1, "只有个人收藏原图被复制进 library/: {library_files:?}");
    assert!(original.is_file() && ori.join("duplicate.png").is_file());
    assert!(thumb.join("thumbnail.png").is_file() && market.join("other.png").is_file());
    assert!(!env.data_root.join("pool_thumbs").exists(), "扫盘阶段不得批量生成缩略图");

    assert_eq!(result.logs.len(), 3);
    assert_eq!(result.logs[0].source_name, "Ori");
    assert_eq!(result.logs[0].scanned_count, 3);
    assert_eq!(result.logs[0].imported_count, 1);
    assert_eq!(result.logs[0].skipped_dup_count, 1);
    assert_eq!(result.logs[0].error_count, 0);
    assert_eq!(result.logs[0].status, "success");
    assert!(result.logs[0].message.contains("过滤噪声 1 张"));
    assert_eq!(result.logs[1].source_name, "Thumb");
    assert_eq!(result.logs[1].imported_count, 0);
    assert_eq!(result.logs[1].scanned_count, 1);
    assert!(result.logs[1].message.contains("零拷贝索引"));
    assert!(result.logs[1].message.contains("新增索引 1 张"));
    assert_eq!(result.logs[2].source_name, "marketface");
    assert_eq!(result.logs[2].imported_count, 0);
    assert_eq!(result.logs[2].scanned_count, 1);
    assert!(result.logs[2].message.contains("零拷贝索引"));
    assert!(result.logs[2].message.contains("新增索引 1 张"));

    assert!(!events.is_empty());
    assert!(events.iter().all(|e| e.operation_id == "sync-test"));
    assert!(events.iter().all(|e| e.dir_index >= 1 && e.dir_index <= e.dir_total && e.dir_total == 3));
    assert!(events.iter().any(|e| e.phase == "scanning"));
    let done = events.last().unwrap();
    assert_eq!(done.phase, "done");
    assert_eq!((done.scanned, done.imported, done.duplicates, done.filtered, done.errors), (5, 1, 1, 1, 0));

    {
        let db = env.db.lock().unwrap();
        let sources = list_sync_sources(&db).unwrap();
        assert_eq!(sources.len(), 3);
        assert!(sources.iter().all(|s| s.source_type == "qq_scan" && s.enabled && s.min_size_kb == 1 && s.min_dim_px == 32 && s.last_scan_at.is_some()));
        let ori_source = sources.iter().find(|s| s.path == normalize_input_path(&raw_ori)).unwrap();
        let thumb_source = sources.iter().find(|s| s.path == normalize_input_path(&raw_thumb)).unwrap();
        let market_source = sources.iter().find(|s| s.path == normalize_input_path(&raw_market)).unwrap();
        assert!(ori_source.auto_watch, "新登记的个人收藏原图默认自动监听");
        assert!(ori_source.target_category_id.is_some(), "个人收藏原图仍绑定精选分类");
        assert!(!thumb_source.auto_watch, "缩略图池默认不监听");
        assert!(!market_source.auto_watch, "商城缓存默认不监听");
        assert_eq!(thumb_source.target_category_id, None);
        assert_eq!(market_source.target_category_id, None);
        let persisted = list_sync_logs(&db, Some(1)).unwrap();
        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0].source_path, raw_market);
        assert_eq!(list_sync_logs(&db, Some(50)).unwrap().len(), 3);
        // 显式设置来源名称和路径失效后仍能从快照读取。
        db.execute("UPDATE sync_sources SET name = 'renamed' WHERE path = ?1", [&raw_ori]).unwrap();
        let logs = list_sync_logs(&db, Some(50)).unwrap();
        assert!(logs.iter().any(|l| l.source_path == raw_ori && l.source_name == "Ori"), "snapshot missing in {logs:?}");
    }

    // 二次同步：大小与 mtime 未变直接跳过；已索引池项不重复插入、不重置状态。
    let again = perform_qq_sync(&env.db, &env.data_root, &request, &mut |_| {}).unwrap();
    assert!(again.report.imported.is_empty());
    assert_eq!(again.report.duplicates.len(), 2);
    assert_eq!(again.report.filtered.len(), 1);
    assert!(again.logs[1].message.contains("未变跳过 1 张"), "log was {}", again.logs[1].message);
    assert!(again.logs[2].message.contains("未变跳过 1 张"), "log was {}", again.logs[2].message);
    {
        let db = env.db.lock().unwrap();
        let pool_count: i64 = db.query_row("SELECT COUNT(*) FROM cache_pool_items", [], |r| r.get(0)).unwrap();
        assert_eq!(pool_count, 2, "重复同步不得重复插入池记录");
        assert_eq!(list_sync_sources(&db).unwrap().len(), 3, "重复同步不应新增来源");
        assert_eq!(list_sync_logs(&db, Some(50)).unwrap().len(), 6);
        let stickers: i64 = db.query_row("SELECT COUNT(*) FROM stickers", [], |r| r.get(0)).unwrap();
        assert_eq!(stickers, 1);
    }
}

#[test]
fn qq_sync_rejects_empty_or_invalid_category_and_logs_missing_directory() {
    let env = SyncEnv::new();
    let err = perform_qq_sync(&env.db, &env.data_root, &input(vec!["  ".into()]), &mut |_| {}).unwrap_err();
    assert_eq!(err.code(), "no_qq_paths");
    let mut invalid = input(vec![]);
    invalid.category_id = Some(999_999);
    assert_eq!(perform_qq_sync(&env.db, &env.data_root, &invalid, &mut |_| {}).unwrap_err().code(), "no_qq_paths");
    invalid.paths = vec![env.tmp.path().to_string_lossy().into_owned()];
    assert_eq!(perform_qq_sync(&env.db, &env.data_root, &invalid, &mut |_| {}).unwrap_err().code(), "category_not_found");

    let missing = env.tmp.path().join("gone").to_string_lossy().into_owned();
    let mut events = Vec::new();
    let result = perform_qq_sync(&env.db, &env.data_root, &input(vec![missing]), &mut |e| events.push(e)).unwrap();
    assert_eq!(result.logs.len(), 1);
    assert_eq!(result.logs[0].status, "failed");
    assert_eq!(result.logs[0].error_count, 1);
    assert_eq!(result.logs[0].source_id, None);
    assert_eq!(result.report.errors[0].code, "directory_not_found");
    assert_eq!(events.last().unwrap().phase, "done");
}

#[test]
fn qq_sync_uses_editable_target_names_for_originals_and_pools_thumbnails_without_category() {
    let env = SyncEnv::new();
    let emoji = emoji_root(&env);
    let ori = emoji.join("personal_emoji").join("Ori");
    let thumb = emoji.join("personal_emoji").join("Thumb");
    for dir in [&ori, &thumb] { fs::create_dir_all(dir).unwrap(); }
    write_test_png(&ori.join("original.png"), 48, 11);
    write_test_png(&thumb.join("thumbnail.png"), 48, 12);
    let raw_ori = ori.to_string_lossy().into_owned();
    let raw_thumb = thumb.to_string_lossy().into_owned();
    let mut request = input(vec![raw_ori.clone(), raw_thumb.clone()]);
    request.targets = Some(vec![
        QqSyncTarget { path: format!("{raw_ori}\\"), category_name: "  我的精选  ".into(), category_kind: Some(QqCategoryKind::PersonalOriginal) },
        QqSyncTarget { path: raw_thumb.clone(), category_name: "QQ个人收藏缩略图".into(), category_kind: None },
    ]);
    let result = perform_qq_sync(&env.db, &env.data_root, &request, &mut |_| {}).unwrap();
    assert_eq!(result.report.imported.len(), 1, "缩略图目录只进淘金池，不得进入精选主库");
    let original = &result.report.imported[0];
    assert_eq!(original.orig_filename, "original.png");
    assert_eq!(original.category_name, "我的精选", "目标名称应去首尾空白并按用户编辑保存");
    let db = env.db.lock().unwrap();
    let custom = queries::find_category_by_name(&db, "我的精选").unwrap().unwrap();
    assert_eq!(original.category_id, Some(custom.id));
    assert_eq!(custom.icon, "heart");
    assert!(!custom.is_system, "用户编辑名称创建的是普通分类");
    assert!(queries::find_category_by_name(&db, "  我的精选  ").unwrap().is_none());
    assert!(queries::find_category_by_name(&db, "QQ个人收藏缩略图").unwrap().is_none(), "缩略图桶不再创建精选分类");
    let (bucket, status, path, width, thumb): (String, String, String, Option<i64>, Option<String>) = db
        .query_row("SELECT bucket_kind, status, original_path, width, thumb_rel_path FROM cache_pool_items", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap();
    assert_eq!(bucket, "personal_thumb");
    assert_eq!(status, "pending");
    assert!(path.ends_with("thumbnail.png"));
    assert_eq!((width, thumb), (None, None), "扫盘不生成缩略图，留待按需补全");
    let stickers: i64 = db.query_row("SELECT COUNT(*) FROM stickers", [], |r| r.get(0)).unwrap();
    assert_eq!(stickers, 1);
    let categories: Vec<String> = queries::list_categories(&db).unwrap().into_iter().map(|c| c.name).collect();
    assert!(!categories.iter().any(|n| n.contains("缩略图")), "不应出现缩略图分类: {categories:?}");
}

#[test]
fn qq_sync_updates_existing_duplicates_only_when_requested_and_never_touches_manual() {
    let env = SyncEnv::new();
    let emoji = emoji_root(&env);
    let ori = emoji.join("personal_emoji").join("Ori");
    let second = emoji.join("personal_emoji").join("Second");
    for dir in [&ori, &second] { fs::create_dir_all(dir).unwrap(); }
    write_test_png(&ori.join("favorite.png"), 48, 21);
    write_test_png(&ori.join("manual.png"), 48, 22);
    write_test_png(&second.join("favorite-copy.png"), 48, 21);
    write_test_png(&second.join("manual-copy.png"), 48, 22);
    let raw_ori = ori.to_string_lossy().into_owned();
    let raw_second = second.to_string_lossy().into_owned();
    let mut first_request = input(vec![raw_ori.clone(), raw_second.clone()]);
    first_request.targets = Some(vec![
        QqSyncTarget { path: raw_ori.clone(), category_name: "收藏甲".into(), category_kind: Some(QqCategoryKind::PersonalOriginal) },
        QqSyncTarget { path: raw_second.clone(), category_name: "收藏乙".into(), category_kind: Some(QqCategoryKind::PersonalOriginal) },
    ]);
    let first = perform_qq_sync(&env.db, &env.data_root, &first_request, &mut |_| {}).unwrap();
    assert_eq!(first.report.imported.len(), 2);
    assert_eq!(first.report.duplicates.len(), 2);
    assert_eq!(first.updated_categories, 0);
    let fav_id = first.report.imported.iter().find(|s| s.orig_filename == "favorite.png").unwrap().id;
    let manual_id = first.report.imported.iter().find(|s| s.orig_filename == "manual.png").unwrap().id;
    let fav_path = ori.join("favorite.png");
    let manual_path = ori.join("manual.png");
    let fav_ref = {
        let db = env.db.lock().unwrap();
        // 把第二张伪装为用户手动导入且保持无分类，同步追加分类绝不能越过 source_type 边界。
        db.execute("DELETE FROM sticker_categories WHERE sticker_id = ?1", [manual_id]).unwrap();
        db.execute("UPDATE stickers SET source_type = 'manual', updated_at = 1 WHERE id = ?1", [manual_id]).unwrap();
        db.execute("UPDATE stickers SET updated_at = 1 WHERE id = ?1", [fav_id]).unwrap();
        db.query_row("SELECT source_ref FROM stickers WHERE id = ?1", [fav_id], |row| row.get::<_, String>(0)).unwrap()
    };
    let fav_bytes = fs::read(&fav_path).unwrap();
    // 绑定指向被用户改名的分类：之后的手动同步和自动同步都必须沿用该 ID/名称，不能再建默认名。
    env.db.lock().unwrap().execute("UPDATE categories SET name = '我的收藏乙' WHERE id = (SELECT target_category_id FROM sync_sources WHERE path = ?1)", [normalize_input_path(&raw_second)]).unwrap();
    let mut request = input(vec![raw_second.clone()]);
    request.targets = Some(vec![QqSyncTarget { path: raw_second.clone(), category_name: "我的收藏乙".into(), category_kind: Some(QqCategoryKind::PersonalOriginal) }]);
    // 默认不开启：重复项只统计跳过，不改任何已有记录的归属。
    let skipped = perform_qq_sync(&env.db, &env.data_root, &request, &mut |_| {}).unwrap();
    assert!(skipped.report.imported.is_empty());
    assert_eq!(skipped.report.duplicates.len(), 2);
    assert_eq!(skipped.updated_categories, 0);
    assert!(!skipped.logs[0].message.contains("更新已有重复项分类"));
    {
        let db = env.db.lock().unwrap();
        let fav = queries::find_category_by_name(&db, "收藏甲").unwrap().unwrap();
        let updated_at: i64 = db.query_row("SELECT updated_at FROM stickers WHERE id = ?1", [fav_id], |row| row.get(0)).unwrap();
        assert_eq!(queries::sticker_category_ids(&db, fav_id).unwrap(), vec![fav.id]);
        assert_eq!(updated_at, 1);
    }
    request.update_duplicate_categories = true;
    let moved = perform_qq_sync(&env.db, &env.data_root, &request, &mut |_| {}).unwrap();
    assert!(moved.report.imported.is_empty());
    assert_eq!(moved.report.duplicates.len(), 2);
    assert_eq!(moved.updated_categories, 1, "只允许更新已有 qq_scan，手动来源即使内容相同也不动");
    assert!(moved.logs[0].message.contains("更新已有重复项分类 1 张"), "log was {}", moved.logs[0].message);
    let target_id = {
        let db = env.db.lock().unwrap();
        let target = queries::find_category_by_name(&db, "我的收藏乙").unwrap().unwrap();
        assert_eq!(db.query_row("SELECT target_category_id FROM sync_sources WHERE path = ?1", [normalize_input_path(&request.paths[0])], |r| r.get::<_, Option<i64>>(0)).unwrap(), Some(target.id));
        assert!(queries::find_category_by_name(&db, "QQ个人收藏 - 123456").unwrap().is_none(), "已绑定改名的分类不得重复创建");
        let (source_type, source_ref, updated_at): (String, String, i64) = db.query_row("SELECT source_type, source_ref, updated_at FROM stickers WHERE id = ?1", [fav_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap();
        let origin = queries::find_category_by_name(&db, "收藏甲").unwrap().unwrap();
        assert_eq!(queries::sticker_category_ids(&db, fav_id).unwrap(), vec![origin.id, target.id], "v7 追加新分类，原有的手动归属不被顶掉");
        assert_eq!(source_type, "qq_scan");
        assert_eq!(source_ref, fav_ref, "仅改分类，不改来源路径");
        assert!(updated_at > 1, "分类变化应刷新 updated_at");
        let (manual_type, manual_ref, manual_updated): (String, String, i64) = db.query_row("SELECT source_type, source_ref, updated_at FROM stickers WHERE id = ?1", [manual_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap();
        assert!(queries::sticker_category_ids(&db, manual_id).unwrap().is_empty(), "手动来源保持无分类，不被同步塞进任何分类");
        assert_eq!(manual_type, "manual");
        assert_eq!(manual_ref, manual_path.to_string_lossy());
        assert_eq!(manual_updated, 1);
        target.id
    };
    assert_ne!(target_id, 1);
    assert_eq!(fs::read(&fav_path).unwrap(), fav_bytes, "重分类不重写、不解码、不删除原文件");
    assert!(manual_path.is_file());
    let repeated = perform_qq_sync(&env.db, &env.data_root, &request, &mut |_| {}).unwrap();
    assert_eq!(repeated.updated_categories, 0, "已在目标分类（或已认领的非 QQ 来源）不重复计数");
    let db = env.db.lock().unwrap();
    let origin = queries::find_category_by_name(&db, "收藏甲").unwrap().unwrap();
    let fav_categories = queries::sticker_category_ids(&db, fav_id).unwrap();
    assert_eq!(fav_categories, vec![origin.id, target_id]);
    assert_eq!(queries::sticker_category_ids(&db, manual_id).unwrap(), Vec::<i64>::new());
}

#[test]
fn qq_sync_validates_all_target_names_before_creating_anything() {
    let env = SyncEnv::new();
    let emoji = emoji_root(&env);
    let ori = emoji.join("personal_emoji").join("Ori");
    let second = emoji.join("personal_emoji").join("Second");
    for dir in [&ori, &second] { fs::create_dir_all(dir).unwrap(); }
    write_test_png(&ori.join("original.png"), 48, 31);
    write_test_png(&second.join("other.png"), 48, 32);
    let raw_ori = ori.to_string_lossy().into_owned();
    let raw_second = second.to_string_lossy().into_owned();
    let categories_before: i64 = env.db.lock().unwrap().query_row("SELECT COUNT(*) FROM categories", [], |row| row.get(0)).unwrap();
    let mut request = input(vec![raw_ori.clone(), raw_second.clone()]);
    request.targets = Some(vec![
        QqSyncTarget { path: raw_ori.clone(), category_name: "不应被提前创建".into(), category_kind: Some(QqCategoryKind::PersonalOriginal) },
        QqSyncTarget { path: raw_second.clone(), category_name: "   ".into(), category_kind: Some(QqCategoryKind::PersonalOriginal) },
    ]);
    let err = perform_qq_sync(&env.db, &env.data_root, &request, &mut |_| {}).unwrap_err();
    assert_eq!(err.code(), "invalid_name");
    request.targets.as_mut().unwrap()[1].category_name = "鱼".repeat(61);
    let err = perform_qq_sync(&env.db, &env.data_root, &request, &mut |_| {}).unwrap_err();
    assert_eq!(err.code(), "invalid_name");
    {
        let db = env.db.lock().unwrap();
        assert!(queries::find_category_by_name(&db, "不应被提前创建").unwrap().is_none());
        let categories_after: i64 = db.query_row("SELECT COUNT(*) FROM categories", [], |row| row.get(0)).unwrap();
        assert_eq!(categories_after, categories_before, "校验失败不得留下半套目标分类");
        let stickers: i64 = db.query_row("SELECT COUNT(*) FROM stickers", [], |row| row.get(0)).unwrap();
        assert_eq!(stickers, 0, "校验失败不得提前入库");
    }
    // 旧调用兼容：显式 category_id 优先于 targets，仍走原来的固定目标分类。
    let legacy_id = {
        let db = env.db.lock().unwrap();
        queries::ensure_category_by_name(&db, "兼容显式目标", "folder").unwrap()
    };
    let mut legacy = input(vec![raw_ori]);
    legacy.category_id = Some(legacy_id);
    legacy.targets = request.targets.clone();
    let result = perform_qq_sync(&env.db, &env.data_root, &legacy, &mut |_| {}).unwrap();
    assert_eq!(result.report.imported.len(), 1);
    assert_eq!(result.report.imported[0].category_id, Some(legacy_id));
    assert!(queries::find_category_by_name(&env.db.lock().unwrap(), "不应被提前创建").unwrap().is_none());
}

#[test]
fn incremental_qq_sync_preserves_manual_category_order_and_appends_new_target() {
    let env = SyncEnv::new();
    let emoji = emoji_root(&env);
    let ori = emoji.join("personal_emoji").join("Ori");
    let market = emoji.join("marketface");
    let recv = emoji.join("emoji-recv");
    let fresh = env.tmp.path().join("fresh_bucket");
    for dir in [&ori, &market, &recv, &fresh] { fs::create_dir_all(dir).unwrap(); }
    write_test_png(&ori.join("a.png"), 48, 201);
    write_test_png(&market.join("b.png"), 48, 202);
    write_test_png(&recv.join("c.png"), 48, 203);
    let raw_ori = ori.to_string_lossy().into_owned();
    let raw_market = market.to_string_lossy().into_owned();
    let raw_recv = recv.to_string_lossy().into_owned();
    let raw_fresh = fresh.to_string_lossy().into_owned();
    let paths = vec![raw_ori.clone(), raw_market.clone(), raw_recv.clone()];
    let mut first = input(paths.clone());
    first.targets = Some(vec![
        QqSyncTarget { path: raw_ori.clone(), category_name: "收藏甲".into(), category_kind: Some(QqCategoryKind::PersonalOriginal) },
        QqSyncTarget { path: raw_market.clone(), category_name: "商城乙".into(), category_kind: Some(QqCategoryKind::Marketface) },
        QqSyncTarget { path: raw_recv.clone(), category_name: "缓存丙".into(), category_kind: Some(QqCategoryKind::ReceivedCache) },
    ]);
    let first = perform_qq_sync(&env.db, &env.data_root, &first, &mut |_| {}).unwrap();
    assert_eq!(first.report.imported.len(), 1, "只有个人收藏原图 a.png 进入精选主库");
    assert!(first.report.imported.iter().all(|s| s.category_id != Some(1)));
    let (a, pool_items) = {
        let db = env.db.lock().unwrap();
        let a = queries::find_category_by_name(&db, "收藏甲").unwrap().unwrap();
        assert!(queries::find_category_by_name(&db, "商城乙").unwrap().is_none(), "商城缓存桶不创建精选分类");
        assert!(queries::find_category_by_name(&db, "缓存丙").unwrap().is_none(), "接收缓存桶不创建精选分类");
        let mut stmt = db.prepare("SELECT bucket_kind, original_path FROM cache_pool_items ORDER BY bucket_kind").unwrap();
        let rows: Vec<(String, String)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect();
        (a, rows)
    };
    assert_eq!(pool_items.len(), 2);
    assert_eq!(pool_items[0].0, "emoji_recv");
    assert!(pool_items[0].1.ends_with("c.png"));
    assert_eq!(pool_items[1].0, "marketface");
    assert!(pool_items[1].1.ends_with("b.png"));
    let holder = queries::ensure_category_by_name(&env.db.lock().unwrap(), "固定后排", "folder").unwrap();
    let before: Vec<(i64, i64)> = {
        let db = env.db.lock().unwrap();
        queries::reorder_categories(&db, &[a.id, holder]).unwrap().iter().map(|category| (category.id, category.sort_order)).collect()
    };
    assert_eq!(before, vec![(a.id, 0), (holder, 1)]);
    // 增量：旧目录出现新文件，同时新增尚未绑定的目录。已有绑定忽略本次界面建议名，绝不能新建重复桶或覆写 sort_order。
    write_test_png(&ori.join("a-new.png"), 48, 211);
    write_test_png(&market.join("b-new.png"), 48, 212);
    write_test_png(&recv.join("c-new.png"), 48, 213);
    write_test_png(&fresh.join("d-new.png"), 48, 214);
    let mut second = input(vec![raw_ori.clone(), raw_market.clone(), raw_recv.clone(), raw_fresh.clone()]);
    second.operation_id = Some("sync-incremental".into());
    second.targets = Some(vec![
        QqSyncTarget { path: raw_ori.clone(), category_name: "界面里改过但不应生效".into(), category_kind: Some(QqCategoryKind::PersonalOriginal) },
        QqSyncTarget { path: raw_market.clone(), category_name: "商城乙".into(), category_kind: Some(QqCategoryKind::Marketface) },
        QqSyncTarget { path: raw_recv.clone(), category_name: "缓存丙".into(), category_kind: Some(QqCategoryKind::ReceivedCache) },
        QqSyncTarget { path: raw_fresh.clone(), category_name: "新追加丁".into(), category_kind: Some(QqCategoryKind::Manual) },
    ]);
    let second = perform_qq_sync(&env.db, &env.data_root, &second, &mut |_| {}).unwrap();
    assert_eq!(second.report.imported.len(), 2, "增量同步只新增个人收藏原图 a-new.png 与 d-new.png");
    assert!(second.report.imported.iter().all(|s| s.category_id != Some(1)));
    let db = env.db.lock().unwrap();
    let after = queries::list_categories(&db).unwrap();
    assert_eq!(after.len(), 3, "已绑定来源不应因界面建议名再建桶，缓存桶也不创建分类");
    let new_category = queries::find_category_by_name(&db, "新追加丁").unwrap().expect("新目录应自动创建分类");
    let actual_order: Vec<(i64, i64)> = after.iter().map(|category| (category.id, category.sort_order)).collect();
    assert_eq!(actual_order, vec![(a.id, 0), (holder, 1), (new_category.id, 2)], "旧分类的顺序/序号保持不变，新分类 MAX+1 追加末尾");
    assert_eq!(queries::find_category_by_name(&db, "界面里改过但不应生效").unwrap(), None);
    let by_name = |name: &str| second.report.imported.iter().find(|s| s.orig_filename == name).unwrap().category_id;
    assert_eq!((by_name("a-new.png"), by_name("d-new.png")), (Some(a.id), Some(new_category.id)));
    let sources = list_sync_sources(&db).unwrap();
    assert_eq!(sources.len(), 4);
    let lookup = |path: &str| sources.iter().find(|s| s.path == normalize_input_path(path)).unwrap().target_category_id;
    assert_eq!((lookup(&raw_ori), lookup(&raw_market), lookup(&raw_recv), lookup(&raw_fresh)), (Some(a.id), None, None, Some(new_category.id)));
    let auto_watch = |path: &str| sources.iter().find(|s| s.path == normalize_input_path(path)).unwrap().auto_watch;
    assert!(auto_watch(&raw_ori));
    assert!(!auto_watch(&raw_market) && !auto_watch(&raw_recv) && !auto_watch(&raw_fresh));
    assert_eq!(queries::list_categories(&db).unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), vec![a.id, holder, new_category.id]);
    let mut stmt = db.prepare("SELECT bucket_kind FROM cache_pool_items ORDER BY bucket_kind, original_path").unwrap();
    let kinds: Vec<String> = stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
    assert_eq!(kinds, vec!["emoji_recv", "emoji_recv", "marketface", "marketface"], "增量同步只往池里加索引行");
    let stickers: i64 = db.query_row("SELECT COUNT(*) FROM stickers", [], |r| r.get(0)).unwrap();
    assert_eq!(stickers, 3, "首轮 1 张 + 第二轮仅两张个人收藏原图；淘金池新增不触发 stickers 增长");
}
