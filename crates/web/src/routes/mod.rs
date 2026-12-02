pub mod assets;
pub mod browse;
pub mod dupes;
pub mod file;
pub mod scan;
pub mod search;
pub mod stats;
pub mod tags;
pub mod versions;

use crate::AppState;
use crate::view;
use askama::Template;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use oe_store::Store;
use std::sync::{Arc, MutexGuard};

/// Shared layout data for `base.html`.
pub struct Nav {
    pub active: &'static str,
    pub last_scan: String,
    pub running: bool,
}

impl Nav {
    pub fn new(state: &AppState, store: &Store, active: &'static str) -> Nav {
        let last_scan = match store.last_ok_scan() {
            Ok(Some(s)) => format!(
                "last scan {}",
                view::ago(s.finished_at.unwrap_or(s.started_at))
            ),
            _ => "never scanned".into(),
        };
        Nav {
            active,
            last_scan,
            running: state.progress.snapshot().running,
        }
    }
}

#[derive(Debug)]
pub struct WebError(pub StatusCode, pub String);

impl<E: std::error::Error> From<E> for WebError {
    fn from(e: E) -> Self {
        WebError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    }
}

#[derive(Template)]
#[template(path = "error.html")]
struct ErrorPage<'a> {
    status: u16,
    message: &'a str,
}

impl IntoResponse for WebError {
    fn into_response(self) -> Response {
        if self.0.is_server_error() {
            tracing::error!(error = %self.1, "request failed");
        }
        let body = ErrorPage {
            status: self.0.as_u16(),
            message: &self.1,
        }
        .render()
        .unwrap_or_else(|_| self.1.clone());
        (self.0, Html(body)).into_response()
    }
}

pub type WebResult = Result<Response, WebError>;

pub fn render<T: Template>(t: &T) -> WebResult {
    Ok(Html(t.render()?).into_response())
}

pub fn lock(state: &Arc<AppState>) -> Result<MutexGuard<'_, Store>, WebError> {
    state.store.lock().map_err(|_| {
        WebError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "store lock poisoned".into(),
        )
    })
}

pub async fn not_found() -> WebError {
    WebError(StatusCode::NOT_FOUND, "Page not found".into())
}

/// Trimmed non-empty string param.
pub fn opt(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}
