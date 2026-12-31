-- Comments on rows of the app. What a comment is about is a kind and an id: ('invoice', 17).
-- A removed comment keeps its row and gets `deleted_ms`.
CREATE TABLE comments (
  id INTEGER PRIMARY KEY,
  subject_kind TEXT NOT NULL,
  subject_id INTEGER NOT NULL,
  user_id INTEGER NOT NULL,
  body TEXT NOT NULL,
  created_ms INTEGER NOT NULL,
  deleted_ms INTEGER
);
CREATE INDEX comments_subject ON comments (subject_kind, subject_id, id);
