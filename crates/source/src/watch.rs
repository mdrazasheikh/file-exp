//! Change notifications for the indexed tree (FSEvents on macOS via `notify`).
//!
//! RULE (CLAUDE.md #2): watching is read-only — it only subscribes to kernel events. Nothing
//! here opens, writes or touches files. Consumers react by rescanning through `SourceTree`.

use crate::RelPath;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use oe_core::ignore::{is_ignored_dir, is_ignored_file};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

/// What changed under the root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Paths (relative to the root) that were created, modified, removed or renamed.
    Paths(Vec<RelPath>),
    /// Events were dropped/coalesced by the OS: the whole tree must be rescanned.
    Rescan,
}

/// Live subscription; dropping it stops watching.
pub struct ChangeWatcher {
    _watcher: RecommendedWatcher,
    rx: mpsc::Receiver<Change>,
}

impl ChangeWatcher {
    pub fn recv_timeout(&self, d: Duration) -> Result<Change, mpsc::RecvTimeoutError> {
        self.rx.recv_timeout(d)
    }

    pub fn try_recv(&self) -> Result<Change, mpsc::TryRecvError> {
        self.rx.try_recv()
    }
}

impl std::fmt::Debug for ChangeWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChangeWatcher").finish_non_exhaustive()
    }
}

/// Root prefixes an event path may start with: as given, and with symlinks in the root's
/// *own* path resolved (FSEvents reports e.g. /private/var/... for /var/...).
pub(crate) fn root_prefixes(root: &Path) -> Vec<PathBuf> {
    let mut v = vec![root.to_path_buf()];
    #[expect(
        clippy::disallowed_methods,
        reason = "resolves the root's own location (above the tree) to match FSEvents paths; \
                  never applied to paths inside the tree"
    )]
    if let Ok(real) = std::fs::canonicalize(root)
        && real != root
    {
        v.push(real);
    }
    v
}

/// Map an absolute event path to a relative path, dropping junk and ignored folders.
pub(crate) fn to_rel(prefixes: &[PathBuf], abs: &Path) -> Option<RelPath> {
    let rest = prefixes.iter().find_map(|p| abs.strip_prefix(p).ok())?;
    let s = rest.to_str()?;
    if s.is_empty() {
        return Some(RelPath::root());
    }
    let parts: Vec<&str> = s.split('/').collect();
    let (dirs, name) = parts.split_at(parts.len() - 1);
    if dirs.iter().any(|d| is_ignored_dir(d)) || is_ignored_file(name[0]) || is_ignored_dir(name[0])
    {
        return None;
    }
    RelPath::parse(s).ok()
}

pub(crate) fn start(root: &Path) -> io::Result<ChangeWatcher> {
    let (tx, rx) = mpsc::channel();
    let prefixes = root_prefixes(root);
    let handler = move |res: notify::Result<Event>| {
        let change = match res {
            Ok(ev) if ev.need_rescan() => Some(Change::Rescan),
            Ok(ev) => {
                let paths: Vec<RelPath> = ev
                    .paths
                    .iter()
                    .filter_map(|p| to_rel(&prefixes, p))
                    .collect();
                (!paths.is_empty()).then_some(Change::Paths(paths))
            }
            // Watcher errors: be safe and rescan everything.
            Err(_) => Some(Change::Rescan),
        };
        if let Some(c) = change {
            let _ = tx.send(c);
        }
    };
    let mut watcher = notify::recommended_watcher(handler).map_err(io::Error::other)?;
    watcher
        .watch(root, RecursiveMode::Recursive)
        .map_err(io::Error::other)?;
    Ok(ChangeWatcher {
        _watcher: watcher,
        rx,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_and_filters_paths() {
        let pre = vec![PathBuf::from("/r"), PathBuf::from("/private/r")];
        let rel = |p: &str| to_rel(&pre, Path::new(p)).map(|r| r.to_string());
        assert_eq!(rel("/r/a/b.txt").as_deref(), Some("a/b.txt"));
        assert_eq!(rel("/private/r/a/b.txt").as_deref(), Some("a/b.txt"));
        assert_eq!(rel("/r").as_deref(), Some(""));
        assert_eq!(rel("/elsewhere/x"), None);
        assert_eq!(rel("/r/a/.DS_Store"), None);
        assert_eq!(rel("/r/a/~$doc.docx"), None);
        assert_eq!(rel("/r/proj/.git/objects/ab"), None);
        assert_eq!(rel("/r/.Trash"), None);
    }
}
