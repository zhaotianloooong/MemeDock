use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};

use rusqlite::Connection;

/// 全局共享状态。DB 写入统一通过 `Mutex<Connection>` 串行化；
/// 锁只在短暂查询/写入时持有，图像解码与文件复制不持锁。
pub struct AppState {
    pub db: Mutex<Connection>,
    data_root: RwLock<PathBuf>,
    /// 固定位置的应用配置文件（记录用户自定义的数据目录指针）。
    pub config_file: PathBuf,
    /// 数据目录切换的读写闸：导入持共享读锁，切换持独占写锁，避免迁移期间还有文件写入旧目录。
    operations: RwLock<()>,
}

impl AppState {
    pub fn new(conn: Connection, data_root: PathBuf, config_file: PathBuf) -> Self {
        Self {
            db: Mutex::new(conn),
            data_root: RwLock::new(data_root),
            config_file,
            operations: RwLock::new(()),
        }
    }

    /// 当前数据目录。切换数据目录时由独占锁保证读到的是最新值。
    pub fn data_root(&self) -> PathBuf {
        self.data_root
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn set_data_root(&self, root: PathBuf) {
        *self
            .data_root
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = root;
    }

    /// 即使曾出现 panic 导致锁中毒，也继续使用内部连接而不是让整个应用不可用。
    pub fn lock_db(&self) -> MutexGuard<'_, Connection> {
        self.db
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 导入等普通操作：与数据目录切换互斥（可并发共享）。
    pub fn begin_shared_operation(&self) -> RwLockReadGuard<'_, ()> {
        self.operations
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 切换数据目录：等待所有进行中的操作结束并独占后续操作。
    pub fn begin_exclusive_operation(&self) -> RwLockWriteGuard<'_, ()> {
        self.operations
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}