//! 完整主库备份：数据库一致性快照 + 主库引用的原图/缩略图 + 可读的备份清单。
//! 备份数据目录中不包含淘金池缩略图、QQ 原始缓存、本机配置指针或日志文件。
//! 任何失败/取消都会清理临时中转目录，绝不留下看似完整的半备份。

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use rusqlite::{Connection, OpenFlags};
use serde::Serialize;

use crate::core::library_export::{canonical_for_check, validate_relative_path};
use crate::data_root;
use crate::db::migrations::SCHEMA_VERSION;
use crate::error::AppError;

pub const BACKUP_PREFIX: &str = "MemeDock-Backup-";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupReport {
    pub backup_dir: String,
    pub file_count: u64,
    pub total_bytes: u64,
    pub elapsed_ms: u64,
    pub sticker_count: u64,
    pub active_sticker_count: u64,
    pub schema_version: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupProgress {
    pub operation_id: String,
    pub phase: &'static str,
    pub processed: usize,
    pub total: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BackupManifest<'a> {
    format: &'static str,
    version: u32,
    app_version: &'a str,
    schema_version: i64,
    created_at_ms: i64,
    sticker_count: u64,
    active_sticker_count: u64,
    trashed_sticker_count: u64,
    included: Vec<&'static str>,
    excluded: Vec<&'static str>,
}

fn map_backup_io(err: io::Error, context: &str) -> AppError {
    let hint = match err.raw_os_error() {
        Some(112) => "（磁盘空间不足）",
        Some(28) => "（存储空间不足）",
        Some(5) => "（没有写入权限或被安全软件拦截）",
        _ => "",
    };
    AppError::coded("backup_failed", format!("{context}{hint}：{err}"))
}

/// 使用无时区依赖的公历换算，把 Unix 毫秒转成 UTC 的 YYYYMMDD-HHMMSSZ 片段。
pub fn utc_backup_stamp(now_ms: i64) -> String {
    let secs = now_ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;
    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}Z")
}

fn validate_backup_parent(data_root: &Path, raw_path: &str) -> Result<PathBuf, AppError> {
    let raw = raw_path.trim();
    if raw.is_empty() {
        return Err(AppError::coded("invalid_destination", "请选择保存备份的位置"));
    }
    let parent = PathBuf::from(raw);
    if !parent.is_absolute() {
        return Err(AppError::coded("invalid_destination", "备份位置必须是绝对路径"));
    }
    let parent = std::path::absolute(&parent)?;
    let check_parent = canonical_for_check(&parent);
    let check_root = canonical_for_check(data_root);
    if data_root::same_path(&check_parent, &check_root) || data_root::is_nested(&check_parent, &check_root) {
        return Err(AppError::coded(
            "destination_inside_data_root",
            "备份位置不能是 MemeDock 数据目录或其子目录，请选择其他位置",
        ));
    }
    if data_root::is_nested(&check_root, &check_parent) {
        return Err(AppError::coded(
            "destination_contains_data_root",
            "备份位置不能包含 MemeDock 数据目录，请选择其他位置",
        ));
    }
    Ok(parent)
}

fn ensure_dir_tracked(path: &Path, created_dirs: &mut Vec<PathBuf>) -> Result<(), AppError> {
    let mut missing: Vec<PathBuf> = Vec::new();
    let mut current = Some(path);
    while let Some(dir) = current {
        if dir.is_dir() {
            break;
        }
        if dir.exists() {
            return Err(AppError::coded("backup_failed", "备份位置已存在同名文件，无法创建文件夹"));
        }
        missing.push(dir.to_path_buf());
        current = dir.parent();
    }
    for dir in missing.into_iter().rev() {
        match fs::create_dir(&dir) {
            Ok(()) => created_dirs.push(dir),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => {}
            Err(err) => return Err(map_backup_io(err, "无法创建备份位置")),
        }
    }
    Ok(())
}

fn cleanup_created_dirs(created_dirs: &[PathBuf]) {
    for dir in created_dirs.iter().rev() {
        let _ = fs::remove_dir(dir);
    }
}

/// 生成一份一致的完整备份。调用方须持有主库的独占写入权（命令层同时持有操作闸和 DB 锁）。
pub fn create_backup<'a>(
    conn: &Connection,
    data_root: &Path,
    destination_parent: &str,
    operation_id: &str,
    now_ms: i64,
    app_version: &'a str,
    should_cancel: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(BackupProgress),
) -> Result<BackupReport, AppError> {
    let started = Instant::now();
    let parent = validate_backup_parent(data_root, destination_parent)?;
    let mut created_parent_dirs: Vec<PathBuf> = Vec::new();
    if let Err(err) = ensure_dir_tracked(&parent, &mut created_parent_dirs) {
        cleanup_created_dirs(&created_parent_dirs);
        return Err(err);
    }

    // 探测写入权限：若不可写则立刻干净中止。
    if let Err(err) = tempfile::NamedTempFile::new_in(&parent) {
        cleanup_created_dirs(&created_parent_dirs);
        return Err(map_backup_io(err, "备份位置不可写"));
    }

    if should_cancel() {
        cleanup_created_dirs(&created_parent_dirs);
        return Err(AppError::coded("backup_cancelled", "已取消备份，未留下临时文件"));
    }

    let stamp = utc_backup_stamp(now_ms);
    let base_final_name = format!("{BACKUP_PREFIX}{stamp}");
    let mut seq: u64 = 1;
    let final_dir = loop {
        let name = if seq == 1 { base_final_name.clone() } else { format!("{base_final_name}-{seq}") };
        let candidate = parent.join(name);
        if !candidate.exists() {
            break candidate;
        }
        seq += 1;
    };

    let mut staging_seq: u64 = 1;
    let staging_dir = loop {
        let name = format!(".MemeDock-backup-partial-{}-{now_ms}-{staging_seq}", std::process::id());
        let candidate = parent.join(name);
        match fs::create_dir(&candidate) {
            Ok(()) => break candidate,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                staging_seq += 1;
                continue;
            }
            Err(err) => {
                cleanup_created_dirs(&created_parent_dirs);
                return Err(map_backup_io(err, "无法创建临时备份目录"));
            }
        }
    };
    let mut staging: Option<PathBuf> = Some(staging_dir.clone());
    let staging_path = staging_dir;

    let result = (|| -> Result<BackupReport, AppError> {
        let snapshot_path = staging_path.join("library.db");
        let snapshot_str = snapshot_path.to_string_lossy().into_owned();
        progress(BackupProgress {
            operation_id: operation_id.to_string(),
            phase: "snapshot",
            processed: 0,
            total: 1,
        });
        // VACUUM INTO 会读取当前连接（含 WAL 最新提交）的一致性快照，写入一个独立、完整的 DB 文件。
        conn.execute("VACUUM INTO ?1", rusqlite::params![snapshot_str])
            .map_err(|err| AppError::coded("backup_snapshot_failed", format!("生成主库一致性快照失败：{err}")))?;
        if should_cancel() {
            return Err(AppError::coded("backup_cancelled", "已取消备份，未留下临时文件"));
        }

        let (sticker_count, active_count, trashed_count, schema_version, files): (u64, u64, u64, i64, Vec<String>) = {
            let snap = Connection::open_with_flags(&snapshot_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .map_err(|err| AppError::coded("backup_snapshot_failed", format!("无法读取主库快照：{err}")))?;
            let _ = snap.busy_timeout(std::time::Duration::from_secs(3));
            let total: i64 = snap.query_row("SELECT COUNT(*) FROM stickers", [], |row| row.get(0))?;
            let active: i64 = snap.query_row("SELECT COUNT(*) FROM stickers WHERE is_trashed = 0", [], |row| row.get(0))?;
            let trashed: i64 = snap.query_row("SELECT COUNT(*) FROM stickers WHERE is_trashed != 0", [], |row| row.get(0))?;
            let version: i64 = snap.query_row("PRAGMA user_version", [], |row| row.get(0))?;
            let mut stmt = snap.prepare("SELECT file_path, thumb_path FROM stickers ORDER BY id ASC")?;
            let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
            let mut unique: HashSet<String> = HashSet::new();
            let mut ordered: Vec<String> = Vec::new();
            for row in rows {
                let (file_path, thumb_path) = row?;
                for rel in [file_path, thumb_path] {
                    let trimmed = rel.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if validate_relative_path(trimmed).is_none() {
                        return Err(AppError::coded("backup_source_invalid", "主库记录里存在不安全的文件路径，无法生成完整备份"));
                    }
                    if unique.insert(trimmed.to_string()) {
                        ordered.push(trimmed.to_string());
                    }
                }
            }
            (total.max(0) as u64, active.max(0) as u64, trashed.max(0) as u64, version, ordered)
        };

        let total = files.len();
        let mut processed = 0usize;
        let mut last_emit = Instant::now() - std::time::Duration::from_secs(1);
        for rel in &files {
            if should_cancel() {
                return Err(AppError::coded("backup_cancelled", "已取消备份，未留下临时文件"));
            }
            let relative = validate_relative_path(rel)
                .ok_or_else(|| AppError::coded("backup_source_invalid", "主库记录里存在不安全的文件路径，无法生成完整备份"))?;
            let source = data_root.join(&relative);
            let metadata = match fs::metadata(&source) {
                Ok(meta) if meta.is_file() => meta,
                Ok(_) => {
                    return Err(AppError::coded("backup_source_missing", format!("主库文件缺失，已中止备份并清理半成品：{}", relative.to_string_lossy())));
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    return Err(AppError::coded("backup_source_missing", format!("主库文件缺失，已中止备份并清理半成品：{}", relative.to_string_lossy())));
                }
                Err(err) => return Err(map_backup_io(err, "读取主库文件失败")),
            };
            let target = staging_path.join(&relative);
            if let Some(target_parent) = target.parent() {
                fs::create_dir_all(target_parent).map_err(|err| map_backup_io(err, "创建备份目录失败"))?;
            }
            let copied = fs::copy(&source, &target).map_err(|err| map_backup_io(err, "复制主库文件失败"))?;
            if copied != metadata.len() {
                return Err(AppError::coded("backup_failed", "复制后的文件大小与原图不一致，已中止并清理半成品"));
            }
            processed += 1;
            if last_emit.elapsed().as_millis() >= 100 || processed == total {
                progress(BackupProgress {
                    operation_id: operation_id.to_string(),
                    phase: "copying",
                    processed,
                    total,
                });
                last_emit = Instant::now();
            }
        }

        // 即使主库没有图片也明确保留空目录结构，便于日后识别/恢复。
        fs::create_dir_all(staging_path.join("library")).map_err(|err| map_backup_io(err, "创建备份目录失败"))?;
        fs::create_dir_all(staging_path.join("thumbs")).map_err(|err| map_backup_io(err, "创建备份目录失败"))?;

        if should_cancel() {
            return Err(AppError::coded("backup_cancelled", "已取消备份，未留下临时文件"));
        }

        let manifest = BackupManifest {
            format: "memedock-backup",
            version: 1,
            app_version,
            schema_version: if schema_version > 0 { schema_version } else { SCHEMA_VERSION },
            created_at_ms: now_ms,
            sticker_count,
            active_sticker_count: active_count,
            trashed_sticker_count: trashed_count,
            included: vec!["library.db", "library", "thumbs"],
            excluded: vec!["pool_thumbs"],
        };
        let manifest_bytes = serde_json::to_vec_pretty(&manifest)
            .map_err(|err| AppError::internal(format!("生成备份清单失败：{err}")))?;
        let manifest_path = staging_path.join("backup-manifest.json");
        let mut manifest_file = File::create(&manifest_path).map_err(|err| map_backup_io(err, "写入备份清单失败"))?;
        manifest_file.write_all(&manifest_bytes).map_err(|err| map_backup_io(err, "写入备份清单失败"))?;
        manifest_file.flush().map_err(|err| map_backup_io(err, "写入备份清单失败"))?;
        drop(manifest_file);

        if should_cancel() {
            return Err(AppError::coded("backup_cancelled", "已取消备份，未留下临时文件"));
        }

        fs::rename(&staging_path, &final_dir).map_err(|err| map_backup_io(err, "完成备份目录失败"))?;
        staging = None;

        let mut file_count = 0u64;
        let mut total_bytes = 0u64;
        for entry in walkdir::WalkDir::new(&final_dir) {
            let entry = entry.map_err(|err| AppError::coded("backup_failed", format!("统计备份文件失败：{err}")))?;
            if entry.file_type().is_file() {
                file_count += 1;
                total_bytes = total_bytes.saturating_add(entry.metadata().map_err(|err| map_backup_io(err.into(), "统计备份文件失败"))?.len());
            }
        }

        progress(BackupProgress {
            operation_id: operation_id.to_string(),
            phase: "completed",
            processed: total,
            total,
        });
        Ok(BackupReport {
            backup_dir: final_dir.to_string_lossy().into_owned(),
            file_count,
            total_bytes,
            elapsed_ms: started.elapsed().as_millis() as u64,
            sticker_count,
            active_sticker_count: active_count,
            schema_version: if schema_version > 0 { schema_version } else { SCHEMA_VERSION },
        })
    })();

    if result.is_err() {
        if let Some(dir) = staging {
            let _ = fs::remove_dir_all(&dir);
        } else if final_dir.exists() {
            // 极少数情况下目录改名成功后统计出错：不把半成品留给用户，明确撤销。
            let _ = fs::remove_dir_all(&final_dir);
        }
        cleanup_created_dirs(&created_parent_dirs);
    }
    result
}

#[cfg(test)]
#[path = "library_backup_tests.rs"]
mod tests;
