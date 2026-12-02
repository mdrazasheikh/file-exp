//! Embedding job: name vectors for all files, content-chunk vectors for indexed documents.
//! Inputs come from our own store/index — never from the source tree.

use crate::index::to_bytes;
use crate::{Embedder, Result};
use oe_content::{ContentIndex, ContentProgress};
use oe_store::Store;

const NAME_BATCH: usize = 64;
const CONTENT_FILES_PER_PAGE: u32 = 16;
const CHUNK_CHARS: usize = 1500;
const MAX_CHUNKS: usize = 8;
const CONTENT_BATCH: usize = 8;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EmbedReport {
    pub names: u64,
    /// Names with no meaningful words (e.g. `IMG_1865.JPG`): recorded, not embedded.
    pub skipped_names: u64,
    pub content_files: u64,
    pub chunks: u64,
    pub pruned: u64,
}

/// Bump when the name-embedding policy changes; stored in the row key so affected rows are
/// recomputed.
pub const NAME_KEY_VERSION: &str = "n2";

/// Camera/scanner/device prefixes that carry no meaning on their own.
const DEVICE_PREFIXES: &[&str] = &[
    "img", "pxl", "dsc", "dscn", "dscf", "vid", "mvimg", "pano", "burst", "wp", "gopr", "mvi",
    "sam", "mp", "jpg", "jpeg", "heic", "png", "mov", "mp4", "pdf",
];

/// Does the file name (without folders) contain at least one real word? Names like
/// `IMG_1865.JPG`, `PXL_20220607_192644445.MP.jpg` or `20210414_150942.jpg` do not; their
/// vectors would be near-identical generic points that match every query.
pub fn meaningful_name(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let mut word = String::new();
    let mut found = false;
    let mut check = |w: &mut String| {
        let lw = w.to_lowercase();
        if lw.chars().count() >= 3 && !DEVICE_PREFIXES.contains(&lw.as_str()) {
            found = true;
        }
        w.clear();
    };
    for c in name.chars() {
        if c.is_alphabetic() {
            word.push(c);
        } else {
            check(&mut word);
        }
    }
    check(&mut word);
    found
}

/// "Folder / Sub / Q3 Report final.pdf" — separators turned into spaces so the model sees
/// words, folders kept as context.
pub fn name_text(path: &str) -> String {
    path.split('/')
        .map(|p| p.replace(['_', '-', '.', '+'], " "))
        .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join(" / ")
}

/// Split text into up to `MAX_CHUNKS` chunks of about `CHUNK_CHARS`, on whitespace.
pub fn chunks(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    for word in text.split_whitespace() {
        if cur.len() + word.len() + 1 > CHUNK_CHARS && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
            if out.len() == MAX_CHUNKS {
                return out;
            }
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    if !cur.is_empty() && out.len() < MAX_CHUNKS {
        out.push(cur);
    }
    out
}

pub fn run(
    store: &mut Store,
    content: &ContentIndex,
    embedder: &Embedder,
    progress: &ContentProgress,
) -> Result<EmbedReport> {
    let model = embedder.model_name().to_string();
    let mut report = EmbedReport {
        pruned: store.prune_embeddings(&model)?,
        ..Default::default()
    };

    let stats = store.embedding_stats(&model, NAME_KEY_VERSION)?;
    progress.start_phase("embedding names", stats.pending_names);
    loop {
        if progress.cancelled() {
            return Ok(report);
        }
        let todo = store.name_embed_todo(&model, NAME_KEY_VERSION, 1024)?;
        if todo.is_empty() {
            break;
        }
        for batch in todo.chunks(NAME_BATCH) {
            if progress.cancelled() {
                return Ok(report);
            }
            // Meaningless names get an empty marker row (not loaded into the index) so they
            // are not retried on every run.
            let (keep, skip): (Vec<_>, Vec<_>) =
                batch.iter().partition(|(_, p)| meaningful_name(p));
            let texts: Vec<String> = keep.iter().map(|(_, p)| name_text(p)).collect();
            let vecs = embedder.embed_passages(&texts)?;
            let key = |p: &str| format!("{NAME_KEY_VERSION}:{p}");
            let mut rows: Vec<(i64, String, Vec<u8>)> = keep
                .iter()
                .zip(vecs)
                .map(|((id, path), v)| (*id, key(path), to_bytes(&v)))
                .collect();
            rows.extend(skip.iter().map(|(id, path)| (*id, key(path), vec![])));
            store.put_name_embeddings(&model, &rows)?;
            report.names += keep.len() as u64;
            report.skipped_names += skip.len() as u64;
            for _ in 0..rows.len() {
                progress.step();
            }
        }
    }

    progress.start_phase("embedding content", stats.pending_content);
    let mut skipped = std::collections::HashSet::new();
    loop {
        let todo: Vec<_> = store
            .content_embed_todo(&model, CONTENT_FILES_PER_PAGE + skipped.len() as u32)?
            .into_iter()
            .filter(|(id, _)| !skipped.contains(id))
            .collect();
        if todo.is_empty() {
            break;
        }
        for (file_id, key) in todo {
            if progress.cancelled() {
                return Ok(report);
            }
            progress.step();
            let parts = match content.stored_text(file_id)? {
                Some(t) => chunks(&t),
                None => vec![],
            };
            if parts.is_empty() {
                skipped.insert(file_id);
                continue;
            }
            let mut vecs = vec![];
            for batch in parts.chunks(CONTENT_BATCH) {
                vecs.extend(embedder.embed_passages(batch)?);
            }
            let bytes: Vec<Vec<u8>> = vecs.iter().map(|v| to_bytes(v)).collect();
            store.put_embeddings("content", file_id, &model, &key, &bytes)?;
            report.content_files += 1;
            report.chunks += bytes.len() as u64;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_text_is_wordy() {
        assert_eq!(
            name_text("Steuern_2023/Lohn-steuer.bescheinigung.pdf"),
            "Steuern 2023 / Lohn steuer bescheinigung pdf"
        );
    }

    #[test]
    fn detects_meaningless_names() {
        for p in [
            "Camera Roll/20210414_150942.jpg",
            "x/IMG_1865.JPG",
            "x/PXL_20220607_192644445.MP.jpg",
            "x/DSC01234.JPG",
            "x/12345.pdf",
        ] {
            assert!(!meaningful_name(p), "{p}");
        }
        for p in [
            "x/Rental Agreement.pdf",
            "x/Mietvertrag_2021.pdf",
            "x/IMG_1865 Hochzeit.jpg",
            "x/Screenshot 2024-01-01.png",
        ] {
            assert!(meaningful_name(p), "{p}");
        }
    }

    #[test]
    fn chunks_are_bounded() {
        let text = "word ".repeat(10_000);
        let c = chunks(&text);
        assert_eq!(c.len(), MAX_CHUNKS);
        assert!(c.iter().all(|c| c.len() <= CHUNK_CHARS));
        assert_eq!(chunks("short text"), ["short text"]);
        assert!(chunks("   ").is_empty());
    }
}
