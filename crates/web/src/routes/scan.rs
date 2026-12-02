use super::{Nav, WebResult, lock, render};
use crate::AppState;
use crate::view;
use askama::Template;
use axum::extract::State;
use axum::response::{IntoResponse, Redirect};
use oe_content::indexer::{MAX_FILE_BYTES, SUPPORTED_EXTS};
use oe_core::human;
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
            message: r.message.unwrap_or_default(),
        })
        .collect();
    let content_failures = store
        .content_failures(50)?
        .into_iter()
        .map(|(path, error)| ErrView { path, error })
        .collect();

    let page = ScanPage {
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

/// Run the content job (index + hash) with its own DB connection. Caller has claimed
/// `content_progress`; it is released by the job.
fn content_job(st: &AppState, store: &mut Store) {
    oe_content::job::run(st.tree.as_ref(), store, &st.content, &st.content_progress);
}

/// Start an incremental rescan in the background (read-only on the source tree); after a
/// successful scan, index content and hash local files.
pub async fn rescan(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    if state.progress.try_claim() {
        let st = state.clone();
        tokio::task::spawn_blocking(move || {
            let result = Store::open(&st.db_path)
                .map_err(|e| e.to_string())
                .and_then(|mut store| {
                    let r = oe_scanner::run_scan(st.tree.as_ref(), &mut store, &st.progress)
                        .map_err(|e| e.to_string())?;
                    st.progress.release();
                    if r.status == ScanStatus::Ok && st.content_progress.try_claim() {
                        content_job(&st, &mut store);
                    }
                    Ok(())
                });
            if let Err(e) = result {
                tracing::error!(error = %e, "rescan failed");
            }
            st.progress.release();
        });
    }
    Redirect::to("/scan")
}

/// Run only the content job (index + hash).
pub async fn content_run(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    if state.content_progress.try_claim() {
        let st = state.clone();
        tokio::task::spawn_blocking(move || match Store::open(&st.db_path) {
            Ok(mut store) => content_job(&st, &mut store),
            Err(e) => {
                tracing::error!(error = %e, "content job failed to start");
                st.content_progress.release();
            }
        });
    }
    Redirect::to("/scan")
}

pub async fn content_cancel(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    state.content_progress.request_cancel();
    Redirect::to("/scan")
}
