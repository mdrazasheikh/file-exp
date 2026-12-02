use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

/// Live progress of the content job (hashing + indexing), shared with the UI.
#[derive(Debug, Default)]
pub struct ContentProgress {
    running: AtomicBool,
    cancel: AtomicBool,
    phase: Mutex<&'static str>,
    done: AtomicU64,
    total: AtomicU64,
    indexed: AtomicU64,
    failed: AtomicU64,
    hashed: AtomicU64,
}

#[derive(Debug, Clone, Copy)]
pub struct ContentSnapshot {
    pub running: bool,
    pub phase: &'static str,
    pub done: u64,
    pub total: u64,
    pub indexed: u64,
    pub failed: u64,
    pub hashed: u64,
}

/// Exclusive right to run the content job (and the embedding job after it), from
/// [`ContentProgress::try_claim`]. Released exactly once, on drop — also on panic.
#[derive(Debug)]
#[must_use = "dropping the claim releases it"]
pub struct ContentClaim(Arc<ContentProgress>);

impl Drop for ContentClaim {
    fn drop(&mut self) {
        self.0.set_phase("idle");
        self.0.running.store(false, Relaxed);
    }
}

impl ContentProgress {
    /// Claim the running slot; `None` if a content job is already running.
    pub fn try_claim(self: &Arc<Self>) -> Option<ContentClaim> {
        let ok = self
            .running
            .compare_exchange(false, true, Relaxed, Relaxed)
            .is_ok();
        if ok {
            self.cancel.store(false, Relaxed);
            for c in [
                &self.done,
                &self.total,
                &self.indexed,
                &self.failed,
                &self.hashed,
            ] {
                c.store(0, Relaxed);
            }
        }
        ok.then(|| ContentClaim(Arc::clone(self)))
    }

    pub fn request_cancel(&self) {
        self.cancel.store(true, Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Relaxed)
    }

    pub fn set_phase(&self, phase: &'static str) {
        if let Ok(mut p) = self.phase.lock() {
            *p = phase;
        }
    }

    pub fn start_phase(&self, phase: &'static str, total: u64) {
        self.set_phase(phase);
        self.done.store(0, Relaxed);
        self.total.store(total, Relaxed);
    }

    pub fn step(&self) {
        self.done.fetch_add(1, Relaxed);
    }

    pub fn add_indexed(&self, n: u64) {
        self.indexed.fetch_add(n, Relaxed);
    }

    pub fn add_failed(&self, n: u64) {
        self.failed.fetch_add(n, Relaxed);
    }

    pub fn add_hashed(&self, n: u64) {
        self.hashed.fetch_add(n, Relaxed);
    }

    pub fn snapshot(&self) -> ContentSnapshot {
        ContentSnapshot {
            running: self.running.load(Relaxed),
            phase: self.phase.lock().map(|p| *p).unwrap_or("?"),
            done: self.done.load(Relaxed),
            total: self.total.load(Relaxed),
            indexed: self.indexed.load(Relaxed),
            failed: self.failed.load(Relaxed),
            hashed: self.hashed.load(Relaxed),
        }
    }
}
