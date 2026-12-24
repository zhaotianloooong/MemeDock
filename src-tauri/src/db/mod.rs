pub mod migrations;
pub mod queries;

use std::path::Path;
use std::time::Duration;

use rusqlite::Connection;

use crate::error::AppError;

/// 打开（必要时创建）SQLite 主库，并应用 PRAGMA 与迁移。
pub fn open(path: &Path) -> Result<Connection, AppError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let conn = Connection::open(path)?;
    // 单连接 + Mutex 串行化已经避免大部分 BUSY；这里仍给外部工具留出短暂等待窗口。
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL;",
    )?;
    migrations::apply(&conn)?;
    // M3 老库回填：已有 name/aliases 但拼音为空或与当前规则不一致时重算，幂等且不触碰其他数据。
    queries::backfill_pinyin(&conn)?;
    Ok(conn)
}
