-- A file attached to something of the app: `subject_kind` says which kind of thing
-- ('invoice'), `subject_id` which one. `file` is the id kumi gave the kept file; the name,
-- the size and the type are kept here to be shown without asking for the file.
CREATE TABLE attached_files (
  id INTEGER PRIMARY KEY,
  subject_kind TEXT NOT NULL,
  subject_id INTEGER NOT NULL,
  user_id INTEGER NOT NULL,
  file INTEGER NOT NULL,
  name TEXT NOT NULL,
  size INTEGER NOT NULL,
  content_type TEXT NOT NULL,
  created_ms INTEGER NOT NULL
);
CREATE INDEX attached_files_subject ON attached_files (subject_kind, subject_id, id);
