# Phase 2 plan — content search + exact duplicates

Status: **approved 2026-12-01** — atime exception (A) accepted; 50 MB / 1 MB caps OK; content indexing + hashing run automatically after each successful scan (also available as `index`).

## Finding that blocks a silent start
Reading file content on this Mac updates the file's **atime**: the Data volume is mounted without
`noatime`. Verified on a scratch file: `cat` moved atime from 2020 to now, ctime/mtime/content unchanged.
macOS has no `O_NOATIME`. Any content read will change atime on source files, so Phase 2 cannot be
"zero metadata change" in the strict sense. Restoring atime afterwards would itself be a write, so
that is excluded.

## Scope
- Full-text content search (tantivy) over **locally available** files only (never dataless).
- Exact duplicates: size → partial blake3 (first + last 64 KiB) → full blake3, local files only.
- UI: Search gets a "Names / Contents" toggle with snippets; Duplicates gets "Exact (verified)" and
  "Probable" tabs; File page shows content-index status and hash.

## Read-only guarantees for content reads
1. **`ReadOnlyRoot::open_read(rel) -> ReadOnlyFile`** (crates/source), the only way to read content:
   - `lstat` first: refuse non-regular files and dataless files (`OpenError::Dataless`).
   - `OpenOptions::new().read(true)` + `O_NOFOLLOW`. Never write/create/append/truncate.
   - `fstat` on the fd after open: must be the same inode, still a regular file, still not dataless.
   - `ReadOnlyFile` exposes only `Read + Seek` and a byte cap.
2. **OS-level "never download":** at startup the app calls
   `setiopolicy_np(IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES, IOPOL_SCOPE_PROCESS, IOPOL_MATERIALIZE_DATALESS_FILES_OFF)`.
   With this policy, the kernel fails any access to a dataless file with `EDEADLK` instead of
   downloading it. That closes the race where a file is evicted between `lstat` and `read`. This is
   the only `unsafe` FFI in the workspace, in `crates/source`, with a test.
3. Sandbox profile unchanged (no writes outside the data dir, no network).
4. Snapshot test extended: run scan + content index + hashing and assert that nothing changed except
   atime (if you choose option A below). It also asserts that dataless files are never opened, using
   the MemTree fixture.

## Components
| Where | What |
|---|---|
| `crates/source` | `open_read`, `ReadOnlyFile`, `disable_dataless_materialization()`, MemTree content support |
| `crates/extract` (new) | Pure functions from bytes/reader to text. txt/md/csv/json (UTF-8 lossy), PDF (`pdf-extract`, wrapped in `catch_unwind`), DOCX/PPTX (`zip` + `quick-xml`, `<w:t>`/`<a:t>`), XLSX/XLS/ODS (`calamine`). Caps: skip files > 50 MB; keep ≤ 1 MB text per file. |
| `crates/content` (new) | Jobs that take `Arc<dyn SourceTree>`: **indexer** (extract → tantivy) and **hasher**. Single-threaded, low I/O priority, incremental via size+mtime, cancellable, progress shared with the UI like scans. |
| `crates/store` | Migration 0002: `content_state(file_id, size, modified, status, error, indexed_at)`, `hashes(file_id, size, modified, partial BLOB, full BLOB)`; exact-dupe queries. |
| tantivy index | `<data-dir>/content-index/`. Fields: `file_id` (u64, fast), `body` (text, stored for snippets). Deletes are applied for vanished/changed files. |
| `crates/app` | `onedrive-explorer index [--content] [--hashes]` (default both); `scan --then-index`. |
| `crates/web` | Content search mode + snippets (HTML-escaped, `<mark>` only), exact-dupes tab, "Index content" button on the Scan page. |

Scale today: about 4,000 local (non-dataless) files out of 93k, so the first indexing run should take minutes, not hours.

## Build steps (each passes `scripts/check.sh`)
1. `source`: `open_read` + dataless policy + tests (MemTree and a temp-dir fixture).
2. `store`: migration 0002 + hash/content-state queries + tests.
3. `content`: hasher (partial → full) + exact dupes + tests.
4. `extract`: each format, with tiny fixtures generated in tests.
5. `content`: tantivy indexer + search + tests.
6. CLI `index`; web: content search, exact-dupes tab, index button.
7. Extend the read-only snapshot test; update CLAUDE.md, README and `deny.toml` if licenses need it.

## Open questions
1. **atime.** (A) Accept kernel atime updates from read-only opens as the single documented
   exception to rule 2. Reads happen once per file version, since indexing is incremental. (B) No
   content reads at all, which drops content search and exact dupes and leaves Phase 2 empty.
2. File types and the 50 MB per-file cap: OK?
3. Should content indexing run automatically after each scan, or only when triggered (button /
   `index` command)?
