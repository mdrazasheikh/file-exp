use oe_content::{ContentProgress, hasher};
use oe_scanner::{Progress, run_scan};
use oe_source::fixture::MemTree;
use oe_store::Store;

#[test]
fn finds_exact_duplicates_and_never_opens_dataless() {
    let tree = MemTree::new();
    let big_a: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let mut big_b = big_a.clone();
    big_b[150_000] ^= 1; // same size, same head/tail, different middle
    tree.file_with("x/big1.bin", &big_a, 1);
    tree.file_with("y/big-copy.bin", &big_a, 2);
    tree.file_with("z/big-diff.bin", &big_b, 3);
    tree.file_with("small1.txt", b"hello world", 1);
    tree.file_with("other/small2.txt", b"hello world", 5);
    tree.file_with("small3.txt", b"hello WORLD", 1);
    tree.file_with("unique.txt", b"only one of this size", 1);
    tree.dataless_file("cloud/big1.bin", 300_000, 1);

    let mut store = Store::open_in_memory().unwrap();
    run_scan(&tree, &mut store, &Progress::default()).unwrap();
    let progress = ContentProgress::default();
    assert!(progress.try_claim());
    let r = hasher::run(&tree, &mut store, &progress).unwrap();
    // partial: 3 big + 3 small; full: only the 3 big (small ones got full from partial).
    assert_eq!((r.partial, r.full, r.failed), (6, 3, 0));

    let sum = store.exact_dupe_summary().unwrap();
    assert_eq!(sum.groups, 2);
    let groups = store.exact_dupe_groups(1, 10).unwrap();
    let mut paths: Vec<Vec<String>> = groups
        .iter()
        .map(|g| {
            let mut v: Vec<_> = g.files.iter().map(|f| f.rec.path.clone()).collect();
            v.sort();
            v
        })
        .collect();
    paths.sort();
    assert_eq!(
        paths,
        vec![
            vec!["other/small2.txt".to_string(), "small1.txt".to_string()],
            vec!["x/big1.bin".to_string(), "y/big-copy.bin".to_string()],
        ]
    );

    // Never tried to open a cloud-only file; never opened the unique-size file.
    let opened = tree.opened_paths();
    assert!(!opened.iter().any(|p| p.starts_with("cloud/")));
    assert!(!opened.iter().any(|p| p == "unique.txt"));

    // Second run is a no-op.
    let r = hasher::run(&tree, &mut store, &progress).unwrap();
    assert_eq!((r.partial, r.full), (0, 0));
}
