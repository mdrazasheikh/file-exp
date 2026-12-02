use oe_content::{ContentIndex, ContentProgress, job};
use oe_scanner::{Progress, run_scan};
use oe_source::fixture::MemTree;
use oe_store::{SearchQuery, Store};

fn id_of(store: &Store, path: &str) -> i64 {
    store
        .search(&SearchQuery {
            per_page: 500,
            ..Default::default()
        })
        .unwrap()
        .items
        .into_iter()
        .find(|f| f.rec.path == path)
        .unwrap()
        .id
}

fn run_all(tree: &MemTree, store: &mut Store, index: &ContentIndex) -> oe_store::ContentRunRow {
    run_scan(tree, store, &Progress::default()).unwrap();
    let p = ContentProgress::default();
    assert!(p.try_claim());
    let row = job::run(tree, store, index, &p);
    assert!(!p.snapshot().running);
    row
}

#[test]
fn indexes_local_text_incrementally() {
    let tree = MemTree::new();
    tree.file_with(
        "notes/plan.md",
        b"# Plan\nQuarterly budget review with Finance",
        1,
    );
    tree.file_with(
        "web/page.html",
        b"<p>Caf\xc3\xa9 menu &amp; <b>prices</b></p><script>secret()</script>",
        1,
    );
    tree.file_with("xss.txt", b"quarterly <script>alert(1)</script> numbers", 1);
    tree.file_with("broken.docx", b"not a zip", 1);
    tree.file_with("photo.jpg", b"\xff\xd8 binary quarterly", 1);
    tree.file_with("empty.txt", b"   \n", 1);
    tree.dataless_file("cloud/report.pdf", 5000, 1);

    let mut store = Store::open_in_memory().unwrap();
    let index = ContentIndex::open_in_ram().unwrap();
    let row = run_all(&tree, &mut store, &index);
    assert_eq!(row.status, "ok", "{row:?}");
    assert_eq!((row.indexed, row.failed), (3, 1), "{row:?}");

    // Search: all terms must match; accents folded; script bodies not indexed from HTML.
    let (n, hits) = index.search("quarterly budget", 10).unwrap();
    assert_eq!(n, 1);
    assert_eq!(hits[0].file_id, id_of(&store, "notes/plan.md"));
    assert_eq!(index.search("cafe", 10).unwrap().0, 1);
    assert_eq!(index.search("secret", 10).unwrap().0, 0);
    assert_eq!(index.search("quarterly", 10).unwrap().0, 2);
    assert_eq!(index.search("unbalanced \"quote AND (", 10).unwrap().0, 0);

    // Snippets are HTML-escaped with <mark> highlights.
    let xss = id_of(&store, "xss.txt");
    let snips = index.snippets("quarterly", &[xss]).unwrap();
    assert!(snips[0].1.contains("<mark>quarterly</mark>"), "{snips:?}");
    assert!(!snips[0].1.contains("<script>"), "{snips:?}");

    // Never opened cloud-only or unsupported files.
    let opened = tree.opened_paths();
    assert!(
        !opened
            .iter()
            .any(|p| p.starts_with("cloud/") || p == "photo.jpg"),
        "{opened:?}"
    );

    let stats = store
        .content_stats(oe_extract::SUPPORTED_EXTS, 50 << 20)
        .unwrap();
    assert_eq!(
        (stats.indexed, stats.empty, stats.failed, stats.pending),
        (3, 1, 1, 0)
    );

    // No-op rerun reads nothing.
    let before = tree.opened_paths().len();
    let row = run_all(&tree, &mut store, &index);
    assert_eq!((row.indexed, row.failed, row.removed), (0, 0, 0));
    assert_eq!(tree.opened_paths().len(), before);

    // Change one file, delete another.
    tree.file_with("notes/plan.md", b"Annual forecast", 2);
    tree.remove("xss.txt");
    let row = run_all(&tree, &mut store, &index);
    assert_eq!((row.indexed, row.removed), (1, 1), "{row:?}");
    assert_eq!(index.search("quarterly", 10).unwrap().0, 0);
    assert_eq!(index.search("forecast", 10).unwrap().0, 1);
}

#[test]
fn persists_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let tree = MemTree::new();
    tree.file_with("a.txt", b"persistent words", 1);
    let mut store = Store::open_in_memory().unwrap();
    {
        let index = ContentIndex::open(dir.path()).unwrap();
        run_all(&tree, &mut store, &index);
    }
    let index = ContentIndex::open(dir.path()).unwrap();
    assert_eq!(index.search("persistent", 10).unwrap().0, 1);
}
