use crate::EntryMeta;
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};

/// Why a file could not be opened for reading.
#[derive(Debug)]
pub enum OpenError {
    /// Cloud-only placeholder; reading would trigger a download. Never read.
    Dataless,
    /// Not a regular file (dir, symlink, device, ...).
    NotRegular,
    TooLarge {
        size: u64,
        max: u64,
    },
    /// The entry changed between `lstat` and open (replaced, evicted, ...).
    Changed,
    Io(io::Error),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::Dataless => f.write_str("cloud-only (not downloaded); not read"),
            OpenError::NotRegular => f.write_str("not a regular file"),
            OpenError::TooLarge { size, max } => write!(f, "too large ({size} > {max} bytes)"),
            OpenError::Changed => f.write_str("file changed while opening"),
            OpenError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for OpenError {}

impl From<io::Error> for OpenError {
    fn from(e: io::Error) -> Self {
        // With `forbid_dataless_materialization`, the kernel reports dataless access as
        // EDEADLK instead of downloading.
        if e.raw_os_error() == Some(libc::EDEADLK) {
            OpenError::Dataless
        } else {
            OpenError::Io(e)
        }
    }
}

trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

/// A source file opened read-only. Exposes only `Read` + `Seek`; there is no way to get a
/// writable handle from it.
pub struct ReadOnlyFile {
    inner: Box<dyn ReadSeek>,
    meta: EntryMeta,
}

impl ReadOnlyFile {
    pub(crate) fn new(inner: impl Read + Seek + Send + 'static, meta: EntryMeta) -> Self {
        ReadOnlyFile {
            inner: Box::new(inner),
            meta,
        }
    }

    /// Metadata observed at open time (from `fstat` on the open descriptor).
    pub fn meta(&self) -> &EntryMeta {
        &self.meta
    }
}

impl fmt::Debug for ReadOnlyFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadOnlyFile")
            .field("meta", &self.meta)
            .finish_non_exhaustive()
    }
}

impl Read for ReadOnlyFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Seek for ReadOnlyFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}
