CREATE TABLE board_exported (
  scope TEXT NOT NULL,
  coll TEXT NOT NULL,
  id TEXT NOT NULL,
  sha TEXT NOT NULL,
  PRIMARY KEY (scope, coll, id)
) WITHOUT ROWID;
INSERT INTO board_exported (scope, coll, id, sha)
  SELECT scope, coll, id, exported_sha FROM board_docs WHERE exported_sha IS NOT NULL;
