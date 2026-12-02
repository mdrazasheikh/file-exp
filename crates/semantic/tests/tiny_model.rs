//! Pipeline tests with a tiny, randomly initialised BERT written to a temp dir.
//! Nothing is downloaded. (`real_model_*` uses the installed model and is #[ignore]d.)
#![allow(
    clippy::disallowed_methods,
    reason = "writes a fixture model into a temp dir"
)]

use candle_core::{DType, Device};
use candle_nn::{VarBuilder, VarMap};
use candle_transformers::models::bert::{BertModel, Config};
use oe_content::{ContentIndex, ContentProgress};
use oe_scanner::{Progress, run_scan};
use oe_semantic::{Embedder, SemanticEngine, job};
use oe_source::fixture::MemTree;
use oe_store::Store;
use std::collections::HashMap;
use std::path::Path;

const WORDS: &[&str] = &[
    "<pad>", "[UNK]", "passage", "query", ":", "/", "budget", "report", "rental", "contract",
    "holiday", "photos", "pdf", "txt", "notes", "invoice", "2024",
];

fn write_tiny_model(dir: &Path) {
    let cfg = r#"{"vocab_size": 17, "hidden_size": 16, "num_hidden_layers": 1,
      "num_attention_heads": 2, "intermediate_size": 32, "hidden_act": "gelu",
      "hidden_dropout_prob": 0.0, "max_position_embeddings": 64, "type_vocab_size": 2,
      "initializer_range": 0.02, "layer_norm_eps": 1e-12, "pad_token_id": 0,
      "classifier_dropout": null, "model_type": "bert"}"#;
    std::fs::write(dir.join("config.json"), cfg).unwrap();
    let config: Config = serde_json::from_str(cfg).unwrap();
    let varmap = VarMap::new();
    let vb = VarBuilder::from_varmap(&varmap, DType::F32, &Device::Cpu);
    BertModel::load(vb, &config).unwrap();
    varmap.save(dir.join("model.safetensors")).unwrap();

    use tokenizers::models::wordlevel::WordLevel;
    use tokenizers::pre_tokenizers::whitespace::Whitespace;
    let vocab: HashMap<String, u32> = WORDS
        .iter()
        .enumerate()
        .map(|(i, w)| (w.to_string(), i as u32))
        .collect();
    let model = WordLevel::builder()
        .vocab(vocab.into_iter().collect())
        .unk_token("[UNK]".into())
        .build()
        .unwrap();
    let mut tok = tokenizers::Tokenizer::new(model);
    tok.with_pre_tokenizer(Some(Whitespace {}));
    tok.save(dir.join("tokenizer.json"), false).unwrap();
}

fn tiny() -> (tempfile::TempDir, Embedder) {
    let dir = tempfile::tempdir().unwrap();
    write_tiny_model(dir.path());
    let e = Embedder::load(dir.path(), "tiny").unwrap();
    (dir, e)
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[test]
fn embeddings_are_unit_and_padding_invariant() {
    let (_d, e) = tiny();
    assert_eq!(e.dims(), 16);
    let short = "budget".to_string();
    let long = "rental contract holiday photos invoice 2024 notes report".to_string();
    let alone = e.embed_passages(std::slice::from_ref(&short)).unwrap();
    let batched = e.embed_passages(&[short.clone(), long]).unwrap();
    for v in &batched {
        let n = dot(v, v).sqrt();
        assert!((n - 1.0).abs() < 1e-4, "norm {n}");
    }
    // Padding must not change a short text's embedding (attention mask + masked pooling).
    let cos = dot(&alone[0], &batched[0]);
    assert!(cos > 0.9999, "padding changed embedding: cos={cos}");
    // Deterministic.
    assert_eq!(e.embed_passages(&[short]).unwrap(), alone);
    assert!(e.embed_passages(&[]).unwrap().is_empty());
}

#[test]
fn job_embeds_names_and_content_incrementally() {
    let (_d, e) = tiny();
    let tree = MemTree::new();
    tree.file_with(
        "Docs/budget report.txt",
        b"budget report 2024 invoice notes",
        1,
    );
    tree.file_with("Docs/rental contract.txt", b"rental contract", 1);
    tree.dataless_file("Photos/holiday photos.pdf", 100, 1);
    tree.file("Photos/x.jpg", 10, 1);

    let mut store = Store::open_in_memory().unwrap();
    run_scan(&tree, &mut store, &Progress::default()).unwrap();
    let content = ContentIndex::open_in_ram().unwrap();
    let p = ContentProgress::default();
    assert!(p.try_claim());
    oe_content::job::run(&tree, &mut store, &content, &p);
    let before_opens = tree.opened_paths().len();

    let p = ContentProgress::default();
    let r = job::run(&mut store, &content, &e, &p).unwrap();
    // "Photos/x.jpg" has no meaningful name -> marker row, no vector.
    assert_eq!(
        (r.names, r.skipped_names, r.content_files),
        (3, 1, 2),
        "{r:?}"
    );
    assert_eq!(
        tree.opened_paths().len(),
        before_opens,
        "embedding must not read source files"
    );

    let st = store
        .embedding_stats("tiny", job::NAME_KEY_VERSION)
        .unwrap();
    assert_eq!((st.pending_names, st.pending_content), (0, 0));
    let r = job::run(&mut store, &content, &e, &p).unwrap();
    assert_eq!((r.names, r.content_files), (0, 0), "second run is a no-op");

    let engine = SemanticEngine::new(e, &store).unwrap();
    assert_eq!(engine.counts(), (3, 2));
    let hits = engine.search("budget", 10).unwrap();
    assert_eq!(hits.len(), 3);
    let id = hits[0].0;
    assert!(engine.similar(id, 3).iter().all(|(i, _)| *i != id));
}

/// Uses the real installed model. Run with:
/// `cargo test -p oe-semantic --release -- --ignored real_model`
#[test]
#[ignore]
fn real_model_understands_meaning_across_languages() {
    let dir =
        std::env::var("OE_MODEL_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| {
                std::env::var("HOME").map(std::path::PathBuf::from).unwrap()
            .join("Library/Application Support/onedrive-explorer/models/multilingual-e5-small")
            });
    let e = Embedder::load(&dir, oe_semantic::MODEL_NAME).unwrap();
    assert_eq!(e.dims(), 384);
    let q = e.embed_query("rental contract for my apartment").unwrap();
    let docs = e
        .embed_passages(&[
            "Wohnung / Mietvertrag Hamburg.pdf".into(),
            "Urlaub / Fotos Strand Sommer.jpg".into(),
            "Steuern / Lohnsteuerbescheinigung 2023.pdf".into(),
        ])
        .unwrap();
    let s: Vec<f32> = docs.iter().map(|d| dot(&q, d)).collect();
    eprintln!("scores: {s:?} on {}", e.device_name());
    assert!(s[0] > s[1] && s[0] > s[2], "{s:?}");
}
