use crate::dirs::{DIR_COLS, DirRow, dir_row};
use crate::files::{FILE_COLS, FileRow, file_row};
use crate::{Result, Store};
use oe_core::Category;

#[derive(Debug, Clone)]
pub struct CategoryStat {
    pub category: Category,
    pub count: u64,
    pub size: u64,
    pub dataless: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Stats {
    pub files: u64,
    pub size: u64,
    pub dataless: u64,
    pub dataless_size: u64,
    pub by_category: Vec<CategoryStat>,
}

impl Store {
    pub fn stats(&self) -> Result<Stats> {
        let mut s = self.conn.query_row(
            "SELECT count(*), coalesce(sum(size),0), coalesce(sum(is_dataless),0),
                    coalesce(sum(CASE WHEN is_dataless THEN size ELSE 0 END),0) FROM files",
            [],
            |r| {
                Ok(Stats {
                    files: r.get(0)?,
                    size: r.get(1)?,
                    dataless: r.get(2)?,
                    dataless_size: r.get(3)?,
                    by_category: vec![],
                })
            },
        )?;
        let mut st = self.conn.prepare(
            "SELECT category, count(*), sum(size), sum(is_dataless) FROM files
             GROUP BY category ORDER BY sum(size) DESC",
        )?;
        s.by_category = st
            .query_map([], |r| {
                let c: String = r.get(0)?;
                Ok(CategoryStat {
                    category: c.parse().unwrap_or(Category::Other),
                    count: r.get(1)?,
                    size: r.get(2)?,
                    dataless: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(s)
    }

    pub fn largest_files(&self, limit: u32) -> Result<Vec<FileRow>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {FILE_COLS} FROM files ORDER BY size DESC LIMIT ?1"
        ))?;
        let rows = st
            .query_map([limit], file_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Largest folders by recursive size, excluding the root.
    pub fn largest_dirs(&self, limit: u32) -> Result<Vec<DirRow>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {DIR_COLS} FROM dirs WHERE path <> '' ORDER BY total_size DESC LIMIT ?1"
        ))?;
        let rows = st
            .query_map([limit], dir_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use crate::{ScanKind, Store, files::tests::rec};

    #[test]
    fn computes_stats() {
        let mut s = Store::open_in_memory().unwrap();
        let id = s.begin_scan(ScanKind::Full).unwrap();
        s.upsert_batch(
            id,
            &[
                rec("a.pdf", 10, 0),
                rec("d/b.pdf", 30, 0),
                rec("c.jpg", 5, 0),
            ],
        )
        .unwrap();
        s.rebuild_dirs().unwrap();
        let st = s.stats().unwrap();
        assert_eq!((st.files, st.size, st.dataless), (3, 45, 0));
        assert_eq!(st.by_category[0].category.as_str(), "pdfs");
        assert_eq!(s.largest_files(1).unwrap()[0].rec.name, "b.pdf");
        assert_eq!(s.largest_dirs(5).unwrap()[0].path, "d");
    }
}
