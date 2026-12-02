//! Tags: stored only in our DB (CLAUDE.md rule 2 — never written to source files).

use super::{Nav, WebError, WebResult, lock, render};
use crate::AppState;
use crate::view;
use askama::Template;
use axum::Form;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect};
use oe_core::human;
use oe_store::valid_tag_name;
use serde::Deserialize;
use std::sync::Arc;

pub struct TagView {
    pub id: i64,
    pub name: String,
    pub count: String,
    pub missing: u64,
    pub search_href: String,
    pub missing_paths: Vec<String>,
}

#[derive(Template)]
#[template(path = "tags.html")]
struct TagsPage {
    nav: Nav,
    tags: Vec<TagView>,
}

pub async fn page(State(state): State<Arc<AppState>>) -> WebResult {
    let store = lock(&state)?;
    let mut tags = vec![];
    for t in store.tags()? {
        let missing_paths = if t.missing > 0 {
            store
                .missing_tagged_paths(t.id)?
                .into_iter()
                .take(50)
                .map(|p| p.path)
                .collect()
        } else {
            vec![]
        };
        tags.push(TagView {
            id: t.id,
            search_href: format!("/?{}", view::qs([("tag", t.name.as_str())])),
            name: t.name,
            count: human::count(t.count),
            missing: t.missing,
            missing_paths,
        });
    }
    let page = TagsPage {
        nav: Nav::new(&state, &store, "tags"),
        tags,
    };
    render(&page)
}

#[derive(Deserialize)]
pub struct NameForm {
    name: String,
}

fn bad_request(msg: impl Into<String>) -> WebError {
    WebError(StatusCode::BAD_REQUEST, msg.into())
}

fn checked(name: &str) -> Result<String, WebError> {
    valid_tag_name(name).map_err(bad_request)
}

/// Only redirect to local paths (no open redirects).
fn safe_back(back: Option<&str>, fallback: &str) -> String {
    match back {
        Some(b) if b.starts_with('/') && !b.starts_with("//") && !b.contains('\\') => b.into(),
        _ => fallback.into(),
    }
}

pub async fn add_to_file(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Form(f): Form<NameForm>,
) -> WebResult {
    let name = checked(&f.name)?;
    let mut store = lock(&state)?;
    let Some(row) = store.file(id)? else {
        return Err(WebError(StatusCode::NOT_FOUND, "File not in index".into()));
    };
    store.add_tag(&[row.rec.path], &name)?;
    Ok(Redirect::to(&format!("/file/{id}")).into_response())
}

pub async fn remove_from_file(
    State(state): State<Arc<AppState>>,
    Path((id, tag_id)): Path<(i64, i64)>,
) -> WebResult {
    let mut store = lock(&state)?;
    let Some(row) = store.file(id)? else {
        return Err(WebError(StatusCode::NOT_FOUND, "File not in index".into()));
    };
    store.remove_tag(&row.rec.path, tag_id)?;
    Ok(Redirect::to(&format!("/file/{id}")).into_response())
}

/// Bulk tag from search results. Body: repeated `ids`, `name`, optional `back`.
/// Parsed by hand because repeated keys are not supported by `Form<T>`.
pub async fn bulk(State(state): State<Arc<AppState>>, body: Bytes) -> WebResult {
    let pairs: Vec<(String, String)> =
        serde_urlencoded::from_bytes(&body).map_err(|e| bad_request(e.to_string()))?;
    let mut ids = vec![];
    let (mut name, mut back) = (String::new(), None);
    for (k, v) in pairs {
        match k.as_str() {
            "ids" => ids.push(v.parse::<i64>().map_err(|e| bad_request(e.to_string()))?),
            "name" => name = v,
            "back" => back = Some(v),
            _ => {}
        }
    }
    let name = checked(&name)?;
    if ids.is_empty() {
        return Err(bad_request(
            "No files selected — tick the boxes next to the files to tag.",
        ));
    }
    if ids.len() > 1000 {
        return Err(bad_request("Too many files selected"));
    }
    let mut store = lock(&state)?;
    let mut paths = vec![];
    for id in ids {
        if let Some(r) = store.file(id)? {
            paths.push(r.rec.path);
        }
    }
    store.add_tag(&paths, &name)?;
    Ok(Redirect::to(&safe_back(back.as_deref(), "/")).into_response())
}

pub async fn rename(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Form(f): Form<NameForm>,
) -> WebResult {
    let name = checked(&f.name)?;
    lock(&state)?.rename_tag(id, &name)?;
    Ok(Redirect::to("/tags").into_response())
}

pub async fn delete(State(state): State<Arc<AppState>>, Path(id): Path<i64>) -> WebResult {
    lock(&state)?.delete_tag(id)?;
    Ok(Redirect::to("/tags").into_response())
}

pub async fn forget_missing(State(state): State<Arc<AppState>>, Path(id): Path<i64>) -> WebResult {
    lock(&state)?.forget_missing(id)?;
    Ok(Redirect::to("/tags").into_response())
}

#[cfg(test)]
mod tests {
    use super::safe_back;

    #[test]
    fn back_is_local_only() {
        assert_eq!(safe_back(Some("/?q=x&page=2"), "/"), "/?q=x&page=2");
        assert_eq!(safe_back(Some("//evil.com"), "/"), "/");
        assert_eq!(safe_back(Some("https://evil.com"), "/"), "/");
        assert_eq!(safe_back(Some("/\\evil.com"), "/"), "/");
        assert_eq!(safe_back(None, "/x"), "/x");
    }
}
