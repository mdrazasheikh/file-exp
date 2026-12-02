-- Phase 3: related files + user tags (stored in OUR DB only; never on source files).

ALTER TABLE files ADD COLUMN stem_norm TEXT;   -- same value + other ext = other format
ALTER TABLE files ADD COLUMN base_stem TEXT;   -- version-family key (documents only)
CREATE INDEX files_stem_norm ON files(stem_norm);
CREATE INDEX files_base_stem ON files(parent, base_stem) WHERE base_stem IS NOT NULL;
CREATE INDEX files_base_any  ON files(base_stem) WHERE base_stem IS NOT NULL;

CREATE TABLE tags (
  id         INTEGER PRIMARY KEY,
  name       TEXT NOT NULL UNIQUE COLLATE NOCASE,
  created_at INTEGER NOT NULL
);

-- Keyed by relative path (not file id) so tags survive rescans and a file that
-- disappears and comes back keeps its tags. Rows for vanished files are kept and
-- shown as "missing" on the Tags page.
CREATE TABLE file_tags (
  path       TEXT NOT NULL,
  tag_id     INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (path, tag_id)
);
CREATE INDEX file_tags_tag ON file_tags(tag_id);
