use crate::{Result, Store, now};
use oe_core::normalize::nfc_lower;
use oe_core::{Category, FileRecord};
use rusqlite::{OptionalExtension, params};

#[derive(Debug, Clone)]
pub struct FileRow {
    pub id: i64,
    pub rec: FileRecord,
    pub first_seen: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UpsertOutcome {
    pub added: u64,
    pub updated: u64,
    pub unchanged: u64,
}

pub(crate) const FILE_COLS: &str = "id, path, parent, name, stem, ext, name_norm, size, created, \
     modified, flags, is_dataless, category, first_seen, stem_norm, base_stem";

pub(crate) fn file_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<FileRow> {
    let cat: String = r.get(12)?;
    Ok(FileRow {
        id: r.get(0)?,
        rec: FileRecord {
            path: r.get(1)?,
            parent: r.get(2)?,
            name: r.get(3)?,
            stem: r.get(4)?,
            ext: r.get(5)?,
            name_norm: r.get(6)?,
            size: r.get(7)?,
            created: r.get(8)?,
            modified: r.get(9)?,
            flags: r.get(10)?,
            is_dataless: r.get(11)?,
            category: cat.parse().unwrap_or(Category::Other),
            stem_norm: r.get::<_, Option<String>>(14)?.unwrap_or_default(),
            base_stem: r.get(15)?,
        },
        first_seen: r.get(13)?,
    })
}

impl Store {
    /// Insert new files, update changed ones (size/mtime/flags), and mark all as seen in
    /// `scan_id`. Unchanged rows only get `last_seen_scan` bumped (no FTS churn).
    pub fn upsert_batch(&mut self, scan_id: i64, recs: &[FileRecord]) -> Result<UpsertOutcome> {
        let ts = now();
        let mut out = UpsertOutcome::default();
        let tx = self.conn.transaction()?;
        {
            let mut lookup =
                tx.prepare_cached("SELECT id, size, modified, flags FROM files WHERE path=?1")?;
            let mut touch = tx.prepare_cached("UPDATE files SET last_seen_scan=?2 WHERE id=?1")?;
            let mut update = tx.prepare_cached(
                "UPDATE files SET size=?2, created=?3, modified=?4, flags=?5, is_dataless=?6,
                 last_seen_scan=?7 WHERE id=?1",
            )?;
            let mut insert = tx.prepare_cached(
                "INSERT INTO files(path, path_norm, parent, name, stem, ext, name_norm, size,
                 created, modified, flags, is_dataless, category, first_seen, last_seen_scan,
                 stem_norm, base_stem)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
            )?;
            for r in recs {
                let existing: Option<(i64, u64, Option<i64>, u32)> = lookup
                    .query_row([&r.path], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                    })
                    .optional()?;
                match existing {
                    Some((id, size, modified, flags))
                        if size == r.size && modified == r.modified && flags == r.flags =>
                    {
                        touch.execute(params![id, scan_id])?;
                        out.unchanged += 1;
                    }
                    Some((id, ..)) => {
                        update.execute(params![
                            id,
                            r.size,
                            r.created,
                            r.modified,
                            r.flags,
                            r.is_dataless,
                            scan_id
                        ])?;
                        out.updated += 1;
                    }
                    None => {
                        insert.execute(params![
                            r.path,
                            nfc_lower(&r.path),
                            r.parent,
                            r.name,
                            r.stem,
                            r.ext,
                            r.name_norm,
                            r.size,
                            r.created,
                            r.modified,
                            r.flags,
                            r.is_dataless,
                            r.category.as_str(),
                            ts,
                            scan_id,
                            r.stem_norm,
                            r.base_stem
                        ])?;
                        out.added += 1;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(out)
    }

    /// Mark everything under `dir` (recursively) as seen. Used when a directory could not be
    /// listed during a scan, so its previously indexed files are not wrongly removed.
    pub fn keep_subtree(&mut self, scan_id: i64, dir: &str) -> Result<u64> {
        let n = if dir.is_empty() {
            self.conn
                .execute("UPDATE files SET last_seen_scan=?1", [scan_id])?
        } else {
            self.conn.execute(
                "UPDATE files SET last_seen_scan=?1
                 WHERE parent=?2 OR substr(parent, 1, length(?2) + 1) = ?2 || '/'",
                params![scan_id, dir],
            )?
        };
        Ok(n as u64)
    }

    /// Delete rows not seen in `scan_id`. Call only after a successful walk.
    pub fn remove_unseen(&mut self, scan_id: i64) -> Result<u64> {
        let n = self
            .conn
            .execute("DELETE FROM files WHERE last_seen_scan <> ?1", [scan_id])?;
        Ok(n as u64)
    }

    /// Fill derived columns (`stem_norm`, `base_stem`) for rows indexed before they existed.
    /// Recomputed from the stored name with the same pure functions used at scan time.
    pub(crate) fn backfill_derived(&mut self) -> Result<u64> {
        let todo: Vec<(i64, String, String)> = {
            let mut st = self
                .conn
                .prepare("SELECT id, stem, category FROM files WHERE stem_norm IS NULL")?;
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        if todo.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.transaction()?;
        {
            let mut up =
                tx.prepare("UPDATE files SET stem_norm = ?2, base_stem = ?3 WHERE id = ?1")?;
            for (id, stem, cat) in &todo {
                let cat = cat.parse().unwrap_or(Category::Other);
                up.execute(params![
                    id,
                    oe_core::normalize::normalize_stem(stem),
                    oe_core::related::version_base(stem, cat)
                ])?;
            }
        }
        tx.commit()?;
        tracing::info!(rows = todo.len(), "backfilled related-file keys");
        Ok(todo.len() as u64)
    }

    /// Delete rows under `dir` (recursively) not seen in `scan_id` (partial scans).
    pub fn remove_unseen_under(&mut self, scan_id: i64, dir: &str) -> Result<u64> {
        let n = self.conn.execute(
            "DELETE FROM files WHERE last_seen_scan <> ?1
             AND (parent = ?2 OR substr(parent, 1, length(?2) + 1) = ?2 || '/')",
            params![scan_id, dir],
        )?;
        Ok(n as u64)
    }

    pub fn file(&self, id: i64) -> Result<Option<FileRow>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {FILE_COLS} FROM files WHERE id=?1"),
                [id],
                file_row,
            )
            .optional()?)
    }

    pub fn file_count(&self) -> Result<u64> {
        Ok(self
            .conn
            .query_row("SELECT count(*) FROM files", [], |r| r.get(0))?)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ScanKind;
    use oe_core::record::FileFacts;

    pub(crate) fn rec(path: &str, size: u64, modified: i64) -> FileRecord {
        FileRecord::from_facts(FileFacts {
            path,
            size,
            created: None,
            modified: Some(modified),
            flags: 0,
            is_dataless: false,
        })
    }

    #[test]
    fn incremental_upsert_and_removal() {
        let mut s = Store::open_in_memory().unwrap();
        let s1 = s.begin_scan(ScanKind::Full).unwrap();
        let o = s
            .upsert_batch(s1, &[rec("a.txt", 1, 1), rec("d/b.txt", 2, 2)])
            .unwrap();
        assert_eq!(o.added, 2);

        let s2 = s.begin_scan(ScanKind::Incremental).unwrap();
        let o = s
            .upsert_batch(s2, &[rec("a.txt", 1, 1), rec("c.txt", 3, 3)])
            .unwrap();
        assert_eq!(
            o,
            UpsertOutcome {
                added: 1,
                updated: 0,
                unchanged: 1
            }
        );
        assert_eq!(s.remove_unseen(s2).unwrap(), 1);
        assert_eq!(s.file_count().unwrap(), 2);

        let s3 = s.begin_scan(ScanKind::Incremental).unwrap();
        let o = s
            .upsert_batch(s3, &[rec("a.txt", 9, 1), rec("c.txt", 3, 3)])
            .unwrap();
        assert_eq!(o.updated, 1);
        assert_eq!(s.remove_unseen(s3).unwrap(), 0);
    }

    #[test]
    fn keep_subtree_protects_unlisted_dirs() {
        let mut s = Store::open_in_memory().unwrap();
        let s1 = s.begin_scan(ScanKind::Full).unwrap();
        s.upsert_batch(
            s1,
            &[
                rec("x/a.txt", 1, 1),
                rec("x/y/b.txt", 1, 1),
                rec("xz/c.txt", 1, 1),
            ],
        )
        .unwrap();
        let s2 = s.begin_scan(ScanKind::Incremental).unwrap();
        assert_eq!(s.keep_subtree(s2, "x").unwrap(), 2);
        assert_eq!(s.remove_unseen(s2).unwrap(), 1); // only xz/c.txt
    }
}
