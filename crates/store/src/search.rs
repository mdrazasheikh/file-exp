use crate::files::{FILE_COLS, FileRow, file_row};
use crate::{Result, Store};
use oe_core::CategoryFilter;
use oe_core::normalize::nfc_lower;
use rusqlite::params_from_iter;
use rusqlite::types::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortKey {
    #[default]
    Name,
    Folder,
    Size,
    Modified,
    Category,
}

impl SortKey {
    pub fn parse(s: &str) -> SortKey {
        match s {
            "folder" => SortKey::Folder,
            "size" => SortKey::Size,
            "modified" => SortKey::Modified,
            "category" => SortKey::Category,
            _ => SortKey::Name,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SortKey::Name => "name",
            SortKey::Folder => "folder",
            SortKey::Size => "size",
            SortKey::Modified => "modified",
            SortKey::Category => "category",
        }
    }

    fn column(self) -> &'static str {
        match self {
            SortKey::Name => "name COLLATE NOCASE",
            SortKey::Folder => "parent COLLATE NOCASE",
            SortKey::Size => "size",
            SortKey::Modified => "modified",
            // Same order as `Category::label`: subcategories stay together.
            SortKey::Category => {
                "CASE category
                   WHEN 'documents' THEN 'documents › text'
                   WHEN 'pdfs' THEN 'documents › pdfs'
                   WHEN 'presentations' THEN 'documents › presentations'
                   WHEN 'spreadsheets' THEN 'documents › spreadsheets'
                   ELSE category END"
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SearchQuery {
    /// Free text; every whitespace-separated term must appear in the relative path.
    pub text: String,
    pub category: Option<CategoryFilter>,
    pub ext: Option<String>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    pub modified_from: Option<i64>,
    pub modified_to: Option<i64>,
    /// Folder prefix (relative path); includes subfolders.
    pub folder: Option<String>,
    /// Exact parent folder (no subfolders); "" = root.
    pub parent: Option<String>,
    /// Only files with this tag (case-insensitive).
    pub tag: Option<String>,
    /// Some(true) = only cloud-only, Some(false) = only local.
    pub dataless: Option<bool>,
    pub sort: SortKey,
    pub desc: bool,
    /// 1-based.
    pub page: u32,
    pub per_page: u32,
}

#[derive(Debug, Clone)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: u64,
    pub page: u32,
    pub per_page: u32,
}

impl<T> Page<T> {
    pub fn page_count(&self) -> u32 {
        (self.total.div_ceil(u64::from(self.per_page.max(1))) as u32).max(1)
    }
}

#[derive(Debug, Clone)]
pub struct DupeGroup {
    pub name_norm: String,
    pub size: u64,
    pub files: Vec<FileRow>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DupeSummary {
    pub groups: u64,
    pub files: u64,
    /// Bytes that would be freed by keeping one file per group (informational only).
    pub redundant_bytes: u64,
}

fn like_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Builds the WHERE clause + params for a search.
fn where_clause(q: &SearchQuery) -> (String, Vec<Value>) {
    let mut conds: Vec<String> = vec![];
    let mut params: Vec<Value> = vec![];
    let mut fts_terms = vec![];
    for term in nfc_lower(&q.text).split_whitespace() {
        if term.chars().count() >= 3 {
            fts_terms.push(format!("\"{}\"", term.replace('"', "\"\"")));
        } else {
            conds.push("path_norm LIKE ? ESCAPE '\\'".into());
            params.push(Value::Text(format!("%{}%", like_escape(term))));
        }
    }
    if !fts_terms.is_empty() {
        conds.push("id IN (SELECT rowid FROM files_fts WHERE files_fts MATCH ?)".into());
        params.push(Value::Text(fts_terms.join(" ")));
    }
    if let Some(c) = q.category {
        let cats = c.categories();
        conds.push(format!(
            "category IN ({})",
            vec!["?"; cats.len()].join(", ")
        ));
        params.extend(cats.iter().map(|c| Value::Text(c.as_str().into())));
    }
    if let Some(e) = &q.ext {
        conds.push("ext = ?".into());
        params.push(Value::Text(e.trim_start_matches('.').to_lowercase()));
    }
    if let Some(v) = q.min_size {
        conds.push("size >= ?".into());
        params.push(Value::Integer(v as i64));
    }
    if let Some(v) = q.max_size {
        conds.push("size <= ?".into());
        params.push(Value::Integer(v as i64));
    }
    if let Some(v) = q.modified_from {
        conds.push("modified >= ?".into());
        params.push(Value::Integer(v));
    }
    if let Some(v) = q.modified_to {
        conds.push("modified <= ?".into());
        params.push(Value::Integer(v));
    }
    if let Some(f) = q.folder.as_deref().map(|f| f.trim_matches('/'))
        && !f.is_empty()
    {
        conds.push("(parent = ? OR substr(parent, 1, length(?) + 1) = ? || '/')".into());
        params.extend([
            Value::Text(f.into()),
            Value::Text(f.into()),
            Value::Text(f.into()),
        ]);
    }
    if let Some(p) = &q.parent {
        conds.push("parent = ?".into());
        params.push(Value::Text(p.clone()));
    }
    if let Some(t) = &q.tag {
        conds.push(
            "path IN (SELECT ft.path FROM file_tags ft JOIN tags t ON t.id = ft.tag_id
                      WHERE t.name = ?)"
                .into(),
        );
        params.push(Value::Text(t.clone()));
    }
    if let Some(d) = q.dataless {
        conds.push("is_dataless = ?".into());
        params.push(Value::Integer(i64::from(d)));
    }
    let sql = if conds.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", conds.join(" AND "))
    };
    (sql, params)
}

impl Store {
    pub fn search(&self, q: &SearchQuery) -> Result<Page<FileRow>> {
        let (where_sql, params) = where_clause(q);
        let total: u64 = self.conn.query_row(
            &format!("SELECT count(*) FROM files {where_sql}"),
            params_from_iter(params.iter()),
            |r| r.get(0),
        )?;
        let per_page = q.per_page.clamp(1, 500);
        let page = q.page.max(1);
        let dir = if q.desc { "DESC" } else { "ASC" };
        let sql = format!(
            "SELECT {FILE_COLS} FROM files {where_sql} ORDER BY {} {dir}, path LIMIT {} OFFSET {}",
            q.sort.column(),
            per_page,
            u64::from(page - 1) * u64::from(per_page)
        );
        let mut st = self.conn.prepare(&sql)?;
        let items = st
            .query_map(params_from_iter(params.iter()), file_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Page {
            items,
            total,
            page,
            per_page,
        })
    }

    /// Rows for `ids` (e.g. content-search hits) that also match the non-text filters of `q`.
    /// Unordered; `q.text`, paging and sorting are ignored.
    pub fn filter_ids(&self, q: &SearchQuery, ids: &[i64]) -> Result<Vec<FileRow>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let filters = SearchQuery {
            text: String::new(),
            ..q.clone()
        };
        let (where_sql, mut params) = where_clause(&filters);
        let ph = vec!["?"; ids.len()].join(",");
        let sql = if where_sql.is_empty() {
            format!("SELECT {FILE_COLS} FROM files WHERE id IN ({ph})")
        } else {
            format!("SELECT {FILE_COLS} FROM files {where_sql} AND id IN ({ph})")
        };
        params.extend(ids.iter().map(|&i| Value::Integer(i)));
        let mut st = self.conn.prepare(&sql)?;
        let rows = st
            .query_map(params_from_iter(params.iter()), file_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Other files with the same size and normalized name (probable duplicates of `f`).
    pub fn probable_dupes_of(&self, f: &FileRow) -> Result<Vec<FileRow>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {FILE_COLS} FROM files WHERE size=?1 AND name_norm=?2 AND id<>?3 AND size>0
             ORDER BY path LIMIT 100"
        ))?;
        let rows = st
            .query_map(
                rusqlite::params![f.rec.size, f.rec.name_norm, f.id],
                file_row,
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn dupe_summary(&self) -> Result<DupeSummary> {
        Ok(self.conn.query_row(
            "SELECT count(*), coalesce(sum(n), 0), coalesce(sum(size * (n - 1)), 0) FROM (
               SELECT size, count(*) AS n FROM files WHERE size > 0
               GROUP BY size, name_norm HAVING n > 1)",
            [],
            |r| {
                Ok(DupeSummary {
                    groups: r.get(0)?,
                    files: r.get(1)?,
                    redundant_bytes: r.get(2)?,
                })
            },
        )?)
    }

    /// Probable duplicates: same size AND same normalized name. Largest waste first.
    pub fn dupe_groups(&self, page: u32, per_page: u32) -> Result<Vec<DupeGroup>> {
        let per_page = per_page.clamp(1, 200);
        let offset = u64::from(page.max(1) - 1) * u64::from(per_page);
        let mut st = self.conn.prepare(
            "SELECT size, name_norm FROM files WHERE size > 0
             GROUP BY size, name_norm HAVING count(*) > 1
             ORDER BY size * (count(*) - 1) DESC, name_norm LIMIT ?1 OFFSET ?2",
        )?;
        let keys: Vec<(u64, String)> = st
            .query_map(rusqlite::params![per_page, offset], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut members = self.conn.prepare(&format!(
            "SELECT {FILE_COLS} FROM files WHERE size=?1 AND name_norm=?2 ORDER BY modified DESC"
        ))?;
        let mut groups = Vec::with_capacity(keys.len());
        for (size, name_norm) in keys {
            let files = members
                .query_map(rusqlite::params![size, name_norm], file_row)?
                .collect::<rusqlite::Result<_>>()?;
            groups.push(DupeGroup {
                name_norm,
                size,
                files,
            });
        }
        Ok(groups)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ScanKind, files::tests::rec};
    use oe_core::Category;

    fn store() -> Store {
        let mut s = Store::open_in_memory().unwrap();
        let id = s.begin_scan(ScanKind::Full).unwrap();
        s.upsert_batch(
            id,
            &[
                rec("Work/Finance/Q3 Report.docx", 100, 10),
                rec("Work/Finance/old/Q3 Report (1).docx", 100, 5),
                rec("Desktop/Q3 report.DOCX", 100, 1),
                rec("Desktop/Q3 report.pdf", 100, 1),
                rec("Photos/Cafe\u{301}.jpg", 5000, 20),
                rec("a b.txt", 1, 1),
            ],
        )
        .unwrap();
        s
    }

    fn q(text: &str) -> SearchQuery {
        SearchQuery {
            text: text.into(),
            per_page: 50,
            ..Default::default()
        }
    }

    #[test]
    fn text_search_uses_fts_and_like() {
        let s = store();
        assert_eq!(s.search(&q("report")).unwrap().total, 4);
        assert_eq!(s.search(&q("REPORT finance")).unwrap().total, 2);
        assert_eq!(s.search(&q("q3")).unwrap().total, 4); // < 3 chars -> LIKE
        assert_eq!(s.search(&q("caf\u{e9}")).unwrap().total, 1); // NFD stored, NFC query
        assert_eq!(s.search(&q("a_b")).unwrap().total, 0); // '_' is literal
        assert_eq!(s.search(&q("")).unwrap().total, 6);
    }

    #[test]
    fn filters_and_sorting() {
        let s = store();
        let mut sq = q("");
        sq.category = Some(CategoryFilter::One(Category::Documents));
        sq.folder = Some("Work".into());
        assert_eq!(s.search(&sq).unwrap().total, 2);

        let mut sq = q("");
        sq.min_size = Some(1000);
        assert_eq!(s.search(&sq).unwrap().items[0].rec.ext, "jpg");

        let mut sq = q("");
        sq.sort = SortKey::Size;
        sq.desc = true;
        sq.per_page = 2;
        sq.page = 3;
        let p = s.search(&sq).unwrap();
        assert_eq!(p.page_count(), 3);
        assert_eq!(p.items.len(), 2);
        assert_eq!(p.items[1].rec.size, 1);
    }

    #[test]
    fn documents_group_filter_and_category_order() {
        let s = store();
        let mut sq = q("");
        sq.category = Some(CategoryFilter::AllDocuments);
        assert_eq!(s.search(&sq).unwrap().total, 5);

        let mut sq = q("");
        sq.sort = SortKey::Category;
        let items = s.search(&sq).unwrap().items;
        let labels: Vec<_> = items.iter().map(|r| r.rec.category.label()).collect();
        assert!(labels.is_sorted(), "{labels:?}");
        // SQL and `Category::label` must agree for every category.
        for c in Category::ALL {
            let sql = format!(
                "SELECT {} FROM (SELECT ?1 AS category)",
                SortKey::Category.column()
            );
            let label: String = s.conn.query_row(&sql, [c.as_str()], |r| r.get(0)).unwrap();
            assert_eq!(label, c.label());
        }
    }

    #[test]
    fn finds_probable_dupes() {
        let s = store();
        let sum = s.dupe_summary().unwrap();
        assert_eq!((sum.groups, sum.files, sum.redundant_bytes), (1, 3, 200));
        let g = s.dupe_groups(1, 10).unwrap();
        assert_eq!(g[0].name_norm, "q3 report.docx");
        assert_eq!(g[0].files.len(), 3);
        assert_eq!(s.probable_dupes_of(&g[0].files[0]).unwrap().len(), 2);
    }

    #[test]
    fn filters_id_sets() {
        let s = store();
        let all: Vec<i64> = (1..=6).collect();
        let mut sq = q("ignored text");
        assert_eq!(s.filter_ids(&sq, &all).unwrap().len(), 6);
        sq.category = Some(CategoryFilter::One(Category::Images));
        assert_eq!(s.filter_ids(&sq, &all).unwrap().len(), 1);
        assert!(s.filter_ids(&sq, &[]).unwrap().is_empty());
    }

    #[test]
    fn exact_parent_filter() {
        let s = store();
        let mut sq = q("");
        sq.parent = Some("Work/Finance".into());
        assert_eq!(s.search(&sq).unwrap().total, 1);
        sq.parent = Some(String::new());
        assert_eq!(s.search(&sq).unwrap().total, 1);
    }
}
