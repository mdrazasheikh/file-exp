//! Local web UI. Server-rendered HTML only; binds 127.0.0.1 only (CLAUDE.md rule 3).
//! Reads the source tree only via `SourceTree` (rule 2). No outbound network (rule 1).

mod guard;
mod routes;
mod view;
pub mod watch;

use axum::Router;
use axum::routing::{get, post};
use oe_content::{ContentIndex, ContentProgress};
use oe_scanner::Progress;
use oe_source::SourceTree;
use oe_store::Store;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub struct AppState {
    /// Read connection for page queries. Scans use their own connection (WAL).
    pub store: Mutex<Store>,
    pub db_path: PathBuf,
    pub tree: Arc<dyn SourceTree>,
    pub progress: Arc<Progress>,
    /// Full-text index of local file contents.
    pub content: Arc<ContentIndex>,
    pub content_progress: Arc<ContentProgress>,
    /// Embedding model + vectors; `None` when the model is not installed.
    pub semantic: Option<Arc<oe_semantic::SemanticEngine>>,
    /// File watcher / periodic rescan status (shown on the Scan page).
    pub watch_status: Mutex<watch::WatchStatus>,
    pub port: u16,
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(routes::search::page))
        .route("/browse", get(routes::browse::page))
        .route("/dupes", get(routes::dupes::page))
        .route("/stats", get(routes::stats::page))
        .route("/scan", get(routes::scan::page))
        .route("/scan/rescan", post(routes::scan::rescan))
        .route("/content/run", post(routes::scan::content_run))
        .route("/content/cancel", post(routes::scan::content_cancel))
        .route("/file/{id}", get(routes::file::page))
        .route("/file/{id}/reveal", post(routes::file::reveal))
        .route("/file/{id}/tags", post(routes::tags::add_to_file))
        .route(
            "/file/{id}/tags/{tag_id}/remove",
            post(routes::tags::remove_from_file),
        )
        .route("/versions", get(routes::versions::page))
        .route("/tags", get(routes::tags::page))
        .route("/tags/bulk", post(routes::tags::bulk))
        .route("/tags/{id}/rename", post(routes::tags::rename))
        .route("/tags/{id}/delete", post(routes::tags::delete))
        .route(
            "/tags/{id}/forget-missing",
            post(routes::tags::forget_missing),
        )
        .route("/static/style.css", get(routes::assets::css))
        .route("/static/app.js", get(routes::assets::js))
        .route(
            "/favicon.ico",
            get(|| async { axum::http::StatusCode::NO_CONTENT }),
        )
        .fallback(routes::not_found)
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            guard::local_only,
        ))
        .with_state(state)
}

/// Serve on `127.0.0.1:<port>`. Never binds any other interface.
pub async fn serve(state: Arc<AppState>) -> std::io::Result<()> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, state.port));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("listening on http://{addr}");
    axum::serve(listener, router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
}

#[cfg(test)]
mod tests;
