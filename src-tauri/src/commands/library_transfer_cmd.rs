//! 导出与完整备份命令：长任务放到阻塞线程池，并支持协作式取消和进度事件。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Emitter, Manager, State};

use crate::core::library_backup::{self, BackupProgress};
use crate::core::library_export::{self, ExportFilter, ExportLayout, ExportPreview, ExportRequest};
use crate::error::AppError;
use crate::platform;
use crate::state::AppState;

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 当前运行中的导出/备份取消标记。只保留内存中的操作 ID -> 原子取消位，不持久化任何数据。
#[derive(Default)]
pub struct OutputOperationRegistry {
    active: Mutex<HashMap<String, Arc<AtomicBool>>>,
}

impl OutputOperationRegistry {
    fn lock_map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<AtomicBool>>> {
        self.active.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn register(&self, operation_id: &str) -> Result<Arc<AtomicBool>, AppError> {
        if operation_id.trim().is_empty() || operation_id.len() > 160 {
            return Err(AppError::coded("invalid_operation", "操作标识无效"));
        }
        let mut map = self.lock_map();
        if map.contains_key(operation_id) {
            return Err(AppError::coded("operation_in_progress", "已有相同的导出或备份操作正在进行"));
        }
        let token = Arc::new(AtomicBool::new(false));
        map.insert(operation_id.to_string(), token.clone());
        Ok(token)
    }

    fn finish(&self, operation_id: &str) {
        self.lock_map().remove(operation_id);
    }

    fn cancel(&self, operation_id: &str) -> bool {
        let map = self.lock_map();
        match map.get(operation_id) {
            Some(token) => {
                token.store(true, Ordering::SeqCst);
                true
            }
            None => false,
        }
    }
}

#[tauri::command]
pub fn preview_library_export(
    state: State<'_, AppState>,
    filter: ExportFilter,
    layout: ExportLayout,
) -> Result<ExportPreview, AppError> {
    let _operation = state.begin_shared_operation();
    let root = state.data_root();
    let db = state.lock_db();
    library_export::preview_export(&db, &root, &filter, layout, now_millis())
}

#[tauri::command]
pub async fn start_library_export(
    app: AppHandle,
    request: ExportRequest,
) -> Result<library_export::ExportReport, AppError> {
    let registry = app.state::<OutputOperationRegistry>();
    let token = registry.register(&request.operation_id)?;
    let operation_id = request.operation_id.clone();
    let worker_app = app.clone();
    let cancel_token = token.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        let state = worker_app.state::<AppState>();
        // 导出期间数据目录与 DB 视图保持不变；不会修改数据库，也不碰 QQ 缓存。
        let _operation = state.begin_shared_operation();
        let root = state.data_root();
        let db = state.lock_db();
        let mut emit_progress = |progress: library_export::ExportProgress| {
            if let Err(err) = worker_app.emit("export://progress", progress) {
                eprintln!("[MemeDock] 发送导出进度失败：{err}");
            }
        };
        library_export::execute_export(
            &db,
            &root,
            &request,
            now_millis(),
            &|| cancel_token.load(Ordering::SeqCst),
            &mut emit_progress,
        )
    })
    .await;
    registry.finish(&operation_id);
    match outcome {
        // 领域错误（拒绝目标、缺源、取消、写盘失败等）保留原始错误码与说明；
        // 只有后台任务自身异常退出（panic/cancel）才归为内部错误。
        Ok(result) => result,
        Err(err) => Err(AppError::internal(format!("导出任务执行异常：{err}"))),
    }
}

#[tauri::command]
pub async fn start_library_backup(
    app: AppHandle,
    destination: String,
    operation_id: String,
) -> Result<library_backup::BackupReport, AppError> {
    let registry = app.state::<OutputOperationRegistry>();
    let token = registry.register(&operation_id)?;
    let worker_app = app.clone();
    let worker_operation_id = operation_id.clone();
    let cancel_token = token.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        let state = worker_app.state::<AppState>();
        // 独占操作闸 + DB 锁一直持有到复制完成：快照和主库文件来自同一个一致时间点。
        // 复制在阻塞线程池运行，不占界面线程；为保证字节级一致，其它主库命令可能短暂等待。
        let _operation = state.begin_exclusive_operation();
        let root = state.data_root();
        let db = state.lock_db();
        let mut emit_progress = |progress: BackupProgress| {
            if let Err(err) = worker_app.emit("backup://progress", progress) {
                eprintln!("[MemeDock] 发送备份进度失败：{err}");
            }
        };
        library_backup::create_backup(
            &db,
            &root,
            &destination,
            &worker_operation_id,
            now_millis(),
            env!("CARGO_PKG_VERSION"),
            &|| cancel_token.load(Ordering::SeqCst),
            &mut emit_progress,
        )
    })
    .await;
    registry.finish(&operation_id);
    match outcome {
        // 领域错误（位置不合法、缺源、空间/权限、取消等）保留原始 code 与提示。
        Ok(result) => result,
        Err(err) => Err(AppError::internal(format!("备份任务执行异常：{err}"))),
    }
}

/// 请求取消正在运行的导出或完整备份；返回是否找到了对应操作。
#[tauri::command]
pub fn cancel_library_operation(
    registry: State<'_, OutputOperationRegistry>,
    operation_id: String,
) -> Result<bool, AppError> {
    Ok(registry.cancel(&operation_id))
}

#[tauri::command]
pub fn open_output_directory(path: String) -> Result<(), AppError> {
    let raw = path.trim();
    if raw.is_empty() {
        return Err(AppError::coded("directory_missing", "没有可打开的文件夹"));
    }
    let dir = std::path::PathBuf::from(raw);
    if !dir.is_absolute() || !dir.is_dir() {
        return Err(AppError::coded("directory_missing", "目标文件夹不存在或已被移动"));
    }
    platform::open_directory_in_file_manager(&dir)
}
