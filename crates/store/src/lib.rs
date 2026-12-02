//! SQLite store. Writes ONLY to the DB file in the app-data dir (CLAUDE.md rule 2).

mod content;
mod dirs;
mod embeddings;
mod files;
mod hashes;
mod migrations;
mod related;
mod scans;
mod search;
mod stats;
mod tags;

pub use content::{ContentRunRow, ContentStateRow, ContentStats, ContentStatus, ContentTask};
pub use dirs::DirRow;
pub use embeddings::EmbeddingStats;
pub use files::{FileRow, UpsertOutcome};
pub use hashes::{ExactGroup, HashTask};
pub use related::{CoModified, VersionFamily};
pub use scans::{ScanCounts, ScanErrorRow, ScanKind, ScanRow, ScanStatus};
pub use search::{DupeGroup, DupeSummary, Page, SearchQuery, SortKey};
pub use stats::{CategoryRow, CategoryStat, Stats};
pub use tags::{TagRow, TaggedPath, valid_tag_name};

use rusqlite::Connection;
use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, StoreError>;

pub struct Store {
    conn: Connection,
}

impl Store {
    /// Open (or create) the DB file. The caller guarantees `path` is inside the app-data dir.
    pub fn open(path: &Path) -> Result<Store> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Store> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Store> {
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;",
        )?;
        let mut store = Store { conn };
        migrations::run(&mut store.conn)?;
        store.backfill_derived()?;
        Ok(store)
    }
}

pub(crate) fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
