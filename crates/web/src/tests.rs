use crate::{AppState, router};
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use oe_content::{ContentIndex, ContentProgress};
use oe_scanner::{Progress, run_scan};
use oe_source::fixture::MemTree;
use oe_store::Store;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const PORT: u16 = 8787;

fn state() -> (Arc<AppState>, tempfile::TempDir) {
    let tree = Arc::new(MemTree::new());
    tree.file("Work/Q3 Report.docx", 100, 1_700_000_000);
    tree.file("Work/old/Q3 Report (1).docx", 100, 1_700_000_000);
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
    let cp = Arc::new(ContentProgress::default());
    assert!(cp.try_claim());
    oe_content::job::run(tree.as_ref(), &mut store, &content, &cp);
    let st = AppState {
        store: Mutex::new(store),
        db_path: db,
        tree,
        progress: Arc::new(Progress::default()),
        content,
        content_progress: Arc::new(ContentProgress::default()),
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
