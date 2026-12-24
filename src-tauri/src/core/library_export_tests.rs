use super::*;
use crate::db::{self, queries::{self, NewSticker}};
use serde_json::{json, Value};
use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

const NOW: i64 = 1_800_000_000_000;
const DAY: i64 = 86_400_000;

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

fn attach_category(conn: &Connection, sticker: i64, category: i64) {
    conn.execute("INSERT INTO sticker_categories(sticker_id, category_id) VALUES(?1, ?2)", rusqlite::params![sticker, category]).unwrap();
}

fn attach_tag(conn: &Connection, sticker: i64, tag: i64) {
    conn.execute("INSERT INTO sticker_tags(sticker_id, tag_id) VALUES(?1, ?2)", rusqlite::params![sticker, tag]).unwrap();
}

fn tune(conn: &Connection, sticker: i64, aliases: &str, favorite: bool, trashed: bool, updated_at: i64) {
    conn.execute(
        "UPDATE stickers SET aliases = ?1, is_favorite = ?2, is_trashed = ?3, updated_at = ?4 WHERE id = ?5",
        rusqlite::params![aliases, favorite as i64, trashed as i64, updated_at, sticker],
    ).unwrap();
}

#[allow(clippy::too_many_arguments)]
fn add_sticker(conn: &Connection, root: &Path, name: &str, stored: &str, format: &str, bytes: &[u8], created_at: i64, create_source: bool) -> i64 {
    let rel = format!("library/{stored}");
    let abs = root.join(&rel);
    if create_source {
        if let Some(parent) = abs.parent() { fs::create_dir_all(parent).unwrap(); }
        fs::write(&abs, bytes).unwrap();
    }
    let thumb = format!("thumbs/{stored}.webp");
    let dto = queries::insert_sticker(conn, &NewSticker {
        sha256: &format!("sha-{stored}"),
        file_path: &rel,
        thumb_path: &thumb,
        orig_filename: "original_secret_9988776655.gif",
        format,
        is_animated: format == "gif",
        width: 1,
        height: 1,
        file_size: bytes.len() as i64,
        name,
        source_type: "qq",
        source_ref: r"C:\Users\9988776655\QQCache\secret.gif",
        category_id: None,
        created_at,
        updated_at: created_at,
    }).unwrap();
    dto.id
}

/// 可独立播放的最小 GIF 动图（两帧循环），追加标签用于区分每张图。
fn gif_bytes(tag: &str) -> Vec<u8> {
    let mut v = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x00\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;\x21\xf9\x04\x00\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;".to_vec();
    v.extend_from_slice(tag.as_bytes());
    v
}

fn base_filter(scope: ExportScope, time: ExportTimeFilter) -> ExportFilter {
    ExportFilter { scope, category_id: None, sticker_ids: Vec::new(), time_filter: time, custom_since_ms: None }
}

fn tree_paths(root: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = walkdir::WalkDir::new(root).into_iter().map(|entry| entry.unwrap().path().to_path_buf()).collect();
    paths.sort();
    paths
}

fn collect_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) => out.push(text.clone()),
        Value::Array(items) => for item in items { collect_strings(item, out); },
        Value::Object(map) => for (_, item) in map { collect_strings(item, out); },
        _ => {}
    }
}

fn assert_manifest_private(doc: &Value, tmp_root: &Path, data_root: &Path) {
    let mut strings = Vec::new();
    collect_strings(doc, &mut strings);
    let joined = strings.join("\n");
    let lower = joined.to_ascii_lowercase();
    assert!(!joined.contains(&tmp_root.to_string_lossy().to_string()), "清单泄露了绝对目录");
    assert!(!joined.contains(&data_root.to_string_lossy().to_string()), "清单泄露了数据目录");
    assert!(!joined.contains("9988776655"), "清单泄露了 QQ 号");
    assert!(!lower.contains("qqcache"), "清单泄露了 QQ 缓存路径");
    assert!(!joined.contains("original_secret"), "清单泄露了来源文件名");
    assert!(!lower.contains("source_ref") && !lower.contains("sourceref"), "清单不应含来源字段");
    assert!(!lower.contains("filepath") && !lower.contains("file_path"), "清单不应含本机文件路径字段");
    assert!(!lower.contains("origfilename") && !lower.contains("orig_filename"), "清单不应含原始文件名");
    assert!(!lower.contains("\"c:\\"), "清单不应含盘符绝对路径");
}

#[test]
fn preview_follows_scope_layout_created_at_and_multi_category() {
    let (tmp, conn, root) = fixture();
    let cat_a = add_category(&conn, "甲", 1);
    let cat_b = add_category(&conn, "乙", 2);
    let old_bytes = gif_bytes("old");
    let png_bytes = b"PNG-recent-a".to_vec();
    let fav_bytes = gif_bytes("favorite");
    let trash_bytes = gif_bytes("trashed");

    let s_old = add_sticker(&conn, &root, "旧图", "old.gif", "gif", &old_bytes, NOW - 10 * DAY, true);
    attach_category(&conn, s_old, cat_a);
    attach_category(&conn, s_old, cat_b);
    // 最近使用与收藏时间刻意晚于入库时间，时间筛选必须只看入库时间。
    tune(&conn, s_old, "旧, old", true, false, NOW - 1000);

    let s_recent_a = add_sticker(&conn, &root, "新甲", "recent_a.png", "png", &png_bytes, NOW - 2 * DAY, true);
    attach_category(&conn, s_recent_a, cat_a);
    let s_recent_fav = add_sticker(&conn, &root, "新收藏", "recent_fav.gif", "gif", &fav_bytes, NOW - DAY, true);
    tune(&conn, s_recent_fav, "", true, false, NOW);

    let s_trashed = add_sticker(&conn, &root, "回收站已收藏", "trashed.gif", "gif", &trash_bytes, NOW, true);
    attach_category(&conn, s_trashed, cat_a);
    tune(&conn, s_trashed, "", true, true, NOW);

    // 淘金池中尚未收入主库的条目不应出现在预览或导出中。
    conn.execute(
        "INSERT INTO cache_pool_items(bucket_kind, original_path, file_size, mtime_ms, format, last_seen_at, created_at) VALUES ('qq_cache', ?1, 3, 1, 'gif', 1, 1)",
        rusqlite::params![r"C:\Users\9988776655\QQCache\pool.gif"],
    ).unwrap();
    let before = tree_paths(tmp.path());

    let all = base_filter(ExportScope::All, ExportTimeFilter::All);
    let p = preview_export(&conn, &root, &all, ExportLayout::ByCategory, NOW).unwrap();
    assert_eq!((p.sticker_count, p.available_sticker_count, p.copy_count, p.available_copy_count, p.missing_count), (3, 3, 4, 4, 0), "旧图属于两类各一份，另两张无分类各一份；回收站排除");
    assert_eq!(p.total_bytes, old_bytes.len() as u64 * 2 + png_bytes.len() as u64 + fav_bytes.len() as u64);
    assert_eq!(p.category_name, None);
    assert_eq!(p.cutoff_ms, None);
    assert_eq!(p.time_basis, TIME_BASIS);

    let flat = preview_export(&conn, &root, &all, ExportLayout::Flat, NOW).unwrap();
    assert_eq!((flat.sticker_count, flat.copy_count, flat.available_copy_count), (3, 3, 3), "平铺多分类只留一份");
    assert_eq!(flat.total_bytes, old_bytes.len() as u64 + png_bytes.len() as u64 + fav_bytes.len() as u64);

    let favorites = base_filter(ExportScope::Favorites, ExportTimeFilter::All);
    let p = preview_export(&conn, &root, &favorites, ExportLayout::ByCategory, NOW).unwrap();
    assert_eq!((p.sticker_count, p.copy_count), (2, 3));
    assert_eq!(p.total_bytes, old_bytes.len() as u64 * 2 + fav_bytes.len() as u64);

    let recent2 = base_filter(ExportScope::All, ExportTimeFilter::Recent2);
    let p = preview_export(&conn, &root, &recent2, ExportLayout::ByCategory, NOW).unwrap();
    assert_eq!((p.sticker_count, p.copy_count), (2, 2), "恰好位于两天边界的新甲应计入");
    assert_eq!(p.cutoff_ms, Some(NOW - 2 * DAY));
    assert_eq!(p.total_bytes, png_bytes.len() as u64 + fav_bytes.len() as u64);

    let recent7 = base_filter(ExportScope::All, ExportTimeFilter::Recent7);
    let p = preview_export(&conn, &root, &recent7, ExportLayout::ByCategory, NOW).unwrap();
    assert_eq!((p.sticker_count, p.copy_count), (2, 2));
    assert_eq!(p.cutoff_ms, Some(NOW - 7 * DAY));
   
    let fav_recent2 = base_filter(ExportScope::Favorites, ExportTimeFilter::Recent2);
    let p = preview_export(&conn, &root, &fav_recent2, ExportLayout::Flat, NOW).unwrap();
    assert_eq!((p.sticker_count, p.copy_count, p.total_bytes), (1, 1, fav_bytes.len() as u64), "旧图虽在最近使用/已收藏，入库已十天，不应计入最近两天");

    let mut custom = base_filter(ExportScope::All, ExportTimeFilter::Custom);
    custom.custom_since_ms = Some(NOW - DAY - 1);
    let p = preview_export(&conn, &root, &custom, ExportLayout::Flat, NOW).unwrap();
    assert_eq!((p.sticker_count, p.total_bytes), (1, fav_bytes.len() as u64));
    assert_eq!(p.cutoff_ms, Some(NOW - DAY - 1));
    custom.custom_since_ms = Some(NOW - 2 * DAY);
    let p = preview_export(&conn, &root, &custom, ExportLayout::Flat, NOW).unwrap();
    assert_eq!(p.sticker_count, 2);

    let mut category = base_filter(ExportScope::Category, ExportTimeFilter::All);
    category.category_id = Some(cat_a);
    let p = preview_export(&conn, &root, &category, ExportLayout::ByCategory, NOW).unwrap();
    assert_eq!((p.sticker_count, p.copy_count), (2, 3));
    assert_eq!(p.category_name.as_deref(), Some("甲"));
    assert_eq!(p.total_bytes, old_bytes.len() as u64 * 2 + png_bytes.len() as u64);
    let p = preview_export(&conn, &root, &category, ExportLayout::Flat, NOW).unwrap();
    assert_eq!((p.sticker_count, p.copy_count), (2, 2));
    category.category_id = Some(cat_b);
    let p = preview_export(&conn, &root, &category, ExportLayout::ByCategory, NOW).unwrap();
    assert_eq!((p.sticker_count, p.copy_count), (1, 2));
    assert_eq!(p.category_name.as_deref(), Some("乙"));

    let mut selected = base_filter(ExportScope::Selected, ExportTimeFilter::All);
    selected.sticker_ids = vec![s_recent_fav, s_trashed, s_recent_fav, 999_999];
    let p = preview_export(&conn, &root, &selected, ExportLayout::ByCategory, NOW).unwrap();
    assert_eq!((p.sticker_count, p.copy_count), (1, 1), "重复 ID、回收站与不存在 ID 不计入");
    selected.sticker_ids = vec![s_recent_a, s_old];
    let p = preview_export(&conn, &root, &selected, ExportLayout::ByCategory, NOW).unwrap();
    assert_eq!((p.sticker_count, p.copy_count), (2, 3));
    assert_eq!(p.total_bytes, old_bytes.len() as u64 * 2 + png_bytes.len() as u64);

    assert_eq!(tree_paths(tmp.path()), before, "预览是只读的，不写主库或输出目录");
}

#[test]
fn export_by_category_is_lossless_private_and_never_overwrites() {
    let (tmp, conn, root) = fixture();
    let common = add_category(&conn, "常用", 1);
    let slash = add_category(&conn, "表情/包", 2);
    let tag_cute = add_tag(&conn, "萌", 1);
    let tag_freq = add_tag(&conn, "高频", 2);

    let gif = gif_bytes("cat");
    let png = b"PNG-uncat-original".to_vec();
    let jpg1 = b"JPG-ONE-original".to_vec();
    let jpg2 = b"JPG-TWO-original".to_vec();
    let s1 = add_sticker(&conn, &root, "猫猫:开心?", "multi.gif", "gif", &gif, NOW - DAY, true);
    attach_category(&conn, s1, common);
    attach_category(&conn, s1, slash);
    attach_tag(&conn, s1, tag_cute);
    attach_tag(&conn, s1, tag_freq);
    tune(&conn, s1, "happy, 喵喵", true, false, NOW + 123);
    let s2 = add_sticker(&conn, &root, "", "uncat.png", "png", &png, NOW - 2 * DAY, true);
    let s3 = add_sticker(&conn, &root, "CON", "reserved1.jpg", "jpg", &jpg1, NOW - 3 * DAY, true);
    attach_category(&conn, s3, common);
    let s4 = add_sticker(&conn, &root, "CON", "reserved2.jpg", "jpg", &jpg2, NOW - DAY, true);
    attach_category(&conn, s4, common);
    let s_trash = add_sticker(&conn, &root, "不应导出", "gone.gif", "gif", &gif_bytes("gone"), NOW, true);
    attach_category(&conn, s_trash, common);
    tune(&conn, s_trash, "", true, true, NOW);
    conn.execute(
        "INSERT INTO cache_pool_items(bucket_kind, original_path, file_size, mtime_ms, format, last_seen_at, created_at) VALUES ('qq_cache', ?1, 3, 1, 'gif', 1, 1)",
        rusqlite::params![r"C:\Users\9988776655\QQCache\qq-9988776655.gif"],
    ).unwrap();
    let root_before = tree_paths(&root);

    let dest = tmp.path().join("导出位置");
    let folder = dest.join("常用");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("_CON.jpg"), b"old-one").unwrap();
    fs::write(dest.join("sticker-000002.png"), b"old-root").unwrap();
    fs::write(dest.join("MemeDock-导出清单.json"), b"old-manifest").unwrap();
    let request = ExportRequest {
        filter: base_filter(ExportScope::All, ExportTimeFilter::All),
        destination: dest.to_string_lossy().into_owned(),
        layout: ExportLayout::ByCategory,
        include_manifest: true,
        operation_id: "export-test".into(),
    };
    let mut events: Vec<ExportProgress> = Vec::new();
    let mut emit = |event: ExportProgress| events.push(event);
    let report = execute_export(&conn, &root, &request, NOW, &|| false, &mut emit).unwrap();
    drop(emit);

    assert_eq!((report.total_stickers, report.exported, report.missing, report.failed), (4, 4, 0, 0));
    assert_eq!((report.planned_files, report.exported_files), (5, 5));
    assert_eq!(report.total_bytes, gif.len() as u64 * 2 + (png.len() + jpg1.len() + jpg2.len()) as u64);
    assert!(!report.cancelled);
    assert_eq!(report.destination, dest.to_string_lossy());
    assert!(report.manifest_written);
    assert_eq!(report.manifest_file_name.as_deref(), Some("MemeDock-导出清单 (2).json"));
    assert!(report.issues.is_empty());
    assert_eq!(events.first().unwrap().phase, "exporting");
    assert_eq!((events.first().unwrap().processed, events.first().unwrap().total), (0, 4));
    let last = events.last().unwrap();
    assert_eq!((last.phase, last.processed, last.total, last.exported, last.missing, last.failed), ("completed", 4, 4, 4, 0, 0));
    assert_eq!(last.operation_id, "export-test");

    // 原图逐字节一致，动图帧完整；已有文件绝不覆盖。
    assert_eq!(fs::read(dest.join("常用").join("猫猫_开心_.gif")).unwrap(), gif);
    assert_eq!(fs::read(dest.join("表情_包").join("猫猫_开心_.gif")).unwrap(), gif);
    assert_eq!(&fs::read(dest.join("常用").join("猫猫_开心_.gif")).unwrap()[..6], b"GIF89a");
    assert_eq!(fs::read(dest.join("sticker-000002 (2).png")).unwrap(), png);
    assert_eq!(fs::read(dest.join("常用").join("_CON (2).jpg")).unwrap(), jpg1);
    assert_eq!(fs::read(dest.join("常用").join("_CON (3).jpg")).unwrap(), jpg2);
    assert_eq!(fs::read(dest.join("sticker-000002.png")).unwrap(), b"old-root");
    assert_eq!(fs::read(dest.join("常用").join("_CON.jpg")).unwrap(), b"old-one");
    assert_eq!(fs::read(dest.join("MemeDock-导出清单.json")).unwrap(), b"old-manifest");
    assert!(!dest.join("表情_包").join("_CON.jpg").exists());
    assert_eq!(tree_paths(&root), root_before, "导出绝不改动主库或 QQ 来源记录对应的文件");

    let manifest_bytes = fs::read(dest.join("MemeDock-导出清单 (2).json")).unwrap();
    let doc: Value = serde_json::from_slice(&manifest_bytes).unwrap();
    assert_eq!(doc["format"], "memedock-export");
    assert_eq!(doc["version"], 1);
    assert_eq!(doc["appVersion"], env!("CARGO_PKG_VERSION"));
    assert!(doc["exportedAtMs"].as_i64().unwrap() > 0);
    assert_eq!(doc["destination"], ".");
    assert_eq!(doc["filter"]["scope"], "all");
    assert_eq!(doc["filter"]["timeFilter"], "all");
    assert_eq!(doc["filter"]["timeBasis"], TIME_BASIS);
    assert_eq!(doc["filter"]["nowMs"], NOW);
    assert_eq!(doc["filter"]["cutoffMs"], Value::Null);
    assert_eq!(doc["filter"]["layout"], "by_category");
    assert_eq!(doc["filter"]["includeTrashed"], false);
    assert_eq!(doc["filter"]["excludedPool"], true);
    assert_eq!(doc["filter"]["uncategorizedLocation"], "export_root");
    let items = doc["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    assert!(items.iter().all(|item| item["id"].as_i64() != Some(s_trash)));
    let item = items.iter().find(|item| item["id"].as_i64() == Some(s1)).unwrap();
    assert_eq!(item["name"], "猫猫:开心?");
    assert_eq!(item["aliases"], json!(["happy", "喵喵"]));
    assert_eq!(item["tags"], json!(["萌", "高频"]));
    assert_eq!(item["categories"], json!(["常用", "表情/包"]));
    assert_eq!(item["favorite"], true);
    assert_eq!(item["createdAtMs"], NOW - DAY);
    assert_eq!(item["format"], "gif");
    assert_eq!(item["sha256"], "sha-multi.gif");
    assert_eq!(item["exportedFiles"], json!([
        {"path": "常用/猫猫_开心_.gif", "category": "常用"},
        {"path": "表情_包/猫猫_开心_.gif", "category": "表情/包"}
    ]));
    let uncat = items.iter().find(|item| item["id"].as_i64() == Some(s2)).unwrap();
    assert_eq!(uncat["name"], "");
    assert_eq!(uncat["aliases"], json!([]));
    assert_eq!(uncat["tags"], json!([]));
    assert_eq!(uncat["categories"], json!([]));
    assert_eq!(uncat["favorite"], false);
    assert_eq!(uncat["exportedFiles"], json!([{"path": "sticker-000002 (2).png", "category": null}]));
    assert_manifest_private(&doc, tmp.path(), &root);
    assert!(!String::from_utf8_lossy(&manifest_bytes).contains("不应导出"));

    // 平铺：多分类表情只一份，无分类与有分类都在根目录。
    let flat_dest = tmp.path().join("平铺导出");
    let flat_request = ExportRequest {
        filter: base_filter(ExportScope::All, ExportTimeFilter::All),
        destination: flat_dest.to_string_lossy().into_owned(),
        layout: ExportLayout::Flat,
        include_manifest: true,
        operation_id: "flat-test".into(),
    };
    let mut flat_events = Vec::new();
    let mut emit_flat = |event: ExportProgress| flat_events.push(event);
    let flat_report = execute_export(&conn, &root, &flat_request, NOW, &|| false, &mut emit_flat).unwrap();
    drop(emit_flat);
    assert_eq!((flat_report.total_stickers, flat_report.exported, flat_report.exported_files, flat_report.planned_files), (4, 4, 4, 4));
    assert_eq!(flat_report.total_bytes, gif.len() as u64 + (png.len() + jpg1.len() + jpg2.len()) as u64);
    assert!(flat_report.manifest_written);
    assert_eq!(flat_report.manifest_file_name.as_deref(), Some("MemeDock-导出清单.json"));
    assert_eq!(flat_events.last().unwrap().phase, "completed");
    assert_eq!(fs::read(flat_dest.join("猫猫_开心_.gif")).unwrap(), gif);
    assert_eq!(fs::read(flat_dest.join("sticker-000002.png")).unwrap(), png);
    assert_eq!(fs::read(flat_dest.join("_CON.jpg")).unwrap(), jpg1);
    assert_eq!(fs::read(flat_dest.join("_CON (2).jpg")).unwrap(), jpg2);
    let mut names: Vec<_> = fs::read_dir(&flat_dest).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, vec![std::ffi::OsString::from("MemeDock-导出清单.json"), "_CON (2).jpg".into(), "_CON.jpg".into(), "sticker-000002.png".into(), "猫猫_开心_.gif".into()]);
    assert!(names.iter().all(|name| fs::metadata(flat_dest.join(name)).unwrap().is_file()));
    let flat_doc: Value = serde_json::from_slice(&fs::read(flat_dest.join("MemeDock-导出清单.json")).unwrap()).unwrap();
    assert_eq!(flat_doc["filter"]["layout"], "flat");
    assert_eq!(flat_doc["filter"]["uncategorizedLocation"], "flat_root");
    let flat_items = flat_doc["items"].as_array().unwrap();
    assert_eq!(flat_items.len(), 4);
    let flat_s1 = flat_items.iter().find(|item| item["id"].as_i64() == Some(s1)).unwrap();
    assert_eq!(flat_s1["categories"], json!(["常用", "表情/包"]), "平铺不丢元数据里的原始归属");
    assert_eq!(flat_s1["exportedFiles"], json!([{"path": "猫猫_开心_.gif", "category": null}]));
    assert_manifest_private(&flat_doc, tmp.path(), &root);
}

#[test]
fn export_skips_missing_and_failed_items_but_keeps_successes() {
    let (tmp, conn, root) = fixture();
    let cat_a = add_category(&conn, "甲", 1);
    let cat_b = add_category(&conn, "乙", 2);
    let dest = tmp.path().join("部分成功导出");
    fs::create_dir_all(&dest).unwrap();
    // 用同名文件堵住第二个分类文件夹，让多分类副本写到一半失败。
    fs::write(dest.join("乙"), b"blocker").unwrap();
    let ok_bytes = b"OKPNG-original".to_vec();
    let half = gif_bytes("half");
    let ok = add_sticker(&conn, &root, "完成", "ok.png", "png", &ok_bytes, NOW - DAY, true);
    let missing = add_sticker(&conn, &root, "丢失", "missing.gif", "gif", &gif_bytes("missing"), NOW - DAY, false);
    let failing = add_sticker(&conn, &root, "半途", "half.gif", "gif", &half, NOW - DAY, true);
    attach_category(&conn, failing, cat_a);
    attach_category(&conn, failing, cat_b);
    let filter = base_filter(ExportScope::All, ExportTimeFilter::All);

    let preview = preview_export(&conn, &root, &filter, ExportLayout::ByCategory, NOW).unwrap();
    assert_eq!((preview.sticker_count, preview.available_sticker_count, preview.missing_count), (3, 2, 1));
    assert_eq!((preview.copy_count, preview.available_copy_count), (4, 3));
    assert_eq!(preview.total_bytes, ok_bytes.len() as u64 + half.len() as u64 * 2);

    let request = ExportRequest { destination: dest.to_string_lossy().into_owned(), layout: ExportLayout::ByCategory, include_manifest: true, operation_id: "partial-test".into(), filter };
    let mut events = Vec::new();
    let mut emit = |event: ExportProgress| events.push(event);
    let report = execute_export(&conn, &root, &request, NOW, &|| false, &mut emit).unwrap();
    drop(emit);
    assert_eq!((report.total_stickers, report.exported, report.missing, report.failed), (3, 1, 1, 1));
    assert_eq!((report.planned_files, report.exported_files), (4, 1));
    assert_eq!(report.total_bytes, ok_bytes.len() as u64);
    assert!(!report.cancelled);
    assert!(report.manifest_written);
    assert_eq!(report.issues.len(), 2);
    assert_eq!(report.issues[0].sticker_id, missing);
    assert_eq!(report.issues[0].label, "丢失");
    assert!(report.issues[0].reason.contains("缺失"), "原因：{}", report.issues[0].reason);
    assert_eq!(report.issues[1].sticker_id, failing);
    assert_eq!(report.issues[1].label, "半途");
    assert!(report.issues[1].reason.contains("无法创建分类文件夹"), "原因：{}", report.issues[1].reason);
    let last = events.last().unwrap();
    assert_eq!((last.phase, last.processed, last.total, last.exported, last.missing, last.failed), ("completed", 3, 3, 1, 1, 1));

    assert_eq!(fs::read(dest.join("完成.png")).unwrap(), ok_bytes);
    assert_eq!(fs::read(dest.join("乙")).unwrap(), b"blocker");
    assert!(!dest.join("甲").exists(), "半途失败后应撤销已写入的副本与刚创建的空分类文件夹");
    assert!(!dest.join("丢失.gif").exists());
    let mut names: Vec<_> = fs::read_dir(&dest).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, vec![std::ffi::OsString::from("MemeDock-导出清单.json"), "乙".into(), "完成.png".into()]);
    let doc: Value = serde_json::from_slice(&fs::read(dest.join("MemeDock-导出清单.json")).unwrap()).unwrap();
    let items = doc["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "清单只记录实际完整导出的表情");
    assert_eq!(items[0]["id"].as_i64(), Some(ok));
    assert_eq!(items[0]["exportedFiles"], json!([{"path": "完成.png", "category": null}]));
    assert_eq!(fs::read(root.join("library/half.gif")).unwrap(), half, "失败只影响导出副本，与原图无关");
    assert_eq!(fs::read(root.join("library/ok.png")).unwrap(), ok_bytes);
}

#[test]
fn export_rejects_dangerous_destinations_and_empty_or_invalid_filters() {
    let (tmp, conn, root) = fixture();
    let active = add_sticker(&conn, &root, "一张", "one.gif", "gif", &gif_bytes("one"), NOW, true);
    let trashed = add_sticker(&conn, &root, "回收站", "trash.gif", "gif", &gif_bytes("trash"), NOW, true);
    tune(&conn, trashed, "", true, true, NOW);
    let filter = base_filter(ExportScope::All, ExportTimeFilter::All);
    let before = tree_paths(tmp.path());
    let cases = vec![
        (root.to_string_lossy().into_owned(), "destination_inside_data_root"),
        (root.join("library").to_string_lossy().into_owned(), "destination_inside_data_root"),
        (root.join("new/nested/export").to_string_lossy().into_owned(), "destination_inside_data_root"),
        (tmp.path().to_string_lossy().into_owned(), "destination_contains_data_root"),
        ("relative/out".to_string(), "invalid_destination"),
        ("   ".to_string(), "invalid_destination"),
    ];
    for (destination, code) in cases {
        let request = ExportRequest { filter: filter.clone(), destination: destination.clone(), layout: ExportLayout::Flat, include_manifest: true, operation_id: "bad".into() };
        let mut noop = |_: ExportProgress| {};
        let err = execute_export(&conn, &root, &request, NOW, &|| false, &mut noop).expect_err("危险或非法导出位置必须拒绝");
        assert_eq!(err.code(), code, "destination={destination}");
        assert_eq!(tree_paths(tmp.path()), before, "拒绝时不得创建或改动任何路径：{destination}");
    }

    let mut bad = base_filter(ExportScope::Category, ExportTimeFilter::All);
    assert_eq!(preview_export(&conn, &root, &bad, ExportLayout::Flat, NOW).unwrap_err().code(), "invalid_export_filter");
    bad.category_id = Some(999_999);
    assert_eq!(preview_export(&conn, &root, &bad, ExportLayout::ByCategory, NOW).unwrap_err().code(), "invalid_export_filter");
    let bad = base_filter(ExportScope::Selected, ExportTimeFilter::All);
    assert_eq!(preview_export(&conn, &root, &bad, ExportLayout::ByCategory, NOW).unwrap_err().code(), "invalid_export_filter");
    for value in [None, Some(0), Some(-1)] {
        let mut bad = base_filter(ExportScope::All, ExportTimeFilter::Custom);
        bad.custom_since_ms = value;
        assert_eq!(preview_export(&conn, &root, &bad, ExportLayout::ByCategory, NOW).unwrap_err().code(), "invalid_export_filter");
    }
    let mut valid = base_filter(ExportScope::All, ExportTimeFilter::Custom);
    valid.custom_since_ms = Some(1);
    let preview = preview_export(&conn, &root, &valid, ExportLayout::Flat, NOW).unwrap();
    assert_eq!((preview.sticker_count, preview.cutoff_ms), (1, Some(1)));

    let empty_dest = tmp.path().join("没有可导出的内容");
    let mut selected = base_filter(ExportScope::Selected, ExportTimeFilter::All);
    selected.sticker_ids = vec![trashed, 999_999];
    let request = ExportRequest { destination: empty_dest.to_string_lossy().into_owned(), layout: ExportLayout::Flat, include_manifest: true, operation_id: "empty".into(), filter: selected };
    let mut noop = |_: ExportProgress| {};
    let err = execute_export(&conn, &root, &request, NOW, &|| false, &mut noop).expect_err("只有回收站或无匹配时不得创建空导出");
    assert_eq!(err.code(), "export_empty");
    assert!(!empty_dest.exists());

    // 取消勾选附带清单时，只复制原图，不生成清单。
    let no_manifest_dest = tmp.path().join("不带清单");
    let mut chosen = base_filter(ExportScope::Selected, ExportTimeFilter::All);
    chosen.sticker_ids = vec![active];
    let request = ExportRequest { destination: no_manifest_dest.to_string_lossy().into_owned(), layout: ExportLayout::Flat, include_manifest: false, operation_id: "no-manifest".into(), filter: chosen };
    let mut emit = |_: ExportProgress| {};
    let report = execute_export(&conn, &root, &request, NOW, &|| false, &mut emit).unwrap();
    assert_eq!((report.exported, report.exported_files), (1, 1));
    assert!(!report.manifest_written);
    assert_eq!(report.manifest_file_name, None);
    let names: Vec<_> = fs::read_dir(&no_manifest_dest).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(names, vec![std::ffi::OsString::from("一张.gif")]);
}

#[test]
fn cancelled_export_rolls_back_only_its_own_files_and_directories() {
    let (tmp, conn, root) = fixture();
    let cat_a = add_category(&conn, "甲", 1);
    let cat_b = add_category(&conn, "乙", 2);
    let s1 = add_sticker(&conn, &root, "第一", "one.gif", "gif", &gif_bytes("one"), NOW, true);
    attach_category(&conn, s1, cat_a);
    attach_category(&conn, s1, cat_b);
    let s2 = add_sticker(&conn, &root, "第二", "two.gif", "gif", &gif_bytes("two"), NOW, true);
    attach_category(&conn, s2, cat_b);
    let root_before = tree_paths(&root);
    let dest = tmp.path().join("已有导出目录");
    fs::create_dir_all(&dest).unwrap();
    fs::write(dest.join("keep.txt"), b"user-file").unwrap();
    let dest_before = tree_paths(&dest);
    let filter = base_filter(ExportScope::All, ExportTimeFilter::All);
    let request = ExportRequest { filter: filter.clone(), destination: dest.to_string_lossy().into_owned(), layout: ExportLayout::ByCategory, include_manifest: true, operation_id: "cancel-test".into() };

    // 第一次预检查、第一张开始前各问一次；要求第二张开始前取消。
    let calls = Cell::new(0usize);
    let cancel = || { let next = calls.get() + 1; calls.set(next); next >= 3 };
    let mut events = Vec::new();
    let mut emit = |event: ExportProgress| events.push(event);
    let report = execute_export(&conn, &root, &request, NOW, &cancel, &mut emit).unwrap();
    drop(emit);
    assert_eq!(calls.get(), 3, "应在第一张的两个分类副本都写完后才要求取消");
    assert!(report.cancelled);
    assert_eq!((report.total_stickers, report.planned_files), (2, 3));
    assert_eq!((report.exported, report.exported_files, report.total_bytes), (0, 0, 0));
    assert_eq!((report.missing, report.failed), (0, 0));
    assert!(!report.manifest_written);
    assert_eq!(report.manifest_file_name, None);
    assert!(report.issues.is_empty());
    let last = events.last().unwrap();
    assert_eq!((last.phase, last.exported, last.missing, last.failed, last.total), ("cancelled", 0, 0, 0, 2));
    assert_eq!(tree_paths(&dest), dest_before, "应撤销第一张已写副本与新建分类目录，保留用户原文件");
    assert_eq!(tree_paths(&root), root_before, "取消不得改动主库");

    // 开工前已请求取消：连目标文件夹也不创建。
    let untouched = tmp.path().join("取消时未创建的目录/inner");
    let request = ExportRequest { destination: untouched.to_string_lossy().into_owned(), operation_id: "pre-cancel".into(), ..request.clone() };
    let mut noop = |_: ExportProgress| {};
    let report = execute_export(&conn, &root, &request, NOW, &|| true, &mut noop).unwrap();
    assert!(report.cancelled);
    assert_eq!((report.exported, report.exported_files, report.total_bytes), (0, 0, 0));
    assert_eq!((report.missing, report.failed), (0, 0));
    assert!(!report.manifest_written);
    assert!(!report.destination.is_empty());
    assert!(!tmp.path().join("取消时未创建的目录").exists());
    assert_eq!(tree_paths(&root), root_before);
}
