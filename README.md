# OneDrive Explorer

A local, **read-only** explorer for your OneDrive folder on macOS. It indexes file metadata into a local SQLite database, indexes the text of files that are already on your Mac, and serves a simple web UI on `127.0.0.1`. You get fast name and content search, filters, categories, exact and probable duplicate detection, and folder-size stats, without OneDrive's own UI.

- **No network.** It never calls the OneDrive or Microsoft Graph APIs, or any other service. HTTP-client crates are banned by `cargo deny`.
- **Never writes to your OneDrive folder.** This is enforced by the type system, by clippy lints, by a macOS sandbox profile and by a snapshot test. See [`CLAUDE.md`](CLAUDE.md).
- **Doesn't download cloud-only files.** Only files already on your Mac are read for content. Cloud-only ("dataless") files are skipped, and the app also sets a macOS kernel policy (`IOPOL_MATERIALIZE_DATALESS_FILES_OFF`) at startup, so any accidental access to a cloud-only file fails instead of downloading it. The app refuses to start if that policy can't be set.
- **One accepted side effect:** reading a file's content makes macOS update its *last-access time* (atime), because the volume isn't mounted with `noatime`. Nothing else changes: not content, mtime, ctime, permissions or xattrs. Each file version is read once, because indexing is incremental.

It writes only to `data/` in this project folder (`index.sqlite`, `content-index/`, `models/`, optional `config.toml`). The folder is git-ignored. Its path is fixed at build time, so rebuild after moving the project.

## Requirements

- macOS, with OneDrive syncing to `~/Library/CloudStorage/OneDrive-Personal` (or pass `--root`)
- Rust 1.100 or newer (stable, edition 2024)
- For development: `cargo install --locked cargo-deny`

## Quick start

```sh
cargo build --release

# 1. Index: metadata scan (full on first run, then incremental), then content
#    indexing + hashing of local files. Add --no-content to skip the second part.
./target/release/onedrive-explorer scan

# Content indexing + hashing + embeddings only (no metadata rescan)
./target/release/onedrive-explorer index

# Embeddings only
./target/release/onedrive-explorer embed

# 2. Serve the UI
./target/release/onedrive-explorer serve          # --port 8787 by default
open http://127.0.0.1:8787/

# Summary in the terminal
./target/release/onedrive-explorer stats
```

You can also rescan from the **Scan** page in the UI. A rescan from the UI also runs content indexing and hashing when it finishes.

### Running under the sandbox (recommended)

`scripts/run-sandboxed.sh` runs the binary under `sandbox-exec` with [`sandbox/onedrive-explorer.sb`](sandbox/onedrive-explorer.sb). The profile:

- denies **all file writes** except the app-data dir (and `/dev/null`),
- explicitly denies writes under the OneDrive root,
- denies **all outbound network**. The loopback listener still accepts your browser.

```sh
scripts/run-sandboxed.sh scan
scripts/run-sandboxed.sh index
scripts/run-sandboxed.sh serve
scripts/run-sandboxed.sh stats
```

The script rebuilds the release binary first (quick when nothing changed), unless `OE_BIN` names one to run as is. It resolves real paths, refuses a data dir inside the root, and points `TMPDIR`/`SQLITE_TMPDIR` into the data dir. You can override the defaults with `OE_ROOT`, `OE_DATA_DIR` and `OE_BIN`.

`sandbox-exec` is deprecated by Apple but still works. It adds a second, OS-level guarantee on top of the read-only design of the code.

## Configuration

Precedence: CLI flags, then `<data-dir>/config.toml`, then defaults.

```sh
onedrive-explorer --root ~/Library/CloudStorage/OneDrive-Personal --data-dir /path/to/appdata serve --port 9000
```

```toml
# data/config.toml
root = "/Users/me/Library/CloudStorage/OneDrive-Personal"
port = 8787
watch = true                   # FSEvents change watching while serving
rescan_interval_minutes = 60   # periodic full rescan while serving (0 = off)
```

The data dir and the root must not contain each other. If they do, startup fails. Logging goes to stderr; set the level with `RUST_LOG` (e.g. `RUST_LOG=debug`).

## UI

| Page | What it does |
|---|---|
| **Search** (`/`) | **Names & paths:** substring search (FTS5 trigram, Unicode-normalized). **File contents:** full-text search over local files (tantivy; all words must match, accents ignored), ranked by relevance, with highlighted snippets. Filters: category, extension, size range, modified-date range, folder, cloud-only or local. Tag filter, tag chips on results, and tagging of ticked results in bulk. Sortable columns and pagination. |
| **Browse** | Folder navigation with recursive file counts, sizes and % cloud-only. |
| **Duplicates** | **Exact:** verified identical content (blake3), local files only. **Probable:** same size **and** same normalized name; normalization ignores case, Unicode form, and suffixes like `(1)`, `- Copy` and `copy 2`. Informational only. |
| **Versions** | Documents in the same folder whose names differ only by version markers (`v2`, `final`, `draft`, `rev 3`, `(2)`) or dates. Both edited versions and dated series (monthly statements, invoices) show up here. |
| **Tags** | Your tags with file counts. Rename (renaming onto an existing tag merges the two), delete, and review tagged paths that are no longer in the index. |
| **Stats** | Totals, size by category, % cloud-only, searchable files, exact-duplicate totals, largest files and folders, last scan. |
| **Scan** | Live progress, the **Rescan** button, watcher status, scan history (full, incremental, partial) and per-scan errors. Content job: progress, **Index content now** / **Cancel**, run history, and files whose text couldn't be extracted. |
| **File** | Full metadata, full path with a copy button, tags (add and remove), content-index status, blake3 hash, **related files** (same name in other formats, other versions, files modified within 10 minutes), exact and probable duplicates, and **Reveal in Finder** (`open -R`, which only selects the file in Finder). |

## How scanning works

- Walks the tree through `ReadOnlyRoot` (`crates/source`), the only code that touches it. It uses `lstat` only, never follows symlinks, and never opens files.
- Cloud-only files are detected with `st_flags & SF_DATALESS`.
- Junk is skipped: `.DS_Store`, `Icon\r`, `~$*`, `.~lock*`, `._*`, `.Trash`, `.Trashes` and similar.
- Rescans are incremental. A row is rewritten only when its size, mtime or flags changed, so downloading a file updates its cloud-only status. Files that are gone get removed.
- **Safety:** if the root can't be listed, or is empty while the index isn't (for example, OneDrive isn't mounted), the scan is marked failed and **nothing is removed**. If a subfolder can't be listed, its indexed files are kept.

**Documents and subcategories:** *documents* groups *text* (Word, txt, Markdown, e-books, …), *pdfs*, *presentations* and *spreadsheets*. In Search, filter by the whole group or by one subcategory; Stats shows the group total with its subcategories below. The other categories have no subcategories.

**Packages category:** installers, app packages and disk images (`.exe`, `.msi`, `.dmg`, `.pkg`, `.iso`, `.deb`, `.apk`, `.jar`, …; the full list is `PACKAGE_EXTS` in `crates/core/src/category.rs`) have their own category. Filter for it in Search, or see the total on Stats. They are indexed by name and metadata, including cloud-only ones; their contents aren't unpacked. Generic extensions such as `.bin` and `.img` stay in *other*. macOS `.app` and folder-style `.pkg` bundles are folders, so their files are listed individually.

## How content indexing works

- **Which files:** files already on your Mac with a supported type (txt/md/csv/json/…, HTML, PDF, DOCX/PPTX, ODT/ODP, XLSX/XLS/ODS), up to 50 MB each. At most 1 MB of extracted text is kept per file.
- **How it reads:** through `ReadOnlyRoot::open_read`, which opens read-only with `O_NOFOLLOW`, refuses cloud-only and non-regular files, and re-checks the open file's inode and flags.
- **Incremental:** a file is re-read only when its size or mtime changes. Files that are deleted are removed from the index. A file that becomes cloud-only keeps its indexed text.
- **Exact duplicates:** only files that share their size with another local file are hashed. First a blake3 of the first and last 64 KiB, then a full blake3 only when those match.
- **Failures:** corrupt or encrypted documents are recorded per file version and listed on the Scan page. PDF parsing runs with a panic guard and a 30 s timeout.

## Keeping the index up to date

While `serve` is running:

- **Watching (FSEvents):** the app subscribes to change notifications for the root. Watching only receives events; it never opens or touches files.
  - Junk files and ignored folders (`.DS_Store`, `~$*`, `.git`, …) are filtered out.
  - Events are debounced: the rescan starts once there's been 2 s without new changes, or after 30 s at most during constant activity.
  - Only the affected folders are rescanned (a *partial* scan). New, changed and removed files are picked up there, then content indexing, hashing and embeddings run for just those files.
  - A change at the top level of the root, or a notice from macOS that events were dropped, triggers a full incremental scan instead.
- **Periodic rescan:** a full incremental scan runs every 60 minutes as a fallback, for example when OneDrive changes a file's cloud-only status without sending an event.
- **Options:** `serve --no-watch` turns watching off; `serve --rescan-minutes N` changes the interval (0 = off). Both can also be set in `config.toml`.
- **Status:** the Scan page shows whether watching is active, when the last change and the last automatic scan happened, and whether any changes are pending. Partial scans appear in the history as `partial`, with the folders they covered.

## Semantic search (optional, local model)

Meaning search and "Similar files" use a local embedding model, `intfloat/multilingual-e5-small`: 384-dim, German + English, about 450 MB. It runs on the Mac's GPU via [candle](https://github.com/huggingface/candle).

It is an embedding model, not a chat LLM: it turns text into vectors for search and doesn't generate text. There is no separate model server to start (no Ollama, Python or API key). The app loads the model itself, from local files.

### Running the local model

1. **Install the model once.** This script is the only step that uses the network, and the app never calls it:

   ```sh
   scripts/fetch-model.sh   # pinned revision + sha256 check → <data-dir>/models/multilingual-e5-small/
   ```

   With a custom data dir, use the same one for both steps: `OE_DATA_DIR=/path scripts/fetch-model.sh`, then `OE_DATA_DIR=/path scripts/run-sandboxed.sh …` (or `--data-dir /path` when running the binary directly).

2. **Compute the embeddings.** Stop the server first if it's running. If you have never scanned, run `scan` instead; it includes this step.

   ```sh
   scripts/run-sandboxed.sh embed
   ```

3. **Start the server.** It loads the model at startup, which can take several seconds while the GPU warms up.

   ```sh
   scripts/run-sandboxed.sh serve
   ```

4. **Check it.** The Scan page shows the model, the device (`Metal GPU` or `CPU`) and how much is still pending. `stats` prints the same counts in the terminal. Then try **Search → Meaning**.

The model uses the GPU when Metal is available and the CPU otherwise. To force the CPU (slower):

```sh
OE_DEVICE=cpu scripts/run-sandboxed.sh serve
```

| Problem | Fix |
|---|---|
| "Embedding model not installed" | Run `scripts/fetch-model.sh` with the same data dir, then restart the server. |
| Checksum mismatch in `fetch-model.sh` | Delete `<data-dir>/models/multilingual-e5-small/` and run the script again; it doesn't re-download files that already exist. |
| "loading model from …" error at startup | A model file is missing or damaged. Run `scripts/fetch-model.sh`; if its check fails, delete the folder and run it again. |
| Meaning search finds nothing new after `embed` | Restart the server; it reads the vectors into memory at startup. |

To turn semantic search off, delete `<data-dir>/models/multilingual-e5-small/` and restart. Everything else works without the model.

### When the model loads

The model loads once, at startup of a command that needs it, and stays in memory until that process exits. There is no idle unload.

| Command | Loads the model? |
|---|---|
| `serve` | Yes, before the web server starts listening. Rescans reuse it. |
| `scan` | Yes, after the metadata scan, even if nothing needs embedding. |
| `index`, `embed` | Yes, at the start. |
| `scan --no-content`, `stats` | No. |

Loading reads the files from `<data-dir>/models/multilingual-e5-small/`, puts the weights on the GPU (or CPU) and runs one warm-up query, so the first search isn't slowed down by shader compilation (about 10 s). The stored vectors are then read into memory.

If the model is missing, `serve`, `scan` and `index` continue without semantic features, and `embed` exits with an error. If you install it while `serve` is running, restart `serve`: it only checks at startup.

### How it works

- **What is embedded:**
  - the folder path and name of every file, so it also covers cloud-only files;
  - up to 8 text chunks of each locally indexed document.
- **Skipped names:** names without real words (`IMG_1865.JPG`, `20210414_150942.jpg`) aren't embedded, because they would match every query.
- **When it runs:** automatically after each scan's content job, and incrementally, so only new, renamed or changed files are embedded. The first run over ~93k names took about 3.5 minutes on Metal.
- **Search → Meaning:** finds files by meaning in any language, e.g. "rental contract" also finds `Wohnungsgeberbestätigung.pdf`. Results show a similarity score.
- **File page → Similar files:** nearest files by content when the file is local and indexed, otherwise by name and folder.
- **Memory:** the server uses about 1.4 GB of RAM with the model loaded.

## Related files and tags

- **Same name, other formats:** files with the same normalized stem and a different extension (`Report.docx` ↔ `Report.pdf`). Same-folder matches come first. Very common stems (more than 50 matches, e.g. `index`, `readme`) only show matches in the same folder.
- **Other versions:** the stem with version markers, dates and small trailing numbers removed (`Budget v2 FINAL` → `budget`). This only applies to documents, spreadsheets, presentations and PDFs, because photos and code would produce noise.
- **Modified around the same time:** files whose mtime is within ±10 minutes. If more than 20 files fall in that window, the list is collapsed and labelled as a probable bulk copy, sync or restore.
- **Tags** are stored only in this app's SQLite DB and keyed by relative path. They are never written to your files: no xattrs, no Finder tags. If a tagged file is moved or renamed, the tag stays on the old path and is listed on the Tags page, where you can forget it.

## Development

```sh
scripts/check.sh   # fmt --check, build, clippy -D warnings, tests, cargo deny
```

Workspace layout (see [`CLAUDE.md`](CLAUDE.md) and [`docs/PLAN.md`](docs/PLAN.md)):

```
crates/core     domain types, categories, ignore rules, name normalization (no I/O)
crates/source   SourceTree trait + ReadOnlyRoot (the only filesystem gateway) + MemTree fixture
crates/scanner  walker + incremental sync + read-only snapshot test
crates/store    SQLite schema/migrations, FTS5 search, duplicates, stats, content state, hashes
crates/extract  bytes → text for supported document types (no I/O)
crates/content  content job: tantivy indexer + blake3 hasher (reads only via open_read)
crates/semantic local embeddings (candle BERT), embed job, in-memory cosine index (no source reads)
crates/web      axum + askama UI, embedded CSS/JS, local-only guards
crates/app      `onedrive-explorer` binary (scan / serve / stats)
```

Read-only enforcement in tests: `crates/scanner/tests/readonly_snapshot.rs` snapshots a fixture tree before and after a full scan, a rescan and two content-indexing and hashing runs. The snapshot covers paths, sizes, mtime, ctime, modes, flags, inodes, xattrs and contents; atime is the documented exception. The test asserts nothing changed. A companion test shows that the snapshot does detect xattr and chmod changes. Other tests check that cloud-only files are never opened.

## Roadmap

1. ✅ Metadata index, search, browse, probable duplicates, stats
2. ✅ Content search (tantivy) for locally available files; exact duplicates via blake3
3. ✅ Related files (other formats, versions & series, co-modified); user tags stored in our DB only
4. ✅ Local semantic similarity (multilingual-e5-small via candle; Meaning search, Similar files)
5. ✅ FSEvents change watching with debounced partial rescans + periodic fallback (still read-only)
