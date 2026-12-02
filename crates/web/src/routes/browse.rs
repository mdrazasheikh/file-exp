use super::{Nav, WebError, WebResult, lock, opt, render};
use crate::AppState;
use crate::view::{self, Crumb, DirView, FileView, PageLink};
use askama::Template;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use oe_core::human;
use oe_store::{SearchQuery, SortKey};
use serde::Deserialize;
use std::sync::Arc;

#[derive(Deserialize)]
pub struct Params {
    path: Option<String>,
    page: Option<String>,
}

#[derive(Template)]
#[template(path = "browse.html")]
struct BrowsePage {
    nav: Nav,
    crumbs: Vec<Crumb>,
    summary: String,
    search_href: String,
    dirs: Vec<DirView>,
    files: Vec<FileView>,
    pager: Vec<PageLink>,
}

pub async fn page(State(state): State<Arc<AppState>>, Query(p): Query<Params>) -> WebResult {
    let path = opt(&p.path).unwrap_or("").trim_matches('/').to_string();
    let page_no = opt(&p.page).and_then(|v| v.parse().ok()).unwrap_or(1);
    let store = lock(&state)?;
    let Some(dir) = store.dir(&path)? else {
        return Err(WebError(
            StatusCode::NOT_FOUND,
            format!("Folder not indexed: {path}"),
        ));
    };
    let dirs = store.subdirs(&path)?;
    let files = store.search(&SearchQuery {
        parent: Some(path.clone()),
        sort: SortKey::Name,
        page: page_no,
        per_page: 100,
        ..Default::default()
    })?;
    let summary = format!(
        "{} files · {} · {}% cloud-only (including subfolders)",
        human::count(dir.file_count),
        human::size(dir.total_size),
        human::pct(dir.dataless_count, dir.file_count)
    );
    let pager = view::pager(files.page, files.page_count(), |n| {
        format!(
            "/browse?{}",
            view::qs([("path", path.as_str()), ("page", &n.to_string())])
        )
    });
    let page = BrowsePage {
        nav: Nav::new(&state, &store, "browse"),
        crumbs: view::crumbs(&path),
        summary,
        search_href: format!("/?{}", view::qs([("folder", path.as_str())])),
        dirs: dirs.iter().map(DirView::from).collect(),
        files: view::files(&files.items),
        pager,
    };
    render(&page)
}
