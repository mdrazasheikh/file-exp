//! READ-ONLY GUARANTEE (CLAUDE.md rule 2): scans, rescans, content indexing and hashing
//! must not change anything in the source tree — not content, sizes, mtimes, ctimes (which
//! catch any metadata change), permissions, flags, inodes, xattrs, or the set of entries.
//! The only accepted change is the kernel's atime update on content reads, so atime is not
//! part of the snapshot.
#![allow(clippy::disallowed_methods, reason = "fixture setup in a temp dir")]

use oe_content::{ContentIndex, ContentProgress};
use oe_scanner::{Progress, run_partial_scan, run_scan};
use oe_source::ReadOnlyRoot;
use oe_store::{ContentRunRow, ScanStatus, Store};
use std::collections::BTreeMap;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
struct EntrySnap {
    kind: &'static str,
    size: u64,
    mode: u32,
    ino: u64,
    nlink: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
    flags: u32,
    link_target: Option<String>,
    xattrs: BTreeMap<String, Vec<u8>>,
    content: Option<Vec<u8>>,
}

fn snapshot(root: &Path) -> BTreeMap<String, EntrySnap> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(p) = stack.pop() {
        let m = std::fs::symlink_metadata(&p).unwrap();
        let ft = m.file_type();
        let kind = if ft.is_symlink() {
            "symlink"
        } else if ft.is_dir() {
            "dir"
        } else {
            "file"
        };
        let mut xattrs = BTreeMap::new();
        if !ft.is_symlink() {
            match xattr::list(&p) {
                Ok(names) => {
                    for name in names {
                        let v = xattr::get(&p, &name).unwrap().unwrap_or_default();
                        xattrs.insert(name.to_string_lossy().into_owned(), v);
                    }
                }
                // Unreadable (e.g. mode 000): record that, it must stay that way.
                Err(e) => {
                    xattrs.insert(format!("<unreadable: {:?}>", e.kind()), vec![]);
                }
            }
        }
        #[cfg(target_os = "macos")]
        let flags = std::os::macos::fs::MetadataExt::st_flags(&m);
        #[cfg(not(target_os = "macos"))]
        let flags = 0;
        let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
        out.insert(
            rel,
            EntrySnap {
                kind,
                size: m.len(),
                mode: m.permissions().mode(),
                ino: m.ino(),
                nlink: m.nlink(),
                mtime: (m.mtime(), m.mtime_nsec()),
                ctime: (m.ctime(), m.ctime_nsec()),
                flags,
                link_target: ft.is_symlink().then(|| {
                    std::fs::read_link(&p)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned()
                }),
                xattrs,
                // Reading content here is the test's own check, not the app's.
                content: (kind == "file" && m.mode() & 0o400 != 0)
                    .then(|| std::fs::read(&p).unwrap()),
            },
        );
        if ft.is_dir() {
            for e in std::fs::read_dir(&p).unwrap() {
                stack.push(e.unwrap().path());
            }
        }
    }
    out
}

fn build_fixture(root: &Path) {
    let t = std::time::UNIX_EPOCH + std::time::Duration::new(1_600_000_000, 123);
    let old = || std::fs::FileTimes::new().set_accessed(t).set_modified(t);
    std::fs::create_dir_all(root.join("Docs/Nested/Deeper")).unwrap();
    std::fs::create_dir_all(root.join("Photos")).unwrap();
    std::fs::create_dir_all(root.join(".Trashes")).unwrap();
    let files: &[(&str, &[u8])] = &[
        ("Docs/report.docx", b"docx bytes"),
        ("Docs/Report (1).docx", b"docx bytes"),
        ("Docs/Nested/Deeper/data.xlsx", b"xlsx"),
        ("Docs/~$report.docx", b"lock"),
        ("Docs/.DS_Store", b"junk"),
        ("Photos/Cafe\u{301}.jpg", b"jpeg"),
        ("Photos/readonly.png", b"png"),
        ("Photos/private.txt", b"secret"),
        ("Photos/locked.txt", b"no read permission"),
        ("Docs/notes.md", b"# Notes\nquarterly planning"),
        ("Docs/notes copy.md", b"# Notes\nquarterly planning"),
        ("Docs/page.html", b"<p>hello <b>world</b></p>"),
        ("empty.txt", b""),
        (".Trashes/gone.txt", b"x"),
    ];
    for (path, data) in files {
        std::fs::write(root.join(path), data).unwrap();
        std::fs::set_times_nofollow(root.join(path), old()).unwrap();
    }
    xattr::set(root.join("Docs/report.docx"), "com.example.tag", b"v1").unwrap();
    xattr::set(root.join("Photos"), "com.example.dir", b"d").unwrap();
    std::fs::set_permissions(
        root.join("Photos/readonly.png"),
        std::fs::Permissions::from_mode(0o444),
    )
    .unwrap();
    std::fs::set_permissions(
        root.join("Photos/private.txt"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    std::fs::set_permissions(
        root.join("Photos/locked.txt"),
        std::fs::Permissions::from_mode(0o000),
    )
    .unwrap();
    std::os::unix::fs::symlink("../Docs", root.join("Photos/docs-link")).unwrap();
    std::os::unix::fs::symlink("/nonexistent", root.join("dangling")).unwrap();
    for dir in ["Docs/Nested/Deeper", "Docs/Nested", "Docs", "Photos", ""] {
        std::fs::set_times_nofollow(root.join(dir), old()).unwrap();
    }
}

fn content_job(root: &ReadOnlyRoot, store: &mut Store, index: &ContentIndex) -> ContentRunRow {
    let p = ContentProgress::default();
    assert!(p.try_claim());
    oe_content::job::run(root, store, index, &p)
}

#[test]
fn scan_index_hash_leave_source_tree_untouched() {
    let src = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    build_fixture(src.path());
    // Let any lingering metadata updates from fixture creation settle.
    std::thread::sleep(std::time::Duration::from_millis(50));

    let before = snapshot(src.path());
    assert!(before.len() >= 15, "fixture should be non-trivial");

    let root = ReadOnlyRoot::open(src.path()).unwrap();
    // A live FSEvents watcher for the whole run: subscribing must not change anything.
    let watcher = root.watch().unwrap();
    let mut store = Store::open(&data.path().join("index.sqlite")).unwrap();
    let progress = Progress::default();

    let full = run_scan(&root, &mut store, &progress).unwrap();
    assert_eq!(full.status, ScanStatus::Ok);
    assert_eq!(full.counts.added, 11);
    let index = ContentIndex::open(data.path()).unwrap();
    let c1 = content_job(&root, &mut store, &index);
    assert_eq!(c1.status, "ok", "{c1:?}");
    assert!(c1.indexed >= 4, "content must actually be read: {c1:?}");
    assert!(c1.hashed >= 2, "hashing must actually run: {c1:?}");
    assert_eq!(
        store.exact_dupe_summary().unwrap().groups,
        2,
        "notes + report copies"
    );
    let re = run_scan(&root, &mut store, &progress).unwrap();
    assert_eq!(re.status, ScanStatus::Ok);
    assert_eq!(
        (re.counts.added, re.counts.updated, re.counts.removed),
        (0, 0, 0)
    );
    let part = run_partial_scan(
        &root,
        &mut store,
        &progress,
        &[oe_source::RelPath::parse("Docs/Nested/Deeper/data.xlsx").unwrap()],
    )
    .unwrap();
    assert_eq!(part.status, ScanStatus::Ok);
    assert_eq!((part.counts.added, part.counts.removed), (0, 0));
    let c2 = content_job(&root, &mut store, &index);
    assert_eq!(
        (c2.indexed, c2.hashed),
        (0, 0),
        "second content run is a no-op"
    );

    // Our own activity must not generate change events (reads don't).
    std::thread::sleep(std::time::Duration::from_millis(500));
    let mut events = vec![];
    while let Ok(c) = watcher.try_recv() {
        events.push(c);
    }
    drop(watcher);
    assert!(
        events.is_empty(),
        "scanning/indexing produced FS events: {events:?}"
    );

    let after = snapshot(src.path());
    for (path, b) in &before {
        assert_eq!(Some(b), after.get(path), "entry changed: {path:?}");
    }
    assert_eq!(
        before.len(),
        after.len(),
        "entries added/removed in source tree"
    );
}

/// Guards the guard: the snapshot must notice metadata-only and xattr-only changes.
#[test]
fn snapshot_detects_mutations() {
    let src = tempfile::tempdir().unwrap();
    build_fixture(src.path());
    let f = src.path().join("Docs/report.docx");

    let a = snapshot(src.path());
    xattr::set(&f, "com.example.tag", b"v2").unwrap();
    assert_ne!(a, snapshot(src.path()), "xattr change not detected");

    let b = snapshot(src.path());
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_ne!(b, snapshot(src.path()), "chmod not detected");

    let c = snapshot(src.path());
    let _ = std::fs::File::open(&f).unwrap(); // read-only open: must NOT count as a change
    assert_eq!(
        c,
        snapshot(src.path()),
        "read-only open changed the snapshot"
    );
}
