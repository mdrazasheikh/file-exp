-- Phase 2: content indexing state and content hashes.

-- One row per file whose content we tried to index. Not cascaded on purpose: when a file
-- disappears the content job must also delete its tantivy document, so it looks for
-- orphans here. `path` guards against rowid reuse in `files`.
CREATE TABLE content_state (
  file_id    INTEGER PRIMARY KEY,
  path       TEXT NOT NULL,
  size       INTEGER NOT NULL,
  modified   INTEGER,
  status     TEXT NOT NULL,          -- indexed | empty | failed
  error      TEXT,
  chars      INTEGER NOT NULL DEFAULT 0,
  indexed_at INTEGER NOT NULL
);

CREATE TABLE hashes (
  file_id   INTEGER PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
  size      INTEGER NOT NULL,
  modified  INTEGER,
  partial   BLOB NOT NULL,           -- blake3 of first + last 64 KiB
  full      BLOB,                    -- blake3 of whole file (only when needed)
  hashed_at INTEGER NOT NULL
);
CREATE INDEX hashes_partial ON hashes(size, partial);
CREATE INDEX hashes_full    ON hashes(full) WHERE full IS NOT NULL;

-- History of content/hash jobs (shown on the Scan page).
CREATE TABLE content_runs (
  id          INTEGER PRIMARY KEY,
  started_at  INTEGER NOT NULL,
  finished_at INTEGER,
  status      TEXT NOT NULL,         -- running | ok | failed | cancelled
  indexed     INTEGER NOT NULL DEFAULT 0,
  failed      INTEGER NOT NULL DEFAULT 0,
  removed     INTEGER NOT NULL DEFAULT 0,
  hashed      INTEGER NOT NULL DEFAULT 0,
  message     TEXT
);
