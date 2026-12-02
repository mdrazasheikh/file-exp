//! Related-file queries (Phase 3): other formats, other versions, co-modified files.

use crate::files::{FILE_COLS, FileRow, file_row};
use crate::{Result, Store};
use rusqlite::params;

/// Above this many matches anywhere, only same-folder matches are shown (e.g. "index",
/// "readme" across hundreds of folders are not meaningfully related).
const BROAD: u64 = 50;
const LIMIT: u32 = 30;

#[derive(Debug, Clone)]
pub struct CoModified {
    /// Files modified within the window (excluding the file itself), across the index.
    pub total: u64,
    pub files: Vec<FileRow>,
}

#[derive(Debug, Clone)]
pub struct VersionFamily {
    pub parent: String,
    pub base_stem: String,
    pub files: Vec<FileRow>,
}

impl Store {
    /// Same document in other formats: same normalized stem, different extension.
    pub fn other_formats(&self, f: &FileRow) -> Result<Vec<FileRow>> {
        let n: u64 = self.conn.query_row(
            "SELECT count(*) FROM files WHERE stem_norm = ?1 AND ext <> ?2",
            params![f.rec.stem_norm, f.rec.ext],
            |r| r.get(0),
        )?;
        let same_folder_only = n > BROAD;
        let mut st = self.conn.prepare(&format!(
            "SELECT {FILE_COLS} FROM files
             WHERE stem_norm = ?1 AND ext <> ?2 AND id <> ?3 AND (?4 = 0 OR parent = ?5)
             ORDER BY parent = ?5 DESC, path LIMIT ?6"
        ))?;
        let rows = st
            .query_map(
                params![
                    f.rec.stem_norm,
                    f.rec.ext,
                    f.id,
                    same_folder_only,
                    f.rec.parent,
                    LIMIT
                ],
                file_row,
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Other versions: same version-family key, different normalized stem.
    pub fn other_versions(&self, f: &FileRow) -> Result<Vec<FileRow>> {
        let Some(base) = &f.rec.base_stem else {
            return Ok(vec![]);
        };
        let n: u64 = self.conn.query_row(
            "SELECT count(*) FROM files WHERE base_stem = ?1",
            [base],
            |r| r.get(0),
        )?;
        let same_folder_only = n > BROAD;
        let mut st = self.conn.prepare(&format!(
            "SELECT {FILE_COLS} FROM files
             WHERE base_stem = ?1 AND stem_norm <> ?2 AND id <> ?3 AND (?4 = 0 OR parent = ?5)
             ORDER BY parent = ?5 DESC, modified DESC LIMIT ?6"
        ))?;
        let rows = st
            .query_map(
                params![
                    base,
                    f.rec.stem_norm,
                    f.id,
                    same_folder_only,
                    f.rec.parent,
                    LIMIT
                ],
                file_row,
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Files modified within `window_secs` of `f` (same folder first, then closest in time).
    pub fn co_modified(&self, f: &FileRow, window_secs: i64) -> Result<CoModified> {
        let Some(m) = f.rec.modified else {
            return Ok(CoModified {
                total: 0,
                files: vec![],
            });
        };
        let (lo, hi) = (m - window_secs, m + window_secs);
        let total: u64 = self.conn.query_row(
            "SELECT count(*) FROM files WHERE modified BETWEEN ?1 AND ?2 AND id <> ?3",
            params![lo, hi, f.id],
            |r| r.get(0),
        )?;
        let mut st = self.conn.prepare(&format!(
            "SELECT {FILE_COLS} FROM files
             WHERE modified BETWEEN ?1 AND ?2 AND id <> ?3
             ORDER BY parent = ?4 DESC, abs(modified - ?5), path LIMIT 25"
        ))?;
        let files = st
            .query_map(params![lo, hi, f.id, f.rec.parent, m], file_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(CoModified { total, files })
    }

    const FAMILIES: &str = "SELECT parent, base_stem FROM files WHERE base_stem IS NOT NULL
         GROUP BY parent, base_stem HAVING count(DISTINCT stem_norm) > 1";

    pub fn version_family_count(&self) -> Result<u64> {
        Ok(self.conn.query_row(
            &format!("SELECT count(*) FROM ({})", Self::FAMILIES),
            [],
            |r| r.get(0),
        )?)
    }

    /// Version families: documents in the same folder whose names differ only by version
    /// markers. Most recently changed families first.
    pub fn version_families(&self, page: u32, per_page: u32) -> Result<Vec<VersionFamily>> {
        let per_page = per_page.clamp(1, 200);
        let offset = u64::from(page.max(1) - 1) * u64::from(per_page);
        let mut st = self.conn.prepare(
            "SELECT parent, base_stem FROM files WHERE base_stem IS NOT NULL
             GROUP BY parent, base_stem HAVING count(DISTINCT stem_norm) > 1
             ORDER BY max(modified) DESC, parent, base_stem LIMIT ?1 OFFSET ?2",
        )?;
        let keys: Vec<(String, String)> = st
            .query_map(params![per_page, offset], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut members = self.conn.prepare(&format!(
            "SELECT {FILE_COLS} FROM files WHERE parent = ?1 AND base_stem = ?2
             ORDER BY modified DESC, name"
        ))?;
        let mut out = Vec::with_capacity(keys.len());
        for (parent, base_stem) in keys {
            let files = members
                .query_map(params![parent, base_stem], file_row)?
                .collect::<rusqlite::Result<_>>()?;
            out.push(VersionFamily {
                parent,
                base_stem,
                files,
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use crate::files::tests::rec;
    use crate::{ScanKind, SearchQuery, Store};

    fn store() -> Store {
        let mut s = Store::open_in_memory().unwrap();
        let id = s.begin_scan(ScanKind::Full).unwrap();
        s.upsert_batch(
            id,
            &[
                rec("Work/Budget.xlsx", 10, 1000),
                rec("Work/Budget.pdf", 10, 1100),
                rec("Work/Budget v2.xlsx", 10, 2000),
                rec("Work/Budget FINAL.xlsx", 10, 3000),
                rec("Other/budget.docx", 10, 50_000),
                rec("Work/Notes.txt", 10, 1200),
                rec("Photos/IMG_0001.jpg", 10, 1050),
                rec("Photos/IMG_0002.jpg", 10, 9_999),
            ],
        )
        .unwrap();
        s
    }

    fn by_path(s: &Store, p: &str) -> crate::FileRow {
        s.search(&SearchQuery {
            per_page: 100,
            ..Default::default()
        })
        .unwrap()
        .items
        .into_iter()
        .find(|f| f.rec.path == p)
        .unwrap()
    }

    fn paths(v: Vec<crate::FileRow>) -> Vec<String> {
        v.into_iter().map(|f| f.rec.path).collect()
    }

    #[test]
    fn finds_other_formats() {
        let s = store();
        let f = by_path(&s, "Work/Budget.xlsx");
        assert_eq!(
            paths(s.other_formats(&f).unwrap()),
            ["Work/Budget.pdf", "Other/budget.docx"]
        );
    }

    #[test]
    fn finds_versions() {
        let s = store();
        let f = by_path(&s, "Work/Budget.xlsx");
        let v = paths(s.other_versions(&f).unwrap());
        assert_eq!(v, ["Work/Budget FINAL.xlsx", "Work/Budget v2.xlsx"]);
        assert!(
            s.other_versions(&by_path(&s, "Photos/IMG_0001.jpg"))
                .unwrap()
                .is_empty()
        );
        assert_eq!(s.version_family_count().unwrap(), 1);
        let fam = s.version_families(1, 10).unwrap();
        assert_eq!(fam[0].base_stem, "budget");
        assert_eq!(fam[0].files.len(), 4);
    }

    #[test]
    fn finds_co_modified_same_folder_first() {
        let s = store();
        let f = by_path(&s, "Work/Budget.xlsx");
        let c = s.co_modified(&f, 600).unwrap();
        assert_eq!(c.total, 3);
        assert_eq!(
            paths(c.files),
            ["Work/Budget.pdf", "Work/Notes.txt", "Photos/IMG_0001.jpg"]
        );
    }
}
