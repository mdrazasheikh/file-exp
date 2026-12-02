//! User tags. Stored only in our DB, keyed by relative path; never written to files.

use crate::{Result, Store, StoreError, now};
use rusqlite::{OptionalExtension, params};

#[derive(Debug, Clone)]
pub struct TagRow {
    pub id: i64,
    pub name: String,
    /// Tagged paths that currently exist in the index.
    pub count: u64,
    /// Tagged paths not currently in the index (moved/deleted, or a failed scan).
    pub missing: u64,
}

#[derive(Debug, Clone)]
pub struct TaggedPath {
    pub path: String,
    pub file_id: Option<i64>,
}

/// Trim, collapse whitespace; 1–50 chars, no control characters.
pub fn valid_tag_name(raw: &str) -> std::result::Result<String, String> {
    let name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err("Tag name is empty".into());
    }
    if name.chars().count() > 50 {
        return Err("Tag name is longer than 50 characters".into());
    }
    if name.chars().any(char::is_control) {
        return Err("Tag name contains control characters".into());
    }
    Ok(name)
}

fn bad(e: String) -> StoreError {
    StoreError::Other(e)
}

impl Store {
    fn tag_id_or_create(&self, name: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT OR IGNORE INTO tags(name, created_at) VALUES (?1, ?2)",
            params![name, now()],
        )?;
        Ok(self
            .conn
            .query_row("SELECT id FROM tags WHERE name = ?1", [name], |r| r.get(0))?)
    }

    /// Tag the given paths (created if the tag does not exist). Returns rows added.
    pub fn add_tag(&mut self, paths: &[String], name: &str) -> Result<u64> {
        let name = valid_tag_name(name).map_err(bad)?;
        let id = self.tag_id_or_create(&name)?;
        let tx = self.conn.transaction()?;
        let mut added = 0;
        {
            let mut st = tx.prepare_cached(
                "INSERT OR IGNORE INTO file_tags(path, tag_id, created_at) VALUES (?1, ?2, ?3)",
            )?;
            for p in paths {
                added += st.execute(params![p, id, now()])? as u64;
            }
        }
        tx.commit()?;
        Ok(added)
    }

    pub fn remove_tag(&mut self, path: &str, tag_id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM file_tags WHERE path = ?1 AND tag_id = ?2",
            params![path, tag_id],
        )?;
        Ok(())
    }

    pub fn tags_for_path(&self, path: &str) -> Result<Vec<TagRow>> {
        let mut st = self.conn.prepare(
            "SELECT t.id, t.name FROM tags t JOIN file_tags ft ON ft.tag_id = t.id
             WHERE ft.path = ?1 ORDER BY t.name COLLATE NOCASE",
        )?;
        let rows = st
            .query_map([path], |r| {
                Ok(TagRow {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    count: 0,
                    missing: 0,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Tag names for many paths at once (for result lists).
    pub fn tags_for_paths(
        &self,
        paths: &[&str],
    ) -> Result<std::collections::HashMap<String, Vec<String>>> {
        let mut out: std::collections::HashMap<String, Vec<String>> = Default::default();
        if paths.is_empty() {
            return Ok(out);
        }
        let ph = vec!["?"; paths.len()].join(",");
        let mut st = self.conn.prepare(&format!(
            "SELECT ft.path, t.name FROM file_tags ft JOIN tags t ON t.id = ft.tag_id
             WHERE ft.path IN ({ph}) ORDER BY t.name COLLATE NOCASE"
        ))?;
        let mut rows = st.query(rusqlite::params_from_iter(paths.iter()))?;
        while let Some(r) = rows.next()? {
            out.entry(r.get(0)?).or_default().push(r.get(1)?);
        }
        Ok(out)
    }

    pub fn tags(&self) -> Result<Vec<TagRow>> {
        let mut st = self.conn.prepare(
            "SELECT t.id, t.name,
                    count(f.id),
                    count(ft.path) - count(f.id)
             FROM tags t
             LEFT JOIN file_tags ft ON ft.tag_id = t.id
             LEFT JOIN files f ON f.path = ft.path
             GROUP BY t.id ORDER BY t.name COLLATE NOCASE",
        )?;
        let rows = st
            .query_map([], |r| {
                Ok(TagRow {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    count: r.get(2)?,
                    missing: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn tag(&self, id: i64) -> Result<Option<TagRow>> {
        Ok(self.tags()?.into_iter().find(|t| t.id == id))
    }

    /// Paths with this tag that are not in the index right now.
    pub fn missing_tagged_paths(&self, tag_id: i64) -> Result<Vec<TaggedPath>> {
        let mut st = self.conn.prepare(
            "SELECT ft.path FROM file_tags ft LEFT JOIN files f ON f.path = ft.path
             WHERE ft.tag_id = ?1 AND f.id IS NULL ORDER BY ft.path",
        )?;
        let rows = st
            .query_map([tag_id], |r| {
                Ok(TaggedPath {
                    path: r.get(0)?,
                    file_id: None,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Rename a tag. If another tag already has the new name, the two are merged.
    pub fn rename_tag(&mut self, id: i64, new_name: &str) -> Result<()> {
        let name = valid_tag_name(new_name).map_err(bad)?;
        let existing: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM tags WHERE name = ?1 AND id <> ?2",
                params![name, id],
                |r| r.get(0),
            )
            .optional()?;
        let tx = self.conn.transaction()?;
        match existing {
            Some(target) => {
                tx.execute(
                    "INSERT OR IGNORE INTO file_tags(path, tag_id, created_at)
                     SELECT path, ?2, created_at FROM file_tags WHERE tag_id = ?1",
                    params![id, target],
                )?;
                tx.execute("DELETE FROM tags WHERE id = ?1", [id])?;
            }
            None => {
                tx.execute("UPDATE tags SET name = ?2 WHERE id = ?1", params![id, name])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_tag(&mut self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM tags WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Drop tag rows for paths that are not in the index (user action on the Tags page).
    pub fn forget_missing(&mut self, tag_id: i64) -> Result<u64> {
        Ok(self.conn.execute(
            "DELETE FROM file_tags WHERE tag_id = ?1
             AND path NOT IN (SELECT path FROM files)",
            [tag_id],
        )? as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::rec;
    use crate::{ScanKind, SearchQuery};

    fn store() -> Store {
        let mut s = Store::open_in_memory().unwrap();
        let id = s.begin_scan(ScanKind::Full).unwrap();
        s.upsert_batch(
            id,
            &[rec("a.txt", 1, 1), rec("b.txt", 1, 1), rec("c.pdf", 1, 1)],
        )
        .unwrap();
        s
    }

    #[test]
    fn validates_names() {
        assert_eq!(valid_tag_name("  tax   2024 ").unwrap(), "tax 2024");
        assert!(valid_tag_name("   ").is_err());
        assert!(valid_tag_name(&"x".repeat(51)).is_err());
        assert!(valid_tag_name("a\u{7}b").is_err());
    }

    #[test]
    fn tag_lifecycle() {
        let mut s = store();
        let paths = vec!["a.txt".to_string(), "b.txt".to_string()];
        assert_eq!(s.add_tag(&paths, "Tax").unwrap(), 2);
        assert_eq!(
            s.add_tag(&paths, "tax").unwrap(),
            0,
            "case-insensitive, idempotent"
        );
        s.add_tag(&["c.pdf".into()], "Work").unwrap();
        let tags = s.tags().unwrap();
        assert_eq!(tags.len(), 2);
        assert_eq!((tags[0].name.as_str(), tags[0].count), ("Tax", 2));

        // Search filter by tag (case-insensitive).
        let q = SearchQuery {
            tag: Some("TAX".into()),
            per_page: 10,
            ..Default::default()
        };
        assert_eq!(s.search(&q).unwrap().total, 2);

        // Rename onto an existing tag merges.
        let tax = tags[0].id;
        let work = tags[1].id;
        s.rename_tag(work, "tax").unwrap();
        let tags = s.tags().unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].count, 3);

        // Tags survive the file vanishing; shown as missing; can be forgotten.
        let id = s.begin_scan(ScanKind::Incremental).unwrap();
        s.upsert_batch(id, &[rec("b.txt", 1, 1), rec("c.pdf", 1, 1)])
            .unwrap();
        s.remove_unseen(id).unwrap();
        let t = s.tag(tax).unwrap().unwrap();
        assert_eq!((t.count, t.missing), (2, 1));
        assert_eq!(s.missing_tagged_paths(tax).unwrap()[0].path, "a.txt");
        assert_eq!(s.forget_missing(tax).unwrap(), 1);

        s.remove_tag("b.txt", tax).unwrap();
        assert!(s.tags_for_path("b.txt").unwrap().is_empty());
        assert_eq!(s.tags_for_path("c.pdf").unwrap()[0].name, "Tax");
        let m = s.tags_for_paths(&["c.pdf", "b.txt"]).unwrap();
        assert_eq!(m["c.pdf"], ["Tax"]);
        assert!(!m.contains_key("b.txt"));
        s.delete_tag(tax).unwrap();
        assert!(s.tags().unwrap().is_empty());
    }
}
