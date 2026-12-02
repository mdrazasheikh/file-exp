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
}

pub struct FamilyView {
    pub name: String,
    pub folder: String,
    pub folder_href: String,
    pub files: Vec<FileView>,
}

#[derive(Template)]
#[template(path = "versions.html")]
struct VersionsPage {
    nav: Nav,
    total: String,
    families: Vec<FamilyView>,
    pager: Vec<PageLink>,
}

pub async fn page(State(state): State<Arc<AppState>>, Query(p): Query<Params>) -> WebResult {
    let page_no: u32 = opt(&p.page)
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
        .max(1);
    let store = lock(&state)?;
    let total = store.version_family_count()?;
    let families = store
        .version_families(page_no, PER_PAGE)?
        .into_iter()
        .map(|f| FamilyView {
            name: f.base_stem,
            folder: if f.parent.is_empty() {
                "/".into()
            } else {
                f.parent.clone()
            },
            folder_href: view::browse_href(&f.parent),
            files: view::files(&f.files),
        })
        .collect();
    let pages = (total.div_ceil(u64::from(PER_PAGE)) as u32).max(1);
    let page = VersionsPage {
        nav: Nav::new(&state, &store, "versions"),
        total: human::count(total),
        families,
        pager: view::pager(page_no, pages, |n| format!("/versions?page={n}")),
    };
    render(&page)
}
