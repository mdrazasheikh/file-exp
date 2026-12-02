//! Background service: reacts to file-system change events (debounced partial rescans) and
//! runs a periodic full rescan as a fallback. All scanning is read-only (CLAUDE.md rule 2).

use crate::AppState;
use crate::routes::scan::{ScanTarget, run_scan_job};
use oe_scanner::ScanClaim;
use oe_source::{Change, ChangeWatcher, RelPath};
use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

/// Wait this long without new events before scanning ...
const QUIET: Duration = Duration::from_secs(2);
/// ... but never longer than this after the first pending event (constant churn).
const MAX_WAIT: Duration = Duration::from_secs(30);
const TICK: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Default)]
pub struct WatchStatus {
    /// FSEvents subscription active.
    pub watching: bool,
    /// Periodic full rescan interval (0 = off).
    pub periodic_minutes: u64,
    pub last_event: Option<i64>,
    pub last_auto_scan: Option<i64>,
    pub last_auto_scan_what: String,
    pub pending: usize,
    pub error: Option<String>,
}

/// Collects change events and decides when a scan is due.
#[derive(Debug, Default)]
pub struct Debouncer {
    paths: BTreeSet<RelPath>,
    rescan_all: bool,
    first: Option<Instant>,
    last: Option<Instant>,
}

impl Debouncer {
    pub fn add(&mut self, c: Change, now: Instant) {
        match c {
            Change::Rescan => self.rescan_all = true,
            Change::Paths(ps) => self.paths.extend(ps),
        }
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    pub fn pending(&self) -> usize {
        if self.rescan_all {
            usize::MAX
        } else {
            self.paths.len()
        }
    }

    pub fn ready(&self, now: Instant) -> bool {
        match (self.first, self.last) {
            (Some(f), Some(l)) => now - l >= QUIET || now - f >= MAX_WAIT,
            _ => false,
        }
    }

    pub fn take(&mut self) -> ScanTarget {
        let t = if self.rescan_all {
            ScanTarget::Full
        } else {
            ScanTarget::Paths(std::mem::take(&mut self.paths).into_iter().collect())
        };
        *self = Debouncer::default();
        t
    }
}

fn now_secs() -> i64 {
    jiff::Timestamp::now().as_second()
}

fn update(state: &AppState, f: impl FnOnce(&mut WatchStatus)) {
    if let Ok(mut s) = state.watch_status.lock() {
        f(&mut s);
    }
}

/// Start the service thread. `watcher` may be `None` (watching disabled or unavailable);
/// `periodic` may be `None` (no periodic rescans). Runs for the life of the process.
pub fn spawn(
    state: Arc<AppState>,
    watcher: Option<ChangeWatcher>,
    periodic: Option<Duration>,
) -> std::thread::JoinHandle<()> {
    update(&state, |s| {
        s.watching = watcher.is_some();
        s.periodic_minutes = periodic.map_or(0, |d| d.as_secs() / 60);
    });
    std::thread::Builder::new()
        .name("watch-service".into())
        .spawn(move || service(state, watcher, periodic))
        .expect("spawn watch-service thread")
}

/// Run one automatic scan job. A panic in it is reported but must not end the service; the
/// changes it covered are picked up by the next full rescan.
fn auto_scan(state: &AppState, claim: ScanClaim, target: ScanTarget, mut what: String) {
    // Unwind-safe: the job has its own DB connection, and its claims are released on drop.
    if catch_unwind(AssertUnwindSafe(|| run_scan_job(state, claim, target))).is_err() {
        tracing::error!(what = %what, "automatic rescan panicked");
        what.push_str(" — crashed, see log");
    }
    update(state, |s| {
        s.last_auto_scan = Some(now_secs());
        s.last_auto_scan_what = what;
    });
}

fn service(state: Arc<AppState>, mut watcher: Option<ChangeWatcher>, periodic: Option<Duration>) {
    let mut deb = Debouncer::default();
    let mut next_periodic = periodic.map(|d| Instant::now() + d);
    loop {
        match &watcher {
            Some(w) => match w.recv_timeout(TICK) {
                Ok(c) => {
                    deb.add(c, Instant::now());
                    // Drain whatever else is queued before deciding.
                    while let Ok(c) = w.try_recv() {
                        deb.add(c, Instant::now());
                    }
                    let pending = deb.pending();
                    update(&state, |s| {
                        s.last_event = Some(now_secs());
                        s.pending = pending;
                    });
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    tracing::warn!("file watcher stopped; relying on periodic rescans");
                    watcher = None;
                    update(&state, |s| {
                        s.watching = false;
                        s.error = Some("watcher stopped".into());
                    });
                }
            },
            None => std::thread::sleep(TICK),
        }

        let now = Instant::now();
        if deb.ready(now)
            && let Some(claim) = state.progress.try_claim()
        {
            let target = deb.take();
            let what = target.describe();
            tracing::info!(what = %what, "change detected; rescanning");
            auto_scan(&state, claim, target, what);
            update(&state, |s| s.pending = 0);
        } else if let (Some(due), Some(every)) = (next_periodic, periodic)
            && now >= due
            && let Some(claim) = state.progress.try_claim()
        {
            tracing::info!("periodic rescan");
            auto_scan(
                &state,
                claim,
                ScanTarget::Full,
                "periodic full rescan".into(),
            );
            next_periodic = Some(Instant::now() + every);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(s: &str) -> RelPath {
        RelPath::parse(s).unwrap()
    }

    #[test]
    fn debounces_bursts() {
        let t0 = Instant::now();
        let mut d = Debouncer::default();
        assert!(!d.ready(t0));
        d.add(Change::Paths(vec![rel("a/x")]), t0);
        d.add(
            Change::Paths(vec![rel("a/x"), rel("b/y")]),
            t0 + Duration::from_secs(1),
        );
        assert_eq!(d.pending(), 2);
        assert!(
            !d.ready(t0 + Duration::from_millis(2500)),
            "quiet period not over"
        );
        assert!(d.ready(t0 + Duration::from_secs(3)));
        match d.take() {
            ScanTarget::Paths(p) => assert_eq!(p, [rel("a/x"), rel("b/y")]),
            ScanTarget::Full => panic!("expected paths"),
        }
        assert_eq!(d.pending(), 0);
        assert!(!d.ready(t0 + Duration::from_secs(100)));
    }

    #[test]
    fn continuous_churn_still_scans_and_rescan_wins() {
        let t0 = Instant::now();
        let mut d = Debouncer::default();
        for i in 0..40 {
            d.add(Change::Paths(vec![rel("a/x")]), t0 + Duration::from_secs(i));
        }
        assert!(
            d.ready(t0 + Duration::from_secs(31)),
            "max wait caps the delay"
        );
        d.add(Change::Rescan, t0 + Duration::from_secs(31));
        assert!(matches!(d.take(), ScanTarget::Full));
    }
}
