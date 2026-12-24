//! 统一入库管线：格式嗅探（魔数）-> 可选噪声过滤 -> SHA-256 精确去重 -> 首帧解码/缩略图 -> 落盘 -> 写库。
//!
//! 每个文件独立处理，任何单文件失败只记录到 report.errors/filtered，不中断整批导入。
//! 数据库锁只在“查重 / 插入 / 冲突复查”这些短操作期间持有，解码与磁盘写入不持锁。

use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use serde::Serialize;
use walkdir::WalkDir;

use crate::core::format_detect;
use crate::core::hash;
use crate::core::thumbnail;
use crate::db::queries::{self, NewSticker, StickerDto};
use crate::error::AppError;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportDuplicate {
    pub path: String,
    pub existing_id: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportFileError {
    pub path: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub scanned: usize,
    pub imported: Vec<StickerDto>,
    pub duplicates: Vec<ImportDuplicate>,
    /// 被 minSizeKb / minDimPx 判为噪声而未入库的文件；不算失败。
    pub filtered: Vec<ImportFileError>,
    pub errors: Vec<ImportFileError>,
    pub warnings: Vec<String>,
}

/// 实时进度负载，与前端 ImportProgress 对应（import://progress / sync://progress）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportProgress {
    pub operation_id: String,
    pub phase: String,
    pub scanned: usize,
    pub total: usize,
    pub imported: usize,
    pub duplicates: usize,
    pub filtered: usize,
    pub errors: usize,
    pub current_path: String,
}

#[derive(Debug, Clone, Copy)]
pub struct ImportOptions {
    /// 小于该大小的文件视为噪声；0 表示不过滤。
    pub min_size_kb: u64,
    /// 宽或高小于该像素数的文件视为噪声；0 表示不过滤。
    pub min_dim_px: u32,
}

impl ImportOptions {
    pub const NONE: Self = Self { min_size_kb: 0, min_dim_px: 0 };
    pub fn folder_defaults(min_size_kb: Option<u64>, min_dim_px: Option<u32>) -> Self {
        Self {
            min_size_kb: min_size_kb.unwrap_or(1).min(1024 * 1024),
            min_dim_px: min_dim_px.unwrap_or(32).min(100_000),
        }
    }
}

enum ImportOutcome {
    Imported(StickerDto),
    Duplicate(i64),
    Filtered(ImportFileError),
}

struct FileFailure {
    code: &'static str,
    message: String,
}

impl FileFailure {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }

    fn io(code: &'static str, err: std::io::Error) -> Self {
        Self::new(code, format!("文件读写失败：{err}"))
    }

    fn db(err: AppError) -> Self {
        Self::new("db_error", err.to_string())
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

/// 只接受契约中列出的来源类型，未知值归一为 manual。
fn normalize_source_type(source_type: &str) -> &'static str {
    match source_type {
        "manual" => "manual",
        "drag" => "drag",
        "qq_scan" => "qq_scan",
        "clipboard" => "clipboard",
        _ => "manual",
    }
}

fn progress_event(operation_id: &str, phase: &str, report: &ImportReport, total: usize, current_path: &str) -> ImportProgress {
    ImportProgress {
        operation_id: operation_id.to_string(),
        phase: phase.to_string(),
        scanned: report.scanned,
        total,
        imported: report.imported.len(),
        duplicates: report.duplicates.len(),
        filtered: report.filtered.len(),
        errors: report.errors.len(),
        current_path: current_path.to_string(),
    }
}

fn record_outcome(report: &mut ImportReport, raw: &str, outcome: Result<ImportOutcome, FileFailure>) {
    match outcome {
        Ok(ImportOutcome::Imported(dto)) => report.imported.push(dto),
        Ok(ImportOutcome::Duplicate(existing_id)) => report.duplicates.push(ImportDuplicate { path: raw.to_string(), existing_id }),
        Ok(ImportOutcome::Filtered(item)) => report.filtered.push(item),
        Err(failure) => report.errors.push(ImportFileError { path: raw.to_string(), code: failure.code.to_string(), message: failure.message }),
    }
}

/// 兼容 M1/M2 的入口：不启用噪声阈值，不推送 UI 进度事件。
pub fn import_files(
    conn: &Mutex<Connection>,
    data_root: &Path,
    paths: &[String],
    category_id: Option<i64>,
    source_type: &str,
) -> ImportReport {
    let mut ignored = |_event: ImportProgress| {};
    import_paths_with_progress(conn, data_root, paths, category_id, source_type, ImportOptions::NONE, "", &mut ignored)
}

/// 对已收集的文件列表执行入库并逐步上报进度（同时用于文件导入、文件夹导入、剪贴板与 QQ 同步）。
#[allow(clippy::too_many_arguments)]
pub fn import_paths_with_progress(
    conn: &Mutex<Connection>,
    data_root: &Path,
    paths: &[String],
    category_id: Option<i64>,
    source_type: &str,
    options: ImportOptions,
    operation_id: &str,
    progress: &mut dyn FnMut(ImportProgress),
) -> ImportReport {
    let source_type = normalize_source_type(source_type);
    let total = paths.len();
    let mut report = ImportReport { scanned: total, ..ImportReport::default() };
    let mut last_emit = std::time::Instant::now();
    for raw in paths {
        let path = Path::new(raw);
        let outcome = import_single(conn, data_root, path, category_id, source_type, options);
        record_outcome(&mut report, raw, outcome);
        if last_emit.elapsed() >= std::time::Duration::from_millis(40) {
            progress(progress_event(operation_id, "progress", &report, total, raw));
            last_emit = std::time::Instant::now();
        }
    }
    progress(progress_event(operation_id, "done", &report, total, ""));
    report
}

/// 递归扫描文件夹并入库：遍历完全在 Rust 完成，任何单个坏文件/目录不中断整批。
/// 进度事件 phase 为 scanning（枚举中）→ progress（逐文件入库）→ done。
#[allow(clippy::too_many_arguments)]
pub fn import_folder_with_progress(
    conn: &Mutex<Connection>,
    data_root: &Path,
    folder: &str,
    category_id: Option<i64>,
    source_type: &str,
    options: ImportOptions,
    operation_id: &str,
    progress: &mut dyn FnMut(ImportProgress),
) -> ImportReport {
    let root = Path::new(folder);
    let mut report = ImportReport::default();
    if !root.is_dir() {
        report.errors.push(ImportFileError {
            path: folder.to_string(),
            code: "not_a_directory".to_string(),
            message: "选择的路径不存在或不是文件夹".to_string(),
        });
        progress(progress_event(operation_id, "done", &report, 0, folder));
        return report;
    }
    let mut paths: Vec<String> = Vec::new();
    let mut last_emit = std::time::Instant::now();
    for entry in WalkDir::new(root).follow_links(false).into_iter() {
        match entry {
            Ok(entry) => {
                if entry.file_type().is_file() {
                    let raw = entry.path().to_string_lossy().into_owned();
                    paths.push(raw.clone());
                    report.scanned += 1;
                    if last_emit.elapsed() >= std::time::Duration::from_millis(40) {
                        progress(progress_event(operation_id, "scanning", &report, 0, &raw));
                        last_emit = std::time::Instant::now();
                    }
                }
            }
            Err(err) => {
                let path = err.path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| folder.to_string());
                report.errors.push(ImportFileError {
                    path,
                    code: "scan_error".to_string(),
                    message: format!("无法读取目录或文件，已跳过：{err}"),
                });
            }
        }
    }
    progress(progress_event(operation_id, "scanning", &report, paths.len(), ""));
    let normalized = normalize_source_type(source_type);
    let total = paths.len();
    let mut last_emit = std::time::Instant::now();
    for raw in &paths {
        let outcome = import_single(conn, data_root, Path::new(raw), category_id, normalized, options);
        record_outcome(&mut report, raw, outcome);
        if last_emit.elapsed() >= std::time::Duration::from_millis(40) {
            progress(progress_event(operation_id, "progress", &report, total, raw));
            last_emit = std::time::Instant::now();
        }
    }
    progress(progress_event(operation_id, "done", &report, total, ""));
    report
}

/// 兼容普通文件入口实现；每次只处理一个文件，所有错误转为 outcome。
fn import_single(
    conn: &Mutex<Connection>,
    data_root: &Path,
    path: &Path,
    category_id: Option<i64>,
    source_type: &str,
    options: ImportOptions,
) -> Result<ImportOutcome, FileFailure> {
    let raw = path.to_string_lossy().into_owned();
    let meta = fs::metadata(path).map_err(|err| FileFailure::io("file_unreadable", err))?;
    if !meta.is_file() {
        return Err(FileFailure::new("not_a_file", "目标不是普通文件"));
    }
    // 0) 大小噪声过滤（在读取魔数/哈希之前完成）。
    if options.min_size_kb > 0 && meta.len() < options.min_size_kb.saturating_mul(1024) {
        return Ok(ImportOutcome::Filtered(ImportFileError {
            path: raw,
            code: "too_small_size".to_string(),
            message: format!("文件小于 {} KB，按噪声过滤", options.min_size_kb),
        }));
    }

    // 1) 只看魔数，不看扩展名。
    let format = match format_detect::detect_file(path).map_err(|err| FileFailure::io("file_unreadable", err))? {
        Some(format) => format,
        None => return Err(FileFailure::new("unsupported_format", "不支持的图片格式（仅接受 GIF / PNG / JPG / WebP / BMP）")),
    };

    // 1.5) 尺寸噪声过滤：只读图片头，不完整解码；损坏图片仍走下方既有错误路径。
    if options.min_dim_px > 0 {
        if let Ok((width, height)) = thumbnail::probe_dimensions(path) {
            if width < options.min_dim_px || height < options.min_dim_px {
                return Ok(ImportOutcome::Filtered(ImportFileError {
                    path: raw,
                    code: "too_small_dimensions".to_string(),
                    message: format!("图片尺寸 {width}×{height} 小于 {} px，按噪声过滤", options.min_dim_px),
                }));
            }
        }
    }

    // 2) 精确去重（SHA-256）。短临界区。
    let sha256 = hash::sha256_file(path).map_err(|err| FileFailure::io("hash_failed", err))?;
    {
        let db = lock_db(conn);
        if let Some(existing) = queries::find_by_sha256(&db, &sha256).map_err(FileFailure::db)? {
            return Ok(ImportOutcome::Duplicate(existing.id));
        }
    }

    // 3) 解码首帧并生成缩略图（不持 DB 锁）。损坏/伪装文件在这里被拦下，不产生任何落盘。
    let thumb = thumbnail::generate_thumbnail(path).map_err(|err| FileFailure::new("image_decode_failed", err.to_string()))?;
    let is_animated = format_detect::is_animated(path, format);

    // 4) 内容寻址路径：library/{sha前2位}/{sha}.{ext} 与 thumbs/{sha前2位}/{sha}.webp
    let bucket = sha256.get(..2).ok_or_else(|| FileFailure::new("hash_failed", "SHA-256 摘要长度异常"))?;
    let disk_file_name = format!("{sha256}.{}", format.extension());
    let rel_file = format!("library/{bucket}/{disk_file_name}");
    let rel_thumb = format!("thumbs/{bucket}/{sha256}.webp");
    let abs_file = data_root.join("library").join(bucket).join(&disk_file_name);
    let abs_thumb = data_root.join("thumbs").join(bucket).join(format!("{sha256}.webp"));

    // 用户可能正好导入 data_root/library 里已有的文件：源与目标相同时不能自己覆盖自己。
    let same_file = matches!(
        (fs::canonicalize(path), abs_file.canonicalize()),
        (Ok(source), Ok(dest)) if source == dest
    );
    if !same_file {
        copy_atomic(path, &abs_file).map_err(|err| FileFailure::new("write_failed", format!("保存原图失败：{err}")))?;
    }
    if let Err(err) = write_atomic(&abs_thumb, &thumb.thumb_webp) {
        if !same_file {
            let _ = fs::remove_file(&abs_file);
        }
        return Err(FileFailure::new("write_failed", format!("保存缩略图失败：{err}")));
    }

    // 5) 写库。
    let now = now_millis();
    let orig_filename = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let name = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
    let source_ref = path.to_string_lossy().into_owned();
    let new_row = NewSticker {
        sha256: &sha256,
        file_path: &rel_file,
        thumb_path: &rel_thumb,
        orig_filename: &orig_filename,
        format: format.as_str(),
        is_animated,
        width: i64::from(thumb.width),
        height: i64::from(thumb.height),
        file_size: meta.len() as i64,
        name: &name,
        source_type,
        source_ref: &source_ref,
        category_id,
        created_at: now,
        updated_at: now,
    };
    let insert_result = {
        let db = lock_db(conn);
        queries::insert_sticker(&db, &new_row)
    };

    match insert_result {
        Ok(mut dto) => {
            queries::fill_abs_paths(&mut dto, data_root);
            Ok(ImportOutcome::Imported(dto))
        }
        Err(err) => {
            // 极小概率的并发冲突：唯一键已存在则按重复处理；否则回滚已落盘文件。
            let existing = {
                let db = lock_db(conn);
                queries::find_by_sha256(&db, &sha256).ok().flatten()
            };
            if let Some(existing) = existing {
                return Ok(ImportOutcome::Duplicate(existing.id));
            }
            let _ = fs::remove_file(&abs_thumb);
            if !same_file {
                let _ = fs::remove_file(&abs_file);
            }
            Err(FileFailure::new("db_error", err.to_string()))
        }
    }
}

/// 先写同目录临时文件再原子替换，避免崩溃留下半截文件。
fn copy_atomic(source: &Path, dest: &Path) -> Result<(), AppError> {
    let parent = dest.parent().ok_or_else(|| AppError::coded("write_failed", "目标路径缺少父目录"))?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut reader = fs::File::open(source)?;
        std::io::copy(&mut reader, tmp.as_file_mut())?;
        tmp.as_file_mut().flush()?;
    }
    tmp.persist(dest).map_err(|err| AppError::Io(err.error))?;
    Ok(())
}

fn write_atomic(dest: &Path, bytes: &[u8]) -> Result<(), AppError> {
    let parent = dest.parent().ok_or_else(|| AppError::coded("write_failed", "目标路径缺少父目录"))?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file_mut().flush()?;
    tmp.persist(dest).map_err(|err| AppError::Io(err.error))?;
    Ok(())
}

/// 淘金池「收入精选」的单文件结果。复用既有入库管线：魔数校验 → SHA-256 → 按 stickers.sha256 去重 →
/// 复制原图进 `library\` → 生成主库缩略图 → 写 stickers。绝不移动/修改源缓存文件。
pub(crate) enum PoolIngestOutcome {
    /// 新入库的精选表情（已完成收藏标记）。
    Imported(StickerDto),
    /// 主库已存在同 SHA-256：不重复拷文件，也不改动既有分类/名称/标签。
    AlreadyExisted(i64),
    /// 读取/校验/解码/写库失败（不会留下半截落盘文件）。
    Failed { code: &'static str, message: String },
}

/// 供 `core::pool::promote_pool_items` 复用；`mark_favorite` 只在本次真正新建 stickers 行时点亮。
pub(crate) fn ingest_pool_source(
    conn: &Mutex<Connection>,
    data_root: &Path,
    path: &Path,
    category_id: Option<i64>,
    mark_favorite: bool,
) -> PoolIngestOutcome {
    match import_single(conn, data_root, path, category_id, "qq_scan", ImportOptions::NONE) {
        Ok(ImportOutcome::Imported(mut dto)) => {
            if mark_favorite {
                let now = now_millis();
                let update = {
                    let db = lock_db(conn);
                    db.execute(
                        "UPDATE stickers SET is_favorite = 1, updated_at = ?1 WHERE id = ?2",
                        rusqlite::params![now, dto.id],
                    )
                };
                match update {
                    Ok(_) => {
                        dto.is_favorite = true;
                        dto.updated_at = now;
                    }
                    Err(err) => {
                        // 表情已成功落盘入库；收藏标记失败不撤销入库，但如实报告失败。
                        return PoolIngestOutcome::Failed { code: "db_error", message: err.to_string() };
                    }
                }
            }
            PoolIngestOutcome::Imported(dto)
        }
        Ok(ImportOutcome::Duplicate(id)) => PoolIngestOutcome::AlreadyExisted(id),
        Ok(ImportOutcome::Filtered(item)) => PoolIngestOutcome::Failed { code: "filtered", message: item.message },
        Err(failure) => PoolIngestOutcome::Failed { code: failure.code, message: failure.message },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use image::codecs::gif::{GifEncoder, Repeat};
    use image::codecs::webp::WebPEncoder;
    use image::{DynamicImage, ExtendedColorType, Frame, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};

    struct TestEnv {
        _tmp: tempfile::TempDir,
        data_root: PathBuf,
        source_dir: PathBuf,
        db: Mutex<Connection>,
    }

    impl TestEnv {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let data_root = tmp.path().join("data");
            let source_dir = tmp.path().join("source");
            for dir in [
                data_root.join("library"),
                data_root.join("thumbs"),
                data_root.join("trash"),
                source_dir.clone(),
            ] {
                fs::create_dir_all(dir).unwrap();
            }
            let conn = crate::db::open(&data_root.join("library.db")).unwrap();
            Self {
                _tmp: tmp,
                data_root,
                source_dir,
                db: Mutex::new(conn),
            }
        }

        fn path_of(&self, name: &str) -> PathBuf {
            self.source_dir.join(name)
        }
    }

    fn rgba_image(seed: u8) -> RgbaImage {
        RgbaImage::from_fn(24, 16, |x, y| {
            Rgba([
                seed.wrapping_add((x * 7) as u8),
                seed.wrapping_add((y * 11) as u8),
                seed.wrapping_mul(3),
                255,
            ])
        })
    }

    fn rgb_image(seed: u8) -> RgbImage {
        RgbImage::from_fn(24, 16, |x, y| {
            Rgb([
                seed.wrapping_add((x * 5) as u8),
                seed.wrapping_add((y * 9) as u8),
                seed.wrapping_mul(2),
            ])
        })
    }

    fn write_png(path: &Path, seed: u8) {
        DynamicImage::ImageRgba8(rgba_image(seed))
            .save_with_format(path, ImageFormat::Png)
            .unwrap();
    }

    fn write_jpeg(path: &Path, seed: u8) {
        DynamicImage::ImageRgb8(rgb_image(seed))
            .save_with_format(path, ImageFormat::Jpeg)
            .unwrap();
    }

    fn write_bmp(path: &Path, seed: u8) {
        DynamicImage::ImageRgb8(rgb_image(seed))
            .save_with_format(path, ImageFormat::Bmp)
            .unwrap();
    }

    fn write_webp(path: &Path, seed: u8) {
        let img = rgba_image(seed);
        let mut bytes = Vec::new();
        WebPEncoder::new_lossless(&mut bytes)
            .encode(
                img.as_raw(),
                img.width(),
                img.height(),
                ExtendedColorType::Rgba8,
            )
            .unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn write_animated_gif(path: &Path) {
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            encoder.set_repeat(Repeat::Infinite).unwrap();
            encoder.encode_frame(Frame::new(rgba_image(10))).unwrap();
            encoder.encode_frame(Frame::new(rgba_image(130))).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    fn to_strings(paths: &[PathBuf]) -> Vec<String> {
        paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn imports_supported_formats_dedupes_and_paginates() {
        let env = TestEnv::new();
        let a_png = env.path_of("a.png");
        let b_jpg = env.path_of("b.jpg");
        let c_gif = env.path_of("c.gif");
        let d_webp = env.path_of("d.webp");
        let e_bmp = env.path_of("e.bmp");
        let noext = env.path_of("noext");
        let a_dup = env.path_of("a_dup.png");
        let broken = env.path_of("broken");
        let fake_png = env.path_of("fake.png");

        write_png(&a_png, 1);
        write_jpeg(&b_jpg, 2);
        write_animated_gif(&c_gif);
        write_webp(&d_webp, 5);
        write_bmp(&e_bmp, 6);
        write_png(&noext, 7); // 没有扩展名，魔数仍是 PNG
        write_png(&a_dup, 1); // 与 a.png 内容完全相同
        fs::write(&broken, b"definitely not an image").unwrap();
        let mut fake = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        fake.extend_from_slice(&[0u8; 64]);
        fs::write(&fake_png, fake).unwrap();

        let paths = to_strings(&[
            a_png.clone(),
            b_jpg.clone(),
            c_gif.clone(),
            d_webp.clone(),
            e_bmp.clone(),
            noext.clone(),
            a_dup.clone(),
            broken.clone(),
            fake_png.clone(),
        ]);
        let report = import_files(&env.db, &env.data_root, &paths, None, "drag");

        assert_eq!(report.scanned, 9);
        assert_eq!(report.imported.len(), 6, "errors: {:?}", report.errors);
        assert_eq!(report.duplicates.len(), 1);
        assert_eq!(report.errors.len(), 2);

        let by_file = |filename: &str| {
            report
                .imported
                .iter()
                .find(|item| item.orig_filename == filename)
                .unwrap_or_else(|| panic!("missing {filename}"))
        };
        assert_eq!(by_file("a.png").format, "png");
        assert_eq!(by_file("b.jpg").format, "jpg");
        assert_eq!(by_file("d.webp").format, "webp");
        assert_eq!(by_file("e.bmp").format, "bmp");

        // 无后缀图片按魔数识别为 PNG，尺寸来自原图。
        let noext_dto = by_file("noext");
        assert_eq!(noext_dto.format, "png");
        assert_eq!((noext_dto.width, noext_dto.height), (24, 16));
        assert!(!noext_dto.is_animated);

        // 动图标记：真实两帧 GIF 为 true；静态 WebP/PNG 为 false。
        let gif_dto = by_file("c.gif");
        assert!(gif_dto.is_animated);
        assert!(!by_file("d.webp").is_animated);
        assert!(!by_file("a.png").is_animated);

        // 去重记录指向已入库的 a.png；失败项带精确 code。
        assert_eq!(report.duplicates[0].existing_id, by_file("a.png").id);
        assert_eq!(report.errors[0].code, "unsupported_format");
        assert_eq!(report.errors[1].code, "image_decode_failed");

        // 源类型归一 + 文件落盘路径与缩略图。
        for dto in &report.imported {
            assert_eq!(dto.source_type, "drag");
            let file_path = Path::new(&dto.file_abs_path);
            let thumb_path = Path::new(&dto.thumb_abs_path);
            assert!(file_path.is_file(), "missing original {}", dto.file_abs_path);
            assert!(thumb_path.is_file(), "missing thumb {}", dto.thumb_abs_path);
            assert!(dto.file_path.starts_with("library/"));
            assert!(dto.thumb_path.starts_with("thumbs/"));
            assert_eq!(
                hash::sha256_file(file_path).unwrap(),
                dto.sha256,
                "落盘内容应与哈希一致"
            );
            let thumb_bytes = fs::read(thumb_path).unwrap();
            assert!(thumb_bytes.starts_with(b"RIFF"));
            assert_eq!(&thumb_bytes[8..12], b"WEBP");
            let decoded =
                image::load_from_memory_with_format(&thumb_bytes, ImageFormat::WebP).unwrap();
            assert!(decoded.width().max(decoded.height()) <= thumbnail::THUMB_MAX_EDGE);
        }

        // 分页读取：6 条数据按 4/4 分页得到 4 + 2 条，total 始终为 6。
        {
            let db = lock_db(&env.db);
            let page1 = queries::search(
                &db,
                &queries::SearchFilter {
                    query: None,
                    smart_view: Some("all".to_string()),
                    category_id: None,
                    uncategorized_only: false,
                    tag_ids: Vec::new(),
                    animated_only: false,
                    format: None,
                    sort: None,
                    limit: 4,
                    offset: 0,
                },
                &env.data_root,
            )
            .unwrap();
            assert_eq!(page1.total, 6);
            assert_eq!(page1.items.len(), 4);

            let page2 = queries::search(
                &db,
                &queries::SearchFilter {
                    query: None,
                    smart_view: Some("all".to_string()),
                    category_id: None,
                    uncategorized_only: false,
                    tag_ids: Vec::new(),
                    animated_only: false,
                    format: None,
                    sort: None,
                    limit: 4,
                    offset: 4,
                },
                &env.data_root,
            )
            .unwrap();
            assert_eq!(page2.total, 6);
            assert_eq!(page2.items.len(), 2);
            assert!(page2.items.iter().all(|item| !item.file_abs_path.is_empty()));

            // 名称/格式/仅动图过滤。
            let gif_query = queries::search(
                &db,
                &queries::SearchFilter {
                    query: Some("gif".to_string()),
                    smart_view: Some("all".to_string()),
                    category_id: None,
                    uncategorized_only: false,
                    tag_ids: Vec::new(),
                    animated_only: false,
                    format: None,
                    sort: None,
                    limit: 24,
                    offset: 0,
                },
                &env.data_root,
            )
            .unwrap();
            assert_eq!(gif_query.total, 1);

            let animated_only = queries::search(
                &db,
                &queries::SearchFilter {
                    query: None,
                    smart_view: Some("all".to_string()),
                    category_id: None,
                    uncategorized_only: false,
                    tag_ids: Vec::new(),
                    animated_only: true,
                    format: None,
                    sort: None,
                    limit: 24,
                    offset: 0,
                },
                &env.data_root,
            )
            .unwrap();
            assert_eq!(animated_only.total, 1);
            assert_eq!(animated_only.items[0].orig_filename, "c.gif");

            let stats = queries::library_stats(&db, &env.data_root).unwrap();
            assert_eq!(stats.total, 6);
            assert_eq!(stats.animated, 1);
            assert_eq!(stats.formats.get("png").copied(), Some(2));
        }
    }

    #[test]
    fn reimport_is_idempotent_and_uses_default_source_type() {
        let env = TestEnv::new();
        let png = env.path_of("same.png");
        write_png(&png, 42);
        let paths = to_strings(&[png.clone()]);

        let first = import_files(&env.db, &env.data_root, &paths, None, "unknown-source");
        assert_eq!(first.imported.len(), 1);
        assert_eq!(first.imported[0].source_type, "manual");
        // v7：未指定分类的导入直接进入无分类状态。
        assert_eq!(first.imported[0].category_id, None);
        assert!(first.imported[0].category_ids.is_empty());
        assert!(first.imported[0].category_names.is_empty());

        let second = import_files(&env.db, &env.data_root, &paths, None, "manual");
        assert!(second.imported.is_empty());
        assert_eq!(second.duplicates.len(), 1);
        assert_eq!(second.duplicates[0].existing_id, first.imported[0].id);

        let count: i64 = lock_db(&env.db)
            .query_row("SELECT COUNT(*) FROM stickers", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn missing_path_is_reported_without_aborting_batch() {
        let env = TestEnv::new();
        let png = env.path_of("ok.png");
        write_png(&png, 9);
        let missing = env.path_of("does-not-exist.png");
        let paths = to_strings(&[missing, png]);
        let report = import_files(&env.db, &env.data_root, &paths, None, "manual");
        assert_eq!(report.imported.len(), 1);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.errors[0].code, "file_unreadable");
    }

    /// 48×48 的确定性噪声图：无损 PNG 也明显大于 1 KB，可同时验证尺寸/体积阈值。
    fn write_noise_png(path: &Path, size: u32, seed: u32) {
        let mut state = seed.wrapping_mul(747796405).wrapping_add(2891336453);
        let img = RgbaImage::from_fn(size, size, |_, _| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            Rgba([(state >> 24) as u8, (state >> 16) as u8, (state >> 8) as u8, 255])
        });
        DynamicImage::ImageRgba8(img).save_with_format(path, ImageFormat::Png).unwrap();
        assert!(fs::metadata(path).unwrap().len() > 1024, "测试图必须大于 1 KB");
    }

    fn write_large_png(path: &Path, seed: u32) {
        write_noise_png(path, 48, seed);
    }

    #[test]
    fn folder_import_recurses_filters_noise_and_dedupes_without_aborting() {
        let env = TestEnv::new();
        let nested = env.source_dir.join("相册").join("nested").join("deeper");
        fs::create_dir_all(&nested).unwrap();
        let big = env.source_dir.join("相册").join("原图无后缀");
        let big_copy = nested.join("同内容副本.cache");
        let unique = nested.join("another.bin");
        write_large_png(&big, 1);
        fs::copy(&big, &big_copy).unwrap();
        write_large_png(&unique, 2);
        // 合法但太小的图（尺寸过滤）；极小合法 PNG 文件（体积过滤）。
        // 噪声图 31×31：压缩后仍超过 1 KB，因此只会命中尺寸阈值，不会先命中体积阈值。
        write_noise_png(&env.path_of("相册/tiny.png"), 31, 7);
        fs::write(env.path_of("相册/byte.png"), b"tiny").unwrap();
        // 非图片文本故意大于 1 KB：先过体积门槛，再因魔数不符进入 errors（而非 filtered）。
        fs::write(env.path_of("相册/readme.txt"), vec![b'r'; 2048]).unwrap();
        fs::write(env.path_of("相册/fake.png"), b"still not an image".repeat(128)).unwrap();

        let mut events = Vec::new();
        let folder = env.source_dir.join("相册").to_string_lossy().into_owned();
        let report = import_folder_with_progress(
            &env.db,
            &env.data_root,
            &folder,
            None,
            "manual",
            ImportOptions::folder_defaults(None, None),
            "folder-test",
            &mut |event| events.push(event),
        );

        assert_eq!(report.scanned, 7);
        assert_eq!(report.imported.len(), 2);
        assert_eq!(report.duplicates.len(), 1);
        // 遍历顺序不保证“原图”先于副本：重复项必须指向本批已入库的那张表情。
        assert!(report.imported.iter().any(|item| item.id == report.duplicates[0].existing_id));
        assert_eq!(report.filtered.len(), 2);
        assert!(report.filtered.iter().any(|item| item.code == "too_small_size"));
        assert!(report.filtered.iter().any(|item| item.code == "too_small_dimensions"));
        assert_eq!(report.errors.len(), 2);
        assert!(report.errors.iter().all(|item| item.code == "unsupported_format"));
        // 两个入库项分别来自 .bin 与（无后缀 / .cache 中先被遍历到的一个），都靠魔数识别为 PNG。
        assert!(report.imported.iter().any(|item| item.orig_filename == "another.bin" && item.format == "png"));
        assert!(report.imported.iter().all(|item| item.width == 48 && item.height == 48 && item.source_type == "manual" && item.category_id.is_none() && item.category_ids.is_empty()));
        let original_path = big.to_string_lossy();
        assert!(report.imported.iter().any(|item| item.source_ref == original_path)
            || report.duplicates.iter().any(|item| item.path == original_path));
        let unique_item = report.imported.iter().find(|item| item.orig_filename == "another.bin").unwrap();
        assert_eq!(unique_item.pinyin_full, "another");
        assert_eq!(unique_item.pinyin_abbr, "another");

        assert!(events.iter().all(|event| event.operation_id == "folder-test"));
        assert!(events.iter().any(|event| event.phase == "scanning"));
        let done = events.last().unwrap();
        assert_eq!(done.phase, "done");
        assert_eq!((done.scanned, done.total, done.imported, done.duplicates, done.filtered, done.errors), (7, 7, 2, 1, 2, 2));

        // 再次扫描：已入库的同一内容均计为重复，不会多出记录。
        let again = import_folder_with_progress(
            &env.db, &env.data_root, &folder, None, "manual",
            ImportOptions::folder_defaults(None, None), "folder-test-2", &mut |_| {},
        );
        assert!(again.imported.is_empty());
        assert_eq!(again.duplicates.len(), 3);
        let count: i64 = lock_db(&env.db).query_row("SELECT COUNT(*) FROM stickers", [], |row| row.get(0)).unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn folder_import_rejects_non_directory_and_emits_done() {
        let env = TestEnv::new();
        let png = env.path_of("file.png");
        write_png(&png, 1);
        let mut events = Vec::new();
        let report = import_folder_with_progress(
            &env.db, &env.data_root, &png.to_string_lossy(), None, "manual",
            ImportOptions::folder_defaults(Some(1), Some(32)), "bad-folder", &mut |event| events.push(event),
        );
        assert!(report.imported.is_empty());
        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.errors[0].code, "not_a_directory");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].phase, "done");
    }

    #[test]
    fn legacy_clipboard_rows_remain_fully_manageable_in_temporary_library() {
        let env = TestEnv::new();
        let png = env.path_of("legacy-clipboard.png");
        write_png(&png, 17);
        let report = import_files(&env.db, &env.data_root, &to_strings(&[png]), None, "manual");
        assert_eq!(report.imported.len(), 1);
        let imported = &report.imported[0];
        let id = imported.id;
        let original = PathBuf::from(&imported.file_abs_path);
        let thumb = PathBuf::from(&imported.thumb_abs_path);
        assert!(original.is_file() && thumb.is_file());
        // 仅把此临时库中的一行伪装成旧版剪贴板入库记录，模拟升级前数据。
        {
            let db = lock_db(&env.db);
            db.execute("UPDATE stickers SET source_type = 'clipboard', source_ref = 'legacy-clip' WHERE id = ?1", [id]).unwrap();
            let detail = queries::get_sticker_detail(&db, id).unwrap();
            assert_eq!(detail.source_type, "clipboard");
            assert_eq!(detail.source_ref, "legacy-clip");
            assert!(detail.file_abs_path.is_empty() || original.is_file());
        }
        let result = {
            let db = lock_db(&env.db);
            let edited = queries::update_sticker(&db, &queries::UpdateStickerInput {
                id, name: Some("怀旧表情".to_string()), aliases: Some("legacyclip".to_string()),
                category_ids: None, tag_ids: None, is_pinned: None, is_favorite: Some(true),
            }, 100).unwrap();
            assert_eq!(edited.source_type, "clipboard");
            assert!(edited.is_favorite);
            let category = queries::upsert_category(&db, &queries::UpsertCategoryInput {
                id: None, name: "旧日收藏".to_string(), icon: None,
            }, 110).unwrap();
            let tag = queries::upsert_tag(&db, &queries::UpsertTagInput {
                id: None, name: "怀旧".to_string(), color: Some("#ff8800".to_string()),
            }).unwrap();
            let changed = queries::batch_update_stickers(&db, &queries::BatchUpdateInput {
                ids: vec![id], category_ids: Some(vec![category.id]),
                add_tag_ids: Some(vec![tag.id]), remove_tag_ids: None, move_to_trash: None,
            }, 120).unwrap();
            assert_eq!(changed, 1);
            let result = queries::search(&db, &queries::SearchFilter {
                query: Some("legacyclip".to_string()), smart_view: Some("favorite".to_string()),
                category_id: Some(category.id), uncategorized_only: false, tag_ids: vec![tag.id],
                animated_only: false, format: None, sort: None, limit: 50, offset: 0,
            }, &env.data_root).unwrap();
            assert_eq!(result.total, 1);
            let found = result.items.iter().find(|item| item.id == id).unwrap();
            assert_eq!(found.source_type, "clipboard");
            assert_eq!(found.name, "怀旧表情");
            assert!(found.is_favorite && found.category_ids.contains(&category.id));
            assert!(found.tags.iter().any(|item| item.id == tag.id));
            let all = queries::search(&db, &queries::SearchFilter { query: None, smart_view: Some("all".to_string()), category_id: None, uncategorized_only: false, tag_ids: Vec::new(), animated_only: false, format: None, sort: None, limit: 50, offset: 0 }, &env.data_root).unwrap();
            assert!(all.items.iter().any(|item| item.id == id));
            // 发图时选择/写出剪贴板由平台层负责；这里验证其调用的使用记录对旧行照常工作。
            assert!(queries::record_sticker_use(&db, id, 130).unwrap());
            assert_eq!(queries::get_sticker_detail(&db, id).unwrap().use_count, 1);
            assert!(queries::delete_stickers(&db, &env.data_root, &[id], false, 140).unwrap().deleted == 1);
            let trashed = queries::get_sticker_detail(&db, id).unwrap();
            assert!(trashed.is_trashed);
            assert!(original.is_file() && thumb.is_file());
            assert_eq!(queries::restore_stickers(&db, &[id], 150).unwrap(), 1);
            assert!(!queries::get_sticker_detail(&db, id).unwrap().is_trashed);
            assert_eq!(queries::search(&db, &queries::SearchFilter { query: None, smart_view: Some("all".to_string()), category_id: None, uncategorized_only: false, tag_ids: Vec::new(), animated_only: false, format: None, sort: None, limit: 50, offset: 0 }, &env.data_root).unwrap().total, 1);
            let permanent = queries::delete_stickers(&db, &env.data_root, &[id], true, 160).unwrap();
            assert_eq!(permanent.deleted, 1);
            assert!(permanent.errors.is_empty(), "delete errors: {:?}", permanent.errors);
            assert!(queries::get_sticker_detail(&db, id).is_err());
            result
        };
        let _ = result;
        assert!(!original.exists() && !thumb.exists());
    }
}
