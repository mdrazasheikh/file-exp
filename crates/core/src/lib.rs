//! Domain types and pure logic for onedrive-explorer. No I/O lives here.

pub mod category;
pub mod config;
pub mod human;
pub mod ignore;
pub mod normalize;
pub mod record;
pub mod related;

pub use category::{Category, CategoryFilter};
pub use config::Config;
pub use record::FileRecord;
