//! Embedding vectors (Phase 4). Vectors are opaque f16 blobs to the store.

use crate::{Result, Store};
use rusqlite::params;

/// Content version key: changes whenever the file is re-indexed.
const CONTENT_KEY: &str = "c.size || ':' || coalesce(c.modified, '') || ':' || c.indexed_at";

#[derive(Debug, Clone, Copy, Default)]
pub struct EmbeddingStats {
    pub names: u64,
    pub content_files: u64,
    pub pending_names: u64,
    pub pending_content: u64,
}

impl Store {
    /// Files whose name vector is missing, from another model, or stale. Name rows are keyed
    /// `"{version}:{path}"`, so a new path or a new naming policy (version) re-embeds.
    pub fn name_embed_todo(
        &self,
        model: &str,
        version: &str,
        limit: u32,
    ) -> Result<Vec<(i64, String)>> {
        let mut st = self.conn.prepare(
            "SELECT f.id, f.path FROM files f
             LEFT JOIN embeddings e ON e.kind = 'name' AND e.file_id = f.id AND e.chunk = 0
             WHERE e.file_id IS NULL OR e.model <> ?1 OR e.key <> ?2 || ':' || f.path
             ORDER BY f.id LIMIT ?3",
        )?;
        let rows = st
            .query_map(params![model, version, limit], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Indexed documents whose content vectors are missing or stale. Returns (id, key).
    pub fn content_embed_todo(&self, model: &str, limit: u32) -> Result<Vec<(i64, String)>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT c.file_id, {CONTENT_KEY} FROM content_state c
             JOIN files f ON f.id = c.file_id AND f.path = c.path
             LEFT JOIN embeddings e ON e.kind = 'content' AND e.file_id = c.file_id AND e.chunk = 0
             WHERE c.status = 'indexed'
               AND (e.file_id IS NULL OR e.model <> ?1 OR e.key <> {CONTENT_KEY})
             ORDER BY c.file_id LIMIT ?2"
        ))?;
        let rows = st
            .query_map(params![model, limit], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Replace all vectors of one kind for a file.
    pub fn put_embeddings(
        &mut self,
        kind: &str,
        file_id: i64,
        model: &str,
        key: &str,
        vecs: &[Vec<u8>],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM embeddings WHERE kind = ?1 AND file_id = ?2",
            params![kind, file_id],
        )?;
        {
            let mut ins = tx.prepare_cached(
                "INSERT INTO embeddings(kind, file_id, chunk, model, key, vec)
                 VALUES (?1,?2,?3,?4,?5,?6)",
            )?;
            for (i, v) in vecs.iter().enumerate() {
                ins.execute(params![kind, file_id, i as i64, model, key, v])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Batch variant for name vectors (one transaction).
    pub fn put_name_embeddings(
        &mut self,
        model: &str,
        rows: &[(i64, String, Vec<u8>)],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut ins = tx.prepare_cached(
                "INSERT OR REPLACE INTO embeddings(kind, file_id, chunk, model, key, vec)
                 VALUES ('name', ?1, 0, ?2, ?3, ?4)",
            )?;
            for (id, key, v) in rows {
                ins.execute(params![id, model, key, v])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Drop content vectors of files that are no longer indexed (excluded, failed, gone),
    /// and vectors from other models. Returns rows deleted.
    pub fn prune_embeddings(&mut self, model: &str) -> Result<u64> {
        let a = self.conn.execute(
            "DELETE FROM embeddings WHERE kind = 'content' AND file_id NOT IN
               (SELECT file_id FROM content_state WHERE status = 'indexed')",
            [],
        )?;
        let b = self
            .conn
            .execute("DELETE FROM embeddings WHERE model <> ?1", [model])?;
        Ok((a + b) as u64)
    }

    /// Stream all vectors of a model: (kind, file_id, vec bytes).
    pub fn for_each_embedding(
        &self,
        model: &str,
        mut f: impl FnMut(&str, i64, &[u8]),
    ) -> Result<()> {
        let mut st = self.conn.prepare(
            "SELECT kind, file_id, vec FROM embeddings WHERE model = ?1 AND length(vec) > 0
             ORDER BY kind, file_id, chunk",
        )?;
        let mut rows = st.query([model])?;
        while let Some(r) = rows.next()? {
            let kind: String = r.get(0)?;
            let id: i64 = r.get(1)?;
            let v = r.get_ref(2)?.as_blob().map_err(rusqlite::Error::from)?;
            f(&kind, id, v);
        }
        Ok(())
    }

    /// Name rows with an empty vector are "nothing meaningful to embed" markers and are not
    /// counted as embedded. `version` is the current name-key version.
    pub fn embedding_stats(&self, model: &str, version: &str) -> Result<EmbeddingStats> {
        let count = |sql: &str, p: &[&dyn rusqlite::ToSql]| -> Result<u64> {
            Ok(self.conn.query_row(sql, p, |r| r.get(0))?)
        };
        Ok(EmbeddingStats {
            names: count(
                "SELECT count(*) FROM embeddings
                 WHERE kind = 'name' AND model = ?1 AND length(vec) > 0",
                &[&model],
            )?,
            content_files: count(
                "SELECT count(*) FROM embeddings
                 WHERE kind = 'content' AND chunk = 0 AND model = ?1",
                &[&model],
            )?,
            pending_names: count(
                "SELECT count(*) FROM files f
                 LEFT JOIN embeddings e ON e.kind = 'name' AND e.file_id = f.id AND e.chunk = 0
                 WHERE e.file_id IS NULL OR e.model <> ?1 OR e.key <> ?2 || ':' || f.path",
                &[&model, &version],
            )?,
            pending_content: count(
                &format!(
                    "SELECT count(*) FROM content_state c
                     JOIN files f ON f.id = c.file_id AND f.path = c.path
                     LEFT JOIN embeddings e
                       ON e.kind = 'content' AND e.file_id = c.file_id AND e.chunk = 0
                     WHERE c.status = 'indexed'
                       AND (e.file_id IS NULL OR e.model <> ?1 OR e.key <> {CONTENT_KEY})"
                ),
                &[&model],
            )?,
        })
    }

    pub fn set_run_embedded(&mut self, run_id: i64, n: u64) -> Result<()> {
        self.conn.execute(
            "UPDATE content_runs SET embedded = ?2 WHERE id = ?1",
            params![run_id, n],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::files::tests::rec;
    use crate::{ContentStatus, ScanKind, Store};

    #[test]
    fn embedding_bookkeeping() {
        let mut s = Store::open_in_memory().unwrap();
        let id = s.begin_scan(ScanKind::Full).unwrap();
        s.upsert_batch(id, &[rec("a.txt", 1, 1), rec("b.pdf", 2, 1)])
            .unwrap();
        let todo = s.name_embed_todo("m1", "v1", 10).unwrap();
        assert_eq!(todo.len(), 2);
        // a.txt gets a vector, b.pdf an empty "nothing meaningful" marker.
        let rows: Vec<_> = todo
            .iter()
            .map(|(i, p)| {
                let v = if p == "a.txt" { vec![0u8; 4] } else { vec![] };
                (*i, format!("v1:{p}"), v)
            })
            .collect();
        s.put_name_embeddings("m1", &rows).unwrap();
        assert!(s.name_embed_todo("m1", "v1", 10).unwrap().is_empty());
        assert_eq!(
            s.name_embed_todo("m1", "v2", 10).unwrap().len(),
            2,
            "new policy"
        );
        assert_eq!(
            s.name_embed_todo("m2", "v1", 10).unwrap().len(),
            2,
            "other model"
        );

        // Content: only indexed docs, keyed to content version.
        let t = s
            .content_todo(&["txt", "pdf"], 100, 0, 10)
            .unwrap()
            .into_iter()
            .find(|t| t.path == "a.txt")
            .unwrap();
        s.set_content_state(&t, ContentStatus::Indexed, None, 5)
            .unwrap();
        let ct = s.content_embed_todo("m1", 10).unwrap();
        assert_eq!(ct.len(), 1);
        s.put_embeddings(
            "content",
            ct[0].0,
            "m1",
            &ct[0].1,
            &[vec![1, 2], vec![3, 4]],
        )
        .unwrap();
        assert!(s.content_embed_todo("m1", 10).unwrap().is_empty());
        let mut n = 0;
        s.for_each_embedding("m1", |_, _, _| n += 1).unwrap();
        assert_eq!(n, 3, "empty marker rows are not streamed");
        let st = s.embedding_stats("m1", "v1").unwrap();
        assert_eq!(
            (
                st.names,
                st.content_files,
                st.pending_names,
                st.pending_content
            ),
            (1, 1, 0, 0)
        );

        // Content no longer indexed -> pruned; vectors of other models pruned.
        s.set_content_state(&t, ContentStatus::Failed, Some("x"), 0)
            .unwrap();
        assert_eq!(s.prune_embeddings("m1").unwrap(), 2);
        assert_eq!(s.prune_embeddings("m2").unwrap(), 2);
    }
}
