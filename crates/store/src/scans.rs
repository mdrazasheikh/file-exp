use crate::{Result, Store, now};
use rusqlite::{OptionalExtension, params};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanKind {
    Full,
    Incremental,
    /// Only some folders (triggered by the file watcher).
    Partial,
}

impl ScanKind {
    fn as_str(self) -> &'static str {
        match self {
            ScanKind::Full => "full",
            ScanKind::Incremental => "incremental",
            ScanKind::Partial => "partial",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanStatus {
    Running,
    Ok,
    Failed,
}

impl ScanStatus {
    fn as_str(self) -> &'static str {
        match self {
            ScanStatus::Running => "running",
            ScanStatus::Ok => "ok",
            ScanStatus::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanCounts {
    pub seen: u64,
    pub added: u64,
    pub updated: u64,
    pub removed: u64,
    pub errors: u64,
}

#[derive(Debug, Clone)]
pub struct ScanRow {
    pub id: i64,
    pub kind: String,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub status: String,
    pub counts: ScanCounts,
    pub message: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ScanErrorRow {
    pub path: String,
    pub error: String,
}

const SCAN_COLS: &str =
    "id, kind, started_at, finished_at, status, seen, added, updated, removed, errors, message";

fn scan_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ScanRow> {
    Ok(ScanRow {
        id: r.get(0)?,
        kind: r.get(1)?,
        started_at: r.get(2)?,
        finished_at: r.get(3)?,
        status: r.get(4)?,
        counts: ScanCounts {
            seen: r.get(5)?,
            added: r.get(6)?,
            updated: r.get(7)?,
            removed: r.get(8)?,
            errors: r.get(9)?,
        },
        message: r.get(10)?,
    })
}

impl Store {
    /// Start a scan. Any scan left `running` by a crashed process is marked failed first.
    pub fn begin_scan(&mut self, kind: ScanKind) -> Result<i64> {
        self.conn.execute(
            "UPDATE scans SET status='failed', message='interrupted', finished_at=?1
             WHERE status='running'",
            [now()],
        )?;
        self.conn.execute(
            "INSERT INTO scans(kind, started_at, status) VALUES (?1, ?2, 'running')",
            params![kind.as_str(), now()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_scan_progress(&mut self, id: i64, c: ScanCounts) -> Result<()> {
        self.conn.execute(
            "UPDATE scans SET seen=?2, added=?3, updated=?4, removed=?5, errors=?6 WHERE id=?1",
            params![id, c.seen, c.added, c.updated, c.removed, c.errors],
        )?;
        Ok(())
    }

    pub fn finish_scan(
        &mut self,
        id: i64,
        status: ScanStatus,
        c: ScanCounts,
        message: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE scans SET status=?2, finished_at=?3, seen=?4, added=?5, updated=?6,
             removed=?7, errors=?8, message=?9 WHERE id=?1",
            params![
                id,
                status.as_str(),
                now(),
                c.seen,
                c.added,
                c.updated,
                c.removed,
                c.errors,
                message
            ],
        )?;
        Ok(())
    }

    pub fn record_scan_errors(&mut self, id: i64, errors: &[(String, String)]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut st = tx.prepare_cached(
                "INSERT INTO scan_errors(scan_id, path, error) VALUES (?1,?2,?3)",
            )?;
            for (path, err) in errors {
                st.execute(params![id, path, err])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn scan(&self, id: i64) -> Result<Option<ScanRow>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {SCAN_COLS} FROM scans WHERE id=?1"),
                [id],
                scan_row,
            )
            .optional()?)
    }

    pub fn scans(&self, limit: u32) -> Result<Vec<ScanRow>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {SCAN_COLS} FROM scans ORDER BY id DESC LIMIT ?1"
        ))?;
        let rows = st
            .query_map([limit], scan_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Most recent scan that finished successfully.
    pub fn last_ok_scan(&self) -> Result<Option<ScanRow>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {SCAN_COLS} FROM scans WHERE status='ok' ORDER BY id DESC LIMIT 1"
                ),
                [],
                scan_row,
            )
            .optional()?)
    }

    pub fn scan_errors(&self, id: i64, limit: u32) -> Result<Vec<ScanErrorRow>> {
        let mut st = self
            .conn
            .prepare("SELECT path, error FROM scan_errors WHERE scan_id=?1 LIMIT ?2")?;
        let rows = st
            .query_map(params![id, limit], |r| {
                Ok(ScanErrorRow {
                    path: r.get(0)?,
                    error: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }
}
