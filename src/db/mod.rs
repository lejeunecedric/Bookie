//! SQLite store: pool setup (WAL, busy_timeout, foreign_keys) + embedded
//! self-migration (SaussuNet `store/mod.rs` excerpt ported to sqlx 0.9).

use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};
use thiserror::Error;

pub mod models;

#[derive(Debug, Error)]
pub enum DbError {
    #[error("database error: {0}")]
    Sqlx(#[from] sqlx::Error),
    #[error("migration failed: {0}")]
    Migrate(String),
    #[error("io error ({context}): {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },
}

pub type Result<T> = std::result::Result<T, DbError>;

/// Owns the SQLite pool. All SQL in the app runs through `pool()`.
/// Shared handle to the SQLite pool (cheap to clone — `SqlitePool` is an
/// `Arc` inside; clones share the same database, which the acceptance suite
/// relies on when building routers over one store).
#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

impl Store {
    /// Open (creating if needed) a file DB with WAL + busy_timeout + FKs, then
    /// run the embedded migrations. Migration failure is a boot-abort error.
    pub async fn connect(db_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| DbError::Io {
                context: format!("creating db directory {}", parent.display()),
                source: e,
            })?;
        }
        let opts =
            SqliteConnectOptions::from_str(&format!("sqlite://{}?mode=rwc", db_path.display()))?
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                // SQLite serializes writers; busy_timeout makes a contended writer
                // wait briefly instead of erroring SQLITE_BUSY at the visitor.
                .busy_timeout(Duration::from_secs(5))
                // Load-bearing: FKs declared in migrations are dead without this
                // per-connection pragma (SaussuNet store/mod.rs note).
                .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(opts)
            .await?;
        run_migrations(&pool).await?;
        Ok(Self { pool })
    }

    /// In-memory test store. WAL is omitted (memory DBs cannot use it) and the
    /// pool is pinned to ONE connection so every checkout sees the same
    /// private in-memory DB regardless of sqlx shared-cache parsing (0.8 or
    /// 0.9 — version-proof per the SaussuNet W-5 review note).
    pub async fn connect_memory() -> Result<Self> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await?;
        run_migrations(&pool).await?;
        Ok(Self { pool })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }
}

/// `sqlx::migrate!` embeds ./migrations at compile time (single crate →
/// root-relative path). The walking-skeleton test asserts every v1 table
/// exists so a wrong path can never silently embed nothing.
async fn run_migrations(pool: &SqlitePool) -> Result<()> {
    sqlx::migrate!("./migrations")
        .run(pool)
        .await
        // MigrateError's exact shape changed across sqlx versions (port note
        // #1); stringifying keeps this conversion version-proof.
        .map_err(|e| DbError::Migrate(e.to_string()))
}
