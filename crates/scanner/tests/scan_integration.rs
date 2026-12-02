use oe_scanner::{Progress, run_partial_scan, run_scan};
use oe_source::fixture::MemTree;
use oe_source::{ReadOnlyRoot, RelPath, SourceTree};
use oe_store::{ScanStatus, SearchQuery, Store};

fn all(store: &Store) -> Vec<(String, u64, bool)> {
    let page = store
        .search(&SearchQuery {
            per_page: 500,
            ..Default::default()
        })
        .unwrap();
    let mut v: Vec<_> = page
        .items
        .into_iter()
        .map(|f| (f.rec.path, f.rec.size, f.rec.is_dataless))
        .collect();
    v.sort();
    v
}

#[test]
fn full_then_incremental_scan() {
    let tree = MemTree::new();
    tree.file("Docs/report.docx", 100, 1);
    tree.dataless_file("Docs/big.mov", 5_000, 1);
    tree.file("Docs/.DS_Store", 6, 1);
    tree.file("Docs/~$report.docx", 1, 1);
    tree.file("Photos/a.jpg", 10, 1);
    tree.symlink("Photos/link");
    tree.dir(".Trashes");
    tree.file(".Trashes/deleted.txt", 1, 1);

    let mut store = Store::open_in_memory().unwrap();
    let progress = Progress::default();
    let r = run_scan(&tree, &mut store, &progress).unwrap();
    assert_eq!(r.status, ScanStatus::Ok);
    assert_eq!(r.counts.added, 3);
    assert_eq!(
        all(&store),
        vec![
            ("Docs/big.mov".into(), 5000, true),
            ("Docs/report.docx".into(), 100, false),
            ("Photos/a.jpg".into(), 10, false),
        ]
    );
    let stats = store.stats().unwrap();
    assert_eq!(stats.dataless, 1);
    assert_eq!(store.dir("Docs").unwrap().unwrap().file_count, 2);

    // Change: one modified, one downloaded (no longer dataless), one deleted, one added.
    tree.file("Docs/report.docx", 200, 2);
    tree.file("Docs/big.mov", 5_000, 1);
    tree.remove("Photos/a.jpg");
    tree.file("New/notes.txt", 3, 3);
    let r = run_scan(&tree, &mut store, &progress).unwrap();
    assert_eq!(r.status, ScanStatus::Ok);
    assert_eq!(
        (r.counts.added, r.counts.updated, r.counts.removed),
        (1, 2, 1)
    );
    assert_eq!(
        all(&store),
        vec![
            ("Docs/big.mov".into(), 5000, false),
            ("Docs/report.docx".into(), 200, false),
            ("New/notes.txt".into(), 3, false),
        ]
    );
    assert!(store.dir("Photos").unwrap().is_none());
    assert!(!progress.snapshot().running);
}

#[test]
fn empty_root_does_not_wipe_index() {
    let tree = MemTree::new();
    tree.file("a.txt", 1, 1);
    let mut store = Store::open_in_memory().unwrap();
    run_scan(&tree, &mut store, &Progress::default()).unwrap();
    tree.remove("a.txt");
    let r = run_scan(&tree, &mut store, &Progress::default()).unwrap();
    assert_eq!(r.status, ScanStatus::Failed);
    assert_eq!(store.file_count().unwrap(), 1);
}

#[test]
fn scans_real_directory() {
    #![allow(clippy::disallowed_methods, reason = "fixture setup in a temp dir")]
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    std::fs::create_dir_all(p.join("a/b")).unwrap();
    std::fs::write(p.join("a/b/deep.pdf"), b"%PDF").unwrap();
    std::fs::write(p.join("top.txt"), b"hello").unwrap();
    std::fs::write(p.join(".DS_Store"), b"x").unwrap();
    std::os::unix::fs::symlink(p.join("a"), p.join("loop")).unwrap();

    let root = ReadOnlyRoot::open(p).unwrap();
    assert!(root.stat(&RelPath::root()).is_ok());
    let mut store = Store::open_in_memory().unwrap();
    let r = run_scan(&root, &mut store, &Progress::default()).unwrap();
    assert_eq!(r.status, ScanStatus::Ok);
    assert_eq!(
        all(&store),
        vec![
            ("a/b/deep.pdf".into(), 4, false),
            ("top.txt".into(), 5, false)
        ]
    );
}

fn rel(s: &str) -> RelPath {
    RelPath::parse(s).unwrap()
}

#[test]
fn partial_scan_only_touches_changed_folders() {
    let tree = MemTree::new();
    tree.file("A/x.txt", 1, 1);
    tree.file("A/sub/y.txt", 1, 1);
    tree.file("B/z.txt", 1, 1);
    tree.file("C/deep/f.txt", 1, 1);
    let mut store = Store::open_in_memory().unwrap();
    let p = Progress::default();
    run_scan(&tree, &mut store, &p).unwrap();

    tree.file("A/new.txt", 2, 2);
    tree.remove("A/sub/y.txt");
    tree.file("A/sub2/w.txt", 3, 3);
    tree.remove("B/z.txt"); // not reported -> must stay indexed after a partial scan

    let r = run_partial_scan(
        &tree,
        &mut store,
        &p,
        &[rel("A/new.txt"), rel("A/sub/y.txt"), rel("A/sub2")],
    )
    .unwrap();
    assert_eq!(r.status, ScanStatus::Ok);
    assert_eq!(r.message.as_deref(), Some("folders: A"));
    assert_eq!((r.counts.added, r.counts.removed), (2, 1));
    let paths: Vec<String> = all(&store).into_iter().map(|x| x.0).collect();
    assert_eq!(
        paths,
        [
            "A/new.txt",
            "A/sub2/w.txt",
            "A/x.txt",
            "B/z.txt",
            "C/deep/f.txt"
        ]
    );
    assert_eq!(store.scans(1).unwrap()[0].kind, "partial");
    assert_eq!(store.dir("A").unwrap().unwrap().file_count, 3);

    // A whole folder vanished: walk up to the nearest existing folder (root) -> full scan.
    tree.remove("C");
    let r = run_partial_scan(&tree, &mut store, &p, &[rel("C/deep/f.txt")]).unwrap();
    assert_eq!(store.scans(1).unwrap()[0].kind, "incremental");
    assert_eq!(
        r.counts.removed, 2,
        "full scan also catches unreported B/z.txt"
    );
    let paths: Vec<String> = all(&store).into_iter().map(|x| x.0).collect();
    assert_eq!(paths, ["A/new.txt", "A/sub2/w.txt", "A/x.txt"]);
}
