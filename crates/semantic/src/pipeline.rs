//! Everything that runs after a successful scan: content indexing + hashing (oe-content,
//! which reads local files via `open_read`), then embeddings (no source reads).

use crate::SemanticEngine;
use oe_content::{ContentIndex, ContentProgress};
use oe_source::SourceTree;
use oe_store::{ContentRunRow, Store};

/// Run content job, then (if a model is installed) the embedding job. The caller must have
/// claimed `progress`; it is released when this returns.
pub fn run(
    tree: &dyn SourceTree,
    store: &mut Store,
    content: &ContentIndex,
    engine: Option<&SemanticEngine>,
    progress: &ContentProgress,
) -> (
    ContentRunRow,
    Option<Result<crate::job::EmbedReport, String>>,
) {
    // Releases `progress` when done.
    let row = oe_content::job::run(tree, store, content, progress);
    let Some(engine) = engine else {
        return (row, None);
    };
    if row.status != "ok" || !progress.try_claim() {
        return (row, None);
    }
    let result = crate::job::run(store, content, &engine.embedder, progress)
        .map_err(|e| e.to_string())
        .and_then(|r| {
            engine.reload(store).map_err(|e| e.to_string())?;
            store
                .set_run_embedded(row.id, r.names + r.content_files)
                .map_err(|e| e.to_string())?;
            Ok(r)
        });
    match &result {
        Ok(r) => tracing::info!(
            names = r.names,
            content_files = r.content_files,
            chunks = r.chunks,
            "embedding job finished"
        ),
        Err(e) => tracing::error!(error = %e, "embedding job failed"),
    }
    progress.release();
    (row, Some(result))
}
