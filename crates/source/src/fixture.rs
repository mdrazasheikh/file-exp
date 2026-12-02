//! In-memory [`SourceTree`] for tests (e.g. to simulate dataless files, which cannot be
//! created on a temp dir).

use crate::readonly_root::check_readable;
use crate::{
    DirEntry, EntryKind, EntryMeta, Listing, OpenError, ReadOnlyFile, RelPath, SF_DATALESS,
    SourceTree,
};
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

#[derive(Debug, Default)]
pub struct MemTree {
    root: PathBuf,
    entries: RwLock<BTreeMap<String, EntryMeta>>,
    contents: RwLock<HashMap<String, Vec<u8>>>,
    /// Every path passed to `open_read`, for assertions in tests.
    pub opened: Mutex<Vec<String>>,
}

impl MemTree {
    pub fn new() -> MemTree {
        MemTree {
            root: PathBuf::from("/fixture"),
            entries: RwLock::default(),
            contents: RwLock::default(),
            opened: Mutex::default(),
        }
    }

    fn insert(&self, path: &str, meta: EntryMeta) {
        let rel = RelPath::parse(path).expect("valid fixture path");
        // Create parent dirs implicitly.
        let mut map = self.entries.write().unwrap();
        let mut acc = String::new();
        let parts: Vec<_> = rel.as_str().split('/').collect();
        for part in &parts[..parts.len() - 1] {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(part);
            map.entry(acc.clone())
                .or_insert_with(|| meta_of(EntryKind::Dir, 0, 0, 0));
        }
        map.insert(rel.as_str().to_string(), meta);
    }

    pub fn file(&self, path: &str, size: u64, modified: i64) {
        self.insert(path, meta_of(EntryKind::File, size, modified, 0));
    }

    /// Regular file with content; size is the content length.
    pub fn file_with(&self, path: &str, content: &[u8], modified: i64) {
        self.insert(
            path,
            meta_of(EntryKind::File, content.len() as u64, modified, 0),
        );
        self.contents
            .write()
            .unwrap()
            .insert(path.to_string(), content.to_vec());
    }

    /// Paths passed to `open_read` so far.
    pub fn opened_paths(&self) -> Vec<String> {
        self.opened.lock().unwrap().clone()
    }

    pub fn dataless_file(&self, path: &str, size: u64, modified: i64) {
        self.insert(path, meta_of(EntryKind::File, size, modified, SF_DATALESS));
    }

    pub fn symlink(&self, path: &str) {
        self.insert(path, meta_of(EntryKind::Symlink, 0, 0, 0));
    }

    pub fn dir(&self, path: &str) {
        self.insert(path, meta_of(EntryKind::Dir, 0, 0, 0));
    }

    pub fn remove(&self, path: &str) {
        let mut map = self.entries.write().unwrap();
        let prefix = format!("{path}/");
        map.retain(|k, _| k != path && !k.starts_with(&prefix));
    }
}

fn meta_of(kind: EntryKind, size: u64, modified: i64, flags: u32) -> EntryMeta {
    EntryMeta {
        kind,
        size,
        modified: Some(modified),
        created: Some(modified),
        flags,
        is_dataless: flags & SF_DATALESS != 0,
        mode: 0o644,
        ino: 0,
    }
}

impl SourceTree for MemTree {
    fn root_display(&self) -> &Path {
        &self.root
    }

    fn stat(&self, rel: &RelPath) -> io::Result<EntryMeta> {
        if rel.is_root() {
            return Ok(meta_of(EntryKind::Dir, 0, 0, 0));
        }
        self.entries
            .read()
            .unwrap()
            .get(rel.as_str())
            .cloned()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }

    fn read_dir(&self, rel: &RelPath) -> io::Result<Listing> {
        if self.stat(rel)?.kind != EntryKind::Dir {
            return Err(io::Error::from(io::ErrorKind::NotADirectory));
        }
        let map = self.entries.read().unwrap();
        let prefix = if rel.is_root() {
            String::new()
        } else {
            format!("{rel}/")
        };
        let entries = map
            .iter()
            .filter_map(|(k, m)| {
                let name = k.strip_prefix(&prefix)?;
                (!name.contains('/')).then(|| DirEntry {
                    name: name.to_string(),
                    rel: rel.join(name).unwrap(),
                    meta: m.clone(),
                })
            })
            .collect();
        Ok(Listing {
            entries,
            errors: vec![],
        })
    }

    fn open_read(&self, rel: &RelPath, max_size: u64) -> Result<ReadOnlyFile, OpenError> {
        self.opened.lock().unwrap().push(rel.to_string());
        let meta = self.stat(rel)?;
        check_readable(&meta, max_size)?;
        let data = self
            .contents
            .read()
            .unwrap()
            .get(rel.as_str())
            .cloned()
            .unwrap_or_else(|| vec![0; meta.size as usize]);
        Ok(ReadOnlyFile::new(std::io::Cursor::new(data), meta))
    }
}
