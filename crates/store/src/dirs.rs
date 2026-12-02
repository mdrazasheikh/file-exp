use crate::{Result, Store};
use rusqlite::{OptionalExtension, params};
use std::collections::HashMap;

#[derive(Debug, Clone, Default)]
pub struct DirRow {
    pub path: String,
    pub parent: Option<String>,
    pub name: String,
    pub file_count: u64,
    pub total_size: u64,
    pub dataless_count: u64,
    pub direct_file_count: u64,
}

pub(crate) const DIR_COLS: &str =
    "path, parent, name, file_count, total_size, dataless_count, direct_file_count";

pub(crate) fn dir_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<DirRow> {
    Ok(DirRow {
        path: r.get(0)?,
        parent: r.get(1)?,
        name: r.get(2)?,
        file_count: r.get(3)?,
        total_size: r.get(4)?,
        dataless_count: r.get(5)?,
        direct_file_count: r.get(6)?,
    })
}

fn split_parent(path: &str) -> (Option<String>, String) {
    if path.is_empty() {
        return (None, String::new());
    }
    match path.rfind('/') {
        Some(i) => (Some(path[..i].to_string()), path[i + 1..].to_string()),
        None => (Some(String::new()), path.to_string()),
    }
}

impl Store {
    /// Recompute recursive per-directory rollups from `files`.
    pub fn rebuild_dirs(&mut self) -> Result<()> {
        let mut agg: HashMap<String, DirRow> = HashMap::new();
        {
            let mut st = self
                .conn
                .prepare("SELECT parent, size, is_dataless FROM files")?;
            let mut rows = st.query([])?;
            while let Some(r) = rows.next()? {
                let parent: String = r.get(0)?;
                let size: u64 = r.get(1)?;
                let dataless: bool = r.get(2)?;
                let mut dir = parent.as_str();
                let mut direct = true;
                loop {
                    let e = agg.entry(dir.to_string()).or_default();
                    e.file_count += 1;
                    e.total_size += size;
                    e.dataless_count += u64::from(dataless);
                    if direct {
                        e.direct_file_count += 1;
                        direct = false;
                    }
                    if dir.is_empty() {
                        break;
                    }
                    dir = dir.rfind('/').map_or("", |i| &dir[..i]);
                }
            }
        }
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM dirs", [])?;
        {
            let mut ins = tx.prepare(
                "INSERT INTO dirs(path, parent, name, file_count, total_size, dataless_count,
                 direct_file_count) VALUES (?1,?2,?3,?4,?5,?6,?7)",
            )?;
            if agg.is_empty() {
                agg.insert(String::new(), DirRow::default());
            }
            for (path, d) in agg {
                let (parent, name) = split_parent(&path);
                ins.execute(params![
                    path,
                    parent,
                    name,
                    d.file_count,
                    d.total_size,
                    d.dataless_count,
                    d.direct_file_count
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn dir(&self, path: &str) -> Result<Option<DirRow>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {DIR_COLS} FROM dirs WHERE path=?1"),
                [path],
                dir_row,
            )
            .optional()?)
    }

    pub fn subdirs(&self, path: &str) -> Result<Vec<DirRow>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {DIR_COLS} FROM dirs WHERE parent=?1 ORDER BY name COLLATE NOCASE"
        ))?;
        let rows = st
            .query_map([path], dir_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use crate::{ScanKind, Store, files::tests::rec};

    #[test]
    fn rollups_are_recursive() {
        let mut s = Store::open_in_memory().unwrap();
        let id = s.begin_scan(ScanKind::Full).unwrap();
        s.upsert_batch(
            id,
            &[
                rec("a.txt", 1, 0),
                rec("d/b.txt", 10, 0),
                rec("d/e/c.txt", 100, 0),
            ],
        )
        .unwrap();
        s.rebuild_dirs().unwrap();
        let root = s.dir("").unwrap().unwrap();
        assert_eq!(
            (root.file_count, root.total_size, root.direct_file_count),
            (3, 111, 1)
        );
        let d = s.dir("d").unwrap().unwrap();
        assert_eq!(
            (d.file_count, d.total_size, d.direct_file_count),
            (2, 110, 1)
        );
        let subs = s.subdirs("").unwrap();
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].name, "d");
        assert_eq!(s.subdirs("d").unwrap()[0].path, "d/e");
    }
}
