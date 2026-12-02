use std::fs::Metadata;
use std::time::{SystemTime, UNIX_EPOCH};

/// `SF_DATALESS` from `<sys/stat.h>`: the file is a placeholder whose content lives in the
/// cloud. Reading its content would trigger a download.
pub const SF_DATALESS: u32 = 0x4000_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryMeta {
    pub kind: EntryKind,
    pub size: u64,
    /// Unix seconds.
    pub modified: Option<i64>,
    /// Unix seconds (birth time).
    pub created: Option<i64>,
    /// Raw BSD `st_flags`.
    pub flags: u32,
    pub is_dataless: bool,
    pub mode: u32,
    /// Inode number (to detect replacement between `lstat` and open).
    pub ino: u64,
}

fn unix_secs(t: std::io::Result<SystemTime>) -> Option<i64> {
    let t = t.ok()?;
    Some(match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs() as i64),
    })
}

#[cfg(target_os = "macos")]
fn st_flags(m: &Metadata) -> u32 {
    use std::os::macos::fs::MetadataExt;
    m.st_flags()
}

#[cfg(not(target_os = "macos"))]
fn st_flags(_m: &Metadata) -> u32 {
    0
}

impl EntryMeta {
    /// Build from an `lstat` result (`symlink_metadata`).
    pub(crate) fn from_lstat(m: &Metadata) -> EntryMeta {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let ft = m.file_type();
        let kind = if ft.is_symlink() {
            EntryKind::Symlink
        } else if ft.is_dir() {
            EntryKind::Dir
        } else if ft.is_file() {
            EntryKind::File
        } else {
            EntryKind::Other
        };
        let flags = st_flags(m);
        EntryMeta {
            kind,
            size: m.len(),
            modified: unix_secs(m.modified()),
            created: unix_secs(m.created()),
            flags,
            is_dataless: flags & SF_DATALESS != 0,
            mode: m.permissions().mode(),
            ino: m.ino(),
        }
    }
}
