-- Phase 4: embedding vectors (f16, unit length) per file.
-- kind 'name'    : one row (chunk 0) per file, key = relative path
-- kind 'content' : up to 8 chunks per local document, key = content version
CREATE TABLE embeddings (
  kind    TEXT NOT NULL,
  file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
  chunk   INTEGER NOT NULL,
  model   TEXT NOT NULL,
  key     TEXT NOT NULL,
  vec     BLOB NOT NULL,
  PRIMARY KEY (kind, file_id, chunk)
);
CREATE INDEX embeddings_model ON embeddings(model, kind);

ALTER TABLE content_runs ADD COLUMN embedded INTEGER NOT NULL DEFAULT 0;
