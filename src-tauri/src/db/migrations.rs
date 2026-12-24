use rusqlite::{Connection, OptionalExtension};

use crate::error::AppError;

/// 当前 schema 版本，写入 `PRAGMA user_version`。
pub const SCHEMA_VERSION: i64 = 8;

/// v1：完整主库 DDL（与 DESIGN.md 第 6 节一致）+ 默认分类 + 默认设置。
const MIGRATION_V1: &str = r#"
CREATE TABLE IF NOT EXISTS categories (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    name        TEXT NOT NULL UNIQUE,
    icon        TEXT DEFAULT '',
    sort_order  INTEGER NOT NULL DEFAULT 0,
    is_hidden   INTEGER NOT NULL DEFAULT 0,
    is_system   INTEGER NOT NULL DEFAULT 0,
    created_at  INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS stickers (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    sha256        TEXT NOT NULL UNIQUE,
    dhash         TEXT DEFAULT '',
    file_path     TEXT NOT NULL,
    thumb_path    TEXT NOT NULL DEFAULT '',
    orig_filename TEXT DEFAULT '',
    format        TEXT NOT NULL,
    is_animated   INTEGER NOT NULL DEFAULT 0,
    width         INTEGER NOT NULL DEFAULT 0,
    height        INTEGER NOT NULL DEFAULT 0,
    file_size     INTEGER NOT NULL DEFAULT 0,
    name          TEXT NOT NULL DEFAULT '',
    aliases       TEXT NOT NULL DEFAULT '',
    pinyin_full   TEXT NOT NULL DEFAULT '',
    pinyin_abbr   TEXT NOT NULL DEFAULT '',
    ocr_text      TEXT NOT NULL DEFAULT '',
    category_id   INTEGER REFERENCES categories(id) ON DELETE SET NULL,
    source_type   TEXT NOT NULL DEFAULT 'manual',
    source_ref    TEXT DEFAULT '',
    use_count     INTEGER NOT NULL DEFAULT 0,
    is_pinned     INTEGER NOT NULL DEFAULT 0,
    is_favorite   INTEGER NOT NULL DEFAULT 0,
    is_trashed    INTEGER NOT NULL DEFAULT 0,
    last_used_at  INTEGER,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS tags (
    id    INTEGER PRIMARY KEY AUTOINCREMENT,
    name  TEXT NOT NULL UNIQUE,
    color TEXT DEFAULT ''
);

CREATE TABLE IF NOT EXISTS sticker_tags (
    sticker_id INTEGER NOT NULL REFERENCES stickers(id) ON DELETE CASCADE,
    tag_id     INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (sticker_id, tag_id)
);

CREATE TABLE IF NOT EXISTS sync_sources (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    name         TEXT NOT NULL,
    source_type  TEXT NOT NULL,
    path         TEXT NOT NULL UNIQUE,
    enabled      INTEGER NOT NULL DEFAULT 1,
    auto_watch   INTEGER NOT NULL DEFAULT 0,
    min_size_kb  INTEGER NOT NULL DEFAULT 1,
    min_dim_px   INTEGER NOT NULL DEFAULT 32,
    last_scan_at INTEGER
);

CREATE TABLE IF NOT EXISTS sync_logs (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    source_id         INTEGER REFERENCES sync_sources(id) ON DELETE SET NULL,
    status            TEXT NOT NULL,
    scanned_count     INTEGER NOT NULL DEFAULT 0,
    imported_count    INTEGER NOT NULL DEFAULT 0,
    skipped_dup_count INTEGER NOT NULL DEFAULT 0,
    error_count       INTEGER NOT NULL DEFAULT 0,
    message           TEXT DEFAULT '',
    created_at        INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_stickers_cat ON stickers(is_trashed, category_id);
CREATE INDEX IF NOT EXISTS idx_stickers_use ON stickers(is_trashed, is_pinned DESC, use_count DESC, last_used_at DESC);
CREATE INDEX IF NOT EXISTS idx_stickers_recent ON stickers(is_trashed, last_used_at DESC);
CREATE INDEX IF NOT EXISTS idx_stickers_pinyin_abbr ON stickers(pinyin_abbr);
CREATE INDEX IF NOT EXISTS idx_stickers_dhash ON stickers(dhash);
CREATE INDEX IF NOT EXISTS idx_sticker_tags_tag ON sticker_tags(tag_id);

INSERT OR IGNORE INTO categories (id, name, icon, sort_order, is_system, created_at)
VALUES (1, '未分类', 'inbox', 0, 1, strftime('%s','now'));

INSERT OR IGNORE INTO settings (key, value) VALUES
    ('global_hotkey', '"Alt+E"'),
    ('data_root', '""'),
    ('popup_position_mode', '"cursor"'),
    ('clipboard_mode', '"smart"'),
    ('auto_paste', 'true'),
    ('auto_paste_delay_ms', '100'),
    ('auto_send', 'false'),
    ('hover_play_delay_ms', '150'),
    ('hide_memory_mode', '"fast"'),
    ('clipboard_watch_enabled', 'false'),
    ('clipboard_watch_processes', '["QQ.exe","TIM.exe"]'),
    ('show_hidden_categories', 'false');
"#;

/// v6：所有语句均幂等，可在 v5 旧库、新库、重复执行时安全运行；不改任何既有表结构或数据。
const MIGRATION_V6: &str = r#"
CREATE INDEX IF NOT EXISTS idx_stickers_page_all ON stickers(is_trashed, is_pinned DESC, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_stickers_page_frequent ON stickers(is_trashed, use_count DESC, is_pinned DESC, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_stickers_page_recent ON stickers(is_trashed, (last_used_at IS NULL) ASC, last_used_at DESC, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_stickers_page_favorite ON stickers(is_trashed, is_favorite, is_pinned DESC, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_stickers_page_category ON stickers(is_trashed, COALESCE(category_id, 1), is_pinned DESC, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_stickers_page_trashed ON stickers(is_trashed, updated_at DESC, id DESC);
CREATE TABLE IF NOT EXISTS library_revision (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    revision INTEGER NOT NULL
);
INSERT OR IGNORE INTO library_revision(id, revision) VALUES(1, 0);
CREATE TRIGGER IF NOT EXISTS trg_librev_stickers_ai AFTER INSERT ON stickers BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
CREATE TRIGGER IF NOT EXISTS trg_librev_stickers_au AFTER UPDATE ON stickers BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
CREATE TRIGGER IF NOT EXISTS trg_librev_stickers_ad AFTER DELETE ON stickers BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
CREATE TRIGGER IF NOT EXISTS trg_librev_categories_ai AFTER INSERT ON categories BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
CREATE TRIGGER IF NOT EXISTS trg_librev_categories_au AFTER UPDATE ON categories BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
CREATE TRIGGER IF NOT EXISTS trg_librev_categories_ad AFTER DELETE ON categories BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
CREATE TRIGGER IF NOT EXISTS trg_librev_tags_ai AFTER INSERT ON tags BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
CREATE TRIGGER IF NOT EXISTS trg_librev_tags_au AFTER UPDATE ON tags BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
CREATE TRIGGER IF NOT EXISTS trg_librev_tags_ad AFTER DELETE ON tags BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
CREATE TRIGGER IF NOT EXISTS trg_librev_sticker_tags_ai AFTER INSERT ON sticker_tags BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
CREATE TRIGGER IF NOT EXISTS trg_librev_sticker_tags_au AFTER UPDATE ON sticker_tags BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
CREATE TRIGGER IF NOT EXISTS trg_librev_sticker_tags_ad AFTER DELETE ON sticker_tags BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
"#;

/// v6 的第二层：零拷贝淘金池索引表（与精选主库 stickers 完全分离）。
/// 全部语句幂等：v5 旧库、已是 v6 里程碑的库、新库以及重复执行都安全；不触碰任何既有数据。
const MIGRATION_V6_POOL: &str = r#"
CREATE TABLE IF NOT EXISTS cache_pool_items (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    source_id           INTEGER REFERENCES sync_sources(id) ON DELETE SET NULL,
    bucket_kind         TEXT NOT NULL,
    original_path       TEXT NOT NULL UNIQUE,
    file_size           INTEGER NOT NULL,
    mtime_ms            INTEGER NOT NULL,
    format              TEXT NOT NULL,
    is_animated         INTEGER,
    width               INTEGER,
    height              INTEGER,
    thumb_rel_path      TEXT,
    status              TEXT NOT NULL DEFAULT 'pending',
    promoted_sticker_id INTEGER REFERENCES stickers(id) ON DELETE SET NULL,
    last_seen_at        INTEGER NOT NULL,
    created_at          INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_pool_status_mtime ON cache_pool_items(status, mtime_ms DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_pool_status_bucket_mtime ON cache_pool_items(status, bucket_kind, mtime_ms DESC);
CREATE INDEX IF NOT EXISTS idx_pool_source_status ON cache_pool_items(source_id, status);
CREATE INDEX IF NOT EXISTS idx_pool_promoted ON cache_pool_items(promoted_sticker_id);
CREATE UNIQUE INDEX IF NOT EXISTS idx_pool_original_path_nocase ON cache_pool_items(lower(original_path));
CREATE TABLE IF NOT EXISTS sync_ignored_hashes (
    sha256     TEXT PRIMARY KEY,
    reason     TEXT,
    created_at INTEGER
);
"#;

/// v7 第一层：表情 ↔ 分类多对多关联表（替换 stickers.category_id 单值列）。
const MIGRATION_V7_CATEGORIES: &str = r#"
CREATE TABLE IF NOT EXISTS sticker_categories (
    sticker_id  INTEGER NOT NULL REFERENCES stickers(id) ON DELETE CASCADE,
    category_id INTEGER NOT NULL REFERENCES categories(id) ON DELETE CASCADE,
    created_at  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (sticker_id, category_id)
);
CREATE INDEX IF NOT EXISTS idx_sticker_categories_cat ON sticker_categories(category_id, created_at DESC, sticker_id DESC);
CREATE INDEX IF NOT EXISTS idx_sticker_categories_cat_sticker ON sticker_categories(category_id, sticker_id);
"#;

/// v7 第二层：重建 stickers 去掉 category_id 单值列，并恢复索引、版本触发器与关联表触发器。
/// 仅在 foreign_keys = OFF 的事务中执行，完成后由调用方执行 PRAGMA foreign_key_check。
const MIGRATION_V7_REBUILD: &str = r#"
DROP TABLE IF EXISTS stickers_v7;
CREATE TABLE stickers_v7 (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    sha256        TEXT NOT NULL UNIQUE,
    dhash         TEXT DEFAULT '',
    file_path     TEXT NOT NULL,
    thumb_path    TEXT NOT NULL DEFAULT '',
    orig_filename TEXT DEFAULT '',
    format        TEXT NOT NULL,
    is_animated   INTEGER NOT NULL DEFAULT 0,
    width         INTEGER NOT NULL DEFAULT 0,
    height        INTEGER NOT NULL DEFAULT 0,
    file_size     INTEGER NOT NULL DEFAULT 0,
    name          TEXT NOT NULL DEFAULT '',
    aliases       TEXT NOT NULL DEFAULT '',
    pinyin_full   TEXT NOT NULL DEFAULT '',
    pinyin_abbr   TEXT NOT NULL DEFAULT '',
    ocr_text      TEXT NOT NULL DEFAULT '',
    source_type   TEXT NOT NULL DEFAULT 'manual',
    source_ref    TEXT DEFAULT '',
    use_count     INTEGER NOT NULL DEFAULT 0,
    is_pinned     INTEGER NOT NULL DEFAULT 0,
    is_favorite   INTEGER NOT NULL DEFAULT 0,
    is_trashed    INTEGER NOT NULL DEFAULT 0,
    last_used_at  INTEGER,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);
INSERT INTO stickers_v7 (id, sha256, dhash, file_path, thumb_path, orig_filename, format, is_animated, width, height, file_size, name, aliases, pinyin_full, pinyin_abbr, ocr_text, source_type, source_ref, use_count, is_pinned, is_favorite, is_trashed, last_used_at, created_at, updated_at)
SELECT id, sha256, dhash, file_path, thumb_path, orig_filename, format, is_animated, width, height, file_size, name, aliases, pinyin_full, pinyin_abbr, ocr_text, source_type, source_ref, use_count, is_pinned, is_favorite, is_trashed, last_used_at, created_at, updated_at FROM stickers;
DROP TABLE stickers;
ALTER TABLE stickers_v7 RENAME TO stickers;
CREATE INDEX IF NOT EXISTS idx_stickers_use ON stickers(is_trashed, is_pinned DESC, use_count DESC, last_used_at DESC);
CREATE INDEX IF NOT EXISTS idx_stickers_recent ON stickers(is_trashed, last_used_at DESC);
CREATE INDEX IF NOT EXISTS idx_stickers_pinyin_abbr ON stickers(pinyin_abbr);
CREATE INDEX IF NOT EXISTS idx_stickers_dhash ON stickers(dhash);
CREATE INDEX IF NOT EXISTS idx_stickers_page_all ON stickers(is_trashed, is_pinned DESC, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_stickers_page_frequent ON stickers(is_trashed, use_count DESC, is_pinned DESC, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_stickers_page_recent ON stickers(is_trashed, (last_used_at IS NULL) ASC, last_used_at DESC, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_stickers_page_favorite ON stickers(is_trashed, is_favorite, is_pinned DESC, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_stickers_page_trashed ON stickers(is_trashed, updated_at DESC, id DESC);
CREATE TRIGGER IF NOT EXISTS trg_librev_stickers_ai AFTER INSERT ON stickers BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
CREATE TRIGGER IF NOT EXISTS trg_librev_stickers_au AFTER UPDATE ON stickers BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
CREATE TRIGGER IF NOT EXISTS trg_librev_stickers_ad AFTER DELETE ON stickers BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
CREATE TRIGGER IF NOT EXISTS trg_librev_sticker_categories_ai AFTER INSERT ON sticker_categories BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
CREATE TRIGGER IF NOT EXISTS trg_librev_sticker_categories_au AFTER UPDATE ON sticker_categories BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
CREATE TRIGGER IF NOT EXISTS trg_librev_sticker_categories_ad AFTER DELETE ON sticker_categories BEGIN UPDATE library_revision SET revision = revision + 1 WHERE id = 1; END;
"#;

/// v7：取消强制「未分类」分类，改为多对多归属。
/// - 旧库默认的 id=1 / is_system=1 / 名为「未分类」的分类：其表情变为无分类（不写关联行），删除该分类并解绑来源；
/// - 其他分类（含用户改过名的 id=1、历史残留分类）全部保留为普通分类，原有归属完整迁入关联表；
/// - 重建 stickers 时关闭外键，避免 DROP TABLE 触发子表的 ON DELETE 动作；提交前执行外键校验。
fn migrate_v7(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
    let result = (|| -> Result<(), AppError> {
        conn.execute_batch("BEGIN IMMEDIATE;")?;
        let inner = (|| -> Result<(), AppError> {
            conn.execute_batch(MIGRATION_V7_CATEGORIES)?;
            let legacy_inbox: Option<i64> = conn
                .query_row("SELECT id FROM categories WHERE id = 1 AND is_system = 1 AND trim(name) = '未分类'", [], |row| row.get(0))
                .optional()?;
            if legacy_inbox.is_some() {
                conn.execute(
                    "INSERT OR IGNORE INTO sticker_categories(sticker_id, category_id, created_at) \
                     SELECT s.id, s.category_id, s.updated_at FROM stickers s JOIN categories c ON c.id = s.category_id \
                     WHERE s.category_id IS NOT NULL AND s.category_id <> 1",
                    [],
                )?;
                conn.execute("UPDATE sync_sources SET target_category_id = NULL WHERE target_category_id = 1", [])?;
                conn.execute("DELETE FROM categories WHERE id = 1", [])?;
            } else {
                conn.execute(
                    "INSERT OR IGNORE INTO sticker_categories(sticker_id, category_id, created_at) \
                     SELECT s.id, s.category_id, s.updated_at FROM stickers s JOIN categories c ON c.id = s.category_id \
                     WHERE s.category_id IS NOT NULL",
                    [],
                )?;
            }
            // 不再有系统保留分类：历史 is_system 标记全部清零，所有分类一律可重命名、可删除。
            conn.execute("UPDATE categories SET is_system = 0 WHERE is_system <> 0", [])?;
            conn.execute_batch(MIGRATION_V7_REBUILD)?;
            // DROP TABLE 不触发 DELETE 触发器，手动推进一次库版本让前端缓存失效。
            conn.execute("UPDATE library_revision SET revision = revision + 1 WHERE id = 1", [])?;
            let violations: i64 = conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| row.get(0))?;
            if violations > 0 {
                return Err(AppError::internal(format!("v7 迁移外键校验失败：{violations} 条")));
            }
            conn.execute_batch("PRAGMA user_version = 7;")?;
            Ok(())
        })();
        match inner {
            Ok(()) => {
                conn.execute_batch("COMMIT;")?;
                Ok(())
            }
            Err(err) => {
                let _ = conn.execute_batch("ROLLBACK;");
                Err(err)
            }
        }
    })();
    let restore = conn.execute_batch("PRAGMA foreign_keys = ON;");
    result?;
    restore?;
    Ok(())
}

/// v8：为标签增加独立的展示顺序（不改变名称/颜色/关联数据）。
/// 旧库按原先的列表顺序（名称不区分大小写 + id）回填 0..n-1，之后重命名不会打乱用户手动排序。
fn migrate_v8(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch("BEGIN IMMEDIATE;")?;
    let result = (|| -> Result<(), AppError> {
        let mut stmt = conn.prepare("PRAGMA table_info(tags)")?;
        let columns: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        if !columns.iter().any(|c| c.eq_ignore_ascii_case("sort_order")) {
            conn.execute_batch("ALTER TABLE tags ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0;")?;
            let ids: Vec<i64> = {
                let mut stmt = conn.prepare("SELECT id FROM tags ORDER BY name COLLATE NOCASE ASC, id ASC")?;
                let rows = stmt.query_map([], |row| row.get(0))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            };
            for (index, id) in ids.iter().enumerate() {
                conn.execute("UPDATE tags SET sort_order = ?1 WHERE id = ?2", rusqlite::params![index as i64, id])?;
            }
        }
        conn.execute_batch("PRAGMA user_version = 8;")?;
        Ok(())
    })();
    match result {
        Ok(()) => conn.execute_batch("COMMIT;")?,
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK;");
            return Err(err);
        }
    }
    Ok(())
}

/// 幂等迁移：后续里程碑按 `if version < 2 { ... }` 顺序追加，不允许修改已发布版本的 DDL。
pub fn apply(conn: &Connection) -> Result<(), AppError> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version < 1 {
        conn.execute_batch("BEGIN IMMEDIATE;")?;
        let result = (|| -> Result<(), AppError> {
            conn.execute_batch(MIGRATION_V1)?;
            conn.execute_batch("PRAGMA user_version = 1;")?;
            Ok(())
        })();
        match result {
            Ok(()) => conn.execute_batch("COMMIT;")?,
            Err(err) => {
                let _ = conn.execute_batch("ROLLBACK;");
                return Err(err);
            }
        }
    }
    if version < 3 {
        // v3（M3）：同步日志保存来源快照，即使 sync_sources 被删也能还原历史记录。
        conn.execute_batch("BEGIN IMMEDIATE;")?;
        let result = (|| -> Result<(), AppError> {
            // 已升级过的库被重新执行为 v1/v2 时列已存在；逐列检查，保证重复执行幂等。
            let mut stmt = conn.prepare("PRAGMA table_info(sync_logs)")?;
            let columns: Vec<String> = stmt
                .query_map([], |row| row.get::<_, String>(1))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(stmt);
            for (name, ddl) in [
                ("source_name", "ALTER TABLE sync_logs ADD COLUMN source_name TEXT NOT NULL DEFAULT ''"),
                ("source_path", "ALTER TABLE sync_logs ADD COLUMN source_path TEXT NOT NULL DEFAULT ''"),
            ] {
                if !columns.iter().any(|c| c.eq_ignore_ascii_case(name)) {
                    conn.execute_batch(ddl)?;
                }
            }
            // 这里只推进到 v3；不能直接写成最新版本，否则 v4 失败回滚后版本号已提交，下次会跳过补列。
            conn.execute_batch("PRAGMA user_version = 3;")?;
            Ok(())
        })();
        match result {
            Ok(()) => conn.execute_batch("COMMIT;")?,
            Err(err) => {
                let _ = conn.execute_batch("ROLLBACK;");
                return Err(err);
            }
        }
    }
    if version < 4 {
        // v4：记录同步源目录绑定的目标分类，保留已有来源与分类数据。
        conn.execute_batch("BEGIN IMMEDIATE;")?;
        let result = (|| -> Result<(), AppError> {
            let mut stmt = conn.prepare("PRAGMA table_info(sync_sources)")?;
            let columns: Vec<String> = stmt
                .query_map([], |row| row.get::<_, String>(1))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(stmt);
            if !columns.iter().any(|c| c.eq_ignore_ascii_case("target_category_id")) {
                conn.execute_batch("ALTER TABLE sync_sources ADD COLUMN target_category_id INTEGER REFERENCES categories(id) ON DELETE SET NULL")?;
            }
            conn.execute_batch("PRAGMA user_version = 4;")?;
            Ok(())
        })();
        match result {
            Ok(()) => conn.execute_batch("COMMIT;")?,
            Err(err) => {
                let _ = conn.execute_batch("ROLLBACK;");
                return Err(err);
            }
        }
    }
    if version < 5 {
        // v5：旧版漫游单桶不再内置。只推进 schema 版本；实际清理由下面
        // cleanup_legacy_roaming_category 执行，并在之后每次启动时继续幂等运行。
        conn.execute_batch("BEGIN IMMEDIATE;")?;
        let result = (|| -> Result<(), AppError> {
            conn.execute_batch("PRAGMA user_version = 5;")?;
            Ok(())
        })();
        match result {
            Ok(()) => conn.execute_batch("COMMIT;")?,
            Err(err) => {
                let _ = conn.execute_batch("ROLLBACK;");
                return Err(err);
            }
        }
    }
    if version <= 6 {
        // v6：幂等增量创建覆盖索引（深翻页两阶段只扫索引）、库版本计数器（前端隐藏复用校验），
        // 以及零拷贝淘金池表 cache_pool_items / 忽略哈希黑名单。`<= 6` 让曾停在早期 v6 里程碑的库
        // 也能幂等补建池表；v1–v5 既有表与数据一律不触碰。
        conn.execute_batch("BEGIN IMMEDIATE;")?;
        let result = (|| -> Result<(), AppError> {
            conn.execute_batch(MIGRATION_V6)?;
            conn.execute_batch(MIGRATION_V6_POOL)?;
            conn.execute_batch("PRAGMA user_version = 6;")?;
            Ok(())
        })();
        match result {
            Ok(()) => conn.execute_batch("COMMIT;")?,
            Err(err) => {
                let _ = conn.execute_batch("ROLLBACK;");
                return Err(err);
            }
        }
    }
    if version < 7 {
        migrate_v7(conn)?;
    }
    if version < 8 {
        migrate_v8(conn)?;
    }
    // 旧版同步初始化可能在升级后又留下空桶，因此不能只在 version < 5 时清理。
    cleanup_legacy_roaming_category(conn)?;
    Ok(())
}

/// 幂等清理历史遗留的「QQ漫游表情包」特殊分类：
/// - `id = 1` 是唯一兜底桶，即使改名为该名称也绝不删除；
/// - 仍有表情（含回收站中的表情）时仅解除系统保护，让用户可像普通分类一样编辑/删除；
/// - 没有表情时先解绑同步来源的目标分类外键，再删除分类，避免外键约束阻止清理。
fn cleanup_legacy_roaming_category(conn: &Connection) -> Result<(), AppError> {
    const LEGACY_NAME: &str = "QQ漫游表情包";
    conn.execute_batch("BEGIN IMMEDIATE;")?;
    let result = (|| -> Result<(), AppError> {
        let legacy_id: Option<i64> = conn
            .query_row(
                "SELECT id FROM categories WHERE name = ?1 AND id <> 1",
                [LEGACY_NAME],
                |row| row.get(0),
            )
            .optional()?;
        let Some(legacy_id) = legacy_id else {
            return Ok(());
        };
        let sticker_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sticker_categories WHERE category_id = ?1",
            [legacy_id],
            |row| row.get(0),
        )?;
        if sticker_count > 0 {
            conn.execute(
                "UPDATE categories SET is_system = 0 WHERE id = ?1",
                [legacy_id],
            )?;
        } else {
            conn.execute(
                "UPDATE sync_sources SET target_category_id = NULL WHERE target_category_id = ?1",
                [legacy_id],
            )?;
            conn.execute("DELETE FROM categories WHERE id = ?1", [legacy_id])?;
        }
        Ok(())
    })();
    match result {
        Ok(()) => conn.execute_batch("COMMIT;")?,
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK;");
            return Err(err);
        }
    }
    Ok(())
}

/// 历史 v2 迁移 SQL，仅供测试构造旧库；现行迁移不再执行它。
const MIGRATION_V2: &str = r#"
INSERT OR IGNORE INTO categories (name, icon, sort_order, is_system, created_at)
VALUES ('QQ漫游表情包', 'cloud', 1, 1, strftime('%s','now'));
UPDATE categories SET is_system = 1 WHERE name = 'QQ漫游表情包';
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    fn columns(conn: &Connection, table: &str) -> Vec<String> {
        let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})")).unwrap();
        stmt.query_map([], |row| row.get::<_, String>(1)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap()
    }
    fn version(conn: &Connection) -> i64 {
        conn.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap()
    }

    #[test]
    fn v3_database_gets_nullable_target_binding_without_losing_existing_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        {
            // 精确构造 v3 旧库：来源/日志已带快照列，但 sync_sources 尚无 target_category_id。
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATION_V1).unwrap();
            conn.execute_batch(MIGRATION_V2).unwrap();
            conn.execute_batch("ALTER TABLE sync_logs ADD COLUMN source_name TEXT NOT NULL DEFAULT ''; ALTER TABLE sync_logs ADD COLUMN source_path TEXT NOT NULL DEFAULT '';").unwrap();
            conn.execute("INSERT INTO categories(name,icon,sort_order,is_system,created_at) VALUES('我的旧收藏','heart',9,0,123)", []).unwrap();
            let category_id = conn.last_insert_rowid();
            conn.execute("INSERT INTO stickers(sha256,file_path,thumb_path,format,orig_filename,width,height,name,category_id,source_type,source_ref,is_favorite,created_at,updated_at) VALUES('legacy-hash','library/a.gif','thumbs/a.webp','gif','a.gif',64,64,'旧表情',?1,'qq_scan','D:/QQ/123/Ori/a.gif',1,100,101)", [category_id]).unwrap();
            conn.execute("INSERT INTO sync_sources(name,source_type,path,enabled,auto_watch,min_size_kb,min_dim_px,last_scan_at) VALUES('Ori','qq_scan','D:/QQ/123/Ori',1,0,2,48,999)", []).unwrap();
            conn.execute("INSERT INTO sync_logs(source_id,status,scanned_count,imported_count,message,created_at,source_name,source_path) VALUES(1,'success',3,1,'历史日志',1000,'Ori','D:/QQ/123/Ori')", []).unwrap();
            conn.execute("INSERT INTO settings(key,value) VALUES('legacy_marker','\"keep\"')", []).unwrap();
            conn.execute_batch("PRAGMA user_version = 3;").unwrap();
            assert!(!columns(&conn, "sync_sources").iter().any(|c| c == "target_category_id"));
        }
        let conn = crate::db::open(&path).unwrap();
        assert_eq!(version(&conn), SCHEMA_VERSION);
        let source_columns = columns(&conn, "sync_sources");
        assert!(source_columns.iter().any(|c| c == "target_category_id"));
        assert!(source_columns.iter().filter(|c| c.starts_with("target_category_id")).count() == 1);
        let (name, enabled, auto_watch, min_size, min_dim, last_scan, target): (String, i64, i64, i64, i64, Option<i64>, Option<i64>) = conn.query_row("SELECT name, enabled, auto_watch, min_size_kb, min_dim_px, last_scan_at, target_category_id FROM sync_sources WHERE id=1", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).unwrap();
        assert_eq!((name.as_str(), enabled, auto_watch, min_size, min_dim, last_scan, target), ("Ori", 1, 0, 2, 48, Some(999), None));
        // v7：stickers.category_id 列已移除，归属改存关联表。
        assert!(!columns(&conn, "stickers").iter().any(|c| c == "category_id"));
        let old_sticker: (String, String, String, String, i64, String, String, i64) = conn.query_row("SELECT sha256, file_path, format, source_ref, is_favorite, name, source_type, updated_at FROM stickers WHERE sha256='legacy-hash'", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get::<_, i64>(4)?,r.get(5)?,r.get(6)?,r.get(7)?))).unwrap();
        assert_eq!(old_sticker.0, "legacy-hash");
        assert_eq!(old_sticker.1, "library/a.gif");
        assert_eq!(old_sticker.2, "gif");
        assert_eq!(old_sticker.3, "D:/QQ/123/Ori/a.gif");
        assert_eq!(old_sticker.4, 1);
        assert_eq!((old_sticker.5.as_str(), old_sticker.6.as_str(), old_sticker.7), ("旧表情", "qq_scan", 101));
        let legacy_membership: Vec<i64> = conn.prepare("SELECT sc.category_id FROM sticker_categories sc JOIN stickers s ON s.id=sc.sticker_id WHERE s.sha256='legacy-hash'").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        assert_eq!(legacy_membership, vec![3], "用户分类下的旧表情完整保留归属");
        let log: (String, String, String, i64) = conn.query_row("SELECT status, source_name, source_path, imported_count FROM sync_logs WHERE id=1", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
        assert_eq!(log, ("success".into(), "Ori".into(), "D:/QQ/123/Ori".into(), 1));
        assert_eq!(conn.query_row("SELECT value FROM settings WHERE key='legacy_marker'", [], |r| r.get::<_, String>(0)).unwrap(), "\"keep\"");
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM categories", [], |r| r.get::<_, i64>(0)).unwrap(), 1, "内置未分类与无表情的旧漫游空桶被移除，只保留用户分类");
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM categories WHERE name IN ('未分类','QQ漫游表情包')", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        drop(conn);
        // 再次启动/重复执行迁移：版本与列稳定，不重复加列、不清空已绑定的值。
        let conn = crate::db::open(&path).unwrap();
        conn.execute("UPDATE sync_sources SET target_category_id=3 WHERE id=1", []).unwrap();
        apply(&conn).unwrap();
        apply(&conn).unwrap();
        assert_eq!(version(&conn), SCHEMA_VERSION);
        assert_eq!(columns(&conn, "sync_sources").iter().filter(|c| c.starts_with("target_category_id")).count(), 1);
        assert_eq!(conn.query_row("SELECT target_category_id FROM sync_sources WHERE id=1", [], |r| r.get::<_, Option<i64>>(0)).unwrap(), Some(3));
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM stickers", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM sync_logs", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    }

    #[test]
    fn fresh_and_v1_databases_reach_current_version_and_future_reopen_is_noop() {
        let dir = tempfile::tempdir().unwrap();
        let fresh = crate::db::open(&dir.path().join("fresh.db")).unwrap();
        assert_eq!(version(&fresh), SCHEMA_VERSION);
        for table in ["categories", "stickers", "tags", "sticker_tags", "sync_sources", "sync_logs", "settings"] {
            assert!(!columns(&fresh, table).is_empty(), "missing table {table}");
        }
        assert!(columns(&fresh, "sync_sources").iter().any(|c| c == "target_category_id"));
        assert!(columns(&fresh, "stickers").iter().all(|c| c != "category_id"));
        assert!(!columns(&fresh, "sticker_categories").is_empty());
        let count = |c: &Connection| c.query_row("SELECT COUNT(*) FROM categories", [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(count(&fresh), 0, "新库不再内置任何强制分类");
        apply(&fresh).unwrap();
        assert_eq!(count(&fresh), 0);
        drop(fresh);

        let legacy_path = dir.path().join("v1.db");
        {
            let legacy = Connection::open(&legacy_path).unwrap();
            legacy.execute_batch(MIGRATION_V1).unwrap();
            legacy.execute("INSERT INTO stickers(sha256,file_path,format,created_at,updated_at) VALUES('v1','library/v1.png','png',42,42)", []).unwrap();
            legacy.execute("UPDATE settings SET value='\"D:\\portable\\data\"' WHERE key='data_root'", []).unwrap();
            assert_eq!(version(&legacy), 0);
        }
        let upgraded = crate::db::open(&legacy_path).unwrap();
        assert_eq!(version(&upgraded), SCHEMA_VERSION);
        assert_eq!(count(&upgraded), 0, "内置未分类被移除且不复活，旧漫游空桶不复活");
        assert_eq!(upgraded.query_row("SELECT sha256 FROM stickers WHERE id=1", [], |r| r.get::<_, String>(0)).unwrap(), "v1");
        assert_eq!(upgraded.query_row("SELECT COUNT(*) FROM sticker_categories", [], |r| r.get::<_, i64>(0)).unwrap(), 0, "旧无分类表情进入无分类状态而不是丢失");
        assert_eq!(upgraded.query_row("SELECT value FROM settings WHERE key='data_root'", [], |r| r.get::<_, String>(0)).unwrap(), "\"D:\\portable\\data\"");
        assert!(columns(&upgraded, "sync_logs").iter().any(|c| c == "source_path"));
        assert!(columns(&upgraded, "sync_sources").iter().any(|c| c == "target_category_id"));
        let marker = upgraded.execute("INSERT INTO settings(key,value) VALUES('probe',?1)", params!["1"]).unwrap();
        assert_eq!(marker, 1);
    }

    fn legacy_v4_with_roaming(path: &std::path::Path) -> Connection {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn.execute_batch(MIGRATION_V1).unwrap();
        conn.execute_batch(MIGRATION_V2).unwrap();
        conn.execute_batch("ALTER TABLE sync_logs ADD COLUMN source_name TEXT NOT NULL DEFAULT ''; ALTER TABLE sync_logs ADD COLUMN source_path TEXT NOT NULL DEFAULT ''; ALTER TABLE sync_sources ADD COLUMN target_category_id INTEGER REFERENCES categories(id) ON DELETE SET NULL; PRAGMA user_version = 4;").unwrap();
        conn
    }

    fn category_rows(conn: &Connection) -> Vec<(i64, String, i64, i64)> {
        conn.prepare("SELECT id,name,sort_order,is_system FROM categories ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn assert_no_foreign_key_violations(conn: &Connection) {
        let violations = conn
            .prepare("PRAGMA foreign_key_check")
            .unwrap()
            .query_map([], |_| Ok(()))
            .unwrap()
            .count();
        assert_eq!(violations, 0, "清理后不应遗留悬空外键");
    }

    #[test]
    fn v5_removes_empty_bound_roaming_bucket_and_restart_never_resurrects_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v4-empty.db");
        {
            let conn = legacy_v4_with_roaming(&path);
            conn.execute("INSERT INTO categories(name,icon,sort_order,is_system,created_at) VALUES('用户分类','folder',3,0,123)", []).unwrap();
            // 仅有来源绑定、桶里没有任何表情（包括回收站）时也必须先解绑再删除。
            conn.execute("INSERT INTO sync_sources(name,source_type,path,target_category_id) VALUES('QQ漫游旧源','qq_scan','D:/QQ/legacy',2)", []).unwrap();
            conn.execute("INSERT INTO sync_sources(name,source_type,path,target_category_id) VALUES('Ori','qq_scan','D:/QQ/123/Ori',3)", []).unwrap();
            conn.execute("INSERT INTO stickers(sha256,file_path,format,category_id,is_trashed,created_at,updated_at) VALUES('user-active','library/a.png','png',3,0,42,42)", []).unwrap();
            conn.execute("INSERT INTO stickers(sha256,file_path,format,category_id,is_trashed,created_at,updated_at) VALUES('user-trashed','library/b.png','png',3,1,42,42)", []).unwrap();
        }
        let conn = crate::db::open(&path).unwrap();
        assert_eq!(version(&conn), SCHEMA_VERSION);
        assert_eq!(
            category_rows(&conn),
            vec![(3, "用户分类".into(), 3, 0)],
            "内置未分类与旧空桶即使有来源绑定也移除，其他分类和排序不变"
        );
        let bindings: Vec<(i64, String, Option<i64>)> = conn
            .prepare("SELECT id,name,target_category_id FROM sync_sources ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            bindings,
            vec![
                (1, "QQ漫游旧源".into(), None),
                (2, "Ori".into(), Some(3)),
            ],
            "只解绑指向旧空桶的来源，其他绑定保持不变"
        );
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM sticker_categories WHERE category_id=3", [], |r| r.get::<_, i64>(0)).unwrap(),
            2,
            "无关分类下的表情（含回收站）不受影响"
        );
        assert_no_foreign_key_violations(&conn);
        drop(conn);
        let reopened = crate::db::open(&path).unwrap();
        apply(&reopened).unwrap();
        apply(&reopened).unwrap();
        assert_eq!(
            reopened.query_row("SELECT COUNT(*) FROM categories WHERE name='QQ漫游表情包'", [], |r| r.get::<_, i64>(0)).unwrap(),
            0,
            "反复启动不会复活旧桶，也不会重新插入"
        );
        assert_eq!(category_rows(&reopened).len(), 1);
        assert_eq!(reopened.query_row("SELECT COUNT(*) FROM stickers", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
        assert_eq!(reopened.query_row("SELECT COUNT(*) FROM sync_sources", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
    }

    #[test]
    fn v5_keeps_roaming_bucket_with_stickers_as_ordinary_category_and_allows_normal_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v4-populated.db");
        {
            let conn = legacy_v4_with_roaming(&path);
            conn.execute("INSERT INTO stickers(sha256,file_path,format,category_id,created_at,updated_at) VALUES('roaming-user-sticker','library/r.png','png',2,42,42)", []).unwrap();
            conn.execute("INSERT INTO sync_sources(name,source_type,path,target_category_id) VALUES('QQ漫游旧源','qq_scan','D:/QQ/legacy',2)", []).unwrap();
        }
        let conn = crate::db::open(&path).unwrap();
        assert_eq!(version(&conn), SCHEMA_VERSION);
        let row: (i64, i64, i64) = conn.query_row("SELECT id,is_system,(SELECT COUNT(*) FROM sticker_categories sc WHERE sc.category_id=categories.id) FROM categories WHERE id=2", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(row, (2, 0, 1), "仍有关联表情时保留数据，只解除系统保护");
        assert_eq!(conn.query_row("SELECT value FROM settings WHERE key='data_root'", [], |r| r.get::<_, String>(0)).unwrap(), "\"\"");
        assert_eq!(conn.query_row("SELECT target_category_id FROM sync_sources WHERE name='QQ漫游旧源'", [], |r| r.get::<_, Option<i64>>(0)).unwrap(), Some(2));
        drop(conn);
        let reopened = crate::db::open(&path).unwrap();
        apply(&reopened).unwrap();
        assert_eq!(reopened.query_row("SELECT is_system FROM categories WHERE id=2", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        let members: Vec<i64> = reopened.prepare("SELECT sc.category_id FROM sticker_categories sc JOIN stickers s ON s.id=sc.sticker_id WHERE s.sha256='roaming-user-sticker'").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        assert_eq!(members, vec![2]);
        assert_eq!(reopened.query_row("SELECT target_category_id FROM sync_sources WHERE name='QQ漫游旧源'", [], |r| r.get::<_, Option<i64>>(0)).unwrap(), Some(2));

        // 解除保护后与普通分类完全一致：可编辑名称；删除时可选“取消分类”，表情保留在主库且来源解绑。
        let renamed = reopened
            .query_row("UPDATE categories SET name='我的旧漫游' WHERE id=2 RETURNING name", [], |r| r.get::<_, String>(0))
            .unwrap();
        assert_eq!(renamed, "我的旧漫游");
        let deleted = crate::db::queries::delete_category(&reopened, 2, crate::db::queries::DeleteCategoryMode::Uncategorize, None, 1000).unwrap();
        assert_eq!(deleted.affected_stickers, 1);
        assert!(category_rows(&reopened).is_empty(), "最后一个自定义分类也可删除，内置未分类不再存在");
        assert_eq!(reopened.query_row("SELECT COUNT(*) FROM sticker_categories", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(reopened.query_row("SELECT COUNT(*) FROM stickers WHERE sha256='roaming-user-sticker'", [], |r| r.get::<_, i64>(0)).unwrap(), 1, "表情保留在主库（无分类）");
        assert_eq!(reopened.query_row("SELECT target_category_id FROM sync_sources WHERE name='QQ漫游旧源'", [], |r| r.get::<_, Option<i64>>(0)).unwrap(), None);
        assert_no_foreign_key_violations(&reopened);
        drop(reopened);
        let final_open = crate::db::open(&path).unwrap();
        assert!(category_rows(&final_open).is_empty());
        assert_eq!(final_open.query_row("SELECT COUNT(*) FROM stickers", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    }

    #[test]
    fn v7_cleanup_keeps_populated_legacy_roaming_bucket_as_ordinary_category() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v5-recheck.db");
        let conn = crate::db::open(&path).unwrap();
        assert_eq!(version(&conn), SCHEMA_VERSION);
        assert_eq!(version(&conn), SCHEMA_VERSION);

        // 旧初始化逻辑若又写回空桶或遗留绑定，下一次启动仍会幂等清理。
        conn.execute("INSERT INTO categories(name,icon,sort_order,is_system,created_at) VALUES('QQ漫游表情包','cloud',1,1,123)", []).unwrap();
        let stale_id = conn.last_insert_rowid();
        conn.execute("INSERT INTO sync_sources(name,source_type,path,target_category_id) VALUES('旧同步源','qq_scan','D:/QQ/recheck',?1)", [stale_id]).unwrap();
        apply(&conn).unwrap();
        assert!(category_rows(&conn).is_empty(), "空旧桶被清理，也不再复活内置未分类");
        assert_eq!(conn.query_row("SELECT target_category_id FROM sync_sources WHERE name='旧同步源'", [], |r| r.get::<_, Option<i64>>(0)).unwrap(), None);
        assert_no_foreign_key_violations(&conn);

        // 有表情的旧桶只解除系统保护，不删表情，关联完整保留。
        conn.execute("INSERT INTO categories(name,icon,sort_order,is_system,created_at) VALUES('QQ漫游表情包','cloud',1,1,123)", []).unwrap();
        let populated_id = conn.last_insert_rowid();
        conn.execute("INSERT INTO stickers(sha256,file_path,format,created_at,updated_at) VALUES('v5-legacy-sticker','library/v5.png','png',42,42)", []).unwrap();
        let sticker_id = conn.last_insert_rowid();
        conn.execute("INSERT INTO sticker_categories(sticker_id,category_id,created_at) VALUES(?1,?2,42)", [sticker_id, populated_id]).unwrap();
        apply(&conn).unwrap();
        apply(&conn).unwrap();
        let row: (i64, i64, i64) = conn.query_row("SELECT id,is_system,(SELECT COUNT(*) FROM sticker_categories sc WHERE sc.category_id=categories.id) FROM categories WHERE id=?1", [populated_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(row, (populated_id, 0, 1));
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM stickers WHERE sha256='v5-legacy-sticker'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);

        // v7 不再有兜底桶：任何叫这个名字的分类都按普通分类处理，可正常删除。
        let deleted = crate::db::queries::delete_category(&conn, populated_id, crate::db::queries::DeleteCategoryMode::Uncategorize, None, 1000).unwrap();
        assert_eq!(deleted.affected_stickers, 1);
        assert!(category_rows(&conn).is_empty());
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM categories WHERE id=1", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM stickers WHERE sha256='v5-legacy-sticker'", [], |r| r.get::<_, i64>(0)).unwrap(), 1, "取消分类后表情仍在主库");
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM sticker_categories", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_no_foreign_key_violations(&conn);
    }

    #[test]
    fn v5_to_current_adds_covering_indexes_and_revision_triggers_without_touching_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v5-upgrade.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATION_V1).unwrap();
            conn.execute_batch("ALTER TABLE sync_logs ADD COLUMN source_name TEXT NOT NULL DEFAULT ''; ALTER TABLE sync_logs ADD COLUMN source_path TEXT NOT NULL DEFAULT ''; ALTER TABLE sync_sources ADD COLUMN target_category_id INTEGER REFERENCES categories(id) ON DELETE SET NULL; PRAGMA user_version = 5;").unwrap();
            conn.execute("INSERT INTO categories(name,icon,sort_order,created_at) VALUES('手工顺序','',77,42)", []).unwrap();
            conn.execute("INSERT INTO stickers(sha256,file_path,format,name,use_count,is_favorite,category_id,created_at,updated_at) VALUES('keep','library/keep.webp','webp','保留',8,1,2,42,42)", []).unwrap();
        }
        let conn = crate::db::open(&path).unwrap();
        assert_eq!(version(&conn), SCHEMA_VERSION);
        assert_eq!(category_rows(&conn), vec![(2, "手工顺序".into(), 77, 0)]);
        assert_eq!(conn.query_row("SELECT name FROM stickers WHERE sha256='keep'", [], |r| r.get::<_, String>(0)).unwrap(), "保留");
        let members: Vec<i64> = conn.prepare("SELECT sc.category_id FROM sticker_categories sc JOIN stickers s ON s.id=sc.sticker_id WHERE s.sha256='keep'").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        assert_eq!(members, vec![2]);
        let indexes: Vec<String> = conn.prepare("SELECT name FROM sqlite_master WHERE type='index' AND tbl_name='stickers'").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        for name in ["idx_stickers_page_all", "idx_stickers_page_frequent", "idx_stickers_page_recent", "idx_stickers_page_favorite", "idx_stickers_page_trashed"] {
            assert!(indexes.iter().any(|i| i == name), "missing {name}");
        }
        assert!(!indexes.iter().any(|i| i == "idx_stickers_page_category"), "单分类列上的旧索引应随重建移除");
        let join_indexes: Vec<String> = conn.prepare("SELECT name FROM sqlite_master WHERE type='index' AND tbl_name='sticker_categories'").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        assert!(join_indexes.iter().any(|i| i == "idx_sticker_categories_cat"));
        drop(conn);
        let conn = crate::db::open(&path).unwrap();
        apply(&conn).unwrap();
        apply(&conn).unwrap();
        let triggers: i64 = conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='trigger' AND name LIKE 'trg_librev_%'", [], |r| r.get(0)).unwrap();
        assert_eq!(triggers, 15, "v6 的 12 个版本触发器经重建后保留，并新增关联表 3 个");
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM stickers", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM sticker_categories", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
    }

    #[test]
    fn pool_tables_upgrade_idempotently_and_existing_v6_backfills_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v5-pool.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATION_V1).unwrap();
            conn.execute_batch("ALTER TABLE sync_logs ADD COLUMN source_name TEXT NOT NULL DEFAULT ''; ALTER TABLE sync_logs ADD COLUMN source_path TEXT NOT NULL DEFAULT ''; ALTER TABLE sync_sources ADD COLUMN target_category_id INTEGER REFERENCES categories(id) ON DELETE SET NULL; PRAGMA user_version = 5;").unwrap();
            conn.execute("INSERT INTO categories(name,icon,sort_order,created_at) VALUES('旧分类','',7,42)", []).unwrap();
            conn.execute("INSERT INTO stickers(sha256,file_path,format,name,use_count,is_favorite,category_id,created_at,updated_at) VALUES('keep-v5','library/keep.webp','webp','旧数据',3,1,2,42,42)", []).unwrap();
            conn.execute("INSERT INTO settings(key,value) VALUES('legacy_flag','\"yes\"')", []).unwrap();
        }
        let conn = crate::db::open(&path).unwrap();
        assert_eq!(version(&conn), SCHEMA_VERSION);
        let indexes: Vec<String> = conn.prepare("SELECT name FROM sqlite_master WHERE type='index' AND tbl_name='cache_pool_items'").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        for name in ["idx_pool_status_mtime", "idx_pool_status_bucket_mtime", "idx_pool_source_status", "idx_pool_promoted", "idx_pool_original_path_nocase"] {
            assert!(indexes.iter().any(|i| i == name), "missing pool index {name}");
        }
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM sync_ignored_hashes", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        // 旧数据完整保留；池表与主库互不混用。
        assert_eq!(conn.query_row("SELECT name, use_count, is_favorite FROM stickers WHERE sha256='keep-v5'", [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))).unwrap(), ("旧数据".into(), 3, 1));
        assert_eq!(conn.query_row("SELECT name, sort_order FROM categories WHERE id=2", [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).unwrap(), ("旧分类".into(), 7));
        let members: Vec<i64> = conn.prepare("SELECT sc.category_id FROM sticker_categories sc JOIN stickers s ON s.id=sc.sticker_id WHERE s.sha256='keep-v5'").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        assert_eq!(members, vec![2]);
        assert_eq!(conn.query_row("SELECT value FROM settings WHERE key='legacy_flag'", [], |r| r.get::<_, String>(0)).unwrap(), "\"yes\"");
        // 池表可写入且独立于 stickers。
        conn.execute("INSERT INTO cache_pool_items(source_id,bucket_kind,original_path,file_size,mtime_ms,format,status,last_seen_at,created_at) VALUES(NULL,'emoji_recv','C:\\QQ\\emoji-recv\\a.png',12,34,'png','ignored',1,1)", []).unwrap();
        conn.execute("INSERT INTO sync_ignored_hashes(sha256,reason,created_at) VALUES('abc','test',1)", []).unwrap();
        drop(conn);
        let conn = crate::db::open(&path).unwrap();
        apply(&conn).unwrap();
        apply(&conn).unwrap();
        assert_eq!(version(&conn), SCHEMA_VERSION);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM stickers", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(conn.query_row("SELECT status FROM cache_pool_items WHERE original_path LIKE '%a.png'", [], |r| r.get::<_, String>(0)).unwrap(), "ignored");
        assert_eq!(conn.query_row("SELECT reason FROM sync_ignored_hashes WHERE sha256='abc'", [], |r| r.get::<_, String>(0)).unwrap(), "test");
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM stickers WHERE sha256='keep-v5'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);

        // 已处于 user_version=6 但没有池表的旧 v6 库：再次打开须幂等补齐池表并升级到 v7。
        let old_v6 = dir.path().join("existing-v6.db");
        {
            let conn = Connection::open(&old_v6).unwrap();
            conn.execute_batch(MIGRATION_V1).unwrap();
            conn.execute_batch("ALTER TABLE sync_logs ADD COLUMN source_name TEXT NOT NULL DEFAULT ''; ALTER TABLE sync_logs ADD COLUMN source_path TEXT NOT NULL DEFAULT ''; ALTER TABLE sync_sources ADD COLUMN target_category_id INTEGER REFERENCES categories(id) ON DELETE SET NULL;").unwrap();
            conn.execute_batch(MIGRATION_V6).unwrap();
            conn.execute("INSERT INTO stickers(sha256,file_path,format,created_at,updated_at) VALUES('keep-v6','library/keep6.webp','webp',1,1)", []).unwrap();
            conn.pragma_update(None, "user_version", 6).unwrap();
        }
        let conn = crate::db::open(&old_v6).unwrap();
        assert_eq!(version(&conn), SCHEMA_VERSION);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='cache_pool_items'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='sync_ignored_hashes'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM stickers WHERE sha256='keep-v6'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM sticker_categories", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_no_foreign_key_violations(&conn);
    }

    /// 精确构造 v6 旧库（含完整用户数据），供 v7 无损升级验证。
    fn legacy_v6_rich(path: &std::path::Path) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn.execute_batch(MIGRATION_V1).unwrap();
        conn.execute_batch(MIGRATION_V2).unwrap();
        conn.execute_batch("ALTER TABLE sync_logs ADD COLUMN source_name TEXT NOT NULL DEFAULT ''; ALTER TABLE sync_logs ADD COLUMN source_path TEXT NOT NULL DEFAULT ''; ALTER TABLE sync_sources ADD COLUMN target_category_id INTEGER REFERENCES categories(id) ON DELETE SET NULL;").unwrap();
        conn.execute_batch(MIGRATION_V6).unwrap();
        conn.execute_batch(MIGRATION_V6_POOL).unwrap();
        // 历史分类：id=1 未分类（旧兜底）、id=2 QQ漫游表情包、id=3 QQ商城表情、id=4 QQ个人收藏
        conn.execute("INSERT INTO categories(id,name,icon,sort_order,is_system,created_at) VALUES(3,'QQ商城表情','star',5,0,100)", []).unwrap();
        conn.execute("INSERT INTO categories(id,name,icon,sort_order,is_system,created_at) VALUES(4,'QQ个人收藏','heart',6,0,100)", []).unwrap();
        let insert_sticker = |sha: &str, cat: Option<i64>, trashed: i64, fav: i64, name: &str, use_count: i64, src: &str, updated: i64| {
            conn.execute(
                "INSERT INTO stickers(sha256,dhash,file_path,thumb_path,orig_filename,format,is_animated,width,height,file_size,name,aliases,pinyin_full,pinyin_abbr,ocr_text,category_id,source_type,source_ref,use_count,is_pinned,is_favorite,is_trashed,last_used_at,created_at,updated_at) \
                 VALUES(?1,?2,?3,?4,?5,'gif',1,96,96,2048,?6,?7,'pinyin','py','ocr-text',?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
                params![sha, format!("dhash-{sha}"), format!("library/gif/{sha}.gif"), format!("thumbs/gif/{sha}.webp"), format!("{sha}.gif"), name, format!("{name}，别名"), cat, src, format!("C:/QQ/src/{sha}.gif"), use_count, if use_count > 3 { 1 } else { 0 }, fav, trashed, updated + 1, 1000 + updated, updated],
            ).unwrap();
            conn.last_insert_rowid()
        };
        // A: 旧未分类（显式 category_id=1），带标签、来源、使用次数、收藏
        let a = insert_sticker("a-legacy-inbox", Some(1), 0, 1, "旧无分类带标签", 12, "qq_scan", 500);
        // B: category_id IS NULL 的历史残留
        let _b = insert_sticker("b-null", None, 0, 0, "历史空归属", 0, "qq_scan", 501);
        // C: QQ商城表情
        let c = insert_sticker("c-mall", Some(3), 0, 0, "商城表情", 2, "qq_scan", 502);
        // D: QQ个人收藏分类（名字带心，但与收藏标记无关）
        let _d = insert_sticker("d-heart-category", Some(4), 0, 0, "收藏分类中的图", 0, "manual", 503);
        // E: 已进回收站的商城表情
        let _e = insert_sticker("e-trashed", Some(3), 1, 0, "回收站里的", 7, "qq_scan", 504);
        conn.execute("INSERT INTO tags(id,name,color) VALUES(1,'搞笑','#f00')", []).unwrap();
        conn.execute("INSERT INTO sticker_tags(sticker_id,tag_id) VALUES(?1,1)", [a]).unwrap();
        conn.execute("INSERT INTO sync_sources(id,name,source_type,path,target_category_id,last_scan_at) VALUES(1,'旧未分类源','qq_scan','C:/QQ/inbox',1,888)", []).unwrap();
        conn.execute("INSERT INTO sync_sources(id,name,source_type,path,target_category_id,last_scan_at) VALUES(2,'商城源','qq_scan','C:/QQ/mall',3,889)", []).unwrap();
        conn.execute("INSERT INTO sync_logs(source_id,status,scanned_count,imported_count,message,created_at,source_name,source_path) VALUES(1,'success',9,5,'历史日志',2000,'旧未分类源','C:/QQ/inbox')", []).unwrap();
        conn.execute("INSERT INTO settings(key,value) VALUES('legacy_marker','keep-me')", []).unwrap();
        conn.execute("INSERT INTO cache_pool_items(source_id,bucket_kind,original_path,file_size,mtime_ms,format,is_animated,width,height,thumb_rel_path,status,promoted_sticker_id,last_seen_at,created_at) VALUES(NULL,'emoji_mall','C:/QQ/mall/c.gif',2048,1,'gif',1,96,96,'', 'promoted',?1,1,1)", [c]).unwrap();
        conn.execute("INSERT INTO sync_ignored_hashes(sha256,reason,created_at) VALUES('ignored-sha','pool-ignore',1)", []).unwrap();
        conn.pragma_update(None, "user_version", 6).unwrap();
    }

    #[test]
    fn v6_to_v7_full_upgrade_is_lossless_and_keeps_all_legacy_data_accessible() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v6-rich.db");
        legacy_v6_rich(&path);
        let conn = crate::db::open(&path).unwrap();
        assert_eq!(version(&conn), SCHEMA_VERSION, "旧 v6 库升级到 v7");

        // 1) 结构：stickers 去掉单分类列，关联表上线，所有分类均不再是系统锁定分类。
        assert!(!columns(&conn, "stickers").iter().any(|c| c == "category_id"));
        assert_eq!(category_rows(&conn), vec![(3, "QQ商城表情".into(), 5, 0), (4, "QQ个人收藏".into(), 6, 0)], "内置未分类与空的旧漫游桶被移除，其余分类保持原 id/名称/排序且全部解除锁定");
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM categories WHERE is_system<>0", [], |r| r.get::<_, i64>(0)).unwrap(), 0);

        // 2) 表情：25 列中的每一列都原样保留（逐字段核对）。
        type Row = (i64, String, Option<String>, String, String, String, String, i64, i64, i64, i64, String, String, String, String, String, String, String, i64, i64, i64, i64, i64, i64, i64);
        let rows: Vec<Row> = conn.prepare("SELECT id,sha256,dhash,file_path,thumb_path,orig_filename,format,is_animated,width,height,file_size,name,aliases,pinyin_full,pinyin_abbr,ocr_text,source_type,source_ref,use_count,is_pinned,is_favorite,is_trashed,last_used_at,created_at,updated_at FROM stickers ORDER BY id").unwrap().query_map([], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?,r.get(9)?,r.get(10)?,r.get(11)?,r.get(12)?,r.get(13)?,r.get(14)?,r.get(15)?,r.get(16)?,r.get(17)?,r.get(18)?,r.get(19)?,r.get(20)?,r.get(21)?,r.get(22)?,r.get(23)?,r.get(24)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        assert_eq!(rows.len(), 5);
        let a = &rows[0];
        assert_eq!((a.0, a.1.as_str(), a.12.as_str(), a.15.as_str()), (1, "a-legacy-inbox", "旧无分类带标签，别名", "ocr-text"));
        assert_eq!((a.4.as_str(), a.5.as_str(), a.6.as_str(), a.7, a.8, a.9, a.10), ("thumbs/gif/a-legacy-inbox.webp", "a-legacy-inbox.gif", "gif", 1, 96, 96, 2048));
        assert_eq!((a.11.as_str(), a.13.as_str(), a.14.as_str(), a.16.as_str(), a.17.as_str()), ("旧无分类带标签", "pinyin", "py", "qq_scan", "C:/QQ/src/a-legacy-inbox.gif"));
        assert_eq!((a.18, a.19, a.20, a.21, a.22, a.23, a.24), (12, 1, 1, 0, 501, 1500, 500));
        assert_eq!(a.3, "library/gif/a-legacy-inbox.gif");
        assert_eq!(a.2.as_deref(), Some("dhash-a-legacy-inbox"));
        assert_eq!(rows[1].1, "b-null");
        assert_eq!(rows[2].1, "c-mall");
        assert_eq!(rows[3].1, "d-heart-category");
        assert_eq!((rows[4].1.as_str(), rows[4].20, rows[4].21, rows[4].18), ("e-trashed", 0, 1, 7));

        // 3) 归属：旧未分类/空归属变成“无分类”；其他分类（含回收站表情）归属原样。
        let members = |sha: &str| -> Vec<i64> { conn.prepare("SELECT sc.category_id FROM sticker_categories sc JOIN stickers s ON s.id=sc.sticker_id WHERE s.sha256=?1 ORDER BY sc.category_id").unwrap().query_map([sha], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap() };
        assert!(members("a-legacy-inbox").is_empty());
        assert!(members("b-null").is_empty());
        assert_eq!(members("c-mall"), vec![3]);
        assert_eq!(members("d-heart-category"), vec![4]);
        assert_eq!(members("e-trashed"), vec![3], "回收站表情的分类归属也完整保留");
        let uncategorized: i64 = conn.query_row("SELECT COUNT(*) FROM stickers s WHERE NOT EXISTS(SELECT 1 FROM sticker_categories sc WHERE sc.sticker_id=s.id)", [], |r| r.get(0)).unwrap();
        assert_eq!(uncategorized, 2);

        // 4) 标签、来源、日志、设置、忽略哈希全部保留。
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM sticker_tags st JOIN tags t ON t.id=st.tag_id WHERE st.sticker_id=1 AND t.name='搞笑'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        let sources: Vec<(i64, String, String, String, Option<i64>, i64)> = conn.prepare("SELECT id,name,source_type,path,target_category_id,last_scan_at FROM sync_sources ORDER BY id").unwrap().query_map([], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        assert_eq!(sources, vec![(1, "旧未分类源".into(), "qq_scan".into(), "C:/QQ/inbox".into(), None, 888), (2, "商城源".into(), "qq_scan".into(), "C:/QQ/mall".into(), Some(3), 889)], "指向被移除未分类的来源安全解绑，其他绑定保留");
        assert_eq!(conn.query_row("SELECT status,source_name,source_path,imported_count FROM sync_logs WHERE id=1", [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?))).unwrap(), ("success".into(), "旧未分类源".into(), "C:/QQ/inbox".into(), 5));
        assert_eq!(conn.query_row("SELECT value FROM settings WHERE key='legacy_marker'", [], |r| r.get::<_, String>(0)).unwrap(), "keep-me");
        assert_eq!(conn.query_row("SELECT reason FROM sync_ignored_hashes WHERE sha256='ignored-sha'", [], |r| r.get::<_, String>(0)).unwrap(), "pool-ignore");
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM cache_pool_items WHERE promoted_sticker_id=3 AND status='promoted'", [], |r| r.get::<_, i64>(0)).unwrap(), 1, "淘金池已收入记录继续指向原表情");
        assert_no_foreign_key_violations(&conn);

        // 5) 重建后的触发器/外键仍正常工作：改分类、删表情、写池表都不报错且版本推进。
        let rev0: i64 = conn.query_row("SELECT revision FROM library_revision WHERE id=1", [], |r| r.get(0)).unwrap();
        conn.execute("INSERT INTO sticker_categories(sticker_id,category_id,created_at) VALUES(1,4,1)", []).unwrap();
        let rev1: i64 = conn.query_row("SELECT revision FROM library_revision WHERE id=1", [], |r| r.get(0)).unwrap();
        assert!(rev1 > rev0);
        conn.execute("DELETE FROM stickers WHERE sha256='e-trashed'", []).unwrap();
        let orphans: i64 = conn.query_row("SELECT COUNT(*) FROM sticker_categories sc WHERE NOT EXISTS(SELECT 1 FROM stickers s WHERE s.id=sc.sticker_id)", [], |r| r.get(0)).unwrap();
        assert_eq!(orphans, 0, "删除表情级联清理关联行");
        assert_no_foreign_key_violations(&conn);

        // 6) 重复打开/迁移幂等：不重复建表、不重置未分类为有分类、不丢数据。
        drop(conn);
        let reopened = crate::db::open(&path).unwrap();
        apply(&reopened).unwrap();
        apply(&reopened).unwrap();
        assert_eq!(version(&reopened), SCHEMA_VERSION);
        assert_eq!(reopened.query_row("SELECT COUNT(*) FROM stickers", [], |r| r.get::<_, i64>(0)).unwrap(), 4);
        assert_eq!(reopened.query_row("SELECT COUNT(*) FROM sticker_categories", [], |r| r.get::<_, i64>(0)).unwrap(), 3);
        assert_eq!(reopened.query_row("SELECT COUNT(*) FROM categories", [], |r| r.get::<_, i64>(0)).unwrap(), 2);
        assert_eq!(category_rows(&reopened), vec![(3, "QQ商城表情".into(), 5, 0), (4, "QQ个人收藏".into(), 6, 0)]);
        assert_no_foreign_key_violations(&reopened);
    }

    #[test]
    fn v7_upgrade_keeps_renamed_inbox_as_ordinary_renamable_deletable_category() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v6-renamed-inbox.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATION_V1).unwrap();
            conn.execute_batch("ALTER TABLE sync_logs ADD COLUMN source_name TEXT NOT NULL DEFAULT ''; ALTER TABLE sync_logs ADD COLUMN source_path TEXT NOT NULL DEFAULT ''; ALTER TABLE sync_sources ADD COLUMN target_category_id INTEGER REFERENCES categories(id) ON DELETE SET NULL;").unwrap();
            conn.execute_batch(MIGRATION_V6).unwrap();
            conn.execute_batch(MIGRATION_V6_POOL).unwrap();
            // 用户曾把内置未分类改名为「我的收集」
            conn.execute("UPDATE categories SET name='我的收集' WHERE id=1", []).unwrap();
            conn.execute("INSERT INTO stickers(sha256,file_path,format,category_id,created_at,updated_at) VALUES('in-renamed','library/r.png','png',1,42,42)", []).unwrap();
            conn.execute("INSERT INTO stickers(sha256,file_path,format,category_id,created_at,updated_at) VALUES('null-cat','library/n.png','png',NULL,42,42)", []).unwrap();
            conn.execute("INSERT INTO sync_sources(id,name,source_type,path,target_category_id) VALUES(1,'绑定到改名分类','qq_scan','C:/QQ/x',1)", []).unwrap();
            conn.pragma_update(None, "user_version", 6).unwrap();
        }
        let conn = crate::db::open(&path).unwrap();
        assert_eq!(version(&conn), SCHEMA_VERSION);
        assert_eq!(category_rows(&conn), vec![(1, "我的收集".into(), 0, 0)], "用户主动命名的分类保留为普通分类并解除系统标记");
        assert_eq!(conn.query_row("SELECT target_category_id FROM sync_sources WHERE id=1", [], |r| r.get::<_, Option<i64>>(0)).unwrap(), Some(1), "它不是内置未分类，绑定不应被清空");
        let members = |sha: &str| -> Vec<i64> { conn.prepare("SELECT sc.category_id FROM sticker_categories sc JOIN stickers s ON s.id=sc.sticker_id WHERE s.sha256=?1").unwrap().query_map([sha], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap() };
        assert_eq!(members("in-renamed"), vec![1]);
        assert!(members("null-cat").is_empty(), "旧 NULL 兜底表情进入无分类");
        // 可重命名
        conn.execute("UPDATE categories SET name='新的名字' WHERE id=1", []).unwrap();
        // 可删除（最后一个自定义分类也允许）
        let res = crate::db::queries::delete_category(&conn, 1, crate::db::queries::DeleteCategoryMode::Uncategorize, None, 999).unwrap();
        assert_eq!(res.affected_stickers, 1);
        assert!(category_rows(&conn).is_empty());
        assert_eq!(conn.query_row("SELECT target_category_id FROM sync_sources WHERE id=1", [], |r| r.get::<_, Option<i64>>(0)).unwrap(), None);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM stickers", [], |r| r.get::<_, i64>(0)).unwrap(), 2, "分类删除后表情全部保留");
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM sticker_categories", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_no_foreign_key_violations(&conn);
    }

    #[test]
    fn v8_backfills_legacy_tag_order_once_and_never_resets_user_order_on_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v6-tags.db");
        legacy_v6_rich(&path);
        let before: Vec<(i64, String, String)> = {
            let conn = Connection::open(&path).unwrap();
            assert!(!columns(&conn, "tags").iter().any(|c| c == "sort_order"), "旧库没有标签排序列");
            conn.execute("INSERT INTO tags(id, name, color) VALUES(2, 'Banana', '#222222')", []).unwrap();
            conn.execute("INSERT INTO tags(id, name, color) VALUES(3, 'apple', '#333333')", []).unwrap();
            conn.execute("INSERT INTO tags(id, name, color) VALUES(4, 'working', '#444444')", []).unwrap();
            let ordered = conn.prepare("SELECT id,name,color FROM tags ORDER BY name COLLATE NOCASE ASC, id ASC").unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap();
            ordered
        };
        assert_eq!(before.iter().map(|t| t.0).collect::<Vec<_>>(), vec![3, 2, 4, 1], "旧版列表按名称（ASCII 不区分大小写，apple < Banana < working < 搞笑）再按 id");
        let conn = crate::db::open(&path).unwrap();
        assert_eq!(version(&conn), SCHEMA_VERSION);
        let rows = |c: &Connection| -> Vec<(i64, String, String, i64)> {
            c.prepare("SELECT id,name,color,sort_order FROM tags ORDER BY sort_order ASC, id ASC").unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap()
        };
        let migrated = rows(&conn);
        assert_eq!(migrated.iter().map(|t| (t.0, t.1.clone(), t.2.clone())).collect::<Vec<_>>(), before, "升级不得改名、改色或丢失标签");
        assert_eq!(migrated.iter().map(|t| t.3).collect::<Vec<_>>(), vec![0, 1, 2, 3]);
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM sticker_tags st JOIN stickers s ON s.id=st.sticker_id WHERE s.sha256='a-legacy-inbox' AND st.tag_id=1", [], |r| r.get::<_, i64>(0)).unwrap(), 1, "历史表情与标签的关联完整保留");
        // 模拟用户把 working 拖到首位；再次打开/迁移必须保留该顺序而不是重新按名称回填。
        conn.execute("UPDATE tags SET sort_order=0 WHERE id=4", []).unwrap();
        conn.execute("UPDATE tags SET sort_order=1 WHERE id=3", []).unwrap();
        conn.execute("UPDATE tags SET sort_order=2 WHERE id=1", []).unwrap();
        conn.execute("UPDATE tags SET sort_order=3 WHERE id=2", []).unwrap();
        drop(conn);
        let reopened = crate::db::open(&path).unwrap();
        apply(&reopened).unwrap();
        assert_eq!(rows(&reopened).iter().map(|t| t.0).collect::<Vec<_>>(), vec![4, 3, 1, 2]);
        assert_eq!(rows(&reopened).iter().map(|t| t.3).collect::<Vec<_>>(), vec![0, 1, 2, 3]);
        assert_no_foreign_key_violations(&reopened);
    }

}
