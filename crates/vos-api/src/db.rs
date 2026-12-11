//! Database: sqlite-vec registration, connection options, migrations.

use std::collections::HashSet;
use std::path::Path;
use std::str::FromStr;
use std::sync::Once;
use std::time::Duration;

use sqlx::SqlitePool;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use vos_core::{Error, Result};

/// Reversible migrations from `migrations/` (`*.up.sql` / `*.down.sql`).
pub static MIGRATOR: Migrator = sqlx::migrate!("../../migrations");

static REGISTER_VEC: Once = Once::new();

/// Register sqlite-vec as an auto-extension so every new SQLite connection gets `vec0`.
pub fn register_sqlite_vec() {
    REGISTER_VEC.call_once(|| {
        type EntryPoint = unsafe extern "C" fn(
            *mut libsqlite3_sys::sqlite3,
            *mut *mut std::os::raw::c_char,
            *const libsqlite3_sys::sqlite3_api_routines,
        ) -> std::os::raw::c_int;
        // SAFETY: sqlite3_vec_init is the extension entry point compiled with SQLITE_CORE; the
        // crate declares it without parameters, the real C signature is `EntryPoint`.
        unsafe {
            let entry: EntryPoint = std::mem::transmute(sqlite_vec::sqlite3_vec_init as *const ());
            libsqlite3_sys::sqlite3_auto_extension(Some(entry));
        }
    });
}

/// Open (creating if needed) the database at `path`. Does not migrate.
pub async fn connect(path: &Path) -> Result<SqlitePool> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        tokio::fs::create_dir_all(parent).await?;
    }
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(10));
    pool(options, 8).await
}

/// Private, migrated in-memory database (single connection), for tests.
pub async fn connect_in_memory() -> Result<SqlitePool> {
    let pool = pool(SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true), 1).await?;
    migrate(&pool).await?;
    Ok(pool)
}

async fn pool(options: SqliteConnectOptions, max_connections: u32) -> Result<SqlitePool> {
    register_sqlite_vec();
    Ok(SqlitePoolOptions::new()
        .max_connections(max_connections)
        // an in-memory database lives only as long as its connection
        .idle_timeout(None)
        .max_lifetime(None)
        .connect_with(options)
        .await?)
}

/// Apply pending migrations.
pub async fn migrate(pool: &SqlitePool) -> Result<()> {
    Ok(MIGRATOR.run(pool).await?)
}

/// Revert the most recently applied migration. Returns its version, or `None` if none is applied.
pub async fn revert_last(pool: &SqlitePool) -> Result<Option<i64>> {
    let mut applied: Vec<i64> = applied_versions(pool).await?.into_iter().collect();
    applied.sort_unstable();
    let Some(last) = applied.pop() else { return Ok(None) };
    MIGRATOR.undo(pool, applied.last().copied().unwrap_or(0)).await?;
    Ok(Some(last))
}

/// Fail unless every migration has been applied (the server and admin commands do not migrate implicitly).
pub async fn ensure_migrated(pool: &SqlitePool) -> Result<()> {
    let applied = applied_versions(pool).await?;
    let pending = MIGRATOR.iter().any(|m| !m.migration_type.is_down_migration() && !applied.contains(&m.version));
    if pending {
        return Err(Error::Validation(
            "the database schema is missing or out of date: run `vector-obsidian-server migrate`".into(),
        ));
    }
    Ok(())
}

async fn applied_versions(pool: &SqlitePool) -> Result<HashSet<i64>> {
    let table: Option<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'")
            .fetch_optional(pool)
            .await?;
    if table.is_none() {
        return Ok(HashSet::new());
    }
    Ok(sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success = 1").fetch_all(pool).await?.into_iter().collect())
}

/// Database size in bytes.
pub async fn size_bytes(pool: &SqlitePool) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()")
        .fetch_one(pool)
        .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn migrate_check_and_revert() {
        let dir = tempfile::tempdir().unwrap();
        let pool = connect(&dir.path().join("kb.db")).await.unwrap();
        assert!(ensure_migrated(&pool).await.is_err());
        migrate(&pool).await.unwrap();
        ensure_migrated(&pool).await.unwrap();
        assert_eq!(revert_last(&pool).await.unwrap(), Some(1));
        assert!(ensure_migrated(&pool).await.is_err());
        let tables: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('chunks', 'tasks')")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(tables, 0);
        migrate(&pool).await.unwrap();
        ensure_migrated(&pool).await.unwrap();
    }
}
