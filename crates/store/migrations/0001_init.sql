CREATE TABLE scans (
  id          INTEGER PRIMARY KEY,
  kind        TEXT NOT NULL,              -- full | incremental
  started_at  INTEGER NOT NULL,
  finished_at INTEGER,
  status      TEXT NOT NULL,              -- running | ok | failed
  seen        INTEGER NOT NULL DEFAULT 0,
  added       INTEGER NOT NULL DEFAULT 0,
  updated     INTEGER NOT NULL DEFAULT 0,
  removed     INTEGER NOT NULL DEFAULT 0,
  errors      INTEGER NOT NULL DEFAULT 0,
  message     TEXT
);

CREATE TABLE scan_errors (
  scan_id INTEGER NOT NULL REFERENCES scans(id) ON DELETE CASCADE,
  path    TEXT NOT NULL,
  error   TEXT NOT NULL
);
CREATE INDEX scan_errors_scan ON scan_errors(scan_id);

CREATE TABLE files (
  id             INTEGER PRIMARY KEY,
  path           TEXT NOT NULL UNIQUE,     -- relative to root, original form
  path_norm      TEXT NOT NULL,            -- NFC + lowercase, for search
  parent         TEXT NOT NULL,            -- relative dir ('' = root)
  name           TEXT NOT NULL,
  stem           TEXT NOT NULL,
  ext            TEXT NOT NULL,
  name_norm      TEXT NOT NULL,            -- for probable-duplicate grouping
  size           INTEGER NOT NULL,
  created        INTEGER,
  modified       INTEGER,
  flags          INTEGER NOT NULL,
  is_dataless    INTEGER NOT NULL,
  category       TEXT NOT NULL,
  first_seen     INTEGER NOT NULL,
  last_seen_scan INTEGER NOT NULL
);
CREATE INDEX files_parent   ON files(parent);
CREATE INDEX files_cat      ON files(category);
CREATE INDEX files_ext      ON files(ext);
CREATE INDEX files_size     ON files(size);
CREATE INDEX files_modified ON files(modified);
CREATE INDEX files_dupe     ON files(size, name_norm);
CREATE INDEX files_seen     ON files(last_seen_scan);

CREATE VIRTUAL TABLE files_fts USING fts5(
  path_norm, content='files', content_rowid='id', tokenize='trigram'
);
CREATE TRIGGER files_ai AFTER INSERT ON files BEGIN
  INSERT INTO files_fts(rowid, path_norm) VALUES (new.id, new.path_norm);
END;
CREATE TRIGGER files_ad AFTER DELETE ON files BEGIN
  INSERT INTO files_fts(files_fts, rowid, path_norm) VALUES ('delete', old.id, old.path_norm);
END;
CREATE TRIGGER files_au AFTER UPDATE OF path_norm ON files BEGIN
  INSERT INTO files_fts(files_fts, rowid, path_norm) VALUES ('delete', old.id, old.path_norm);
  INSERT INTO files_fts(rowid, path_norm) VALUES (new.id, new.path_norm);
END;

-- Recursive per-directory rollups, rebuilt at the end of each scan.
CREATE TABLE dirs (
  path              TEXT PRIMARY KEY,
  parent            TEXT,                  -- NULL for root
  name              TEXT NOT NULL,
  file_count        INTEGER NOT NULL,
  total_size        INTEGER NOT NULL,
  dataless_count    INTEGER NOT NULL,
  direct_file_count INTEGER NOT NULL
);
CREATE INDEX dirs_parent ON dirs(parent);
CREATE INDEX dirs_size   ON dirs(total_size);
