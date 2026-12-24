//! 数据目录解析、持久化与迁移辅助。
//!
//! - 便携版默认数据目录：主程序 exe 同级目录下的 `MemeDockData`（放在用户可写的位置）；
//!   若 exe 所在目录不可写，回退到应用数据目录（`%APPDATA%\com.memedock.app`）。
//! - 安装版使用 Cargo feature `installed` 编译，数据和新版缩略图默认直接写入应用数据目录；
//!   不探测、不尝试写入程序安装目录，卸载/升级安装文件也不会碰到表情数据。
//! - 用户自定义目录：通过固定位置（应用配置目录）的 `config.json` 指针记住，重启后继续生效。

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::error::AppError;

/// 默认数据目录名（位于 exe 同级）。
pub const DEFAULT_DIR_NAME: &str = "MemeDockData";
pub const CONFIG_FILE_NAME: &str = "config.json";

const DATA_DIRS: [&str; 3] = ["library", "thumbs", "trash"];
const DATA_FILES: [&str; 3] = ["library.db", "library.db-wal", "library.db-shm"];

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default, rename = "dataRoot", skip_serializing_if = "Option::is_none")]
    pub data_root: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataRootProbe {
    pub target_path: String,
    /// "empty"：空目标（迁移当前数据）；"existing"：已有表情库（直接切换）。
    pub kind: String,
    pub sticker_count: i64,
    pub current_root: String,
    pub current_total: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeDataRootResult {
    pub data_root: String,
    /// "migrated" | "adopted"
    pub mode: String,
    pub sticker_count: i64,
    pub message: String,
}

/// 默认数据根：`<exe 所在目录>/MemeDockData`。
pub fn default_data_root() -> Result<PathBuf, AppError> {
    let exe = std::env::current_exe().map_err(|err| {
        AppError::coded("data_root_unavailable", format!("无法确定程序所在目录：{err}"))
    })?;
    let dir = exe.parent().ok_or_else(|| {
        AppError::coded("data_root_unavailable", "无法确定程序所在目录")
    })?;
    Ok(dir.join(DEFAULT_DIR_NAME))
}

pub fn read_config(config_file: &Path) -> AppConfig {
    fs::read_to_string(config_file)
        .ok()
        // 容忍用户手动编辑后带 UTF-8 BOM 的 config.json。
        .and_then(|text| serde_json::from_str(text.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
}

pub fn write_config(config_file: &Path, config: &AppConfig) -> Result<(), AppError> {
    if let Some(parent) = config_file.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(config)
        .map_err(|err| AppError::internal(format!("保存配置失败：{err}")))?;
    fs::write(config_file, json)?;
    Ok(())
}

/// 记住用户选择的数据目录；若选回默认目录则清空指针。
pub fn persist_choice(config_file: &Path, chosen: &Path, default_root: Option<&Path>) -> Result<(), AppError> {
    let mut config = read_config(config_file);
    let is_default = default_root.is_some_and(|def| same_path(chosen, def));
    config.data_root = if is_default {
        None
    } else {
        Some(chosen.to_string_lossy().into_owned())
    };
    write_config(config_file, &config)
}

/// 创建数据根与三个子目录，并验证根目录可写。
pub fn ensure_layout(root: &Path) -> Result<(), AppError> {
    fs::create_dir_all(root)?;
    for dir in DATA_DIRS {
        fs::create_dir_all(root.join(dir))?;
    }
    ensure_writable(root)
}

fn ensure_writable(dir: &Path) -> Result<(), AppError> {
    tempfile::NamedTempFile::new_in(dir).map(|_| ()).map_err(|err| {
        AppError::coded("data_root_not_writable", format!("数据目录不可写：{err}"))
    })
}

/// Windows 下规范化后的比较键：绝对路径、统一分隔符、忽略大小写、去掉末尾分隔符。
fn compare_key(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let text = absolute.to_string_lossy().replace('/', "\\");
    text.trim_end_matches('\\').to_lowercase()
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    compare_key(a) == compare_key(b)
}

/// 判断 `a` 是否位于 `b` 的内部（不包含相等的情况）。
pub fn is_nested(a: &Path, b: &Path) -> bool {
    let key_a = compare_key(a);
    let key_b = compare_key(b);
    let prefix = if key_b.ends_with('\\') {
        key_b
    } else {
        format!("{key_b}\\")
    };
    key_a.starts_with(&prefix)
}

/// 校验目标目录与当前数据目录的关系；通过后返回规范化后的绝对路径。
fn validate_target(current_root: &Path, raw_target: &str) -> Result<PathBuf, AppError> {
    let raw = raw_target.trim();
    if raw.is_empty() {
        return Err(AppError::coded("invalid_data_root", "未选择有效的文件夹"));
    }
    let target = PathBuf::from(raw);
    if !target.is_absolute() {
        return Err(AppError::coded("invalid_data_root", "数据目录必须是绝对路径"));
    }
    let target = std::path::absolute(&target)?;
    if same_path(&target, current_root) {
        return Err(AppError::coded("same_data_root", "目标文件夹已经是当前数据目录"));
    }
    if is_nested(&target, current_root) || is_nested(current_root, &target) {
        return Err(AppError::coded(
            "nested_data_root",
            "目标文件夹不能与当前数据目录互相包含，请选择其他文件夹",
        ));
    }
    Ok(target)
}

/// 已有表情库（目标目录存在 library.db）时校验并统计表情数量。
fn count_existing_library(db_path: &Path) -> Result<i64, AppError> {
    let invalid = || {
        AppError::coded(
            "invalid_existing_library",
            "目标文件夹里的 library.db 不是有效的 MemeDock 表情库，请选择空文件夹或其他目录",
        )
    };
    let conn = Connection::open(db_path).map_err(|_| invalid())?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(3));
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM stickers WHERE is_trashed = 0", [], |row| row.get(0))
        .map_err(|_| invalid())?;
    Ok(count)
}

/// 探测目标目录：空目录（可迁移）或已有表情库（可切换）。
pub fn probe_target(current_root: &Path, raw_target: &str, current_total: i64) -> Result<DataRootProbe, AppError> {
    let target = validate_target(current_root, raw_target)?;
    fs::create_dir_all(&target)?;

    let existing_db = target.join("library.db");
    if existing_db.is_file() {
        let sticker_count = count_existing_library(&existing_db)?;
        ensure_writable(&target)?;
        return Ok(DataRootProbe {
            target_path: target.to_string_lossy().into_owned(),
            kind: "existing".to_string(),
            sticker_count,
            current_root: current_root.to_string_lossy().into_owned(),
            current_total,
        });
    }

    for dir in DATA_DIRS {
        if target.join(dir).exists() {
            return Err(AppError::coded(
                "target_not_empty",
                format!("目标文件夹里已经存在 {dir} 文件夹（但没有 library.db），请选择空文件夹或有效的 MemeDock 数据目录"),
            ));
        }
    }
    ensure_writable(&target)?;
    Ok(DataRootProbe {
        target_path: target.to_string_lossy().into_owned(),
        kind: "empty".to_string(),
        sticker_count: 0,
        current_root: current_root.to_string_lossy().into_owned(),
        current_total,
    })
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), AppError> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// 把 `src` 下的全部表情数据（library / thumbs / trash / library.db*）复制到 `dst`。
/// 失败时撤销已复制到 `dst` 的内容；`src` 不受影响。
pub fn copy_data_items(src: &Path, dst: &Path) -> Result<(), AppError> {
    let mut created: Vec<PathBuf> = Vec::new();
    let outcome = (|| -> Result<(), AppError> {
        if !src.join("library.db").is_file() {
            return Err(AppError::coded("data_root_invalid", "当前数据目录缺少 library.db，无法迁移"));
        }
        for dir in DATA_DIRS {
            let from = src.join(dir);
            let to = dst.join(dir);
            created.push(to.clone());
            if from.is_dir() {
                copy_dir_recursive(&from, &to)?;
            } else {
                fs::create_dir_all(&to)?;
            }
        }
        for file in DATA_FILES {
            let from = src.join(file);
            if from.is_file() {
                let to = dst.join(file);
                created.push(to.clone());
                fs::copy(&from, &to)?;
            }
        }
        Ok(())
    })();
    if let Err(err) = outcome {
        for path in created.iter().rev() {
            let _ = if path.is_dir() {
                fs::remove_dir_all(path)
            } else {
                fs::remove_file(path)
            };
        }
        return Err(err);
    }
    Ok(())
}

/// 删除数据根下的表情数据，保留目录中其他文件（例如应用配置目录里的 config.json）。
/// 返回未能清理项的描述列表；单个失败不中断其余清理。
pub fn remove_data_items(root: &Path) -> Vec<String> {
    let mut failures = Vec::new();
    for dir in DATA_DIRS {
        let path = root.join(dir);
        if path.exists() {
            if let Err(err) = fs::remove_dir_all(&path) {
                failures.push(format!("{}：{err}", path.display()));
            }
        }
    }
    for file in DATA_FILES {
        let path = root.join(file);
        if path.exists() {
            if let Err(err) = fs::remove_file(&path) {
                failures.push(format!("{}：{err}", path.display()));
            }
        }
    }
    failures
}

fn count_files(path: &Path) -> Result<u64, AppError> {
    if !path.exists() {
        return Ok(0);
    }
    let mut count = 0;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            count += count_files(&entry.path())?;
        } else {
            count += 1;
        }
    }
    Ok(count)
}

/// 统计 library 与 thumbs 下的文件数，用于迁移后的完整性校验。
pub fn count_data_files(root: &Path) -> Result<u64, AppError> {
    Ok(count_files(&root.join("library"))? + count_files(&root.join("thumbs"))?)
}

/// 启动时决定数据根（内部可注入 exe 默认路径与安装/便携模式，便于隔离测试）。
///
/// 安装版（`installed`）：尊重已有自定义目录；否则始终直接使用用户可写的应用数据目录，
/// 连探测文件都不写进安装目录。
/// 便携版：尊重已有自定义目录；否则优先 exe 同级 `MemeDockData`（仅当落点可写）；
/// 仅当该位置不可用时回退应用数据目录。旧版应用数据目录中的数据会按原逻辑迁到便携目录。
fn resolve_initial_root_with(
    config_file: &Path,
    legacy_app_data: &Path,
    exe_default: Result<PathBuf, AppError>,
    installed: bool,
) -> Result<PathBuf, AppError> {
    let config = read_config(config_file);
    if let Some(custom) = config.data_root.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
        let custom_root = PathBuf::from(custom);
        if custom_root.is_absolute() && ensure_layout(&custom_root).is_ok() {
            return Ok(custom_root);
        }
        eprintln!("[MemeDock] 自定义数据目录不可用，回退到默认目录：{custom}");
    }

    if installed {
        ensure_layout(legacy_app_data)?;
        return Ok(legacy_app_data.to_path_buf());
    }

    if let Ok(default_root) = exe_default {
        // 先确认落点可写，再创建子目录；受限的 Program Files 等位置不会留下探测残余。
        let writable_parent = if default_root.is_dir() {
            tempfile::NamedTempFile::new_in(&default_root).is_ok()
        } else {
            default_root
                .parent()
                .is_some_and(|parent| parent.is_dir() && tempfile::NamedTempFile::new_in(parent).is_ok())
        };
        if writable_parent && !same_path(&default_root, legacy_app_data) && ensure_layout(&default_root).is_ok() {
            if legacy_app_data.join("library.db").is_file() && !default_root.join("library.db").exists() {
                if let Err(err) = migrate_legacy_data(legacy_app_data, &default_root) {
                    eprintln!("[MemeDock] 迁移旧数据目录失败，继续使用旧目录：{err}");
                    ensure_layout(legacy_app_data)?;
                    return Ok(legacy_app_data.to_path_buf());
                }
            }
            return Ok(default_root);
        }
    }

    ensure_layout(legacy_app_data)?;
    Ok(legacy_app_data.to_path_buf())
}

pub fn resolve_initial_root(config_file: &Path, legacy_app_data: &Path) -> Result<PathBuf, AppError> {
    resolve_initial_root_with(config_file, legacy_app_data, default_data_root(), cfg!(feature = "installed"))
}

/// 把旧版默认目录中的数据复制到新默认目录，成功后清理旧目录中的表情数据。
fn migrate_legacy_data(legacy: &Path, target: &Path) -> Result<(), AppError> {
    copy_data_items(legacy, target)?;
    let failures = remove_data_items(legacy);
    if !failures.is_empty() {
        eprintln!("[MemeDock] 旧数据目录清理不完整：{}", failures.join("；"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_src(root: &Path) {
        ensure_layout(root).unwrap();
        let conn = crate::db::open(&root.join("library.db")).unwrap();
        drop(conn);
        fs::write(root.join("library").join("a.png"), b"png").unwrap();
        fs::write(root.join("thumbs").join("a.webp"), b"webp").unwrap();
        fs::write(root.join("trash").join("old.bin"), b"trash").unwrap();
    }

    #[test]
    fn exe_default_root_is_memedock_data() {
        let root = default_data_root().unwrap();
        assert_eq!(root.file_name().unwrap(), DEFAULT_DIR_NAME);
        assert_eq!(root.parent().unwrap(), std::env::current_exe().unwrap().parent().unwrap());
    }

    #[test]
    fn installed_build_uses_user_data_without_touching_install_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("config").join("config.json");
        let app_data = tmp.path().join("roaming-app-data");
        let install_dir = tmp.path().join("program-install");
        fs::create_dir_all(&install_dir).unwrap();
        let exe_default = Ok(install_dir.join(DEFAULT_DIR_NAME));
        let resolved = resolve_initial_root_with(&config, &app_data, exe_default, true).unwrap();
        assert_eq!(resolved, app_data);
        for dir in ["library", "thumbs", "trash"] {
            assert!(resolved.join(dir).is_dir(), "安装版数据应落在用户可写应用数据目录：{dir}");
        }
        assert_eq!(fs::read_dir(&install_dir).unwrap().count(), 0, "安装版不得在安装目录落任何数据");
    }

    #[test]
    fn portable_build_keeps_writable_sibling_data_and_falls_back_safely() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("config").join("config.json");
        let portable_dir = tmp.path().join("portable");
        fs::create_dir_all(&portable_dir).unwrap();
        let legacy = tmp.path().join("legacy-app-data");
        let sibling = portable_dir.join(DEFAULT_DIR_NAME);
        let resolved = resolve_initial_root_with(&config, &legacy, Ok(sibling.clone()), false).unwrap();
        assert_eq!(resolved, sibling);
        assert!(!legacy.exists(), "便携版无需创建应用数据副本");
        // 位于普通文件之下的路径无法创建或探测。
        let blocker = tmp.path().join("blocked-file");
        fs::write(&blocker, b"not a directory").unwrap();
        let fallback = tmp.path().join("fallback-app-data");
        let resolved = resolve_initial_root_with(&config, &fallback, Ok(blocker.join(DEFAULT_DIR_NAME)), false).unwrap();
        assert_eq!(resolved, fallback);
        assert!(resolved.join("library").is_dir());
    }

    #[test]
    fn explicit_custom_root_wins_for_installed_build() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("config").join("config.json");
        let custom = tmp.path().join("my-custom-library");
        fs::create_dir_all(custom.parent().unwrap()).unwrap();
        write_config(&config, &AppConfig { data_root: Some(custom.to_string_lossy().into_owned()) }).unwrap();
        let app_data = tmp.path().join("app-data");
        let resolved = resolve_initial_root_with(&config, &app_data, Err(AppError::internal("unused")), true).unwrap();
        assert_eq!(resolved, custom);
        assert!(!app_data.exists());
    }

    #[test]
    fn probe_detects_empty_existing_and_rejects_bad_targets() {
        let tmp = tempfile::tempdir().unwrap();
        let current = tmp.path().join("current");
        make_src(&current);

        let inner = current.join("inner");
        assert_eq!(
            probe_target(&current, inner.to_str().unwrap(), 0).unwrap_err().code(),
            "nested_data_root"
        );
        assert!(!inner.exists(), "嵌套校验应在创建目录前拒绝");
        assert_eq!(
            probe_target(&current, current.to_str().unwrap(), 0).unwrap_err().code(),
            "same_data_root"
        );

        let empty = tmp.path().join("empty");
        let probe = probe_target(&current, empty.to_str().unwrap(), 3).unwrap();
        assert_eq!(probe.kind, "empty");
        assert_eq!(probe.current_total, 3);
        assert!(empty.is_dir());

        fs::create_dir_all(empty.join("library")).unwrap();
        assert_eq!(
            probe_target(&current, empty.to_str().unwrap(), 0).unwrap_err().code(),
            "target_not_empty"
        );

        let existing = tmp.path().join("existing");
        make_src(&existing);
        let probe = probe_target(&current, existing.to_str().unwrap(), 0).unwrap();
        assert_eq!(probe.kind, "existing");
        assert_eq!(probe.sticker_count, 0);
    }

    #[test]
    fn probe_rejects_foreign_database() {
        let tmp = tempfile::tempdir().unwrap();
        let current = tmp.path().join("current");
        make_src(&current);
        let foreign = tmp.path().join("foreign");
        fs::create_dir_all(&foreign).unwrap();
        let conn = Connection::open(foreign.join("library.db")).unwrap();
        conn.execute_batch("CREATE TABLE other (id INTEGER);").unwrap();
        drop(conn);
        let err = probe_target(&current, foreign.to_str().unwrap(), 0).unwrap_err();
        assert_eq!(err.code(), "invalid_existing_library");
    }

    #[test]
    fn copy_and_remove_data_items_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        make_src(&src);
        fs::write(src.join("keep.txt"), b"keep").unwrap();
        let dst = tmp.path().join("dst");
        fs::create_dir_all(&dst).unwrap();

        copy_data_items(&src, &dst).unwrap();
        assert!(dst.join("library").join("a.png").is_file());
        assert!(dst.join("thumbs").join("a.webp").is_file());
        assert!(dst.join("trash").join("old.bin").is_file());
        assert!(dst.join("library.db").is_file());
        assert_eq!(count_data_files(&src).unwrap(), count_data_files(&dst).unwrap());
        assert_eq!(count_data_files(&src).unwrap(), 2);

        let failures = remove_data_items(&src);
        assert!(failures.is_empty(), "{failures:?}");
        assert!(!src.join("library").exists());
        assert!(!src.join("thumbs").exists());
        assert!(!src.join("trash").exists());
        assert!(!src.join("library.db").exists());
        assert!(src.join("keep.txt").is_file(), "非数据文件必须保留");
    }

    #[test]
    fn config_roundtrip_and_clears_custom_for_default() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("config").join("config.json");
        let default = tmp.path().join("MemeDockData");
        let custom = tmp.path().join("D-drive").join("MemeDock");
        persist_choice(&config, &custom, Some(&default)).unwrap();
        assert_eq!(
            read_config(&config).data_root.as_deref(),
            Some(custom.to_str().unwrap())
        );
        persist_choice(&config, &default, Some(&default)).unwrap();
        assert!(read_config(&config).data_root.is_none());

        // 带 BOM 的 config.json 也能读取。
        let bom_json = format!("\u{feff}{}", serde_json::json!({ "dataRoot": "D:\\bom" }));
        fs::write(&config, bom_json).unwrap();
        assert_eq!(read_config(&config).data_root.as_deref(), Some("D:\\bom"));
    }
}
