use super::{Nav, WebResult, lock, render};
use crate::AppState;
use crate::view::{self, DirView, FileView};
use askama::Template;
use axum::extract::State;
use oe_core::human;
use std::sync::Arc;

pub struct CatView {
    pub name: &'static str,
    pub sub: bool,
    pub href: String,
    pub count: String,
    pub size: String,
    pub pct: f64,
    pub cloud_pct: f64,
}

#[derive(Template)]
#[template(path = "stats.html")]
struct StatsPage {
    nav: Nav,
    files: String,
    size: String,
    cloud_pct: f64,
    cloud_files: String,
    cloud_size: String,
    last_scan: String,
    cats: Vec<CatView>,
    largest_files: Vec<FileView>,
    largest_dirs: Vec<DirView>,
    content_indexed: String,
    exact_groups: String,
    exact_redundant: String,
}

pub async fn page(State(state): State<Arc<AppState>>) -> WebResult {
    let store = lock(&state)?;
    let s = store.stats()?;
    let last_scan = match store.last_ok_scan()? {
        Some(sc) => format!(
            "{} ({}, {})",
            view::ts(sc.finished_at),
            sc.kind,
            view::duration(sc.finished_at.unwrap_or(sc.started_at) - sc.started_at)
        ),
        None => "never".into(),
    };
    let cats = s
        .category_rows()
        .iter()
        .map(|c| CatView {
            name: c.filter.as_str(),
            sub: c.filter.is_sub(),
            href: format!("/?{}", view::qs([("cat", c.filter.as_str())])),
            count: human::count(c.count),
            size: human::size(c.size),
            pct: human::pct(c.size, s.size),
            cloud_pct: human::pct(c.dataless, c.count),
        })
        .collect();
    let cs = store.content_stats(
        oe_content::indexer::SUPPORTED_EXTS,
        oe_content::indexer::MAX_FILE_BYTES,
    )?;
    let ex = store.exact_dupe_summary()?;
    let page = StatsPage {
        content_indexed: human::count(cs.indexed),
        exact_groups: human::count(ex.groups),
        exact_redundant: human::size(ex.redundant_bytes),
        nav: Nav::new(&state, &store, "stats"),
        files: human::count(s.files),
        size: human::size(s.size),
        cloud_pct: human::pct(s.dataless, s.files),
        cloud_files: human::count(s.dataless),
        cloud_size: human::size(s.dataless_size),
        last_scan,
        cats,
        largest_files: view::files(&store.largest_files(25)?),
        largest_dirs: store.largest_dirs(25)?.iter().map(DirView::from).collect(),
    };
    render(&page)
}
