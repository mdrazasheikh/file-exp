//! Content jobs: full-text indexing (tantivy) and exact-duplicate hashing.
//!
//! RULE (CLAUDE.md #2): content is read only through `SourceTree::open_read`, which refuses
//! dataless files. Jobs never touch the filesystem directly.

pub mod hasher;
pub mod index;
pub mod indexer;
pub mod job;
mod progress;

pub use index::{ContentIndex, Hit, IndexError};
pub use progress::{ContentClaim, ContentProgress, ContentSnapshot};
