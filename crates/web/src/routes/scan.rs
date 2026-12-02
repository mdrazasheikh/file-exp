use super::{Nav, WebResult, lock, render};
use crate::AppState;
use crate::view;
use askama::Template;
use axum::extract::State;
use axum::response::{IntoResponse, Redirect};
use oe_content::ContentClaim;
use oe_content::indexer::{MAX_FILE_BYTES, SUPPORTED_EXTS};
use oe_core::human;
use oe_scanner::ScanClaim;
use oe_store::{ScanStatus, Store};
use std::sync::Arc;

pub struct ScanView {
    pub id: i64,
    pub kind: String,
    pub status: String,
    pub started: String,
    pub duration: String,
    pub seen: String,
    pub added: String,
    pub updated: String,
    pub removed: String,
    pub errors: String,
    pub message: String,
}

pub struct ErrView {
    pub path: String,
    pub error: String,
}

pub struct RunView {
    pub id: i64,
    pub started: String,
    pub duration: String,
    pub status: String,
    pub indexed: String,
    pub failed: String,
    pub removed: String,
    pub hashed: String,
    pub embedded: String,
    pub message: String,
}

#[derive(Template)]
#[template(path = "scan.html")]
struct ScanPage {
    nav: Nav,
    root: String,
    running: bool,
    live: String,
    scans: Vec<ScanView>,
    errors: Vec<ErrView>,
    errors_scan: i64,
    content_running: bool,
    content_live: String,
    content_stats: String,
    runs: Vec<RunView>,
    content_failures: Vec<ErrView>,
    semantic: String,
    semantic_ok: bool,
    watch: String,
    watch_ok: bool,
}

pub async fn page(State(state): State<Arc<AppState>>) -> WebResult {
    let store = lock(&state)?;
    let snap = state.progress.snapshot();
    let live = format!(
        "{} files seen · {} added · {} updated · {} errors",
        human::count(snap.counts.seen),
        human::count(snap.counts.added),
        human::count(snap.counts.updated),
        human::count(snap.counts.errors)
    );
    let scans = store.scans(20)?;
    let errors_scan = scans
        .iter()
        .find(|s| s.status != "running")
        .map_or(0, |s| s.id);
    let errors = store
        .scan_errors(errors_scan, 200)?
        .into_iter()
        .map(|e| ErrView {
            path: e.path,
            error: e.error,
        })
        .collect();
    let scans = scans
        .iter()
        .map(|s| ScanView {
            id: s.id,
            kind: s.kind.clone(),
            status: s.status.clone(),
            started: view::ts(Some(s.started_at)),
            duration: s
                .finished_at
                .map(|f| view::duration(f - s.started_at))
                .unwrap_or_default(),
            seen: human::count(s.counts.seen),
            added: human::count(s.counts.added),
            updated: human::count(s.counts.updated),
            removed: human::count(s.counts.removed),
            errors: human::count(s.counts.errors),
            message: s.message.clone().unwrap_or_default(),
        })
        .collect();

    let cs = state.content_progress.snapshot();
    let content_live = format!(
        "{} — {} / {} · {} indexed · {} failed · {} hashed",
        cs.phase,
        human::count(cs.done),
        if cs.total > 0 {
            human::count(cs.total)
        } else {
            "?".into()
        },
        human::count(cs.indexed),
        human::count(cs.failed),
        human::count(cs.hashed)
    );
    let st = store.content_stats(SUPPORTED_EXTS, MAX_FILE_BYTES)?;
    let content_stats = format!(
        "{} files indexed · {} empty · {} failed · {} pending · {} documents in index",
        human::count(st.indexed),
        human::count(st.empty),
        human::count(st.failed),
        human::count(st.pending),
        human::count(state.content.num_docs())
    );
    let runs = store
        .content_runs(10)?
        .into_iter()
        .map(|r| RunView {
            id: r.id,
            started: view::ts(Some(r.started_at)),
            duration: r
                .finished_at
                .map(|f| view::duration(f - r.started_at))
                .unwrap_or_default(),
            status: r.status,
            indexed: human::count(r.indexed),
            failed: human::count(r.failed),
            removed: human::count(r.removed),
            hashed: human::count(r.hashed),
            embedded: human::count(r.embedded),
            message: r.message.unwrap_or_default(),
        })
        .collect();
    let content_failures = store
        .content_failures(50)?
        .into_iter()
        .map(|(path, error)| ErrView { path, error })
        .collect();

    let (semantic, semantic_ok) = match &state.semantic {
        Some(engine) => {
            let es = store.embedding_stats(
                engine.embedder.model_name(),
                oe_semantic::job::NAME_KEY_VERSION,
            )?;
            (
                format!(
                    "Model {} on {} · {} names and {} documents embedded · pending: {} names, {} documents",
                    engine.embedder.model_name(),
                    engine.embedder.device_name(),
                    human::count(es.names),
                    human::count(es.content_files),
                    human::count(es.pending_names),
                    human::count(es.pending_content)
                ),
                true,
            )
        }
        None => (
            format!(
                "Embedding model not installed — semantic search is off. Run scripts/fetch-model.sh once \
                 (downloads {} to the app-data folder; the app itself never downloads), then restart.",
                oe_semantic::MODEL_NAME
            ),
            false,
        ),
    };
    let ws = state
        .watch_status
        .lock()
        .map(|w| w.clone())
        .unwrap_or_default();
    let mut watch = if ws.watching {
        "Watching for changes (FSEvents) — changed folders are rescanned automatically".to_string()
    } else {
        "Not watching for changes".to_string()
    };
    if ws.periodic_minutes > 0 {
        watch.push_str(&format!(" · full rescan every {} min", ws.periodic_minutes));
    }
    if let Some(t) = ws.last_event {
        watch.push_str(&format!(" · last change seen {}", view::ago(t)));
    }
    if let Some(t) = ws.last_auto_scan {
        watch.push_str(&format!(
            " · last automatic scan {} ({})",
            view::ago(t),
            ws.last_auto_scan_what
        ));
    }
    if ws.pending > 0 && ws.pending != usize::MAX {
        watch.push_str(&format!(" · {} change(s) pending", ws.pending));
    }
    if let Some(e) = &ws.error {
        watch.push_str(&format!(" · {e}"));
    }
    let page = ScanPage {
        watch_ok: ws.watching,
        watch,
        semantic,
        semantic_ok,
        nav: Nav::new(&state, &store, "scan"),
        root: state.tree.root_display().display().to_string(),
        running: snap.running,
        live,
        scans,
        errors,
        errors_scan,
        content_running: cs.running,
        content_live,
        content_stats,
        runs,
        content_failures,
    };
    render(&page)
}

/// Run the content job (index + hash + embed) with its own DB connection. `_claim` (from
/// `st.content_progress`) is held until it returns or panics.
fn content_job(st: &AppState, _claim: ContentClaim, store: &mut Store) {
    oe_semantic::pipeline::run(
        st.tree.as_ref(),
        store,
        &st.content,
        st.semantic.as_deref(),
        &st.content_progress,
    );
}

/// What a scan job covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanTarget {
    Full,
    /// Changed paths reported by the watcher; their folders are rescanned.
    Paths(Vec<oe_source::RelPath>),
}

impl ScanTarget {
    pub fn describe(&self) -> String {
        match self {
            ScanTarget::Full => "full rescan".into(),
            ScanTarget::Paths(p) => format!("{} changed path(s)", p.len()),
        }
    }
}

/// Run a scan, then — if it succeeded — the content/hash/embedding pipeline. `claim` (from
/// `st.progress`) is held for the scan only, so another scan may start during the pipeline.
/// Blocking; call from a worker thread.
pub fn run_scan_job(st: &AppState, claim: ScanClaim, target: ScanTarget) {
    let result = Store::open(&st.db_path)
        .map_err(|e| e.to_string())
        .and_then(|mut store| {
            let r = match &target {
                ScanTarget::Full => {
                    oe_scanner::run_scan(st.tree.as_ref(), &mut store, &st.progress)
                }
                ScanTarget::Paths(p) => {
                    oe_scanner::run_partial_scan(st.tree.as_ref(), &mut store, &st.progress, p)
                }
            }
            .map_err(|e| e.to_string())?;
            drop(claim);
            if r.status == ScanStatus::Ok
                && let Some(claim) = st.content_progress.try_claim()
            {
                content_job(st, claim, &mut store);
            }
            Ok(())
        });
    if let Err(e) = result {
        tracing::error!(error = %e, "scan failed");
    }
}

/// Start an incremental rescan in the background (read-only on the source tree); after a
/// successful scan, index content, hash and embed.
pub async fn rescan(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    if let Some(claim) = state.progress.try_claim() {
        let st = state.clone();
        tokio::task::spawn_blocking(move || run_scan_job(&st, claim, ScanTarget::Full));
    }
    Redirect::to("/scan")
}

/// Run only the content job (index + hash).
pub async fn content_run(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    if let Some(claim) = state.content_progress.try_claim() {
        let st = state.clone();
        tokio::task::spawn_blocking(move || match Store::open(&st.db_path) {
            Ok(mut store) => content_job(&st, claim, &mut store),
            Err(e) => tracing::error!(error = %e, "content job failed to start"),
        });
    }
    Redirect::to("/scan")
}

pub async fn content_cancel(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    state.content_progress.request_cancel();
    Redirect::to("/scan")
}
