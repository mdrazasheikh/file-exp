use crate::{
    DirEntry, EntryError, EntryKind, EntryMeta, Listing, OpenError, ReadOnlyFile, RelPath,
    SourceTree,
};
use std::io;
use std::path::{Path, PathBuf};

/// Read-only handle to the real indexed tree on disk.
///
/// Exposes only `lstat` and directory listing. There is deliberately no way to obtain a
/// writable handle or to mutate anything through this type.
#[derive(Debug)]
pub struct ReadOnlyRoot {
    root: PathBuf,
}

impl ReadOnlyRoot {
    /// Open an existing directory as the indexed root. The path must be absolute and must
    /// be a real directory (not a symlink).
    pub fn open(root: &Path) -> io::Result<ReadOnlyRoot> {
        if !root.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("root must be absolute: {}", root.display()),
            ));
        }
        let m = std::fs::symlink_metadata(root)?;
        if m.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "root is a symlink; pass the real path instead: {}",
                    root.display()
                ),
            ));
        }
        if !m.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                format!("root is not a directory: {}", root.display()),
            ));
        }
        Ok(ReadOnlyRoot {
            root: root.to_path_buf(),
        })
    }
}

impl ReadOnlyRoot {
    /// Subscribe to changes under the root (FSEvents). Read-only: no file is opened.
    pub fn watch(&self) -> io::Result<crate::ChangeWatcher> {
        crate::watch::start(&self.root)
    }
}

impl SourceTree for ReadOnlyRoot {
    fn root_display(&self) -> &Path {
        &self.root
    }

    fn stat(&self, rel: &RelPath) -> io::Result<EntryMeta> {
        let m = std::fs::symlink_metadata(rel.to_abs(&self.root))?;
        Ok(EntryMeta::from_lstat(&m))
    }

    fn read_dir(&self, rel: &RelPath) -> io::Result<Listing> {
        let dir = rel.to_abs(&self.root);
        let mut listing = Listing::default();
        for item in std::fs::read_dir(&dir)? {
            let item = match item {
                Ok(i) => i,
                Err(error) => {
                    listing.errors.push(EntryError {
                        rel: rel.to_string(),
                        error,
                    });
                    continue;
                }
            };
            let os_name = item.file_name();
            let Some(name) = os_name.to_str() else {
                listing.errors.push(EntryError {
                    rel: format!("{}/{}", rel, os_name.to_string_lossy()),
                    error: io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 file name"),
                });
                continue;
            };
            let child = match rel.join(name) {
                Ok(c) => c,
                Err(e) => {
                    listing.errors.push(EntryError {
                        rel: format!("{rel}/{name}"),
                        error: io::Error::new(io::ErrorKind::InvalidData, e),
                    });
                    continue;
                }
            };
            // lstat: never follow symlinks.
            match std::fs::symlink_metadata(item.path()) {
                Ok(m) => listing.entries.push(DirEntry {
                    name: name.to_string(),
                    rel: child,
                    meta: EntryMeta::from_lstat(&m),
                }),
                Err(error) => listing.errors.push(EntryError {
                    rel: child.to_string(),
                    error,
                }),
            }
        }
        listing.entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(listing)
    }

    fn open_read(&self, rel: &RelPath, max_size: u64) -> Result<ReadOnlyFile, OpenError> {
        use std::os::unix::fs::OpenOptionsExt;
        let path = rel.to_abs(&self.root);
        let before = EntryMeta::from_lstat(&std::fs::symlink_metadata(&path)?);
        check_readable(&before, max_size)?;
        // Read-only, never follow a symlink swapped in after the lstat.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&path)?;
        let after = EntryMeta::from_lstat(&file.metadata()?);
        check_readable(&after, max_size)?;
        if after.ino != before.ino {
            return Err(OpenError::Changed);
        }
        Ok(ReadOnlyFile::new(file, after))
    }
}

pub(crate) fn check_readable(m: &EntryMeta, max_size: u64) -> Result<(), OpenError> {
    if m.kind != EntryKind::File {
        return Err(OpenError::NotRegular);
    }
    if m.is_dataless {
        return Err(OpenError::Dataless);
    }
    if m.size > max_size {
        return Err(OpenError::TooLarge {
            size: m.size,
            max: max_size,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EntryKind;

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        std::process::Command::new("sh")
            .arg("-c")
            .arg("mkdir -p sub && printf hello > sub/a.txt && printf x > b.bin && ln -s sub link")
            .current_dir(p)
            .status()
            .unwrap();
        dir
    }

    #[test]
    fn lists_and_stats_without_following_symlinks() {
        let dir = fixture();
        let root = ReadOnlyRoot::open(dir.path()).unwrap();
        let listing = root.read_dir(&RelPath::root()).unwrap();
        let names: Vec<_> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["b.bin", "link", "sub"]);
        let kinds: Vec<_> = listing.entries.iter().map(|e| e.meta.kind).collect();
        assert_eq!(kinds, [EntryKind::File, EntryKind::Symlink, EntryKind::Dir]);

        let a = root.stat(&RelPath::parse("sub/a.txt").unwrap()).unwrap();
        assert_eq!(a.size, 5);
        assert!(!a.is_dataless);
        assert!(a.modified.is_some());
    }

    #[test]
    fn opens_regular_files_read_only() {
        use std::io::Read;
        let dir = fixture();
        let root = ReadOnlyRoot::open(dir.path()).unwrap();
        let mut f = root
            .open_read(&RelPath::parse("sub/a.txt").unwrap(), 1024)
            .unwrap();
        let mut s = String::new();
        f.read_to_string(&mut s).unwrap();
        assert_eq!(s, "hello");
        assert_eq!(f.meta().size, 5);

        let p = |s| RelPath::parse(s).unwrap();
        assert!(matches!(
            root.open_read(&p("link"), 1024),
            Err(OpenError::NotRegular)
        ));
        assert!(matches!(
            root.open_read(&p("sub"), 1024),
            Err(OpenError::NotRegular)
        ));
        assert!(matches!(
            root.open_read(&p("sub/a.txt"), 4),
            Err(OpenError::TooLarge { size: 5, max: 4 })
        ));
        assert!(matches!(
            root.open_read(&p("missing"), 4),
            Err(OpenError::Io(_))
        ));
    }

    #[test]
    fn watcher_reports_changes() {
        #![allow(
            clippy::disallowed_methods,
            reason = "test mutates its own temp fixture"
        )]
        use crate::Change;
        use std::time::{Duration, Instant};
        let dir = fixture();
        let root = ReadOnlyRoot::open(dir.path()).unwrap();
        let w = root.watch().unwrap();
        std::thread::sleep(Duration::from_millis(300)); // let the stream start
        std::fs::write(dir.path().join("sub/new.txt"), b"x").unwrap();
        std::fs::write(dir.path().join("sub/.DS_Store"), b"junk").unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut seen = vec![];
        while Instant::now() < deadline && !seen.iter().any(|p: &String| p == "sub/new.txt") {
            match w.recv_timeout(Duration::from_millis(500)) {
                Ok(Change::Paths(p)) => seen.extend(p.into_iter().map(|r| r.to_string())),
                Ok(Change::Rescan) => seen.push("<rescan>".into()),
                Err(_) => {}
            }
        }
        assert!(seen.iter().any(|p| p == "sub/new.txt"), "{seen:?}");
        assert!(!seen.iter().any(|p| p.ends_with(".DS_Store")), "{seen:?}");
    }

    #[test]
    fn edeadlk_maps_to_dataless() {
        let e = std::io::Error::from_raw_os_error(libc::EDEADLK);
        assert!(matches!(OpenError::from(e), OpenError::Dataless));
    }

    #[test]
    fn rejects_bad_roots() {
        let dir = fixture();
        assert!(ReadOnlyRoot::open(Path::new("relative")).is_err());
        assert!(ReadOnlyRoot::open(&dir.path().join("link")).is_err());
        assert!(ReadOnlyRoot::open(&dir.path().join("b.bin")).is_err());
        assert!(ReadOnlyRoot::open(&dir.path().join("missing")).is_err());
    }
}
