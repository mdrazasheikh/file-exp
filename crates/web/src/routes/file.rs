use super::{Nav, WebError, WebResult, lock, render};
use crate::AppState;
use crate::view::{self, FileView};
use askama::Template;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect};
use oe_core::human;
use oe_source::RelPath;
use std::sync::Arc;

#[derive(Template)]
#[template(path = "file.html")]
struct FilePage {
    nav: Nav,
    id: i64,
    f: FileView,
    full_path: String,
    size_exact: String,
    created: String,
    ext: String,
    flags: String,
    first_seen: String,
    same_name_href: String,
    dupes: Vec<FileView>,
    exact_dupes: Vec<FileView>,
    content: String,
    hash: String,
    tags: Vec<FileTag>,
    all_tags: Vec<String>,
    other_formats: Vec<FileView>,
    other_versions: Vec<FileView>,
    co_modified: Vec<FileView>,
    co_modified_total: u64,
    co_window: &'static str,
    similar: Vec<FileView>,
    similar_note: String,
}

pub struct FileTag {
    pub id: i64,
    pub name: String,
    pub href: String,
}

/// "Modified around the same time" window, and the count above which the window is
/// treated as a bulk change (sync, import, unzip) rather than related work.
const CO_WINDOW_SECS: i64 = 600;
const BULK_THRESHOLD: u64 = 20;

pub async fn page(State(state): State<Arc<AppState>>, Path(id): Path<i64>) -> WebResult {
    let store = lock(&state)?;
    let Some(row) = store.file(id)? else {
        return Err(WebError(StatusCode::NOT_FOUND, "File not in index".into()));
    };
    let full_path = RelPath::parse(&row.rec.path)
        .map(|r| state.tree.display_path(&r).display().to_string())
        .unwrap_or_else(|_| row.rec.path.clone());
    let dupes = view::files(&store.probable_dupes_of(&row)?);
    let exact_dupes = view::files(&store.exact_dupes_of(id)?);
    let content = match store.content_state(id)? {
        Some(c) if c.status == "indexed" => format!(
            "Indexed ({} characters) on {}",
            human::count(c.chars),
            view::ts(Some(c.indexed_at))
        ),
        Some(c) if c.status == "empty" => "No text found".into(),
        Some(c) => format!("Could not extract text: {}", c.error.unwrap_or_default()),
        None if row.rec.is_dataless => "Not indexed (cloud-only; never downloaded)".into(),
        None if oe_extract_supported(&row.rec.ext) => "Not indexed yet".into(),
        None => "Not indexed (unsupported type)".into(),
    };
    let hash = store
        .full_hash(id)?
        .map(|h| h.iter().map(|b| format!("{b:02x}")).collect())
        .unwrap_or_default();
    let tags = store
        .tags_for_path(&row.rec.path)?
        .into_iter()
        .map(|t| FileTag {
            id: t.id,
            href: view::tag_href(&t.name),
            name: t.name,
        })
        .collect();
    let all_tags = store.tags()?.into_iter().map(|t| t.name).collect();
    let other_formats = view::files(&store.other_formats(&row)?);
    let other_versions = view::files(&store.other_versions(&row)?);
    let co = store.co_modified(&row, CO_WINDOW_SECS)?;
    let (similar, similar_note) = match &state.semantic {
        Some(engine) => {
            let hits = engine.similar(id, 10);
            let ids: Vec<i64> = hits.iter().map(|h| h.0).collect();
            let score: std::collections::HashMap<i64, f32> = hits.into_iter().collect();
            let mut rows = store.filter_ids(&Default::default(), &ids)?;
            rows.sort_by(|a, b| score[&b.id].total_cmp(&score[&a.id]));
            let views = rows
                .iter()
                .map(|r| {
                    let mut v = FileView::from(r);
                    v.score = format!("{:.0}%", score[&r.id] * 100.0);
                    v
                })
                .collect();
            let basis = if store
                .content_state(id)?
                .is_some_and(|c| c.status == "indexed")
            {
                "by content"
            } else {
                "by name and folder"
            };
            (views, basis.to_string())
        }
        None => (vec![], String::new()),
    };
    let page = FilePage {
        similar,
        similar_note,
        tags,
        all_tags,
        other_formats,
        other_versions,
        co_modified: view::files(&co.files),
        co_modified_total: co.total,
        co_window: "10 minutes",
        nav: Nav::new(&state, &store, ""),
        id,
        f: FileView::from(&row),
        full_path,
        size_exact: format!("{} bytes", human::count(row.rec.size)),
        created: view::ts(row.rec.created),
        ext: row.rec.ext.clone(),
        flags: format!("{:#010x}", row.rec.flags),
        first_seen: view::ts(Some(row.first_seen)),
        same_name_href: format!("/?{}", view::qs([("q", row.rec.stem.as_str())])),
        dupes,
        exact_dupes,
        content,
        hash,
    };
    render(&page)
}

/// Reveal in Finder: runs `/usr/bin/open -R <path>`, which only selects the file in a
/// Finder window. The path comes from the index (by id), never from the request.
pub async fn reveal(State(state): State<Arc<AppState>>, Path(id): Path<i64>) -> WebResult {
    let path = {
        let store = lock(&state)?;
        let Some(row) = store.file(id)? else {
            return Err(WebError(StatusCode::NOT_FOUND, "File not in index".into()));
        };
        let rel = RelPath::parse(&row.rec.path)
            .map_err(|e| WebError(StatusCode::BAD_REQUEST, e.to_string()))?;
        state.tree.display_path(&rel)
    };
    std::process::Command::new("/usr/bin/open")
        .arg("-R")
        .arg(&path)
        .status()
        .map_err(|e| WebError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Redirect::to(&format!("/file/{id}")).into_response())
}

impl FilePage {
    fn co_is_bulk(&self) -> bool {
        self.co_modified_total > BULK_THRESHOLD
    }
}

fn oe_extract_supported(ext: &str) -> bool {
    oe_content::indexer::SUPPORTED_EXTS.contains(&ext)
}
