//! Content-indexing bookkeeping (the text itself lives in the tantivy index).

use crate::{Result, Store, now};
use rusqlite::types::Value;
use rusqlite::{OptionalExtension, params, params_from_iter};

/// A local file whose content needs (re)indexing.
#[derive(Debug, Clone)]
pub struct ContentTask {
    pub file_id: i64,
    pub path: String,
    pub ext: String,
    pub size: u64,
    pub modified: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentStatus {
    Indexed,
    Empty,
    Failed,
}

impl ContentStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ContentStatus::Indexed => "indexed",
            ContentStatus::Empty => "empty",
            ContentStatus::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ContentStateRow {
    pub status: String,
    pub error: Option<String>,
    pub chars: u64,
    pub indexed_at: i64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ContentStats {
    pub indexed: u64,
    pub empty: u64,
    pub failed: u64,
    /// Local, supported files not (yet) indexed in their current version.
    pub pending: u64,
}

#[derive(Debug, Clone, Default)]
pub struct ContentRunRow {
    pub id: i64,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub status: String,
    pub indexed: u64,
    pub failed: u64,
    pub removed: u64,
    pub hashed: u64,
    pub embedded: u64,
    pub message: Option<String>,
}

fn ext_filter(exts: &[&str]) -> (String, Vec<Value>) {
    let ph = vec!["?"; exts.len()].join(",");
    (
        format!("f.ext IN ({ph})"),
        exts.iter().map(|e| Value::Text((*e).to_string())).collect(),
    )
}

fn todo_where(ext_sql: &str) -> String {
    format!(
        "f.is_dataless = 0 AND f.size <= ? AND {ext_sql} AND NOT ({}) AND (
          c.file_id IS NULL OR c.path <> f.path OR c.size <> f.size
          OR c.modified IS NOT f.modified)",
        oe_core::ignore::content_excluded_sql("f.path")
    )
}

impl Store {
    /// Local (non-dataless) files with a supported extension whose current version has not
    /// been indexed. Paged by `file_id > after`.
    pub fn content_todo(
        &self,
        exts: &[&str],
        max_size: u64,
        after: i64,
        limit: u32,
    ) -> Result<Vec<ContentTask>> {
        let (ext_sql, mut params) = ext_filter(exts);
        let sql = format!(
            "SELECT f.id, f.path, f.ext, f.size, f.modified FROM files f
             LEFT JOIN content_state c ON c.file_id = f.id
             WHERE {} AND f.id > ? ORDER BY f.id LIMIT ?",
            todo_where(&ext_sql)
        );
        let mut all = vec![Value::Integer(max_size as i64)];
        all.append(&mut params);
        all.push(Value::Integer(after));
        all.push(Value::Integer(i64::from(limit)));
        let mut st = self.conn.prepare(&sql)?;
        let rows = st
            .query_map(params_from_iter(all.iter()), |r| {
                Ok(ContentTask {
                    file_id: r.get(0)?,
                    path: r.get(1)?,
                    ext: r.get(2)?,
                    size: r.get(3)?,
                    modified: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn content_pending(&self, exts: &[&str], max_size: u64) -> Result<u64> {
        let (ext_sql, mut params) = ext_filter(exts);
        let sql = format!(
            "SELECT count(*) FROM files f LEFT JOIN content_state c ON c.file_id = f.id
             WHERE {}",
            todo_where(&ext_sql)
        );
        let mut all = vec![Value::Integer(max_size as i64)];
        all.append(&mut params);
        Ok(self
            .conn
            .query_row(&sql, params_from_iter(all.iter()), |r| r.get(0))?)
    }

    pub fn set_content_state(
        &mut self,
        task: &ContentTask,
        status: ContentStatus,
        error: Option<&str>,
        chars: u64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO content_state(file_id, path, size, modified, status, error, chars, indexed_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(file_id) DO UPDATE SET path=excluded.path, size=excluded.size,
               modified=excluded.modified, status=excluded.status, error=excluded.error,
               chars=excluded.chars, indexed_at=excluded.indexed_at",
            params![
                task.file_id,
                task.path,
                task.size,
                task.modified,
                status.as_str(),
                error,
                chars,
                now()
            ],
        )?;
        Ok(())
    }

    /// `content_state` rows whose file is gone (or whose rowid now belongs to another path),
    /// or whose path is now content-excluded. Their tantivy documents must be deleted.
    /// Files that merely became cloud-only keep their indexed content.
    pub fn content_orphans(&self) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT c.file_id FROM content_state c LEFT JOIN files f ON f.id = c.file_id
             WHERE f.id IS NULL OR f.path <> c.path OR {}",
            oe_core::ignore::content_excluded_sql("c.path")
        ))?;
        let rows = st
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn delete_content_state(&mut self, ids: &[i64]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut st = tx.prepare_cached("DELETE FROM content_state WHERE file_id = ?1")?;
            for id in ids {
                st.execute([id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn content_state(&self, file_id: i64) -> Result<Option<ContentStateRow>> {
        Ok(self
            .conn
            .query_row(
                "SELECT status, error, chars, indexed_at FROM content_state WHERE file_id = ?1",
                [file_id],
                |r| {
                    Ok(ContentStateRow {
                        status: r.get(0)?,
                        error: r.get(1)?,
                        chars: r.get(2)?,
                        indexed_at: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn content_stats(&self, exts: &[&str], max_size: u64) -> Result<ContentStats> {
        let mut s = ContentStats {
            pending: self.content_pending(exts, max_size)?,
            ..Default::default()
        };
        let mut st = self
            .conn
            .prepare("SELECT status, count(*) FROM content_state GROUP BY status")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let n: u64 = r.get(1)?;
            match r.get::<_, String>(0)?.as_str() {
                "indexed" => s.indexed = n,
                "empty" => s.empty = n,
                "failed" => s.failed = n,
                _ => {}
            }
        }
        Ok(s)
    }

    /// Recent failures, for the Scan page.
    pub fn content_failures(&self, limit: u32) -> Result<Vec<(String, String)>> {
        let mut st = self.conn.prepare(
            "SELECT path, coalesce(error, '') FROM content_state WHERE status = 'failed'
             ORDER BY indexed_at DESC LIMIT ?1",
        )?;
        let rows = st
            .query_map([limit], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    // ---- job history ----

    pub fn begin_content_run(&mut self) -> Result<i64> {
        self.conn.execute(
            "UPDATE content_runs SET status='failed', message='interrupted', finished_at=?1
             WHERE status='running'",
            [now()],
        )?;
        self.conn.execute(
            "INSERT INTO content_runs(started_at, status) VALUES (?1, 'running')",
            [now()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn finish_content_run(&mut self, r: &ContentRunRow) -> Result<()> {
        self.conn.execute(
            "UPDATE content_runs SET finished_at=?2, status=?3, indexed=?4, failed=?5, removed=?6,
             hashed=?7, message=?8 WHERE id=?1",
            params![
                r.id,
                now(),
                r.status,
                r.indexed,
                r.failed,
                r.removed,
                r.hashed,
                r.message
            ],
        )?;
        Ok(())
    }

    pub fn content_runs(&self, limit: u32) -> Result<Vec<ContentRunRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, started_at, finished_at, status, indexed, failed, removed, hashed, message,
                    embedded
             FROM content_runs ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = st
            .query_map([limit], |r| {
                Ok(ContentRunRow {
                    id: r.get(0)?,
                    started_at: r.get(1)?,
                    finished_at: r.get(2)?,
                    status: r.get(3)?,
                    indexed: r.get(4)?,
                    failed: r.get(5)?,
                    removed: r.get(6)?,
                    hashed: r.get(7)?,
                    message: r.get(8)?,
                    embedded: r.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ScanKind, files::tests::rec};
    use oe_core::FileRecord;

    fn dataless(path: &str) -> FileRecord {
        let mut r = rec(path, 10, 1);
        r.is_dataless = true;
        r
    }

    #[test]
    fn todo_tracks_versions_and_orphans() {
        let mut s = Store::open_in_memory().unwrap();
        let s1 = s.begin_scan(ScanKind::Full).unwrap();
        s.upsert_batch(
            s1,
            &[
                rec("a.txt", 10, 1),
                rec("b.pdf", 10, 1),
                rec("c.jpg", 10, 1),
                rec("big.txt", 1000, 1),
                rec("app/node_modules/pkg/readme.txt", 10, 1),
                dataless("cloud.txt"),
            ],
        )
        .unwrap();
        let exts = ["txt", "pdf"];
        let todo = s.content_todo(&exts, 100, 0, 10).unwrap();
        let names: Vec<_> = todo.iter().map(|t| t.path.as_str()).collect();
        assert_eq!(names, ["a.txt", "b.pdf"]);
        assert_eq!(s.content_pending(&exts, 100).unwrap(), 2);

        for t in &todo {
            s.set_content_state(t, ContentStatus::Indexed, None, 5)
                .unwrap();
        }
        assert!(s.content_todo(&exts, 100, 0, 10).unwrap().is_empty());

        // a.txt changes -> todo again; b.pdf vanishes -> orphan.
        let s2 = s.begin_scan(ScanKind::Incremental).unwrap();
        s.upsert_batch(s2, &[rec("a.txt", 11, 2), rec("c.jpg", 10, 1)])
            .unwrap();
        s.remove_unseen(s2).unwrap();
        let todo = s.content_todo(&exts, 100, 0, 10).unwrap();
        assert_eq!(todo.len(), 1);
        assert_eq!(todo[0].path, "a.txt");
        let orphans = s.content_orphans().unwrap();
        assert_eq!(orphans.len(), 1);
        s.delete_content_state(&orphans).unwrap();
        assert!(s.content_orphans().unwrap().is_empty());
        let st = s.content_stats(&exts, 100).unwrap();
        assert_eq!((st.indexed, st.pending), (1, 1));
    }
}
