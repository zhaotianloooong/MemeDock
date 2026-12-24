use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager, State};

use crate::data_root::{self, ChangeDataRootResult, DataRootProbe};
use crate::db::{self, queries};
use crate::error::AppError;
use crate::state::AppState;
use crate::commands::sticker_cmd::allow_pool_asset_directories;

/// 探测目标文件夹：是空目录（可迁移）还是已有 MemeDock 表情库（可直接切换）。
#[tauri::command]
pub fn probe_data_root(
    state: State<'_, AppState>,
    target_path: String,
) -> Result<DataRootProbe, AppError> {
    let db = state.lock_db();
    let current_root = state.data_root();
    let current_total = queries::library_stats(&db, &current_root)?.total;
    drop(db);
    data_root::probe_target(&current_root, &target_path, current_total)
}

/// 更改数据目录：空目录则迁移当前数据，已有表情库则直接切换；成功后立即生效并持久化。
#[tauri::command]
pub async fn change_data_root(
    app: AppHandle,
    target_path: String,
) -> Result<ChangeDataRootResult, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        change_data_root_inner(&state, &target_path, |root| allow_asset_dirs(&app, root))
    })
        .await
        .map_err(|err| AppError::internal(format!("切换数据目录任务执行异常：{err}")))?
}

/// 切换数据目录的核心流程；`allow_assets` 负责在切换成功后为新目录授予 asset 协议读取权限。
fn change_data_root_inner(
    state: &AppState,
    target_path: &str,
    allow_assets: impl FnOnce(&Path),
) -> Result<ChangeDataRootResult, AppError> {
    // 独占操作闸：等待正在进行的导入结束，并阻止新的导入在迁移/切换期间写入旧目录。
    let _operation = state.begin_exclusive_operation();

    let current_root = state.data_root();
    let probe = {
        let db = state.lock_db();
        let current_total = queries::library_stats(&db, &current_root)?.total;
        drop(db);
        data_root::probe_target(&current_root, target_path, current_total)?
    };
    let target = PathBuf::from(&probe.target_path);
    let config_file = state.config_file.clone();
    let default_root = data_root::default_data_root().ok();

    let mut db_guard = state.lock_db();
    if probe.kind == "existing" {
        // 目标目录已有表情库：直接切换，旧目录数据保留。
        let new_conn = db::open(&target.join("library.db"))?;
        let stats = queries::library_stats(&new_conn, &target)?;
        data_root::persist_choice(&config_file, &target, default_root.as_deref())?;
        let old_conn = std::mem::replace(&mut *db_guard, new_conn);
        drop(old_conn);
        state.set_data_root(target.clone());
        drop(db_guard);
        allow_assets(&target);
        return Ok(ChangeDataRootResult {
            data_root: target.to_string_lossy().into_owned(),
            mode: "adopted".to_string(),
            sticker_count: stats.total,
            message: format!(
                "已切换到一个已有表情库（{} 张表情），原目录的数据保留在原处。",
                stats.total
            ),
        });
    }

    // 空目标：迁移当前数据。先把 WAL 刷回主库文件，保证复制 library.db 时数据完整。
    db_guard.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    let before_count: i64 = db_guard.query_row("SELECT COUNT(*) FROM stickers", [], |row| row.get(0))?;
    let before_files = data_root::count_data_files(&current_root)?;

    data_root::copy_data_items(&current_root, &target)?;

    let new_conn = match db::open(&target.join("library.db")) {
        Ok(conn) => conn,
        Err(err) => {
            data_root::remove_data_items(&target);
            return Err(err);
        }
    };
    let after_count: i64 = match new_conn.query_row("SELECT COUNT(*) FROM stickers", [], |row| row.get(0)) {
        Ok(value) => value,
        Err(err) => {
            drop(new_conn);
            data_root::remove_data_items(&target);
            return Err(AppError::from(err));
        }
    };
    let after_files = match data_root::count_data_files(&target) {
        Ok(value) => value,
        Err(err) => {
            drop(new_conn);
            data_root::remove_data_items(&target);
            return Err(err);
        }
    };
    if after_count != before_count || after_files != before_files {
        drop(new_conn);
        data_root::remove_data_items(&target);
        return Err(AppError::coded(
            "migration_verify_failed",
            format!(
                "迁移校验失败（表情 {before_count}→{after_count}，文件 {before_files}→{after_files}），已撤销本次迁移"
            ),
        ));
    }

    // 先持久化指针：即使随后进程异常退出，重启后也会直接使用已校验过的新目录。
    data_root::persist_choice(&config_file, &target, default_root.as_deref())?;

    let old_conn = std::mem::replace(&mut *db_guard, new_conn);
    drop(old_conn);
    state.set_data_root(target.clone());
    drop(db_guard);
    allow_assets(&target);

    // 切换完成后清理旧目录中的表情数据（数据库句柄已释放，Windows 下可删除）。
    let cleanup_failures = data_root::remove_data_items(&current_root);
    let mut message = format!(
        "已把 {} 张表情（{} 个文件）迁移到新目录，旧目录中的表情数据已清理。",
        before_count, before_files
    );
    if !cleanup_failures.is_empty() {
        message.push_str(&format!(
            " 旧目录有 {} 项未能清理，可稍后手动删除：{}",
            cleanup_failures.len(),
            cleanup_failures.join("；")
        ));
    }
    Ok(ChangeDataRootResult {
        data_root: target.to_string_lossy().into_owned(),
        mode: "migrated".to_string(),
        sticker_count: before_count,
        message,
    })
}

/// 运行时给新数据目录下的缩略图/原图目录增加 asset 协议读取权限。
fn allow_asset_dirs(app: &AppHandle, root: &Path) {
    let scope = app.asset_protocol_scope();
    for dir in ["thumbs", "library"] {
        if let Err(err) = scope.allow_directory(root.join(dir), true) {
            eprintln!("[MemeDock] 授权 asset 目录失败：{err}");
        }
    }
    // 切换数据目录后同步补放行新根下的 pool_thumbs 及已登记启用的缓存桶来源。
    allow_pool_asset_directories(app, root);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::fs;

    fn insert_sticker(conn: &rusqlite::Connection, sha: &str, file_rel: &str, thumb_rel: &str) {
        conn.execute(
            "INSERT INTO stickers (sha256, file_path, thumb_path, format, file_size, created_at, updated_at) \
             VALUES (?1, ?2, ?3, 'png', 4, 0, 0)",
            rusqlite::params![sha, file_rel, thumb_rel],
        )
        .unwrap();
    }

    /// 在当前目录里建好数据库（1 张表情）与对应的原图/缩略图文件。
    fn setup_current(tmp: &Path, config_file: &Path) -> (AppState, PathBuf) {
        let current = tmp.join("current");
        data_root::ensure_layout(&current).unwrap();
        let conn = db::open(&current.join("library.db")).unwrap();
        insert_sticker(&conn, "abcd", "library/ab/abcd.png", "thumbs/ab/abcd.webp");
        fs::create_dir_all(current.join("library").join("ab")).unwrap();
        fs::write(current.join("library").join("ab").join("abcd.png"), b"PNGD").unwrap();
        fs::create_dir_all(current.join("thumbs").join("ab")).unwrap();
        fs::write(current.join("thumbs").join("ab").join("abcd.webp"), b"WEBP").unwrap();
        fs::write(current.join("keep.txt"), b"keep").unwrap();
        (
            AppState::new(conn, current.clone(), config_file.to_path_buf()),
            current,
        )
    }

    fn count_stickers(state: &AppState) -> i64 {
        state
            .lock_db()
            .query_row("SELECT COUNT(*) FROM stickers", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn migrates_to_empty_target_and_cleans_old_root() {
        let tmp = tempfile::tempdir().unwrap();
        let config_file = tmp.path().join("cfg").join("config.json");
        let (state, current) = setup_current(tmp.path(), &config_file);
        let target = tmp.path().join("new-root");
        fs::create_dir_all(&target).unwrap();

        let allowed = RefCell::new(Vec::new());
        let result = change_data_root_inner(&state, target.to_str().unwrap(), |root| {
            allowed.borrow_mut().push(root.to_path_buf());
        })
        .unwrap();

        assert_eq!(result.mode, "migrated");
        assert_eq!(result.sticker_count, 1);
        assert!(data_root::same_path(&state.data_root(), &target));
        assert_eq!(count_stickers(&state), 1);
        assert!(target.join("library").join("ab").join("abcd.png").is_file());
        assert!(target.join("thumbs").join("ab").join("abcd.webp").is_file());
        assert!(target.join("trash").is_dir());
        // 旧目录的表情数据被清理，非数据文件保留。
        assert!(!current.join("library").exists());
        assert!(!current.join("thumbs").exists());
        assert!(!current.join("library.db").exists());
        assert!(current.join("keep.txt").is_file());
        // 自定义目录指针已持久化。
        assert!(data_root::same_path(
            Path::new(data_root::read_config(&config_file).data_root.as_deref().unwrap()),
            &target
        ));
        // asset 授权回调针对新目录触发。
        assert_eq!(allowed.borrow().len(), 1);
        assert!(data_root::same_path(&allowed.borrow()[0], &target));
    }

    #[test]
    fn adopts_existing_library_and_keeps_old_data() {
        let tmp = tempfile::tempdir().unwrap();
        let config_file = tmp.path().join("cfg").join("config.json");
        let (state, current) = setup_current(tmp.path(), &config_file);
        let target = tmp.path().join("existing");
        data_root::ensure_layout(&target).unwrap();
        {
            let conn = db::open(&target.join("library.db")).unwrap();
            insert_sticker(&conn, "aaaa", "library/aa/aaaa.png", "thumbs/aa/aaaa.webp");
            insert_sticker(&conn, "bbbb", "library/bb/bbbb.png", "thumbs/bb/bbbb.webp");
        }

        let result = change_data_root_inner(&state, target.to_str().unwrap(), |_| {}).unwrap();

        assert_eq!(result.mode, "adopted");
        assert_eq!(result.sticker_count, 2);
        assert!(data_root::same_path(&state.data_root(), &target));
        assert_eq!(count_stickers(&state), 2);
        // 旧目录的数据完整保留。
        assert!(current.join("library.db").is_file());
        assert!(current.join("library").join("ab").join("abcd.png").is_file());
        assert!(data_root::same_path(
            Path::new(data_root::read_config(&config_file).data_root.as_deref().unwrap()),
            &target
        ));
    }

    #[test]
    fn rejects_current_directory_and_nested_targets() {
        let tmp = tempfile::tempdir().unwrap();
        let config_file = tmp.path().join("cfg").join("config.json");
        let (state, current) = setup_current(tmp.path(), &config_file);

        let err = change_data_root_inner(&state, current.to_str().unwrap(), |_| {}).unwrap_err();
        assert_eq!(err.code(), "same_data_root");
        let inner = current.join("inner");
        let err = change_data_root_inner(&state, inner.to_str().unwrap(), |_| {}).unwrap_err();
        assert_eq!(err.code(), "nested_data_root");
        assert!(!inner.exists());
        assert!(data_root::same_path(&state.data_root(), &current));
        assert_eq!(count_stickers(&state), 1);
    }
}
