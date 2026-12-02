//! Scanner: walks the source tree via [`SourceTree`] (read-only) and syncs the store.
//!
//! RULE (CLAUDE.md #2): this crate never touches the filesystem directly; all source access
//! goes through `oe_source::SourceTree`, which only offers `lstat` + directory listing.

mod progress;

pub use progress::{Progress, ProgressSnapshot};

use oe_core::FileRecord;
use oe_core::ignore::{is_ignored_dir, is_ignored_file};
use oe_core::record::FileFacts;
use oe_source::{EntryKind, RelPath, SourceTree};
use oe_store::{ScanCounts, ScanKind, ScanStatus, Store};

const BATCH_SIZE: usize = 2_000;
const MAX_STORED_ERRORS: usize = 1_000;

#[derive(Debug)]
pub struct ScanReport {
    pub scan_id: i64,
    pub status: ScanStatus,
    pub counts: ScanCounts,
    pub message: Option<String>,
}

#[derive(Debug)]
pub enum ScanError {
    Store(oe_store::StoreError),
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScanError::Store(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for ScanError {}
impl From<oe_store::StoreError> for ScanError {
    fn from(e: oe_store::StoreError) -> Self {
        ScanError::Store(e)
    }
}

/// Run a full or incremental scan. Both use the same code path: new/changed files are
/// upserted and files not seen in this scan are removed — but only if the walk succeeded.
/// If the root cannot be listed (or is unexpectedly empty), the scan fails and nothing
/// is removed from the index.
pub fn run_scan(
    tree: &dyn SourceTree,
    store: &mut Store,
    progress: &Progress,
) -> Result<ScanReport, ScanError> {
    let kind = if store.file_count()? == 0 {
        ScanKind::Full
    } else {
        ScanKind::Incremental
    };
    let scan_id = store.begin_scan(kind)?;
    progress.start(scan_id);
    let result = walk_and_sync(tree, store, progress, scan_id);
    let counts = progress.counts();
    let (status, message) = match &result {
        Ok(()) => (ScanStatus::Ok, None),
        Err(Abort::Fatal(m)) => (ScanStatus::Failed, Some(m.clone())),
        Err(Abort::Store(e)) => (ScanStatus::Failed, Some(e.to_string())),
    };
    // Best effort: record the outcome even if the walk failed.
    store.finish_scan(scan_id, status, counts, message.as_deref())?;
    progress.finish();
    tracing::info!(scan_id, ?status, ?counts, ?message, "scan finished");
    if let Err(Abort::Store(e)) = result {
        return Err(e.into());
    }
    Ok(ScanReport {
        scan_id,
        status,
        counts,
        message,
    })
}

enum Abort {
    Fatal(String),
    Store(oe_store::StoreError),
}

impl From<oe_store::StoreError> for Abort {
    fn from(e: oe_store::StoreError) -> Self {
        Abort::Store(e)
    }
}

fn walk_and_sync(
    tree: &dyn SourceTree,
    store: &mut Store,
    progress: &Progress,
    scan_id: i64,
) -> Result<(), Abort> {
    let root = RelPath::root();
    let root_listing = tree.read_dir(&root).map_err(|e| {
        Abort::Fatal(format!(
            "cannot list root {}: {e}",
            tree.root_display().display()
        ))
    })?;
    if root_listing.entries.is_empty() && store.file_count()? > 0 {
        return Err(Abort::Fatal(format!(
            "root {} is empty but the index is not; is OneDrive available? Index left unchanged.",
            tree.root_display().display()
        )));
    }

    let mut errors: Vec<(String, String)> = Vec::new();
    let mut failed_dirs: Vec<String> = Vec::new();
    let mut batch: Vec<FileRecord> = Vec::with_capacity(BATCH_SIZE);
    let mut stack: Vec<RelPath> = Vec::new();
    let mut pending = Some(root_listing);

    loop {
        let listing = match pending.take() {
            Some(l) => l,
            None => {
                let Some(dir) = stack.pop() else { break };
                match tree.read_dir(&dir) {
                    Ok(l) => l,
                    Err(e) => {
                        progress.add_errors(1);
                        errors.push((dir.to_string(), e.to_string()));
                        failed_dirs.push(dir.to_string());
                        continue;
                    }
                }
            }
        };
        for err in listing.errors {
            progress.add_errors(1);
            errors.push((err.rel, err.error.to_string()));
        }
        for entry in listing.entries {
            match entry.meta.kind {
                EntryKind::Dir if !is_ignored_dir(&entry.name) => stack.push(entry.rel),
                EntryKind::File if !is_ignored_file(&entry.name) => {
                    batch.push(FileRecord::from_facts(FileFacts {
                        path: entry.rel.as_str(),
                        size: entry.meta.size,
                        created: entry.meta.created,
                        modified: entry.meta.modified,
                        flags: entry.meta.flags,
                        is_dataless: entry.meta.is_dataless,
                    }));
                    if batch.len() >= BATCH_SIZE {
                        flush(store, scan_id, &mut batch, progress)?;
                    }
                }
                // Symlinks are never followed; sockets/fifos/ignored entries are skipped.
                _ => {}
            }
        }
    }
    flush(store, scan_id, &mut batch, progress)?;

    for dir in &failed_dirs {
        store.keep_subtree(scan_id, dir)?;
    }
    errors.truncate(MAX_STORED_ERRORS);
    store.record_scan_errors(scan_id, &errors)?;
    let removed = store.remove_unseen(scan_id)?;
    progress.add_removed(removed);
    store.rebuild_dirs()?;
    Ok(())
}

fn flush(
    store: &mut Store,
    scan_id: i64,
    batch: &mut Vec<FileRecord>,
    progress: &Progress,
) -> Result<(), Abort> {
    if batch.is_empty() {
        return Ok(());
    }
    let out = store.upsert_batch(scan_id, batch)?;
    progress.add_batch(batch.len() as u64, out.added, out.updated);
    batch.clear();
    store.update_scan_progress(scan_id, progress.counts())?;
    Ok(())
}
