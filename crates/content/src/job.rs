//! The full content job: index text, then hash for exact duplicates. Runs after each
//! successful scan (and via `onedrive-explorer index`).

use crate::index::ContentIndex;
use crate::{ContentProgress, hasher, indexer};
use oe_source::SourceTree;
use oe_store::{ContentRunRow, Store};

/// Run indexing + hashing. The caller must have claimed `progress` (`try_claim`); it is
/// released here. Errors are recorded in the run row and returned as the message.
pub fn run(
    tree: &dyn SourceTree,
    store: &mut Store,
    index: &ContentIndex,
    progress: &ContentProgress,
) -> ContentRunRow {
    if let Err(e) = oe_source::lower_thread_io_priority() {
        tracing::debug!(error = %e, "could not lower I/O priority");
    }
    let mut row = ContentRunRow {
        status: "running".into(),
        ..Default::default()
    };
    match store.begin_content_run() {
        Ok(id) => row.id = id,
        Err(e) => {
            progress.release();
            row.status = "failed".into();
            row.message = Some(e.to_string());
            return row;
        }
    }
    let result = indexer::run(tree, store, index, progress)
        .map_err(|e| e.to_string())
        .and_then(|ir| {
            row.indexed = ir.indexed;
            row.failed = ir.failed;
            row.removed = ir.removed;
            hasher::run(tree, store, progress).map_err(|e| e.to_string())
        });
    match result {
        Ok(hr) => {
            row.hashed = hr.partial + hr.full;
            row.status = if progress.cancelled() {
                "cancelled"
            } else {
                "ok"
            }
            .into();
        }
        Err(e) => {
            row.status = "failed".into();
            row.message = Some(e);
        }
    }
    if let Err(e) = store.finish_content_run(&row) {
        tracing::error!(error = %e, "could not record content run");
    }
    tracing::info!(
        status = %row.status,
        indexed = row.indexed,
        failed = row.failed,
        removed = row.removed,
        hashed = row.hashed,
        "content job finished"
    );
    progress.release();
    row
}
