//! Content hashes for exact-duplicate detection (size → partial → full blake3).

use crate::files::{FILE_COLS, FileRow, file_row};
use crate::search::DupeSummary;
use crate::{Result, Store, now};
use rusqlite::{OptionalExtension, params};

/// A local file that needs hashing.
#[derive(Debug, Clone)]
pub struct HashTask {
    pub file_id: i64,
    pub path: String,
    pub size: u64,
    pub modified: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct ExactGroup {
    pub hash: Vec<u8>,
    pub size: u64,
    pub files: Vec<FileRow>,
}

fn task(r: &rusqlite::Row<'_>) -> rusqlite::Result<HashTask> {
    Ok(HashTask {
        file_id: r.get(0)?,
        path: r.get(1)?,
        size: r.get(2)?,
        modified: r.get(3)?,
    })
}

/// A `hashes` row is current if it matches the file's size and mtime.
const CURRENT: &str = "h.size = f.size AND h.modified IS f.modified";

impl Store {
    /// Local files that share their size with at least one other local file and have no
    /// current partial hash.
    pub fn partial_hash_todo(&self, limit: u32) -> Result<Vec<HashTask>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT f.id, f.path, f.size, f.modified FROM files f
             LEFT JOIN hashes h ON h.file_id = f.id
             WHERE f.is_dataless = 0 AND f.size > 0
               AND f.size IN (SELECT size FROM files WHERE is_dataless = 0 AND size > 0
                              GROUP BY size HAVING count(*) > 1)
               AND (h.file_id IS NULL OR NOT ({CURRENT}))
             ORDER BY f.size DESC, f.id LIMIT ?1"
        ))?;
        let rows = st
            .query_map([limit], task)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Files whose (size, partial) matches another file's and that lack a full hash.
    pub fn full_hash_todo(&self, limit: u32) -> Result<Vec<HashTask>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT f.id, f.path, f.size, f.modified FROM hashes h
             JOIN files f ON f.id = h.file_id
             WHERE f.is_dataless = 0 AND {CURRENT} AND h.full IS NULL
               AND (h.size, h.partial) IN (
                 SELECT h2.size, h2.partial FROM hashes h2 JOIN files f2 ON f2.id = h2.file_id
                 WHERE h2.size = f2.size AND h2.modified IS f2.modified
                 GROUP BY h2.size, h2.partial HAVING count(*) > 1)
             ORDER BY f.size DESC, f.id LIMIT ?1"
        ))?;
        let rows = st
            .query_map([limit], task)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Store a partial hash; `full` is set when the partial already covered the whole file.
    pub fn set_partial_hash(
        &mut self,
        t: &HashTask,
        partial: &[u8],
        full: Option<&[u8]>,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO hashes(file_id, size, modified, partial, full, hashed_at)
             VALUES (?1,?2,?3,?4,?5,?6)
             ON CONFLICT(file_id) DO UPDATE SET size=excluded.size, modified=excluded.modified,
               partial=excluded.partial, full=excluded.full, hashed_at=excluded.hashed_at",
            params![t.file_id, t.size, t.modified, partial, full, now()],
        )?;
        Ok(())
    }

    pub fn set_full_hash(&mut self, t: &HashTask, full: &[u8]) -> Result<()> {
        self.conn.execute(
            "UPDATE hashes SET full = ?2, hashed_at = ?3
             WHERE file_id = ?1 AND size = ?4 AND modified IS ?5",
            params![t.file_id, full, now(), t.size, t.modified],
        )?;
        Ok(())
    }

    /// Current full hash of a file, if known.
    pub fn full_hash(&self, file_id: i64) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT h.full FROM hashes h JOIN files f ON f.id = h.file_id
                     WHERE h.file_id = ?1 AND {CURRENT}"
                ),
                [file_id],
                |r| r.get::<_, Option<Vec<u8>>>(0),
            )
            .optional()?
            .flatten())
    }

    const EXACT_GROUPS: &str = "SELECT h.full, h.size, count(*) AS n FROM hashes h
         JOIN files f ON f.id = h.file_id
         WHERE h.full IS NOT NULL AND h.size = f.size AND h.modified IS f.modified
         GROUP BY h.full HAVING n > 1";

    pub fn exact_dupe_summary(&self) -> Result<DupeSummary> {
        Ok(self.conn.query_row(
            &format!(
                "SELECT count(*), coalesce(sum(n),0), coalesce(sum(size * (n - 1)),0)
                 FROM ({})",
                Self::EXACT_GROUPS
            ),
            [],
            |r| {
                Ok(DupeSummary {
                    groups: r.get(0)?,
                    files: r.get(1)?,
                    redundant_bytes: r.get(2)?,
                })
            },
        )?)
    }

    /// Verified duplicates (identical full blake3). Largest waste first.
    pub fn exact_dupe_groups(&self, page: u32, per_page: u32) -> Result<Vec<ExactGroup>> {
        let per_page = per_page.clamp(1, 200);
        let offset = u64::from(page.max(1) - 1) * u64::from(per_page);
        let mut st = self.conn.prepare(&format!(
            "{} ORDER BY h.size * (n - 1) DESC, h.full LIMIT ?1 OFFSET ?2",
            Self::EXACT_GROUPS
        ))?;
        let keys: Vec<(Vec<u8>, u64)> = st
            .query_map(params![per_page, offset], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let cols = FILE_COLS
            .split(", ")
            .map(|c| format!("f.{}", c.trim()))
            .collect::<Vec<_>>()
            .join(", ");
        let mut members = self.conn.prepare(&format!(
            "SELECT {cols} FROM hashes h JOIN files f ON f.id = h.file_id
             WHERE h.full = ?1 AND h.size = f.size AND h.modified IS f.modified
             ORDER BY f.modified DESC"
        ))?;
        let mut out = Vec::with_capacity(keys.len());
        for (hash, size) in keys {
            let files = members
                .query_map([&hash], file_row)?
                .collect::<rusqlite::Result<_>>()?;
            out.push(ExactGroup { hash, size, files });
        }
        Ok(out)
    }

    /// Other files with the same verified content.
    pub fn exact_dupes_of(&self, file_id: i64) -> Result<Vec<FileRow>> {
        let Some(hash) = self.full_hash(file_id)? else {
            return Ok(vec![]);
        };
        let cols = FILE_COLS
            .split(", ")
            .map(|c| format!("f.{}", c.trim()))
            .collect::<Vec<_>>()
            .join(", ");
        let mut st = self.conn.prepare(&format!(
            "SELECT {cols} FROM hashes h JOIN files f ON f.id = h.file_id
             WHERE h.full = ?1 AND f.id <> ?2 AND h.size = f.size AND h.modified IS f.modified
             ORDER BY f.path LIMIT 100"
        ))?;
        let rows = st
            .query_map(params![hash, file_id], file_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ScanKind, files::tests::rec};

    #[test]
    fn hashing_pipeline_queries() {
        let mut s = Store::open_in_memory().unwrap();
        let id = s.begin_scan(ScanKind::Full).unwrap();
        let mut cloud = rec("cloud.bin", 100, 1);
        cloud.is_dataless = true;
        s.upsert_batch(
            id,
            &[
                rec("a.bin", 100, 1),
                rec("b.bin", 100, 2),
                rec("c.bin", 100, 3),
                rec("unique.bin", 7, 1),
                rec("empty1", 0, 1),
                rec("empty2", 0, 1),
                cloud,
            ],
        )
        .unwrap();
        let todo = s.partial_hash_todo(10).unwrap();
        assert_eq!(todo.len(), 3, "only same-size local non-empty files");

        // a and b share a partial hash, c differs.
        for t in &todo {
            let p: &[u8] = if t.path == "c.bin" { b"P2" } else { b"P1" };
            s.set_partial_hash(t, p, None).unwrap();
        }
        assert!(s.partial_hash_todo(10).unwrap().is_empty());
        let full = s.full_hash_todo(10).unwrap();
        let mut names: Vec<_> = full.iter().map(|t| t.path.clone()).collect();
        names.sort();
        assert_eq!(names, ["a.bin", "b.bin"]);
        for t in &full {
            s.set_full_hash(t, b"F1").unwrap();
        }
        assert!(s.full_hash_todo(10).unwrap().is_empty());

        let sum = s.exact_dupe_summary().unwrap();
        assert_eq!((sum.groups, sum.files, sum.redundant_bytes), (1, 2, 100));
        let g = s.exact_dupe_groups(1, 10).unwrap();
        assert_eq!(g[0].files.len(), 2);
        assert_eq!(s.exact_dupes_of(g[0].files[0].id).unwrap().len(), 1);

        // Modifying a file invalidates its hash.
        let id2 = s.begin_scan(ScanKind::Incremental).unwrap();
        s.upsert_batch(id2, &[rec("a.bin", 100, 9)]).unwrap();
        assert_eq!(s.exact_dupe_summary().unwrap().groups, 0);
        assert_eq!(s.partial_hash_todo(10).unwrap().len(), 1);
    }
}
