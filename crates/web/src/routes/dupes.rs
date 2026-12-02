use super::{Nav, WebResult, lock, opt, render};
use crate::AppState;
use crate::view::{self, FileView, PageLink};
use askama::Template;
use axum::extract::{Query, State};
use oe_core::human;
use serde::Deserialize;
use std::sync::Arc;

const PER_PAGE: u32 = 25;

#[derive(Deserialize)]
pub struct Params {
    page: Option<String>,
    /// "exact" (default) | "probable"
    kind: Option<String>,
}

pub struct GroupView {
    pub name: String,
    pub size: String,
    pub count: usize,
    pub waste: String,
    pub hash: String,
    pub files: Vec<FileView>,
}

#[derive(Template)]
#[template(path = "dupes.html")]
struct DupesPage {
    nav: Nav,
    exact: bool,
    exact_groups: String,
    probable_groups: String,
    groups_total: String,
    files_total: String,
    redundant: String,
    groups: Vec<GroupView>,
    pager: Vec<PageLink>,
}

fn waste(size: u64, n: usize) -> String {
    human::size(size * (n as u64).saturating_sub(1))
}

pub async fn page(State(state): State<Arc<AppState>>, Query(p): Query<Params>) -> WebResult {
    let page_no: u32 = opt(&p.page)
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
        .max(1);
    let exact = opt(&p.kind) != Some("probable");
    let store = lock(&state)?;
    let exact_sum = store.exact_dupe_summary()?;
    let probable_sum = store.dupe_summary()?;
    let summary = if exact { exact_sum } else { probable_sum };
    let groups: Vec<GroupView> = if exact {
        store
            .exact_dupe_groups(page_no, PER_PAGE)?
            .iter()
            .map(|g| GroupView {
                name: g
                    .files
                    .first()
                    .map(|f| f.rec.name.clone())
                    .unwrap_or_default(),
                size: human::size(g.size),
                count: g.files.len(),
                waste: waste(g.size, g.files.len()),
                hash: g.hash.iter().take(8).map(|b| format!("{b:02x}")).collect(),
                files: view::files(&g.files),
            })
            .collect()
    } else {
        store
            .dupe_groups(page_no, PER_PAGE)?
            .iter()
            .map(|g| GroupView {
                name: g.name_norm.clone(),
                size: human::size(g.size),
                count: g.files.len(),
                waste: waste(g.size, g.files.len()),
                hash: String::new(),
                files: view::files(&g.files),
            })
            .collect()
    };
    let pages = (summary.groups.div_ceil(u64::from(PER_PAGE)) as u32).max(1);
    let kind = if exact { "exact" } else { "probable" };
    let page = DupesPage {
        nav: Nav::new(&state, &store, "dupes"),
        exact,
        exact_groups: human::count(exact_sum.groups),
        probable_groups: human::count(probable_sum.groups),
        groups_total: human::count(summary.groups),
        files_total: human::count(summary.files),
        redundant: human::size(summary.redundant_bytes),
        groups,
        pager: view::pager(page_no, pages, |n| format!("/dupes?kind={kind}&page={n}")),
    };
    render(&page)
}
