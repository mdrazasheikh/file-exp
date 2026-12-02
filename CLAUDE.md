# CLAUDE.md — onedrive-explorer

Local, read-only explorer for a OneDrive folder synced on macOS. Rust workspace, server-rendered web UI on 127.0.0.1.

## NON-NEGOTIABLE RULES — read before every change

### 1. No external APIs, no network egress
- Never use the OneDrive / Microsoft Graph API or any other cloud/external API. The only data source is the local filesystem.
- No outbound network calls of any kind: no HTTP client crates (reqwest, ureq, hyper client, isahc, surf, curl, attohttpc, …), no telemetry, no update checks, no CDNs, no web fonts, no externally hosted assets in HTML.
- `deny.toml` bans HTTP-client crates. Never weaken it. If a new dependency pulls one in transitively, pick a different dependency.
- **ML models are local files only.** The app loads the embedding model from `<data-dir>/models/<name>/` and never downloads it. `scripts/fetch-model.sh` is a separate, explicitly-run script (pinned revision + sha256) — never call it from the app. `fastembed`, `ort`, `ort-sys` and `hf-hub` are banned (network at build/run time); use `candle` + `tokenizers` (`default-features = false`).

### 2. STRICTLY READ-ONLY on the indexed tree
The app must never write, modify, rename, move, delete, touch, or set xattrs/permissions/ACLs on anything under the indexed root. Applies to every component: scanner, rescans, watchers, workers, web server, and all future features.

- **Single gateway:** all access to the source tree goes through `ReadOnlyRoot` in `crates/source` (via the `SourceTree` trait). It exposes read operations only. No other crate calls `std::fs` (or `walkdir`/`jwalk`/`notify`/etc.) on source paths. Background jobs receive only `Arc<dyn SourceTree>`.
- **Open flags:** file opens are read-only: `File::open` or `OpenOptions::new().read(true)` — never `write/append/create/create_new/truncate`.
- **No symlink following:** use `symlink_metadata` (lstat). Never `canonicalize` or `metadata` through a link inside the tree.
- **Dataless files:** files with `st_flags & SF_DATALESS (0x40000000)` are cloud-only placeholders. Reading their content triggers a download — never read content of dataless files. Content is read ONLY via `ReadOnlyRoot::open_read`, which refuses dataless files; the app also sets the process policy `IOPOL_MATERIALIZE_DATALESS_FILES_OFF` at startup (`oe_source::forbid_dataless_materialization`) so the kernel fails, rather than downloads, any access to a dataless file.
- **Sole accepted exception (approved by the user 2026-12-01):** the kernel updating a file's **atime** when we read its content (the Data volume is not `noatime`; macOS has no `O_NOATIME`). Never "restore" atime — that would be a write. No other metadata change is acceptable. Content is read incrementally (once per file version) to keep this minimal.
- **OS layer:** `sandbox/onedrive-explorer.sb` + `scripts/run-sandboxed.sh` deny `file-write*` everywhere except the app-data dir, and deny outbound network.
- **Lint layer:** `clippy.toml` `disallowed-methods` bans mutating `std::fs` APIs. The only permitted exceptions, each a narrow `#[expect(clippy::disallowed_methods, reason = "…")]`: `crates/store` / `crates/app` for the app-data dir, and `root_prefixes` in `crates/source/src/watch.rs`, which canonicalizes the root's own location (to match FSEvents paths) and never a path inside the tree. Tests may `allow` it for fixture setup in temp dirs.
- **Test layer:** `crates/scanner/tests/readonly_snapshot.rs` snapshots a fixture tree (paths, sizes, mtimes, ctimes, modes, flags, inodes, xattrs, contents — everything except atime) before/after scan + rescan + content indexing + hashing and asserts equality. Keep it passing; extend it when adding source-touching features.
- **If a feature seems to need writing to the source tree: STOP and ask the user. Do not implement it.**

The ONLY place the app writes is its data dir: `~/Library/Application Support/onedrive-explorer/` (SQLite DB, content index, config). Overridable via `--data-dir` / config. Startup refuses a data dir that is inside the indexed root (and vice versa).

### 3. Local-only
- Web server binds `127.0.0.1` only. Never `0.0.0.0` / `::`. Validate the `Host` header (reject non-localhost → DNS-rebinding guard). State-changing routes are POST-only.
- Skip OS/OneDrive junk: `.DS_Store`, `Icon\r`, `.~lock*`, `~$*`, `._*`, `.localized`, `.Trash`, `.Trashes`, `.fseventsd`, `.Spotlight-V100`, `.TemporaryItems`, `*.tmp` partial-download files.

## Context
- OneDrive syncs via Apple File Provider to `~/Library/CloudStorage/OneDrive-Personal` (default; configurable via `--root` / config, never hardcoded elsewhere).
- Files On-Demand is on: many files are dataless. Metadata (lstat) is local and safe; content reads trigger downloads.
- macOS filenames are often NFD — normalize to NFC for search/comparison, store original bytes for display/paths.

## Architecture (Cargo workspace)
| Crate | Role | May touch source tree? |
|---|---|---|
| `crates/core` (`oe-core`) | Domain types: `FileRecord`, `Category`, `Config`, name normalization, categorization, ignore rules, related-file keys. No I/O. | No |
| `crates/source` (`oe-source`) | `SourceTree` trait + `ReadOnlyRoot` impl (+ test fixtures). Only crate allowed to touch the tree. | **Yes, read-only** |
| `crates/scanner` (`oe-scanner`) | Walk via `SourceTree`, metadata → `FileRecord`, incremental diff. | Only via `source` |
| `crates/store` (`oe-store`) | SQLite (`rusqlite`, bundled, FTS5), migrations, queries (incl. content state, hashes, related files, tags). Writes to app-data dir only. | No |
| `crates/extract` (`oe-extract`) | Pure bytes → text (txt/md/html, PDF, DOCX/PPTX/ODF, spreadsheets). No I/O. | No |
| `crates/semantic` (`oe-semantic`) | Embedding model (candle BERT, loaded from local files), embed job, in-memory cosine index. Uses only names (DB) and extracted text (tantivy) — no source reads. | No |
| `crates/content` (`oe-content`) | Content job: tantivy index in `<data-dir>/content-index/` + blake3 hashing (exact dupes). Reads only via `open_read`. | Only via `source` |
| `crates/web` (`oe-web`) | `axum` + `askama` templates + embedded CSS. Plain HTML forms, no SPA/JSON API/npm. | Only via `source`/`scanner` |
| `crates/app` (`onedrive-explorer`) | Binary: `clap` subcommands `scan`, `index`, `embed`, `serve`, `stats`; config; `tracing`; sets the no-download policy at startup. | Only via `source` |

## Phases
1. ✅ Metadata scan, incremental rescan, categories, FTS name/path search, probable dupes (size + normalized name), UI pages: Search, Browse, Duplicates, Stats, Scan status, File detail.
2. ✅ Content search (`tantivy`) for local PDF/DOCX/PPTX/ODF/XLSX(`calamine`)/TXT/MD/HTML (≤ 50 MB, ≤ 1 MB text); exact dupes via size → partial → full `blake3`. Runs automatically after each successful scan. Plan: `docs/PHASE2.md`.
3. ✅ Related files (same normalized stem across exts; version/series families via `oe_core::related::version_base`, documents only; files modified within ±10 min, bulk windows collapsed) and user tags stored in OUR DB only (`tags`, `file_tags` keyed by relative path). Tags must never be written to files (no xattrs, no Finder tags).
4. ✅ Local embeddings with `candle` (Metal/CPU) + `multilingual-e5-small` (384-dim): name vectors for all files, content-chunk vectors for local documents; Meaning search + Similar files. Plan: `docs/PHASE4.md`.
5. ✅ FSEvents watching (`notify` 9, FSEvents only, wrapped in `crates/source` as `ReadOnlyRoot::watch`) → debounced (2 s quiet / 30 s max) partial rescans of changed folders (`run_partial_scan`; root-level or dropped events → full scan) + periodic full rescan (default 60 min). Only while serving. Our own scans/indexing produce no FS events (asserted in the snapshot test).

## Commands
```sh
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
cargo deny check            # install once: cargo install --locked cargo-deny
scripts/check.sh            # runs all five
```
All five must pass after every change.

Run:
```sh
cargo run -p onedrive-explorer -- scan  [--root PATH] [--data-dir PATH] [--no-content]
cargo run -p onedrive-explorer -- index        # content + hashes + embeddings
cargo run -p onedrive-explorer -- embed        # embeddings only
scripts/fetch-model.sh                         # one-time, explicit model download (NOT the app)
cargo run -p onedrive-explorer -- serve [--port 8787] [--no-watch] [--rescan-minutes N]
cargo run -p onedrive-explorer -- stats
scripts/run-sandboxed.sh serve     # under sandbox-exec profile
```
