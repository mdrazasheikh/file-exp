use oe_store::ScanCounts;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed};

/// Live scan progress, shareable across threads (e.g. with the web UI).
#[derive(Debug, Default)]
pub struct Progress {
    running: AtomicBool,
    scan_id: AtomicI64,
    seen: AtomicU64,
    added: AtomicU64,
    updated: AtomicU64,
    removed: AtomicU64,
    errors: AtomicU64,
}

#[derive(Debug, Clone, Copy)]
pub struct ProgressSnapshot {
    pub running: bool,
    pub scan_id: i64,
    pub counts: ScanCounts,
}

impl Progress {
    /// Atomically claim the "running" slot. Returns false if a scan is already running.
    pub fn try_claim(&self) -> bool {
        self.running
            .compare_exchange(false, true, Relaxed, Relaxed)
            .is_ok()
    }

    /// Release a claim without running (e.g. failed to start).
    pub fn release(&self) {
        self.running.store(false, Relaxed);
    }

    pub(crate) fn start(&self, scan_id: i64) {
        self.running.store(true, Relaxed);
        self.scan_id.store(scan_id, Relaxed);
        for c in [
            &self.seen,
            &self.added,
            &self.updated,
            &self.removed,
            &self.errors,
        ] {
            c.store(0, Relaxed);
        }
    }

    pub(crate) fn finish(&self) {
        self.running.store(false, Relaxed);
    }

    pub(crate) fn add_batch(&self, seen: u64, added: u64, updated: u64) {
        self.seen.fetch_add(seen, Relaxed);
        self.added.fetch_add(added, Relaxed);
        self.updated.fetch_add(updated, Relaxed);
    }

    pub(crate) fn add_removed(&self, n: u64) {
        self.removed.fetch_add(n, Relaxed);
    }

    pub(crate) fn add_errors(&self, n: u64) {
        self.errors.fetch_add(n, Relaxed);
    }

    pub fn counts(&self) -> ScanCounts {
        ScanCounts {
            seen: self.seen.load(Relaxed),
            added: self.added.load(Relaxed),
            updated: self.updated.load(Relaxed),
            removed: self.removed.load(Relaxed),
            errors: self.errors.load(Relaxed),
        }
    }

    pub fn snapshot(&self) -> ProgressSnapshot {
        ProgressSnapshot {
            running: self.running.load(Relaxed),
            scan_id: self.scan_id.load(Relaxed),
            counts: self.counts(),
        }
    }
}
