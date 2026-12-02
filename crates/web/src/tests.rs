use crate::routes::scan::{ScanTarget, run_scan_job};
use crate::{AppState, router};
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use oe_content::{ContentIndex, ContentProgress};
use oe_scanner::{Progress, run_scan};
use oe_source::fixture::MemTree;
use oe_source::{EntryMeta, Listing, OpenError, ReadOnlyFile, RelPath, SourceTree};
use oe_store::Store;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tower::ServiceExt;

const PORT: u16 = 8787;

fn state() -> (Arc<AppState>, tempfile::TempDir) {
    let tree = Arc::new(MemTree::new());
    tree.file("Work/Q3 Report.docx", 100, 1_700_000_000);
    tree.file("Work/old/Q3 Report (1).docx", 100, 1_700_000_000);
    tree.file("Work/Q3 Report v2.docx", 120, 1_700_000_100);
    tree.file("Work/Q3 Report.pdf", 300, 1_700_000_200);
    tree.dataless_file("Videos/<script>alert(1)</script>.mov", 9_000, 1_700_000_000);
    tree.file_with(
        "Notes/minutes.txt",
        b"Budget meeting <script>alert(2)</script> agreed",
        1_700_000_000,
    );
    tree.file_with(
        "Notes/copy-of-minutes.md",
        b"Budget meeting <script>alert(2)</script> agreed",
        1,
    );
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("t.sqlite");
    let mut store = Store::open(&db).unwrap();
    run_scan(tree.as_ref(), &mut store, &Progress::default()).unwrap();
    let content = Arc::new(ContentIndex::open_in_ram().unwrap());
    let cp = ContentProgress::default();
    oe_content::job::run(tree.as_ref(), &mut store, &content, &cp);
    let st = AppState {
        store: Mutex::new(store),
        db_path: db,
        tree,
        progress: Arc::new(Progress::default()),
        content,
        content_progress: Arc::new(ContentProgress::default()),
        semantic: None,
        watch_status: Default::default(),
        port: PORT,
    };
    (Arc::new(st), dir)
}

async fn get(state: &Arc<AppState>, uri: &str, host: &str) -> (StatusCode, String) {
    let req = Request::get(uri)
        .header(header::HOST, host)
        .body(Body::empty())
        .unwrap();
    let resp = router(state.clone()).oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 10 << 20)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

const HOST: &str = "127.0.0.1:8787";

#[tokio::test]
async fn all_pages_render() {
    let (s, _d) = state();
    for uri in [
        "/",
        "/?q=report&cat=documents&sort=size&dir=desc&page=1",
        "/?min_mb=0&max_mb=1&from=2020-01-01&to=2030-01-01&avail=local&folder=Work",
        "/browse",
        "/browse?path=Work",
        "/dupes",
        "/dupes?kind=probable&page=1",
        "/?mode=content&q=budget",
        "/?mode=content&q=budget&sort=size&dir=desc&cat=documents",
        "/?mode=content",
        "/stats",
        "/versions",
        "/tags",
        "/?tag=nothing",
        "/?mode=meaning&q=rental+contract",
        "/?mode=meaning",
        "/scan",
        "/file/1",
        "/static/style.css",
        "/static/app.js",
    ] {
        let (status, body) = get(&s, uri, HOST).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    }
    let (_, body) = get(&s, "/?q=report", HOST).await;
    assert!(body.contains("Q3 Report.docx"));
    let (_, body) = get(&s, "/dupes?kind=probable", HOST).await;
    assert!(body.contains("q3 report.docx"));
}

#[tokio::test]
async fn escapes_html_in_file_names() {
    let (s, _d) = state();
    let (_, body) = get(&s, "/?q=script", HOST).await;
    assert!(!body.contains("<script>alert"));
    assert!(body.contains("&lt;script&gt;") || body.contains("&#60;script&#62;"));
}

#[tokio::test]
async fn not_found_pages() {
    let (s, _d) = state();
    assert_eq!(get(&s, "/file/999", HOST).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        get(&s, "/browse?path=nope", HOST).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(get(&s, "/nope", HOST).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn rejects_foreign_host_header() {
    let (s, _d) = state();
    assert_eq!(
        get(&s, "/", "evil.example:8787").await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        get(&s, "/", "127.0.0.1:9999").await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(get(&s, "/", "localhost:8787").await.0, StatusCode::OK);
}

#[tokio::test]
async fn post_requires_same_origin() {
    let (s, _d) = state();
    let post = |origin: Option<&str>| {
        let mut b = Request::post("/scan/rescan").header(header::HOST, HOST);
        if let Some(o) = origin {
            b = b.header(header::ORIGIN, o);
        }
        router(s.clone()).oneshot(b.body(Body::empty()).unwrap())
    };
    assert_eq!(post(None).await.unwrap().status(), StatusCode::FORBIDDEN);
    assert_eq!(
        post(Some("http://evil.example")).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let ok = post(Some("http://127.0.0.1:8787")).await.unwrap();
    assert_eq!(ok.status(), StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn sets_strict_csp() {
    let (s, _d) = state();
    let req = Request::get("/")
        .header(header::HOST, HOST)
        .body(Body::empty())
        .unwrap();
    let resp = router(s).oneshot(req).await.unwrap();
    let csp = resp.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    assert!(csp.contains("default-src 'none'"));
}

#[tokio::test]
async fn content_search_shows_escaped_snippets() {
    let (s, _d) = state();
    let (status, body) = get(&s, "/?mode=content&q=budget", HOST).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("minutes.txt"), "{body}");
    assert!(body.contains("<mark>Budget</mark>"), "{body}");
    assert!(
        !body.contains("<script>alert(2)"),
        "snippet must be escaped"
    );
    // Name search does not see file contents.
    let (_, body) = get(&s, "/?q=agreed", HOST).await;
    assert!(body.contains("0 results"), "{body}");
}

#[tokio::test]
async fn exact_dupes_tab_lists_verified_copies() {
    let (s, _d) = state();
    let (_, body) = get(&s, "/dupes", HOST).await;
    assert!(
        body.contains("copy-of-minutes.md") && body.contains("minutes.txt"),
        "{body}"
    );
    let (_, body) = get(&s, "/dupes?kind=probable", HOST).await;
    assert!(body.contains("q3 report.docx"));
}

#[tokio::test]
async fn content_run_requires_same_origin() {
    let (s, _d) = state();
    let req = Request::post("/content/run")
        .header(header::HOST, HOST)
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router(s.clone()).oneshot(req).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
}

async fn post_form(state: &Arc<AppState>, uri: &str, body: &str) -> (StatusCode, String) {
    let req = Request::post(uri)
        .header(header::HOST, HOST)
        .header(header::ORIGIN, "http://127.0.0.1:8787")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(body.to_string()))
        .unwrap();
    let resp = router(state.clone()).oneshot(req).await.unwrap();
    let status = resp.status();
    let loc = resp
        .headers()
        .get(header::LOCATION)
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default();
    (status, loc)
}

fn id_of(state: &Arc<AppState>, path: &str) -> i64 {
    let store = state.store.lock().unwrap();
    store
        .search(&oe_store::SearchQuery {
            per_page: 100,
            ..Default::default()
        })
        .unwrap()
        .items
        .into_iter()
        .find(|f| f.rec.path == path)
        .unwrap()
        .id
}

#[tokio::test]
async fn tagging_flows() {
    let (s, _d) = state();
    let a = id_of(&s, "Work/Q3 Report.docx");
    let b = id_of(&s, "Notes/minutes.txt");

    // Add on file page; XSS-y name is stored as text and escaped on output.
    let (st, loc) = post_form(&s, &format!("/file/{a}/tags"), "name=%3Cb%3Ex%3C%2Fb%3E").await;
    assert_eq!(
        (st, loc.as_str()),
        (StatusCode::SEE_OTHER, &*format!("/file/{a}"))
    );
    let (_, body) = get(&s, &format!("/file/{a}"), HOST).await;
    assert!(
        body.contains("&lt;b&gt;x&lt;/b&gt;") || body.contains("&#60;b&#62;x"),
        "{body}"
    );
    assert!(!body.contains("<b>x</b>"));

    // Invalid names are rejected.
    let (st, _) = post_form(&s, &format!("/file/{a}/tags"), "name=++++").await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Bulk tag from search results; back must stay local.
    let body = format!("ids={a}&ids={b}&name=Tax+2024&back=%2F%3Fq%3Dreport");
    let (st, loc) = post_form(&s, "/tags/bulk", &body).await;
    assert_eq!((st, loc.as_str()), (StatusCode::SEE_OTHER, "/?q=report"));
    let (_, loc) = post_form(
        &s,
        "/tags/bulk",
        &format!("ids={a}&name=x&back=%2F%2Fevil.com"),
    )
    .await;
    assert_eq!(loc, "/");
    let (st, _) = post_form(&s, "/tags/bulk", "name=x").await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Filter by tag (case-insensitive) and see chips in results.
    let (_, body) = get(&s, "/?tag=tax+2024", HOST).await;
    assert!(body.contains("2 results"), "{body}");
    assert!(body.contains(r#"class="tag""#));

    // Tags page; rename + delete.
    let (st, body) = get(&s, "/tags", HOST).await;
    assert_eq!(st, StatusCode::OK);
    assert!(body.contains("Tax 2024"));
    let tag_id = s.store.lock().unwrap().tags().unwrap()[1].id;
    assert_eq!(
        post_form(&s, &format!("/tags/{tag_id}/rename"), "name=Taxes")
            .await
            .0,
        StatusCode::SEE_OTHER
    );
    assert!(get(&s, "/tags", HOST).await.1.contains("Taxes"));
    assert_eq!(
        post_form(&s, &format!("/tags/{tag_id}/delete"), "").await.0,
        StatusCode::SEE_OTHER
    );
    assert!(!get(&s, "/tags", HOST).await.1.contains("Taxes"));

    // Remove from file.
    let path = "Work/Q3 Report.docx";
    let before = s.store.lock().unwrap().tags_for_path(path).unwrap();
    assert_eq!(before.len(), 2, "{before:?}"); // "<b>x</b>" and "x"
    post_form(&s, &format!("/file/{a}/tags/{}/remove", before[0].id), "").await;
    let after = s.store.lock().unwrap().tags_for_path(path).unwrap();
    assert_eq!(after.len(), 1);
    assert_ne!(after[0].id, before[0].id);
}

#[tokio::test]
async fn related_sections_and_versions_page() {
    let (s, _d) = state();
    let a = id_of(&s, "Work/Q3 Report.docx");
    let (_, body) = get(&s, &format!("/file/{a}"), HOST).await;
    assert!(body.contains("Related files"));
    assert!(body.contains("Modified within 10 minutes"), "{body}");
    let (st, _) = get(&s, "/versions", HOST).await;
    assert_eq!(st, StatusCode::OK);
}

/// Tree that calls `on_list` / `on_open` before delegating, to act in the middle of a job.
struct HookTree {
    inner: MemTree,
    on_list: Box<dyn Fn() + Send + Sync>,
    on_open: Box<dyn Fn() + Send + Sync>,
}

impl SourceTree for HookTree {
    fn root_display(&self) -> &Path {
        self.inner.root_display()
    }
    fn stat(&self, rel: &RelPath) -> io::Result<EntryMeta> {
        self.inner.stat(rel)
    }
    fn read_dir(&self, rel: &RelPath) -> io::Result<Listing> {
        (self.on_list)();
        self.inner.read_dir(rel)
    }
    fn open_read(&self, rel: &RelPath, max_size: u64) -> Result<ReadOnlyFile, OpenError> {
        (self.on_open)();
        self.inner.open_read(rel, max_size)
    }
}

/// State whose tree holds one not yet indexed file, so a scan job runs the content job too.
fn hooked_state(
    on_list: impl Fn() + Send + Sync + 'static,
    on_open: impl Fn() + Send + Sync + 'static,
    progress: Arc<Progress>,
) -> (AppState, tempfile::TempDir) {
    let (s, dir) = state();
    let mut s = Arc::into_inner(s).unwrap();
    let inner = MemTree::new();
    inner.file_with("Notes/fresh.txt", b"not indexed yet", 1_700_000_500);
    s.tree = Arc::new(HookTree {
        inner,
        on_list: Box::new(on_list),
        on_open: Box::new(on_open),
    });
    s.progress = progress;
    (s, dir)
}

#[test]
fn scan_job_does_not_release_a_claim_taken_during_its_content_job() {
    let progress = Arc::new(Progress::default());
    let (p, other) = (progress.clone(), Arc::new(Mutex::new(None)));
    let slot = other.clone();
    let (s, _d) = hooked_state(
        || {},
        move || {
            slot.lock().unwrap().get_or_insert_with(|| p.try_claim());
        },
        progress.clone(),
    );
    let claim = progress.try_claim().unwrap();
    run_scan_job(&s, claim, ScanTarget::Full);
    assert!(other.lock().unwrap().is_some(), "content job must have run");
    assert!(
        progress.snapshot().running,
        "the other scan's claim was released"
    );
}

#[test]
fn panicking_scan_job_releases_its_claim() {
    let progress = Arc::new(Progress::default());
    let (s, _d) = hooked_state(|| panic!("boom"), || {}, progress.clone());
    let claim = progress.try_claim().unwrap();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_scan_job(&s, claim, ScanTarget::Full);
    }));
    assert!(r.is_err(), "the tree must have panicked");
    assert!(!progress.snapshot().running, "claim leaked");
}

#[test]
fn panicking_content_job_releases_its_claim() {
    let progress = Arc::new(Progress::default());
    let (s, _d) = hooked_state(|| {}, || panic!("boom"), progress.clone());
    let claim = progress.try_claim().unwrap();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_scan_job(&s, claim, ScanTarget::Full);
    }));
    assert!(r.is_err(), "the content job must have panicked");
    let snap = s.content_progress.snapshot();
    assert_eq!((snap.running, snap.phase), (false, "idle"), "claim leaked");
}

#[test]
fn watch_service_survives_a_panicking_rescan() {
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let (s, _d) = hooked_state(
        move || assert!(c.fetch_add(1, Relaxed) > 0, "boom on the first scan"),
        || {},
        Arc::new(Progress::default()),
    );
    // Left running: the service has no stop signal, it ends with the test process.
    crate::watch::spawn(Arc::new(s), None, Some(Duration::from_millis(10)));
    let deadline = Instant::now() + Duration::from_secs(10);
    while calls.load(Relaxed) < 2 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(calls.load(Relaxed) >= 2, "service died after the panic");
}

/// With `no-referrer`, browsers send `Origin: null` on form POSTs, which the same-origin
/// guard refuses, so no button in the UI works.
#[tokio::test]
async fn referrer_policy_keeps_origin_on_own_forms() {
    let (s, _d) = state();
    let req = Request::get("/")
        .header(header::HOST, HOST)
        .body(Body::empty())
        .unwrap();
    let resp = router(s).oneshot(req).await.unwrap();
    assert_eq!(resp.headers()[header::REFERRER_POLICY], "same-origin");
}

#[tokio::test]
async fn refuses_null_origin() {
    let (s, _d) = state();
    let req = Request::post("/scan/rescan")
        .header(header::HOST, HOST)
        .header(header::ORIGIN, "null")
        .body(Body::empty())
        .unwrap();
    let resp = router(s).oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn documents_group_filters_with_subcategories() {
    let (s, _d) = state();
    for (cat, results) in [("documents", 6), ("text", 5), ("pdfs", 1), ("video", 1)] {
        let (_, body) = get(&s, &format!("/?cat={cat}"), HOST).await;
        assert!(body.contains(&format!("{results} results")), "{cat}");
        assert!(
            body.contains(&format!("<option value=\"{cat}\" selected>")),
            "{cat}"
        );
    }
    let (_, body) = get(&s, "/?cat=pdfs", HOST).await;
    assert!(body.contains("<td>documents › pdfs</td>"));
}

#[tokio::test]
async fn stats_nest_subcategories_under_documents() {
    let (s, _d) = state();
    let (_, body) = get(&s, "/stats", HOST).await;
    let pos = |cat: &str| body.find(&format!("href=\"/?cat={cat}\"")).expect(cat);
    let (video, docs, pdfs, text) = (pos("video"), pos("documents"), pos("pdfs"), pos("text"));
    assert!(video < docs, "video is largest");
    assert!(docs < text && docs < pdfs, "parent row first");
    assert!(!body.contains("cat=spreadsheets"), "empty ones are hidden");
}

#[tokio::test]
async fn duplicate_listings_show_file_sizes() {
    let (s, _d) = state();
    let (_, body) = get(&s, "/dupes", HOST).await;
    // Two exact groups of two: the .docx pair (100 B) and the minutes (47 B).
    assert_eq!(body.matches("<section class=\"group\">").count(), 2);
    for size in ["100 B", "47 B"] {
        let cell = format!("<td class=\"num\">{size}</td>");
        assert_eq!(body.matches(&cell).count(), 2, "{size}: {body}");
    }
    let (_, body) = get(&s, "/dupes?kind=probable", HOST).await;
    assert_eq!(body.matches("<td class=\"num\">100 B</td>").count(), 2);

    let id_of = |name: &str| {
        let q = oe_store::SearchQuery {
            text: name.into(),
            per_page: 1,
            ..Default::default()
        };
        s.store.lock().unwrap().search(&q).unwrap().items[0].id
    };
    for name in ["copy-of-minutes.md", "Q3 Report (1).docx"] {
        let (_, body) = get(&s, &format!("/file/{}", id_of(name)), HOST).await;
        let dupes = &body[body.find("uplicates").expect(name)..];
        assert!(dupes.contains("<td class=\"num\">"), "{name}");
    }
}
