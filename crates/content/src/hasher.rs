//! Exact duplicates: size → partial blake3 (first + last 64 KiB) → full blake3.
//! Only local files are read; candidates come from the store.

use crate::ContentProgress;
use oe_source::{OpenError, ReadOnlyFile, RelPath, SourceTree};
use oe_store::{HashTask, Store, StoreError};
use std::io::{self, Read, Seek, SeekFrom};

const EDGE: u64 = 64 * 1024;
const BATCH: u32 = 500;
/// No size cap for hashing: only files sharing a size are hashed, and full hashes only
/// for partial-hash collisions.
const NO_LIMIT: u64 = u64::MAX;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct HashReport {
    pub partial: u64,
    pub full: u64,
    pub failed: u64,
}

#[derive(Debug)]
pub enum HashError {
    Store(StoreError),
}

impl std::fmt::Display for HashError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HashError::Store(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for HashError {}
impl From<StoreError> for HashError {
    fn from(e: StoreError) -> Self {
        HashError::Store(e)
    }
}

fn open(tree: &dyn SourceTree, t: &HashTask) -> Result<ReadOnlyFile, OpenError> {
    let rel = RelPath::parse(&t.path)
        .map_err(|e| OpenError::Io(io::Error::new(io::ErrorKind::InvalidData, e)))?;
    let f = tree.open_read(&rel, NO_LIMIT)?;
    // The file must still be the version the store knows about.
    if f.meta().size != t.size || f.meta().modified != t.modified {
        return Err(OpenError::Changed);
    }
    Ok(f)
}

/// Partial hash. For files ≤ 128 KiB this covers the whole file, so it is also the full
/// hash (returned as the second element).
pub fn partial_hash(f: &mut ReadOnlyFile, size: u64) -> io::Result<([u8; 32], Option<[u8; 32]>)> {
    let mut h = blake3::Hasher::new();
    if size <= 2 * EDGE {
        let n = io::copy(&mut f.take(size), &mut h)?;
        if n != size {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "file shrank"));
        }
        let d = *h.finalize().as_bytes();
        return Ok((d, Some(d)));
    }
    h.update(&size.to_le_bytes());
    let mut buf = vec![0u8; EDGE as usize];
    f.read_exact(&mut buf)?;
    h.update(&buf);
    f.seek(SeekFrom::Start(size - EDGE))?;
    f.read_exact(&mut buf)?;
    h.update(&buf);
    Ok((*h.finalize().as_bytes(), None))
}

pub fn full_hash(
    f: &mut ReadOnlyFile,
    size: u64,
    progress: &ContentProgress,
) -> io::Result<[u8; 32]> {
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        if progress.cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        total += n as u64;
    }
    if total != size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "size changed while hashing",
        ));
    }
    Ok(*h.finalize().as_bytes())
}

fn log_skip(t: &HashTask, e: &dyn std::fmt::Display) {
    tracing::debug!(path = %t.path, error = %e, "hash skipped");
}

/// Run both hashing phases to completion (or cancellation).
pub fn run(
    tree: &dyn SourceTree,
    store: &mut Store,
    progress: &ContentProgress,
) -> Result<HashReport, HashError> {
    let mut report = HashReport::default();

    progress.start_phase("hashing (partial)", 0);
    // Failed files would be returned again; remember them for this run.
    let mut skip = std::collections::HashSet::new();
    'partial: loop {
        let todo: Vec<_> = store
            .partial_hash_todo(BATCH + skip.len() as u32)?
            .into_iter()
            .filter(|t| !skip.contains(&t.file_id))
            .collect();
        if todo.is_empty() {
            break;
        }
        for t in todo {
            if progress.cancelled() {
                break 'partial;
            }
            progress.step();
            let res = open(tree, &t)
                .map_err(|e| e.to_string())
                .and_then(|mut f| partial_hash(&mut f, t.size).map_err(|e| e.to_string()));
            match res {
                Ok((p, full)) => {
                    store.set_partial_hash(&t, &p, full.as_ref().map(|f| f.as_slice()))?;
                    report.partial += 1;
                    progress.add_hashed(1);
                }
                Err(e) => {
                    log_skip(&t, &e);
                    skip.insert(t.file_id);
                    report.failed += 1;
                }
            }
        }
    }

    progress.start_phase("hashing (full)", 0);
    'full: loop {
        if progress.cancelled() {
            break;
        }
        let todo: Vec<_> = store
            .full_hash_todo(BATCH + skip.len() as u32)?
            .into_iter()
            .filter(|t| !skip.contains(&t.file_id))
            .collect();
        if todo.is_empty() {
            break;
        }
        for t in todo {
            if progress.cancelled() {
                break 'full;
            }
            progress.step();
            let res = open(tree, &t)
                .map_err(|e| e.to_string())
                .and_then(|mut f| full_hash(&mut f, t.size, progress).map_err(|e| e.to_string()));
            match res {
                Ok(h) => {
                    store.set_full_hash(&t, &h)?;
                    report.full += 1;
                    progress.add_hashed(1);
                }
                Err(e) => {
                    log_skip(&t, &e);
                    skip.insert(t.file_id);
                    report.failed += 1;
                }
            }
        }
    }
    Ok(report)
}
