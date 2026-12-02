//! Local semantic similarity (Phase 4).
//!
//! RULES (CLAUDE.md): the model is loaded only from local files in the app-data dir and is
//! never downloaded (rule 1). Embeddings are computed from data we already store — file
//! names (SQLite) and extracted text (tantivy) — so nothing new is read from the source
//! tree (rule 2).

mod embedder;
mod index;
pub mod job;
pub mod pipeline;

pub use embedder::{Embedder, MODEL_NAME};
pub use index::VectorIndex;

use std::sync::RwLock;

#[derive(Debug, thiserror::Error)]
pub enum SemanticError {
    #[error("model: {0}")]
    Model(String),
    #[error("{0}")]
    Store(#[from] oe_store::StoreError),
    #[error("content index: {0}")]
    Index(#[from] oe_content::IndexError),
}

impl From<candle_core::Error> for SemanticError {
    fn from(e: candle_core::Error) -> Self {
        SemanticError::Model(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, SemanticError>;

/// Loaded model + in-memory vectors, shared by the web server and jobs.
pub struct SemanticEngine {
    pub embedder: Embedder,
    index: RwLock<VectorIndex>,
}

impl SemanticEngine {
    pub fn new(embedder: Embedder, store: &oe_store::Store) -> Result<SemanticEngine> {
        let index = VectorIndex::load(store, embedder.model_name(), embedder.dims())?;
        Ok(SemanticEngine {
            embedder,
            index: RwLock::new(index),
        })
    }

    /// Rebuild the in-memory index from the store (after an embedding run).
    pub fn reload(&self, store: &oe_store::Store) -> Result<()> {
        let fresh = VectorIndex::load(store, self.embedder.model_name(), self.embedder.dims())?;
        if let Ok(mut idx) = self.index.write() {
            *idx = fresh;
        }
        Ok(())
    }

    /// Files ranked by meaning for a free-text query: `(file_id, score)`, best first.
    pub fn search(&self, query: &str, k: usize) -> Result<Vec<(i64, f32)>> {
        let q = self.embedder.embed_query(query)?;
        Ok(self
            .index
            .read()
            .map(|i| i.search(&q, k))
            .unwrap_or_default())
    }

    /// Files most similar to `file_id` (by content if available, else by name).
    pub fn similar(&self, file_id: i64, k: usize) -> Vec<(i64, f32)> {
        self.index
            .read()
            .map(|i| i.similar(file_id, k))
            .unwrap_or_default()
    }

    pub fn counts(&self) -> (usize, usize) {
        self.index
            .read()
            .map(|i| (i.name_count(), i.content_count()))
            .unwrap_or_default()
    }
}
