//! The ONLY gateway to the indexed source tree. Read-only by construction.
//!
//! RULE (CLAUDE.md #2): nothing in this crate may create, write, rename, remove, or change
//! attributes of anything. Exposed: `lstat`, directory listing, and read-only content
//! access via [`SourceTree::open_read`], which refuses dataless (cloud-only) files.

mod iopolicy;
mod meta;
mod readfile;
mod readonly_root;
mod relpath;
mod watch;

#[cfg(feature = "fixture")]
pub mod fixture;

pub use iopolicy::{
    dataless_materialization_forbidden, forbid_dataless_materialization, lower_thread_io_priority,
};
pub use meta::{EntryKind, EntryMeta, SF_DATALESS};
pub use readfile::{OpenError, ReadOnlyFile};
pub use readonly_root::ReadOnlyRoot;
pub use relpath::{RelPath, RelPathError};
pub use watch::{Change, ChangeWatcher};

use std::io;
use std::path::{Path, PathBuf};

/// One child of a listed directory, already `lstat`ed.
#[derive(Debug, Clone)]
pub struct DirEntry {
    pub name: String,
    pub rel: RelPath,
    pub meta: EntryMeta,
}

/// A child that could not be read (permission denied, non-UTF-8 name, vanished, ...).
#[derive(Debug)]
pub struct EntryError {
    pub rel: String,
    pub error: io::Error,
}

/// Result of listing one directory: readable entries plus per-entry errors.
#[derive(Debug, Default)]
pub struct Listing {
    pub entries: Vec<DirEntry>,
    pub errors: Vec<EntryError>,
}

/// Read-only view of a source tree. No method mutates anything.
pub trait SourceTree: Send + Sync {
    /// Root path, for display and "Reveal in Finder" only.
    fn root_display(&self) -> &Path;

    /// `lstat` of an entry. Never follows symlinks.
    fn stat(&self, rel: &RelPath) -> io::Result<EntryMeta>;

    /// List a directory; every child is `lstat`ed. Never follows symlinks.
    fn read_dir(&self, rel: &RelPath) -> io::Result<Listing>;

    /// Open a regular, locally available file for reading only.
    ///
    /// Refuses symlinks, non-regular files, dataless (cloud-only) files, and files larger
    /// than `max_size`. Reading content updates the file's atime (the one accepted
    /// exception to the read-only rule, see CLAUDE.md); nothing else changes.
    fn open_read(&self, rel: &RelPath, max_size: u64) -> Result<ReadOnlyFile, OpenError>;

    /// Absolute path for display / Finder reveal. Not for I/O outside this crate.
    fn display_path(&self, rel: &RelPath) -> PathBuf {
        rel.to_abs(self.root_display())
    }
}
