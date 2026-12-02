# Phase 1 plan — onedrive-explorer

Status: **approved 2026-12-01; Phase 1 implemented**. Deviation: no `crossbeam-channel` (single-threaded walker + batched upserts is fast enough: ~93k files in 28 s cold, 2.4 s rescan). Rules live in `CLAUDE.md`.

## 1. Workspace layout

```
Cargo.toml                 # [workspace], shared deps, lints
clippy.toml                # disallowed-methods: mutating std::fs APIs
deny.toml                  # bans HTTP clients / TLS stacks
rustfmt.toml
sandbox/onedrive-explorer.sb
scripts/run-sandboxed.sh
crates/
  core/      src/{lib,record,category,normalize,ignore,config}.rs
  source/    src/{lib,readonly_root,relpath,meta}.rs  + src/fixture.rs (feature "fixture")
  scanner/   src/{lib,walk,diff,progress}.rs   tests/{scan_integration,readonly_snapshot}.rs
  store/     src/{lib,migrations,files,dirs,dupes,stats,scans,search}.rs  migrations/0001_init.sql
  web/       src/{lib,routes/*,host_guard,state}.rs  templates/*.html  static/style.css
  app/       src/main.rs  (binary name: onedrive-explorer)
```
Existing `src/main.rs` hello-world is removed; root `Cargo.toml` becomes a virtual workspace.

## 2. Dependencies

| Crate | Deps |
|---|---|
| core | `serde`, `unicode-normalization`, `thiserror` |
| source | `core`, `libc` (SF_DATALESS const / st_flags), `xattr` **dev-only** (snapshot test reads xattrs) |
| scanner | `core`, `source`, `tracing`, `crossbeam-channel` (walk → store pipeline); dev: `tempfile`, `filetime`* |
| store | `core`, `rusqlite` (features `bundled`, FTS5 is included in bundled), `tracing` |
| web | `core`, `source`, `scanner`, `store`, `axum` (server only), `tokio`, `askama`, `serde`, `tracing` |
| app | all above + `clap` (derive), `toml`, `dirs`, `tracing-subscriber`, `anyhow`, `jiff` (time formatting) |

\* `filetime` only in tests, to set fixture mtimes on the temp dir (never the real root).

Walking: custom iterative walker over the `SourceTree` trait instead of `jwalk`/`walkdir` — those call `std::fs` themselves, which would bypass the gateway and make fixtures impossible. Parallelism (rayon over subdirs) can be added inside the walker later if scans are slow.

`deny.toml` bans: `reqwest, ureq, isahc, surf, curl, curl-sys, attohttpc, hyper-tls, hyper-rustls, native-tls, openssl, openssl-sys, rustls, tokio-rustls, http-client, awc`. `hyper` stays allowed (axum server); hyper's client features are not enabled (axum doesn't use them). Also: licenses allow-list, `unknown-registry = deny`, `unknown-git = deny`.

## 3. `ReadOnlyRoot` API (crates/source)

```rust
/// Path relative to the root. Construction rejects absolute paths, `..`, and empty components.
pub struct RelPath(/* String, '/'-separated */);

pub enum EntryKind { File, Dir, Symlink, Other }

pub struct EntryMeta {
    pub kind: EntryKind,
    pub size: u64,
    pub modified: Option<i64>,   // unix seconds (ns kept separately if needed)
    pub created: Option<i64>,    // st_birthtime
    pub flags: u32,              // raw st_flags
    pub is_dataless: bool,       // flags & SF_DATALESS
    pub mode: u32,
}

pub struct DirEntry { pub name: OsString, pub rel: RelPath, pub meta: EntryMeta }

/// The only way any component sees the source tree. Read-only by construction:
/// no method creates, writes, renames, removes, or changes attributes.
pub trait SourceTree: Send + Sync {
    fn root_display(&self) -> &Path;                          // for display / "Reveal in Finder"
    fn stat(&self, rel: &RelPath) -> io::Result<EntryMeta>;   // lstat, never follows symlinks
    fn read_dir(&self, rel: &RelPath) -> io::Result<Vec<DirEntry>>; // each entry lstat'ed
    // Phase 2 (not built now):
    // fn open_read(&self, rel: &RelPath) -> Result<ReadOnlyFile, OpenError>;
    //   -> OpenOptions::new().read(true) + O_NOFOLLOW; Err(Dataless) for dataless files.
    //   ReadOnlyFile exposes only Read + Seek.
}

pub struct ReadOnlyRoot { root: PathBuf }   // fields private, no DerefMut / path escape hatch
impl ReadOnlyRoot { pub fn open(root: &Path) -> io::Result<Self> } // must exist & be a dir
impl SourceTree for ReadOnlyRoot { … }

#[cfg(feature = "fixture")]
pub struct FixtureTree { /* in-memory tree for unit tests */ }
```
`ReadOnlyRoot::open` refuses if root is a symlink. Absolute paths never leave the crate except via `root_display()`.

## 4. SQLite schema (`0001_init.sql`, versioned via `PRAGMA user_version`)

```sql
CREATE TABLE files (
  id            INTEGER PRIMARY KEY,
  path          TEXT NOT NULL UNIQUE,   -- relative to root, original form
  parent        TEXT NOT NULL,          -- relative dir ('' = root)
  name          TEXT NOT NULL,
  stem          TEXT NOT NULL,
  ext           TEXT NOT NULL,          -- lowercase, no dot, '' if none
  name_norm     TEXT NOT NULL,          -- NFC, casefolded, copy-suffixes stripped (" (1)", " - Copy", " copy 2")
  size          INTEGER NOT NULL,
  created       INTEGER,                -- unix s
  modified      INTEGER,
  flags         INTEGER NOT NULL,
  is_dataless   INTEGER NOT NULL,
  category      TEXT NOT NULL,          -- documents|spreadsheets|presentations|pdfs|images|video|audio|archives|code|other
  first_seen    INTEGER NOT NULL,
  last_seen_scan INTEGER NOT NULL REFERENCES scans(id)
);
CREATE INDEX files_parent   ON files(parent);
CREATE INDEX files_cat      ON files(category);
CREATE INDEX files_ext      ON files(ext);
CREATE INDEX files_size     ON files(size);
CREATE INDEX files_modified ON files(modified);
CREATE INDEX files_dupe     ON files(size, name_norm);

CREATE VIRTUAL TABLE files_fts USING fts5(
  name_norm, path, content='files', content_rowid='id', tokenize='trigram'
);  -- + insert/update/delete triggers to keep in sync. Queries <3 chars fall back to LIKE.

CREATE TABLE dirs (                      -- recursive rollups, rebuilt at end of each scan
  path TEXT PRIMARY KEY, parent TEXT, name TEXT,
  file_count INTEGER, total_size INTEGER, dataless_count INTEGER,
  direct_file_count INTEGER
);
CREATE INDEX dirs_parent ON dirs(parent);

CREATE TABLE scans (
  id INTEGER PRIMARY KEY, kind TEXT NOT NULL,       -- full|incremental
  started_at INTEGER NOT NULL, finished_at INTEGER,
  status TEXT NOT NULL,                             -- running|ok|failed|aborted
  seen INTEGER DEFAULT 0, added INTEGER DEFAULT 0, updated INTEGER DEFAULT 0,
  removed INTEGER DEFAULT 0, errors INTEGER DEFAULT 0, message TEXT
);
CREATE TABLE scan_errors (scan_id INTEGER, path TEXT, error TEXT);
```
Pragmas: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`.
Later phases add tables (`content_hashes`, `tags`, `file_tags`, `embeddings`) in new migrations — DB only.

**Incremental rescan:** new `scans` row → walk → per file, upsert only if `size/modified/flags` changed (flags catches dataless↔downloaded), always bump `last_seen_scan` → after a *successful* walk, delete rows with `last_seen_scan < current` → rebuild `dirs`. Safety: if the root is missing/empty or a top-level read fails, the scan is marked `failed` and **nothing is deleted** (protects the DB when OneDrive is unmounted). Batched in transactions of ~5k rows. "Full scan" = same code path on an empty DB (or `--full` to ignore stored rows).

## 5. Web UI

Routes (all GET unless noted, all HTML):
`/` search · `/browse?path=` · `/dupes` · `/stats` · `/scan` · `POST /scan/rescan` · `/file/{id}` · `POST /file/{id}/reveal` (runs `open -R <abs path>`, path from DB not from request) · `/static/style.css` (embedded).
Guards: bind 127.0.0.1, Host header must be `127.0.0.1:<port>`/`localhost:<port>`, POSTs require same-origin `Origin`. Only one scan at a time (mutex); scan runs on `spawn_blocking` with `Arc<dyn SourceTree>`.
Small inline JS only for copy-path button (works without it: path shown in a selectable `<input readonly>`).

### Wireframes

```
┌ onedrive-explorer ── [Search] Browse  Duplicates  Stats  Scan ─── last scan 2h ago ┐
│ [ quarterly report________________________ ] [Search]                               │
│ Category [All ▾] Ext [____] Size [__]–[__] MB  Modified [date]–[date]  Folder [___] │
│ □ cloud-only only   □ local only                                                     │
│ 1,204 results                                                         page 1/25 › » │
│ Name ▲              Folder              Size ▼    Modified     Category             │
│ Q3 report.docx      Work/Finance        48 KB     2025-10-02   documents  ☁         │
│ Q3 report (1).docx  Work/Finance/old    48 KB     2025-10-02   documents            │
└─────────────────────────────────────────────────────────────────────────────────────┘
```
```
Browse:  Home › Work › Finance
  📁 2024/            312 files    1.2 GB   (80% cloud-only)
  📁 old/              41 files   88 MB
  Q3 report.docx                  48 KB   2025-10-02  ☁
```
```
Probable duplicates (same size + normalized name)      312 groups · 2.1 GB reclaimable*
  ▸ "q3 report.docx" · 48 KB × 3
      Work/Finance/Q3 report.docx           2025-10-02 ☁
      Work/Finance/old/Q3 report (1).docx   2025-10-02
      Desktop/Q3 Report.docx                2025-09-30
  (* informational only — app never deletes)
```
```
Stats:  148,203 files · 412 GB · 71% cloud-only · last scan 2026-12-01 10:22 (incremental, 38 s)
  By category: table (count, size, % of total, bar)
  Largest files (top 25) · Largest folders (top 25)
```
```
Scan:  Status: running — 52,310 files seen, 1m12s   [Rescan] (disabled while running)
  History: started · kind · duration · seen/added/updated/removed/errors
  Recent errors (permission denied etc.)
File detail: name, full path [copy], folder link, size, created, modified, category,
  cloud-only?, flags hex · [Reveal in Finder]
```
Scan page auto-refreshes via `<meta http-equiv="refresh" content="2">` while running (no JS).

## 6. Build steps (each compiles + passes all 5 checks)
1. Workspace skeleton, lint/deny/fmt configs, empty crates.
2. `core`: categories, ignore rules, normalization + unit tests.
3. `source`: `RelPath`, `ReadOnlyRoot`, dataless detection, fixture tree + tests.
4. `store`: migrations, upserts, FTS, queries + tests (in-memory DB).
5. `scanner`: walker, incremental diff, progress; integration tests on temp tree; **read-only snapshot test**.
6. `app`: CLI `scan` / `stats`, config, logging, data-dir guard.
7. `web`: layout + Search, Browse, File detail.
8. `web`: Duplicates, Stats, Scan status + rescan.
9. Sandbox profile + run script (verified manually: write to root denied, curl denied).
10. README.
