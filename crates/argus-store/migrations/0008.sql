CREATE TABLE board_docs (
  scope TEXT NOT NULL,
  coll TEXT NOT NULL,
  id TEXT NOT NULL,
  ord INTEGER NOT NULL,
  json TEXT NOT NULL,
  seq INTEGER NOT NULL,
  exported_sha TEXT,
  PRIMARY KEY (scope, coll, id)
) WITHOUT ROWID;
CREATE TABLE board_fields (
  scope TEXT NOT NULL,
  field TEXT NOT NULL,
  ord INTEGER NOT NULL,
  kind TEXT NOT NULL,
  json TEXT NOT NULL,
  PRIMARY KEY (scope, field)
) WITHOUT ROWID;
CREATE TABLE board_state (
  scope TEXT PRIMARY KEY,
  seq INTEGER NOT NULL,
  exported_seq INTEGER NOT NULL DEFAULT 0,
  exported_len INTEGER NOT NULL DEFAULT 0,
  exported_mtime INTEGER NOT NULL DEFAULT 0,
  exported_sha TEXT
) WITHOUT ROWID;
