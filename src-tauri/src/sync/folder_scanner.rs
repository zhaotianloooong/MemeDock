//! QQ 本地缓存目录的只读扫描：只认文件魔数，不解析加密数据库、不信任后缀。
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use walkdir::{DirEntry, WalkDir};

use crate::core::format_detect;

#[derive(Debug, Default)]
pub struct FolderScan {
    /// 按魔数确认是受支持图片的文件（保持稳定的遍历顺序）。
    pub paths: Vec<PathBuf>,
    /// 无法读取的目录/文件；其它文件（数据库、配置等）只是静默跳过。
    pub errors: Vec<String>,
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
    // NTQQ 的 SQLite 旁路文件常见形式：xxx.db-wal / xxx.db-shm / xxx-lock。
    name.ends_with(".db-wal") || name.ends_with(".db-shm") || name.ends_with("-wal") || name.ends_with("-shm") || name.ends_with(".lock")
}

/// 只读收集一个目录及其子目录中魔数合法的图片；跳过 Thumb 缩略图、数据库和锁文件。
pub fn collect_image_files(root: &Path, skip_thumbnail_dirs: bool) -> FolderScan {
    let mut scan = FolderScan::default();
    if !root.is_dir() {
        return scan;
    }
    let walker = WalkDir::new(root).follow_links(false).sort_by_file_name().into_iter().filter_entry(|entry| {
        if entry.depth() == 0 { return true; }
        if skip_thumbnail_dirs && is_thumbnail_dir_name(entry) { return false; }
        !(entry.file_type().is_dir() && entry.file_name().to_str().is_some_and(|n| n.starts_with('.')))
    });
    for item in walker {
        match item {
            Ok(entry) => {
                if !entry.file_type().is_file() { continue; }
                let path = entry.into_path();
                if is_cache_or_lock_file(&path) { continue; }
                let mut file = match File::open(&path) {
                    Ok(file) => file,
                    Err(err) => { scan.errors.push(format!("无法读取 {}: {err}", path.display())); continue; }
                };
                let mut head = [0u8; 16];
                let mut n = 0usize;
                loop {
                    match file.read(&mut head[n..]) {
                        Ok(0) => break,
                        Ok(k) => { n += k; if n == head.len() { break; } }
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(err) => { scan.errors.push(format!("无法读取 {}: {err}", path.display())); n = 0; break; }
                    }
                }
                if format_detect::detect(&head[..n]).is_some() {
                    scan.paths.push(path);
                }
            }
            Err(err) => {
                scan.errors.push(format!("目录扫描失败: {err}"));
            }
        }
    }
    scan
}

fn is_thumbnail_dir_name(entry: &DirEntry) -> bool {
    entry.file_type().is_dir() && entry.file_name().to_str().is_some_and(is_thumbnail_dir)
}

/// 轻量估算：仅数魔数合法的图片个数，用于探测界面展示。
pub fn estimate_image_count(root: &Path) -> usize {
    collect_image_files(root, true).paths.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn png_bytes() -> Vec<u8> {
        // 合法 PNG 魔数 + IHDR 头（扫描计数只需魔数）。
        let mut v = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        v.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
        v
    }

    #[test]
    fn scans_magic_without_suffix_and_skips_thumb_and_databases() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("Ori")).unwrap();
        fs::create_dir_all(root.join("Thumb")).unwrap();
        fs::write(root.join("Ori/12345"), png_bytes()).unwrap();
        fs::write(root.join("Ori/cached.weird"), b"GIF89a\x01\x00\x01\x00").unwrap();
        fs::write(root.join("Thumb/12345"), png_bytes()).unwrap();
        fs::write(root.join("ori_thumb_copy.dat"), b"\x89PNG\r\n\x1a\n").unwrap();
        fs::write(root.join("emoji.db"), b"SQLite format 3\0").unwrap();
        fs::write(root.join("emoji.db-wal"), png_bytes()).unwrap();
        fs::write(root.join("notes.txt"), b"not an image").unwrap();
        fs::write(root.join("fake.png"), b"not really png").unwrap();
        let scan = collect_image_files(root, true);
        assert_eq!(scan.paths.len(), 3, "paths: {:?}", scan.paths);
        assert!(scan.paths.iter().any(|p| p.ends_with("Ori/12345")));
        assert!(scan.paths.iter().any(|p| p.ends_with("Ori/cached.weird")));
        assert!(scan.paths.iter().any(|p| p.ends_with("ori_thumb_copy.dat")));
        assert!(scan.errors.is_empty());
        assert_eq!(estimate_image_count(root), 3);
    }

    #[test]
    fn missing_directory_is_empty_not_panic() {
        let scan = collect_image_files(Path::new("Z:/definitely/not/here/memedock"), true);
        assert!(scan.paths.is_empty());
        assert!(scan.errors.is_empty());
    }
}
