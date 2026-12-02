//! View-model helpers: everything templates show is pre-formatted here.

use oe_core::human;
use oe_store::{DirRow, FileRow};
use serde::Serialize;

pub fn ts(t: Option<i64>) -> String {
    let Some(t) = t else { return String::new() };
    match jiff::Timestamp::from_second(t) {
        Ok(ts) => ts
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%Y-%m-%d %H:%M")
            .to_string(),
        Err(_) => String::new(),
    }
}

pub fn duration(secs: i64) -> String {
    match secs {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m{:02}s", s / 60, s % 60),
        s => format!("{}h{:02}m", s / 3600, (s % 3600) / 60),
    }
}

pub fn ago(t: i64) -> String {
    let now = jiff::Timestamp::now().as_second();
    let d = (now - t).max(0);
    match d {
        d if d < 60 => "just now".into(),
        d if d < 3600 => format!("{} min ago", d / 60),
        d if d < 86_400 => format!("{} h ago", d / 3600),
        d => format!("{} days ago", d / 86_400),
    }
}

/// Encode a query string from key/value pairs.
pub fn qs<T: Serialize>(v: T) -> String {
    serde_urlencoded::to_string(v).unwrap_or_default()
}

pub fn browse_href(path: &str) -> String {
    if path.is_empty() {
        "/browse".into()
    } else {
        format!("/browse?{}", qs([("path", path)]))
    }
}

pub struct TagChip {
    pub name: String,
    pub href: String,
}

pub fn chips(names: &[String]) -> Vec<TagChip> {
    names
        .iter()
        .map(|n| TagChip {
            name: n.clone(),
            href: tag_href(n),
        })
        .collect()
}

pub struct FileView {
    pub id: i64,
    pub href: String,
    pub name: String,
    pub path: String,
    pub folder: String,
    pub folder_href: String,
    pub size: String,
    pub modified: String,
    pub category: String,
    pub cloud: bool,
    /// Content-search snippet: already HTML-escaped by tantivy, highlights in `<mark>`.
    pub snippet: String,
    /// User tags (from our DB), shown as chips.
    pub tags: Vec<TagChip>,
    /// Semantic similarity, e.g. "84%" (empty outside meaning search / similar files).
    pub score: String,
}

impl From<&FileRow> for FileView {
    fn from(f: &FileRow) -> Self {
        FileView {
            id: f.id,
            href: format!("/file/{}", f.id),
            name: f.rec.name.clone(),
            path: f.rec.path.clone(),
            folder: if f.rec.parent.is_empty() {
                "/".into()
            } else {
                f.rec.parent.clone()
            },
            folder_href: browse_href(&f.rec.parent),
            size: human::size(f.rec.size),
            modified: ts(f.rec.modified),
            category: f.rec.category.as_str().into(),
            cloud: f.rec.is_dataless,
            snippet: String::new(),
            tags: vec![],
            score: String::new(),
        }
    }
}

pub fn files(rows: &[FileRow]) -> Vec<FileView> {
    rows.iter().map(FileView::from).collect()
}

pub struct DirView {
    pub href: String,
    pub name: String,
    pub path: String,
    pub files: String,
    pub size: String,
    pub cloud_pct: String,
}

impl From<&DirRow> for DirView {
    fn from(d: &DirRow) -> Self {
        DirView {
            href: browse_href(&d.path),
            name: d.name.clone(),
            path: d.path.clone(),
            files: human::count(d.file_count),
            size: human::size(d.total_size),
            cloud_pct: format!("{}%", human::pct(d.dataless_count, d.file_count)),
        }
    }
}

pub struct PageLink {
    pub label: String,
    pub href: Option<String>,
    pub current: bool,
}

/// Compact pager: « ‹ 1 … 4 5 [6] 7 8 … 20 › »
pub fn pager(page: u32, pages: u32, href: impl Fn(u32) -> String) -> Vec<PageLink> {
    if pages <= 1 {
        return vec![];
    }
    let mut out = vec![];
    let link = |label: String, p: u32, enabled: bool| PageLink {
        label,
        href: enabled.then(|| href(p)),
        current: false,
    };
    out.push(link("‹ Prev".into(), page.saturating_sub(1), page > 1));
    let lo = page.saturating_sub(2).max(1);
    let hi = (page + 2).min(pages);
    if lo > 1 {
        out.push(link("1".into(), 1, true));
        if lo > 2 {
            out.push(link("…".into(), 0, false));
        }
    }
    for p in lo..=hi {
        out.push(PageLink {
            label: p.to_string(),
            href: Some(href(p)),
            current: p == page,
        });
    }
    if hi < pages {
        if hi < pages - 1 {
            out.push(link("…".into(), 0, false));
        }
        out.push(link(pages.to_string(), pages, true));
    }
    out.push(link("Next ›".into(), page + 1, page < pages));
    out
}

pub struct Crumb {
    pub name: String,
    pub href: String,
}

pub fn crumbs(path: &str) -> Vec<Crumb> {
    let mut out = vec![Crumb {
        name: "OneDrive".into(),
        href: browse_href(""),
    }];
    let mut acc = String::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        if !acc.is_empty() {
            acc.push('/');
        }
        acc.push_str(part);
        out.push(Crumb {
            name: part.into(),
            href: browse_href(&acc),
        });
    }
    out
}

pub fn tag_href(name: &str) -> String {
    format!("/?{}", qs([("tag", name)]))
}
