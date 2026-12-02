use rusqlite::Connection;

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_init.sql"),
    include_str!("../migrations/0002_content.sql"),
    include_str!("../migrations/0003_related_tags.sql"),
    include_str!("../migrations/0004_embeddings.sql"),
    include_str!("../migrations/0005_packages.sql"),
];

pub(crate) fn run(conn: &mut Connection) -> rusqlite::Result<()> {
    let current: usize = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", i + 1)?;
        tx.commit()?;
        tracing::info!(version = i + 1, "applied migration");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oe_core::Category;
    use oe_core::category::PACKAGE_EXTS;

    #[test]
    fn existing_package_files_are_recategorized() {
        let mut conn = Connection::open_in_memory().unwrap();
        for sql in &MIGRATIONS[..4] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 4).unwrap();
        let insert = |ext: &str, old: &str| {
            conn.execute(
                "INSERT INTO files(path, path_norm, parent, name, stem, ext, name_norm, size,
                                   flags, is_dataless, category, first_seen, last_seen_scan)
                 VALUES (?1, ?1, '', ?1, 'a', ?2, ?1, 1, 0, 0, ?3, 1, 1)",
                [&format!("a.{ext}"), ext, old],
            )
            .unwrap();
        };
        for ext in PACKAGE_EXTS {
            insert(ext, "other");
        }
        insert("zip", "archives");
        insert("bin", "other");
        run(&mut conn).unwrap();
        let mut st = conn.prepare("SELECT ext, category FROM files").unwrap();
        let rows: Vec<(String, String)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(rows.len(), PACKAGE_EXTS.len() + 2);
        for (ext, cat) in rows {
            assert_eq!(cat, Category::from_ext(&ext).as_str(), "{ext}");
        }
    }
}
