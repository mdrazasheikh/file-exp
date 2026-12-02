//! Full-text indexer: local, supported files → extracted text → tantivy.

use crate::ContentProgress;
use crate::index::{ContentIndex, IndexError};
use oe_source::{OpenError, RelPath, SourceTree};
use oe_store::{ContentStatus, ContentTask, Store, StoreError};
use std::io::Read;

/// Files larger than this are not read for content (user-approved cap).
pub const MAX_FILE_BYTES: u64 = 50 << 20;
/// At most this much extracted text is indexed per file (user-approved cap).
pub const MAX_TEXT_BYTES: usize = 1 << 20;
const PAGE: u32 = 200;

/// Extensions the indexer extracts text from.
pub const SUPPORTED_EXTS: &[&str] = oe_extract::SUPPORTED_EXTS;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct IndexReport {
    pub indexed: u64,
    pub empty: u64,
    pub failed: u64,
    pub skipped: u64,
    pub removed: u64,
}

#[derive(Debug)]
pub enum IndexJobError {
    Store(StoreError),
    Index(IndexError),
}

impl std::fmt::Display for IndexJobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IndexJobError::Store(e) => write!(f, "{e}"),
            IndexJobError::Index(e) => write!(f, "content index: {e}"),
        }
    }
}
impl std::error::Error for IndexJobError {}
impl From<StoreError> for IndexJobError {
    fn from(e: StoreError) -> Self {
        IndexJobError::Store(e)
    }
}
impl From<IndexError> for IndexJobError {
    fn from(e: IndexError) -> Self {
        IndexJobError::Index(e)
    }
}

enum Outcome {
    Text(String),
    /// Transient (evicted to cloud, changed, I/O): leave for a later run, record nothing.
    Skip(String),
    /// Permanent for this file version (corrupt/unsupported content).
    Fail(String),
}

fn read_and_extract(tree: &dyn SourceTree, t: &ContentTask) -> Outcome {
    let rel = match RelPath::parse(&t.path) {
        Ok(r) => r,
        Err(e) => return Outcome::Fail(e.to_string()),
    };
    let mut f = match tree.open_read(&rel, MAX_FILE_BYTES) {
        Ok(f) => f,
        Err(e @ (OpenError::Dataless | OpenError::Changed | OpenError::Io(_))) => {
            return Outcome::Skip(e.to_string());
        }
        Err(e) => return Outcome::Fail(e.to_string()),
    };
    if f.meta().size != t.size || f.meta().modified != t.modified {
        return Outcome::Skip("changed since last scan".into());
    }
    let mut data = Vec::with_capacity(t.size as usize);
    if let Err(e) = (&mut f).take(MAX_FILE_BYTES).read_to_end(&mut data) {
        return Outcome::Skip(OpenError::from(e).to_string());
    }
    match oe_extract::extract(&t.ext, &data, MAX_TEXT_BYTES) {
        Ok(text) => Outcome::Text(text),
        Err(e) => Outcome::Fail(e.to_string()),
    }
}

/// Bring the content index up to date with the store: delete documents of vanished files,
/// then (re)index new/changed local files.
pub fn run(
    tree: &dyn SourceTree,
    store: &mut Store,
    index: &ContentIndex,
    progress: &ContentProgress,
) -> Result<IndexReport, IndexJobError> {
    let mut report = IndexReport::default();
    let mut w = index.writer()?;

    let orphans = store.content_orphans()?;
    if !orphans.is_empty() {
        for id in &orphans {
            w.delete(*id);
        }
        w.commit()?;
        store.delete_content_state(&orphans)?;
        report.removed = orphans.len() as u64;
    }

    let exts = oe_extract::SUPPORTED_EXTS;
    progress.start_phase(
        "indexing content",
        store.content_pending(exts, MAX_FILE_BYTES)?,
    );
    let mut after = 0;
    // States are written only after the tantivy commit that contains their documents.
    let mut pending: Vec<(ContentTask, ContentStatus, Option<String>, u64)> = vec![];
    'outer: loop {
        let todo = store.content_todo(exts, MAX_FILE_BYTES, after, PAGE)?;
        let Some(last) = todo.last() else { break };
        after = last.file_id;
        for t in todo {
            if progress.cancelled() {
                break 'outer;
            }
            progress.step();
            match read_and_extract(tree, &t) {
                Outcome::Text(text) if text.is_empty() => {
                    w.delete(t.file_id);
                    pending.push((t, ContentStatus::Empty, None, 0));
                    report.empty += 1;
                }
                Outcome::Text(text) => {
                    w.upsert(t.file_id, &text)?;
                    let chars = text.chars().count() as u64;
                    pending.push((t, ContentStatus::Indexed, None, chars));
                    report.indexed += 1;
                    progress.add_indexed(1);
                }
                Outcome::Fail(e) => {
                    tracing::debug!(path = %t.path, error = %e, "content extraction failed");
                    w.delete(t.file_id);
                    pending.push((t, ContentStatus::Failed, Some(e), 0));
                    report.failed += 1;
                    progress.add_failed(1);
                }
                Outcome::Skip(e) => {
                    tracing::debug!(path = %t.path, error = %e, "content read skipped");
                    report.skipped += 1;
                }
            }
        }
        flush(&mut w, store, &mut pending)?;
        index.reload()?;
    }
    flush(&mut w, store, &mut pending)?;
    index.reload()?;
    Ok(report)
}

fn flush(
    w: &mut crate::index::ContentWriter,
    store: &mut Store,
    pending: &mut Vec<(ContentTask, ContentStatus, Option<String>, u64)>,
) -> Result<(), IndexJobError> {
    if pending.is_empty() {
        return Ok(());
    }
    w.commit()?;
    for (t, status, err, chars) in pending.drain(..) {
        store.set_content_state(&t, status, err.as_deref(), chars)?;
    }
    Ok(())
}
