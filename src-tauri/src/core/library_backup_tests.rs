use super::*;
use crate::db::{self, queries::{self, NewSticker}};
use serde_json::Value;
use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

const NOW: i64 = 1_700_000_000_000;
const STAMP: &str = "20231114-221320Z";

fn fixture() -> (TempDir, Connection, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("MemeDockData");
    fs::create_dir_all(root.join("library")).unwrap();
    fs::create_dir_all(root.join("thumbs")).unwrap();
    let conn = db::open(&root.join("library.db")).unwrap();
    (tmp, conn, root)
}

fn add_category(conn: &Connection, name: &str, sort: i64) -> i64 {
    conn.execute("INSERT INTO categories(name, icon, sort_order, created_at) VALUES(?1, '', ?2, 1)", rusqlite::params![name, sort]).unwrap();
    conn.last_insert_rowid()
}

fn add_tag(conn: &Connection, name: &str, sort: i64) -> i64 {
    conn.execute("INSERT INTO tags(name, color, sort_order) VALUES(?1, '', ?2)", rusqlite::params![name, sort]).unwrap();
    conn.last_insert_rowid()
}

fn add_sticker(conn: &Connection, root: &Path, name: &str, stored: &str, original: &[u8], thumb_bytes: &[u8], created_at: i64) -> i64 {
    let rel = format!("library/{stored}");
    let thumb = format!("thumbs/{stored}.webp");
    fs::write(root.join(&rel), original).unwrap();
    fs::write(root.join(&thumb), thumb_bytes).unwrap();
    let dto = queries::insert_sticker(conn, &NewSticker {
        sha256: &format!("sha-{stored}"),
        file_path: &rel,
        thumb_path: &thumb,
        orig_filename: "QQ_9988776655_original.gif",
        format: "gif",
        is_animated: true,
        width: 3,
        height: 2,
        file_size: original.len() as i64,
        name,
        source_type: "qq",
        source_ref: r"C:\Users\9988776655\QQCache\secret.gif",
        category_id: None,
        created_at,
        updated_at: created_at,
    }).unwrap();
    dto.id
}

fn tree_paths(root: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = walkdir::WalkDir::new(root).into_iter().map(|entry| entry.unwrap().path().to_path_buf()).collect();
    paths.sort();
    paths
}

fn tree_file_stats(root: &Path) -> (u64, u64) {
    let mut count = 0u64;
    let mut bytes = 0u64;
    for entry in walkdir::WalkDir::new(root) {
        let entry = entry.unwrap();
        if entry.file_type().is_file() {
            count += 1;
            bytes += entry.metadata().unwrap().len();
        }
    }
    (count, bytes)
}

fn collect_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(items) => for item in items { collect_strings(item, out); },
        Value::Object(map) => for (_, item) in map { collect_strings(item, out); },
        _ => {},
    }
}

/// 生成一份含未检查点 WAL 数据、回收站、多分类标签、配置及池缓存的实时主库。
fn populated() -> (TempDir, Connection, PathBuf, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
    let (tmp, conn, root) = fixture();
    fs::create_dir_all(root.join("pool_thumbs")).unwrap();
    let cat_a = add_category(&conn, "甲", 1);
    let cat_b = add_category(&conn, "乙", 2);
    let tag_a = add_tag(&conn, "萌", 1);
    let tag_b = add_tag(&conn, "高频", 2);
    let active_bytes = b"GIF89a-ACTIVE-original-bytes".to_vec();
    let active_thumb = b"RIFF-ACTIVE-THUMB".to_vec();
    let trash_bytes = b"GIF89a-TRASHED-original-bytes".to_vec();
    let trash_thumb = b"RIFF-TRASHED-THUMB".to_vec();
    let active = add_sticker(&conn, &root, "正在使用", "a.gif", &active_bytes, &active_thumb, NOW - 10_000);
    conn.execute("INSERT INTO sticker_categories(sticker_id, category_id) VALUES(?1, ?2)", rusqlite::params![active, cat_a]).unwrap();
    conn.execute("INSERT INTO sticker_categories(sticker_id, category_id) VALUES(?1, ?2)", rusqlite::params![active, cat_b]).unwrap();
    conn.execute("INSERT INTO sticker_tags(sticker_id, tag_id) VALUES(?1, ?2)", rusqlite::params![active, tag_a]).unwrap();
    conn.execute("INSERT INTO sticker_tags(sticker_id, tag_id) VALUES(?1, ?2)", rusqlite::params![active, tag_b]).unwrap();
    conn.execute("UPDATE stickers SET aliases = '快乐, happy', is_favorite = 1, use_count = 7, is_pinned = 1 WHERE id = ?1", rusqlite::params![active]).unwrap();
    let trashed = add_sticker(&conn, &root, "回收站里也要保留", "trash.gif", &trash_bytes, &trash_thumb, NOW - 5_000);
    conn.execute("UPDATE stickers SET is_trashed = 1 WHERE id = ?1", rusqlite::params![trashed]).unwrap();
    conn.execute("INSERT OR REPLACE INTO settings(key, value) VALUES('test.flag', ?1)", rusqlite::params![r#""备份测试""#]).unwrap();
    // 未收入主库的池缩略图、索引和未引用/调试文件都不应被打进备份。
    fs::write(root.join("pool_thumbs/pool-session.webp"), b"POOL-SECRET-THUMB").unwrap();
    conn.execute(
        "INSERT INTO cache_pool_items(bucket_kind, original_path, file_size, mtime_ms, format, last_seen_at, created_at) VALUES ('qq_cache', ?1, 9, 1, 'gif', 1, 1)",
        rusqlite::params![r"C:\Users\9988776655\QQCache\pool.gif"],
    ).unwrap();
    fs::write(root.join("library/orphan-unreferenced.bin"), b"ORPHAN").unwrap();
    fs::write(root.join("thumbs/orphan-unreferenced.webp"), b"ORPHAN-THUMB").unwrap();
    fs::create_dir_all(root.join("logs")).unwrap();
    fs::write(root.join("logs/debug.log"), b"debug-log").unwrap();
    fs::write(root.join("config.json"), br#"{"data_root":"C:\\Users\\9988776655\\MemeDockData"}"#).unwrap();
    (tmp, conn, root, active_bytes, active_thumb, trash_bytes, trash_thumb)
}

#[test]
fn utc_stamp_is_stable_utc_and_handles_leap_day() {
    assert_eq!(utc_backup_stamp(0), "19700101-000000Z");
    assert_eq!(utc_backup_stamp(NOW), STAMP);
    assert_eq!(utc_backup_stamp(951_868_799_000), "20000229-235959Z");
    assert_eq!(utc_backup_stamp(951_782_400_000), "20000229-000000Z");
}

#[test]
fn live_backup_is_consistent_self_contained_and_excludes_pool_thumbs() {
    let (tmp, conn, root, active_bytes, active_thumb, trash_bytes, trash_thumb) = populated();
    let root_before = tree_paths(&root);
    assert_eq!(conn.query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0)).unwrap().to_ascii_lowercase(), "wal");
    let parent = tmp.path().join("我的备份");
    let mut events: Vec<BackupProgress> = Vec::new();
    let mut emit = |event: BackupProgress| events.push(event);
    let report = create_backup(&conn, &root, &parent.to_string_lossy(), "backup-test", NOW, "test-version", &|| false, &mut emit).unwrap();
    drop(emit);
    let expected_dir = parent.join(format!("{BACKUP_PREFIX}{STAMP}"));
    assert_eq!(PathBuf::from(&report.backup_dir), expected_dir);
    assert!(expected_dir.is_dir());
    let (actual_files, actual_bytes) = tree_file_stats(&expected_dir);
    assert_eq!((report.file_count, report.total_bytes), (actual_files, actual_bytes));
    assert_eq!((report.sticker_count, report.active_sticker_count, report.schema_version), (2, 1, SCHEMA_VERSION));
    assert_eq!(report.file_count, 6, "数据库快照+清单+两枚表情各自的原图与缩略图");
    assert_eq!(events.first().unwrap().phase, "snapshot");
    let last = events.last().unwrap();
    assert_eq!((last.phase, last.processed, last.total, last.operation_id.as_str()), ("completed", 4, 4, "backup-test"));
    assert!(events.iter().all(|event| event.phase != "cancelled"));

    // SQLite 快照必须能独立打开并保留完整记录、关系与设置。
    let snapshot_path = expected_dir.join("library.db");
    let snap = Connection::open_with_flags(&snapshot_path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(snap.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0)).unwrap(), "ok");
    assert_eq!(snap.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)).unwrap(), SCHEMA_VERSION);
    assert_eq!(snap.query_row("SELECT COUNT(*) FROM stickers", [], |row| row.get::<_, i64>(0)).unwrap(), 2);
    assert_eq!(snap.query_row("SELECT COUNT(*) FROM stickers WHERE is_trashed = 0", [], |row| row.get::<_, i64>(0)).unwrap(), 1);
    let active_id: i64 = snap.query_row("SELECT id FROM stickers WHERE is_trashed = 0", [], |row| row.get(0)).unwrap();
    let trashed_id: i64 = snap.query_row("SELECT id FROM stickers WHERE is_trashed = 1", [], |row| row.get(0)).unwrap();
    assert_eq!(snap.query_row("SELECT is_trashed FROM stickers WHERE id = ?1", [trashed_id], |row| row.get::<_, i64>(0)).unwrap(), 1);
    let (aliases, fav, uses, pinned): (String, i64, i64, i64) = snap.query_row("SELECT aliases, is_favorite, use_count, is_pinned FROM stickers WHERE id = ?1", [active_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))).unwrap();
    assert_eq!((aliases.as_str(), fav, uses, pinned), ("快乐, happy", 1, 7, 1));
    let categories: Vec<String> = {
        let mut stmt = snap.prepare("SELECT c.name FROM sticker_categories sc JOIN categories c ON c.id = sc.category_id WHERE sc.sticker_id = ?1 ORDER BY c.sort_order, c.id").unwrap();
        let rows = stmt.query_map([active_id], |row| row.get::<_, String>(0)).unwrap();
        rows.map(|row| row.unwrap()).collect()
    };
    assert_eq!(categories, vec!["甲", "乙"]);
    let tags: Vec<String> = {
        let mut stmt = snap.prepare("SELECT t.name FROM sticker_tags st JOIN tags t ON t.id = st.tag_id WHERE st.sticker_id = ?1 ORDER BY t.sort_order, t.id").unwrap();
        let rows = stmt.query_map([active_id], |row| row.get::<_, String>(0)).unwrap();
        rows.map(|row| row.unwrap()).collect()
    };
    assert_eq!(tags, vec!["萌", "高频"]);
    assert_eq!(snap.query_row("SELECT value FROM settings WHERE key = 'test.flag'", [], |row| row.get::<_, String>(0)).unwrap(), r#""备份测试""#);
    drop(snap);

    // 主库原图与缩略图逐字节复制，回收站里的也被完整备份。
    assert_eq!(fs::read(expected_dir.join("library/a.gif")).unwrap(), active_bytes);
    assert_eq!(fs::read(expected_dir.join("thumbs/a.gif.webp")).unwrap(), active_thumb);
    assert_eq!(fs::read(expected_dir.join("library/trash.gif")).unwrap(), trash_bytes);
    assert_eq!(fs::read(expected_dir.join("thumbs/trash.gif.webp")).unwrap(), trash_thumb);
    assert!(!expected_dir.join("pool_thumbs").exists(), "淘金池缩略图不进完整备份");
    assert!(!expected_dir.join("library/orphan-unreferenced.bin").exists());
    assert!(!expected_dir.join("thumbs/orphan-unreferenced.webp").exists());
    assert!(!expected_dir.join("logs").exists());
    assert!(!expected_dir.join("config.json").exists());
    assert!(!fs::read_to_string(expected_dir.join("backup-manifest.json")).unwrap().contains("pool-session"));
    assert!(expected_dir.is_dir(), "暂存目录已原子改名，没有半成品残留");
    let leftovers: Vec<_> = fs::read_dir(&parent).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().to_string()).collect();
    assert_eq!(leftovers, vec![format!("{BACKUP_PREFIX}{STAMP}")]);

    let manifest: Value = serde_json::from_slice(&fs::read(expected_dir.join("backup-manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["format"], "memedock-backup");
    assert_eq!(manifest["version"], 1);
    assert_eq!(manifest["appVersion"], "test-version");
    assert_eq!(manifest["schemaVersion"], SCHEMA_VERSION);
    assert_eq!(manifest["createdAtMs"], NOW);
    assert_eq!(manifest["stickerCount"], 2);
    assert_eq!(manifest["activeStickerCount"], 1);
    assert_eq!(manifest["trashedStickerCount"], 1);
    assert_eq!(manifest["included"], serde_json::json!(["library.db", "library", "thumbs"]));
    assert_eq!(manifest["excluded"], serde_json::json!(["pool_thumbs"]));
    let mut strings = Vec::new();
    collect_strings(&manifest, &mut strings);
    let joined = strings.join("\n");
    assert!(!joined.contains(&tmp.path().to_string_lossy().to_string()));
    assert!(!joined.contains("9988776655"));
    assert!(!joined.to_ascii_lowercase().contains("qqcache"));
    assert!(!joined.contains("pool-session"));

    // 源目录完全未动；同毫秒再次备份也不会覆盖第一份。
    assert_eq!(fs::read(root.join("library/a.gif")).unwrap(), active_bytes);
    assert_eq!(fs::read(root.join("library/trash.gif")).unwrap(), trash_bytes);
    assert_eq!(fs::read(root.join("pool_thumbs/pool-session.webp")).unwrap(), b"POOL-SECRET-THUMB");
    assert_eq!(tree_paths(&root), root_before, "备份是只读操作，不改动正式数据形态");
    let db_before: i64 = conn.query_row("SELECT COUNT(*) FROM stickers", [], |row| row.get(0)).unwrap();
    assert_eq!(db_before, 2);

    let mut noop = |_: BackupProgress| {};
    let second = create_backup(&conn, &root, &parent.to_string_lossy(), "backup-second", NOW, "test-version", &|| false, &mut noop).unwrap();
    assert_eq!(PathBuf::from(&second.backup_dir), parent.join(format!("{BACKUP_PREFIX}{STAMP}-2")));
    assert_eq!(second.file_count, 6);
    assert_eq!(fs::read(expected_dir.join("library/a.gif")).unwrap(), active_bytes);
    assert_eq!(fs::read(PathBuf::from(&second.backup_dir).join("library/a.gif")).unwrap(), active_bytes);
    let mut names: Vec<_> = fs::read_dir(&parent).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, vec![std::ffi::OsString::from(format!("{BACKUP_PREFIX}{STAMP}")), format!("{BACKUP_PREFIX}{STAMP}-2").into()]);
}

#[test]
fn backup_rejects_unsafe_destinations_before_writing() {
    let (tmp, conn, root) = fixture();
    let cases = vec![
        (root.to_string_lossy().into_owned(), "destination_inside_data_root"),
        (root.join("library").to_string_lossy().into_owned(), "destination_inside_data_root"),
        (root.join("not-yet/nested").to_string_lossy().into_owned(), "destination_inside_data_root"),
        (tmp.path().to_string_lossy().into_owned(), "destination_contains_data_root"),
        ("relative-backup".to_string(), "invalid_destination"),
        ("   ".to_string(), "invalid_destination"),
    ];
    let before = tree_paths(tmp.path());
    for (parent, code) in cases {
        let mut noop = |_: BackupProgress| {};
        let err = create_backup(&conn, &root, &parent, "negative", NOW, "test-version", &|| false, &mut noop).expect_err("非法备份位置必须拒绝");
        assert_eq!(err.code(), code, "parent={parent}");
        assert_eq!(tree_paths(tmp.path()), before, "拒绝时不得写入或创建目录：{parent}");
    }
}

#[test]
fn backup_failure_cleans_partial_output_and_preserves_existing_files() {
    let (tmp, conn, root) = fixture();
    let original = b"ORIGINAL-MAIN-ASSET".to_vec();
    let thumb = b"ORIGINAL-THUMB".to_vec();
    let _id = add_sticker(&conn, &root, "半截表情", "half.gif", &original, &thumb, NOW);
    // 快照和第一份原图写完之后才会发现缺缩略图。
    fs::remove_file(root.join("thumbs/half.gif.webp")).unwrap();
    let root_before = tree_paths(&root);
    let parent = tmp.path().join("备份失败清理");
    fs::create_dir_all(&parent).unwrap();
    fs::write(parent.join("用户原文件.txt"), b"keep-me").unwrap();
    let parent_before = tree_paths(&parent);
    let mut noop = |_: BackupProgress| {};
    let err = create_backup(&conn, &root, &parent.to_string_lossy(), "missing", NOW, "test-version", &|| false, &mut noop).expect_err("缺源文件时完整备份应中止");
    assert_eq!(err.code(), "backup_source_missing");
    let message = err.to_string();
    assert!(message.contains("thumbs") && message.contains("half.gif.webp"), "错误应指出缺失的主库相对文件：{}", message);
    assert_eq!(tree_paths(&parent), parent_before, "失败后不得留下快照、原图或临时目录");
    assert_eq!(fs::read(parent.join("用户原文件.txt")).unwrap(), b"keep-me");
    assert_eq!(tree_paths(&root), root_before, "失败不得改动主库");
    assert_eq!(fs::read(root.join("library/half.gif")).unwrap(), original);
    assert_eq!(conn.query_row("SELECT COUNT(*) FROM stickers", [], |row| row.get::<_, i64>(0)).unwrap(), 1);

    // 目标父路径被同名文件占用：干净报错，不触碰该文件。
    let occupied = tmp.path().join("被文件占用的位置");
    fs::write(&occupied, b"not-a-dir").unwrap();
    let err = create_backup(&conn, &root, &occupied.to_string_lossy(), "occupied", NOW, "test-version", &|| false, &mut noop).expect_err("同名文件不能作为备份父目录");
    assert_eq!(err.code(), "backup_failed");
    assert_eq!(fs::read(&occupied).unwrap(), b"not-a-dir");
}

#[test]
fn backup_cancel_cleans_staging_and_new_parent_directories() {
    let (tmp, conn, root) = fixture();
    let original = b"COPY-ONE-ORIGINAL".to_vec();
    let thumb = b"COPY-TWO-THUMB".to_vec();
    let _id = add_sticker(&conn, &root, "取消测试", "one.gif", &original, &thumb, NOW);
    let root_before = tree_paths(&root);
    let parent = tmp.path().join("取消保留的已有目录");
    fs::create_dir_all(&parent).unwrap();
    let parent_before = tree_paths(&parent);
    // 调用顺序：开工前(1)、快照后(2)、复制第一份文件前(3)、第二份前(4)。在已复制一份原图后取消。
    let calls = Cell::new(0usize);
    let cancel = || { let next = calls.get() + 1; calls.set(next); next >= 4 };
    let mut events = Vec::new();
    let mut emit = |event: BackupProgress| events.push(event);
    let err = create_backup(&conn, &root, &parent.to_string_lossy(), "cancel-backup", NOW, "test-version", &cancel, &mut emit).unwrap_err();
    drop(emit);
    assert_eq!(err.code(), "backup_cancelled");
    assert_eq!(calls.get(), 4);
    assert_eq!(tree_paths(&parent), parent_before, "中转目录及已复制的半份文件必须清空");
    assert_eq!(tree_paths(&root), root_before);
    assert_eq!(fs::read(root.join("library/one.gif")).unwrap(), original);
    assert_eq!(events.first().unwrap().phase, "snapshot");
    assert!(events.iter().all(|event| event.phase != "completed"), "取消不得报告完成");

    // 父目录是本次新建时，取消后连新建的空父目录也一并撤回。
    let fresh_parent = tmp.path().join("备份取消新目录/下一层");
    let calls = Cell::new(0usize);
    let cancel = || { let next = calls.get() + 1; calls.set(next); next >= 1 };
    let mut noop = |_: BackupProgress| {};
    let err = create_backup(&conn, &root, &fresh_parent.to_string_lossy(), "cancel-before", NOW, "test-version", &cancel, &mut noop).unwrap_err();
    assert_eq!(err.code(), "backup_cancelled");
    assert_eq!(calls.get(), 1);
    assert!(!fresh_parent.exists());
    assert!(!tmp.path().join("备份取消新目录").exists());
    assert_eq!(tree_paths(&root), root_before);
}

#[test]
fn backup_io_errors_explain_space_and_permission_problems() {
    for (os_code, hint) in [(112, "磁盘空间不足"), (28, "存储空间不足"), (5, "没有写入权限")] {
        let err = map_backup_io(io::Error::from_raw_os_error(os_code), "复制主库文件失败");
        assert_eq!(err.code(), "backup_failed");
        assert!(err.to_string().contains(hint), "{} 应给出清晰提示：{}", os_code, err);
    }
}
