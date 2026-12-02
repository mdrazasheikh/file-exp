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
    execute(store, progress, kind, None, |store, scan_id| {
        let mut w = Walk::default();
        w.walk(tree, store, progress, scan_id, &RelPath::root())?;
        w.finish(store, progress, scan_id, None)
    })
}

/// Rescan only the folders affected by `changed` paths (e.g. from the file watcher).
/// Each changed path's parent folder (or its nearest existing ancestor) is rescanned
/// recursively; rows under those folders not seen are removed. Falls back to a full
/// scan when the root itself is affected or there are too many folders.
pub fn run_partial_scan(
    tree: &dyn SourceTree,
    store: &mut Store,
    progress: &Progress,
    changed: &[RelPath],
) -> Result<ScanReport, ScanError> {
    let targets = resolve_targets(tree, changed);
    if targets.iter().any(RelPath::is_root) || targets.len() > MAX_PARTIAL_TARGETS {
        return run_scan(tree, store, progress);
    }
    if targets.is_empty() {
        return Ok(ScanReport {
            scan_id: 0,
            status: ScanStatus::Ok,
            counts: ScanCounts::default(),
            message: Some("nothing to rescan".into()),
        });
    }
    let shown: Vec<&str> = targets.iter().take(3).map(RelPath::as_str).collect();
    let mut label = format!("folders: {}", shown.join(", "));
    if targets.len() > 3 {
        label.push_str(&format!(" (+{})", targets.len() - 3));
    }
    execute(
        store,
        progress,
        ScanKind::Partial,
        Some(label),
        |store, scan_id| {
            let mut w = Walk::default();
            for t in &targets {
                w.walk(tree, store, progress, scan_id, t)?;
            }
            w.finish(store, progress, scan_id, Some(&targets))
        },
    )
}

const MAX_PARTIAL_TARGETS: usize = 50;

/// Parent folder of each changed path, walked up to an existing folder; nested targets
/// collapsed into their ancestors.
fn resolve_targets(tree: &dyn SourceTree, changed: &[RelPath]) -> Vec<RelPath> {
    let mut dirs: Vec<RelPath> = vec![];
    for p in changed {
        let mut d = parent_of(p);
        loop {
            if d.is_root() {
                break;
            }
            match tree.stat(&d) {
                Ok(m) if m.kind == EntryKind::Dir => break,
                _ => d = parent_of(&d),
            }
        }
        dirs.push(d);
    }
    dirs.sort();
    dirs.dedup();
    let all = dirs.clone();
    dirs.retain(|d| {
        !all.iter()
            .any(|a| a != d && (a.is_root() || d.as_str().starts_with(&format!("{}/", a.as_str()))))
    });
    dirs
}

fn parent_of(p: &RelPath) -> RelPath {
    match p.as_str().rfind('/') {
        Some(i) => RelPath::parse(&p.as_str()[..i]).unwrap_or_default(),
        None => RelPath::root(),
    }
}

/// Shared bookkeeping around one scan run.
fn execute(
    store: &mut Store,
    progress: &Progress,
    kind: ScanKind,
    label: Option<String>,
    body: impl FnOnce(&mut Store, i64) -> Result<(), Abort>,
) -> Result<ScanReport, ScanError> {
    let scan_id = store.begin_scan(kind)?;
    progress.start(scan_id);
    let result = body(store, scan_id);
    let counts = progress.counts();
    let (status, message) = match &result {
        Ok(()) => (ScanStatus::Ok, label),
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

#[derive(Default)]
struct Walk {
    errors: Vec<(String, String)>,
    failed_dirs: Vec<String>,
    batch: Vec<FileRecord>,
}

impl Walk {
    /// Recursively list `start` and upsert every file under it.
    fn walk(
        &mut self,
        tree: &dyn SourceTree,
        store: &mut Store,
        progress: &Progress,
        scan_id: i64,
        start: &RelPath,
    ) -> Result<(), Abort> {
        let first = tree.read_dir(start).map_err(|e| {
            Abort::Fatal(format!(
                "cannot list {} in {}: {e}",
                if start.is_root() {
                    "root"
                } else {
                    start.as_str()
                },
                tree.root_display().display()
            ))
        })?;
        if start.is_root() && first.entries.is_empty() && store.file_count()? > 0 {
            return Err(Abort::Fatal(format!(
                "root {} is empty but the index is not; is OneDrive available? Index left unchanged.",
                tree.root_display().display()
            )));
        }
        let mut stack: Vec<RelPath> = Vec::new();
        let mut pending = Some(first);
        loop {
            let listing = match pending.take() {
                Some(l) => l,
                None => {
                    let Some(dir) = stack.pop() else { break };
                    match tree.read_dir(&dir) {
                        Ok(l) => l,
                        Err(e) => {
                            progress.add_errors(1);
                            self.errors.push((dir.to_string(), e.to_string()));
                            self.failed_dirs.push(dir.to_string());
                            continue;
                        }
                    }
                }
            };
            for err in listing.errors {
                progress.add_errors(1);
                self.errors.push((err.rel, err.error.to_string()));
            }
            for entry in listing.entries {
                match entry.meta.kind {
                    EntryKind::Dir if !is_ignored_dir(&entry.name) => stack.push(entry.rel),
                    EntryKind::File if !is_ignored_file(&entry.name) => {
                        self.batch.push(FileRecord::from_facts(FileFacts {
                            path: entry.rel.as_str(),
                            size: entry.meta.size,
                            created: entry.meta.created,
                            modified: entry.meta.modified,
                            flags: entry.meta.flags,
                            is_dataless: entry.meta.is_dataless,
                        }));
                        if self.batch.len() >= BATCH_SIZE {
                            flush(store, scan_id, &mut self.batch, progress)?;
                        }
                    }
                    // Symlinks are never followed; sockets/fifos/ignored entries are skipped.
                    _ => {}
                }
            }
        }
        flush(store, scan_id, &mut self.batch, progress)
    }

    /// Remove rows not seen (everywhere, or only under `targets`), record errors, rebuild
    /// folder rollups. Folders that could not be listed keep their indexed files.
    fn finish(
        mut self,
        store: &mut Store,
        progress: &Progress,
        scan_id: i64,
        targets: Option<&[RelPath]>,
    ) -> Result<(), Abort> {
        for dir in &self.failed_dirs {
            store.keep_subtree(scan_id, dir)?;
        }
        self.errors.truncate(MAX_STORED_ERRORS);
        store.record_scan_errors(scan_id, &self.errors)?;
        let removed = match targets {
            None => store.remove_unseen(scan_id)?,
            Some(ts) => {
                let mut n = 0;
                for t in ts {
                    n += store.remove_unseen_under(scan_id, t.as_str())?;
                }
                n
            }
        };
        progress.add_removed(removed);
        store.rebuild_dirs()?;
        Ok(())
    }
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
