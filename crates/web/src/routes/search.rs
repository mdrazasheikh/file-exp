use super::{Nav, WebResult, lock, opt, render};
use crate::AppState;
use crate::view::{self, FileView, PageLink};
use askama::Template;
use axum::extract::{Query, State};
use oe_core::{Category, human};
use oe_store::{SearchQuery, SortKey};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const PER_PAGE: u32 = 50;

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Params {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub q: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cat: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_mb: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_mb: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// "cloud" | "local" | empty
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<String>,
    /// "asc" | "desc"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// "content" = full-text search over file contents; otherwise names & paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

fn mb(s: Option<&str>) -> Option<u64> {
    s.and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|v| (v * 1024.0 * 1024.0) as u64)
}

/// `YYYY-MM-DD` (local time) -> unix seconds at start of day, or end of day if `end`.
fn day(s: Option<&str>, end: bool) -> Option<i64> {
    let d: jiff::civil::Date = s?.parse().ok()?;
    let z = d.to_zoned_datetime(jiff::tz::TimeZone::system()).ok()?;
    let z = if end { z.tomorrow().ok()? } else { z };
    Some(z.timestamp().as_second() - i64::from(end))
}

impl Params {
    pub fn to_query(&self) -> SearchQuery {
        SearchQuery {
            text: opt(&self.q).unwrap_or("").to_string(),
            category: opt(&self.cat).and_then(|c| c.parse::<Category>().ok()),
            ext: opt(&self.ext).map(str::to_string),
            min_size: mb(opt(&self.min_mb)),
            max_size: mb(opt(&self.max_mb)),
            modified_from: day(opt(&self.from), false),
            modified_to: day(opt(&self.to), true),
            folder: opt(&self.folder).map(str::to_string),
            parent: None,
            tag: opt(&self.tag).map(str::to_string),
            dataless: match opt(&self.avail) {
                Some("cloud") => Some(true),
                Some("local") => Some(false),
                _ => None,
            },
            sort: SortKey::parse(opt(&self.sort).unwrap_or("name")),
            desc: opt(&self.dir) == Some("desc"),
            page: opt(&self.page).and_then(|p| p.parse().ok()).unwrap_or(1),
            per_page: PER_PAGE,
        }
    }

    fn href(&self, f: impl FnOnce(&mut Params)) -> String {
        let mut p = self.clone();
        f(&mut p);
        format!("/?{}", view::qs(&p))
    }
}

pub struct SortHeader {
    pub label: &'static str,
    pub href: String,
    pub arrow: &'static str,
}

#[derive(Template)]
#[template(path = "search.html")]
struct SearchPage {
    nav: Nav,
    p: Params,
    categories: Vec<&'static str>,
    headers: Vec<SortHeader>,
    files: Vec<FileView>,
    total: String,
    pager: Vec<PageLink>,
    has_filters: bool,
    content_mode: bool,
    meaning_mode: bool,
    note: String,
    all_tags: Vec<String>,
    /// Current URL (for returning after bulk tagging).
    back: String,
}

/// Max content hits considered (then filtered, sorted and paginated).
const CONTENT_TOP: usize = 2000;

fn sort_rows(rows: &mut [oe_store::FileRow], key: SortKey, desc: bool) {
    rows.sort_by(|a, b| {
        let (a, b) = (&a.rec, &b.rec);
        let o = match key {
            SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortKey::Folder => a.parent.to_lowercase().cmp(&b.parent.to_lowercase()),
            SortKey::Size => a.size.cmp(&b.size),
            SortKey::Modified => a.modified.cmp(&b.modified),
            SortKey::Category => a.category.as_str().cmp(b.category.as_str()),
        };
        if desc { o.reverse() } else { o }
    });
}

/// Max semantic hits considered: similarity has a long, meaningless tail.
const MEANING_TOP: usize = 200;

/// Rows for ranked ids, filtered by the non-text filters, ordered by rank (or by an explicit
/// column sort), then paginated.
fn ranked_page(
    store: &oe_store::Store,
    q: &oe_store::SearchQuery,
    explicit_sort: bool,
    ranked_ids: &[i64],
) -> Result<oe_store::Page<oe_store::FileRow>, super::WebError> {
    let rank: std::collections::HashMap<i64, usize> = ranked_ids
        .iter()
        .enumerate()
        .map(|(i, id)| (*id, i))
        .collect();
    let mut rows = store.filter_ids(q, ranked_ids)?;
    if explicit_sort {
        sort_rows(&mut rows, q.sort, q.desc);
    } else {
        rows.sort_by_key(|r| rank.get(&r.id).copied().unwrap_or(usize::MAX));
    }
    let total = rows.len() as u64;
    let per_page = q.per_page as usize;
    let start = (q.page.max(1) as usize - 1) * per_page;
    Ok(oe_store::Page {
        items: rows.into_iter().skip(start).take(per_page).collect(),
        total,
        page: q.page.max(1),
        per_page: q.per_page,
    })
}

pub async fn page(State(state): State<Arc<AppState>>, Query(p): Query<Params>) -> WebResult {
    let q = p.to_query();
    let mode = opt(&p.mode).unwrap_or("");
    let content_mode = mode == "content";
    let meaning_mode = mode == "meaning";
    let ranked_mode = content_mode || meaning_mode;
    let store = lock(&state)?;
    let mut note = String::new();
    let mut scores: std::collections::HashMap<i64, f32> = Default::default();
    let (res, snippets) = if meaning_mode && !q.text.trim().is_empty() {
        match &state.semantic {
            Some(engine) => {
                let hits = engine.search(&q.text, MEANING_TOP).map_err(|e| {
                    super::WebError(axum::http::StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
                })?;
                let ids: Vec<i64> = hits.iter().map(|h| h.0).collect();
                scores = hits.into_iter().collect();
                note = format!(
                    "top {} by meaning (names of all files + text of local documents)",
                    MEANING_TOP
                );
                (
                    ranked_page(&store, &q, opt(&p.sort).is_some(), &ids)?,
                    Default::default(),
                )
            }
            None => {
                note = "Semantic search needs the embedding model — see the Scan page.".into();
                (
                    oe_store::Page {
                        items: vec![],
                        total: 0,
                        page: 1,
                        per_page: q.per_page,
                    },
                    Default::default(),
                )
            }
        }
    } else if content_mode && !q.text.trim().is_empty() {
        let (count, hits) = state.content.search(&q.text, CONTENT_TOP)?;
        if count > CONTENT_TOP {
            note = format!(
                "{} documents match; showing the {} most relevant.",
                human::count(count as u64),
                human::count(CONTENT_TOP as u64)
            );
        }
        let ids: Vec<i64> = hits.iter().map(|h| h.file_id).collect();
        let page = ranked_page(&store, &q, opt(&p.sort).is_some(), &ids)?;
        let items = page.items;
        let total = page.total;
        let page_ids: Vec<i64> = items.iter().map(|r| r.id).collect();
        let snippets: std::collections::HashMap<i64, String> = state
            .content
            .snippets(&q.text, &page_ids)?
            .into_iter()
            .collect();
        (
            oe_store::Page {
                items,
                total,
                page: q.page.max(1),
                per_page: q.per_page,
            },
            snippets,
        )
    } else {
        if content_mode {
            note = "Enter words to search inside file contents.".into();
        }
        if meaning_mode {
            note = "Describe what you are looking for, in any language.".into();
        }
        (store.search(&q)?, Default::default())
    };
    let headers = [
        ("Name", SortKey::Name),
        ("Folder", SortKey::Folder),
        ("Size", SortKey::Size),
        ("Modified", SortKey::Modified),
        ("Category", SortKey::Category),
    ]
    .into_iter()
    .map(|(label, key)| {
        let active = q.sort == key && !(ranked_mode && opt(&p.sort).is_none());
        let next_desc = if active {
            !q.desc
        } else {
            matches!(key, SortKey::Size | SortKey::Modified)
        };
        SortHeader {
            label,
            href: p.href(|p| {
                p.sort = Some(key.as_str().into());
                p.dir = Some(if next_desc { "desc" } else { "asc" }.into());
                p.page = None;
            }),
            arrow: match (active, q.desc) {
                (false, _) => "",
                (true, false) => " ▲",
                (true, true) => " ▼",
            },
        }
    })
    .collect();
    let pager = view::pager(res.page, res.page_count(), |n| {
        p.href(|p| p.page = Some(n.to_string()))
    });
    let has_filters = [
        &p.cat, &p.ext, &p.min_mb, &p.max_mb, &p.from, &p.to, &p.folder, &p.avail,
    ]
    .iter()
    .any(|v| opt(v).is_some());
    let paths: Vec<&str> = res.items.iter().map(|r| r.rec.path.as_str()).collect();
    let tags_by_path = store.tags_for_paths(&paths)?;
    let all_tags = store.tags()?.into_iter().map(|t| t.name).collect();
    let back = format!("/?{}", view::qs(&p));
    let page = SearchPage {
        all_tags,
        back,
        nav: Nav::new(&state, &store, "search"),
        categories: Category::ALL.iter().map(|c| c.as_str()).collect(),
        headers,
        files: res
            .items
            .iter()
            .map(|r| {
                let mut v = FileView::from(r);
                v.snippet = snippets.get(&r.id).cloned().unwrap_or_default();
                v.score = scores
                    .get(&r.id)
                    .map(|s| format!("{:.0}%", s * 100.0))
                    .unwrap_or_default();
                v.tags = view::chips(tags_by_path.get(&r.rec.path).map_or(&[][..], |v| v));
                v
            })
            .collect(),
        total: human::count(res.total),
        pager,
        has_filters,
        content_mode,
        meaning_mode,
        note,
        p,
    };
    render(&page)
}
