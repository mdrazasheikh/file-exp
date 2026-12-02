# Phase 4 plan — semantic similarity (local embeddings)

Status: **approved 2026-12-02** — model A (multilingual-e5-small), fetched once via `scripts/fetch-model.sh` (pinned rev + sha256, verified against Hugging Face LFS hashes), embed names of all files + content of local documents.

## Finding: the planned crate breaks rule 1
CLAUDE.md names `fastembed-rs`/`ort` for Phase 4. Their dependency tree contains `reqwest`,
`hyper-tls`, `native-tls`, `rustls` and `hf-hub`: model download at runtime. It also contains
`ort-sys`, which downloads ONNX Runtime binaries at build time. All of these are banned by rule 1 /
`deny.toml`.

**Proposed instead:** `candle` (Hugging Face's pure-Rust ML framework) + `tokenizers` with
`default-features = false`. Verified in a scratch crate on this Mac:
- 180 crates in the tree, **zero** HTTP/TLS/hf-hub crates.
- Builds and runs on the Apple GPU (Metal), with a CPU fallback.
- It loads a model only from local files (`config.json`, `tokenizer.json`, `model.safetensors`).

## Read-only / no-network guarantees
- **Rule 1:** the app never downloads anything. The model is loaded only from
  `<data-dir>/models/<name>/`. If it's missing, the semantic features show "model not installed"
  plus instructions. The sandbox already blocks network, so a download attempt would fail anyway.
- **Rule 2:** no new reads of source files. Embeddings are computed from data we already store:
  file names/paths (SQLite) and extracted text (tantivy stored field).
- `deny.toml`: also ban `hf-hub`, `ort`, `ort-sys`, `fastembed`.

## What gets embedded
| Vector | Source | Covers |
|---|---|---|
| **name** | folder path + file name, e.g. `Steuern 2023 / Lohnsteuerbescheinigung.pdf` | **all ~93k files**, including the 96% that are cloud-only |
| **content** | extracted text of local documents, split into ~400-token chunks (max 8 per file) | local documents with text (35 today, more as you download files) |

## Features
- **Search → "Meaning" mode** (third option next to Names / Contents). Finds files by meaning,
  across languages. Example: "rental contract" finds `Mietvertrag_Wohnung.pdf`. Name vectors cover
  everything; content chunks boost local documents.
- **File page → "Similar files"**: nearest neighbours by content (if local and indexed), otherwise
  by name.
- **Stats/Scan**: embedding status (model, vectors, pending) and a run/cancel button.

## Design
- New crate `crates/semantic` (`oe-semantic`): model loading (candle BERT), tokenization, mean
  pooling + L2 normalisation, batching on Metal or CPU.
- Storage: migration 0004 adds `embeddings(kind, file_id, chunk, model, size, modified, vec BLOB f16)`.
  Rows are keyed to the file version (size + mtime) and the model name, so changing either
  re-embeds only what's affected.
- Search: brute-force cosine similarity over an in-memory f16 matrix (93k × 384 ≈ 72 MB), about
  20–40 ms per query. No vector-DB dependency.
- Runs automatically after each scan's content job, only when the model is installed (same as
  Phase 2's "after each scan"). It's incremental: only new or renamed files are embedded. The first
  run over ~93k names takes a few minutes on Metal.

## Build steps (each passes `scripts/check.sh`)
1. `semantic` crate: load model from a dir, embed texts; tests with a tiny randomly initialised BERT
   built in the test (no downloads in tests either).
2. Store migration 0004 + vector queries; in-memory index + cosine top-k.
3. Embedding job (names + content chunks), wired after the content job; progress, cancel.
4. UI: Meaning search mode, Similar files, status on Scan/Stats; CLI `embed`; `stats` line.
5. Docs: CLAUDE.md (replace fastembed/ort with candle; model-location rule), README "Installing
   the model".

## Open questions
1. **Model.**
   - **(A, recommended)** `intfloat/multilingual-e5-small`: 118M params, 384-dim, ~470 MB. Handles
     German + English (your files mix both).
   - (B) `sentence-transformers/all-MiniLM-L6-v2`: 23M params, ~90 MB, faster, but English-only.
2. **Getting the model onto disk** (the app itself never downloads):
   - **(A, recommended)** I add `scripts/fetch-model.sh`, a separate script you run explicitly with
     `curl`; it isn't part of the app. I run it once now, with your OK, from huggingface.co.
   - (B) Same script, but you run it yourself.
   - (C) You download the three files manually into `<data-dir>/models/<name>/`.
3. **What to embed:**
   - **(A, recommended)** Names of all files + content of local documents.
   - (B) Content only (just the ~35 local docs today, so it's of limited use right now).

## Implementation notes (2026-12-02)
- **f32, not f16:** candle's BERT builds the attention mask as `(1 - mask) * f32::MIN`, which is
  `0 * -inf = NaN` in f16. The embedder runs in f32 and rejects any non-finite output.
- **Meaningless names are not embedded:** names with no real word (`IMG_1865.JPG`,
  `PXL_….jpg`, `20210414_150942.jpg`) embed to a generic point that matched every query. They
  get an empty marker row (key `n2:<path>`) so they aren't retried. On real data: 67,880
  embedded, 25,268 skipped. Those files remain findable by name, content and folder.
- **Warm-up:** the first Metal run compiles shaders (~13 s), so `Embedder::load` runs one dummy
  query. The first real query then takes ~55 ms.
- **Real run (sandboxed):** names took ~3.5 min on Metal; queries take ~50 ms. Server RSS is
  ~1.4 GB, mostly the f32 model on the GPU's unified memory.
