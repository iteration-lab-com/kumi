-- A tag is a user's own word on a row of the app: `subject_kind` says which kind of thing
-- ('invoice'), `subject_id` which one. Tags are their user's: nobody reads or changes
-- another's, so a tag on a row says nothing to anyone else about that row.
CREATE TABLE tags (
  id INTEGER PRIMARY KEY,
  user_id INTEGER NOT NULL,
  subject_kind TEXT NOT NULL,
  subject_id INTEGER NOT NULL,
  name TEXT NOT NULL,
  created_ms INTEGER NOT NULL,
  UNIQUE (user_id, subject_kind, subject_id, name)
);
-- What carries a tag of mine, and all my tags with their counts.
CREATE INDEX tags_by_name ON tags (user_id, name, subject_kind, subject_id);
