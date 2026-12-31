-- The picture a user gave themselves. `file` is the id kumi gave the kept file. One row a
-- user; no row, no picture.
CREATE TABLE avatars (
  user_id INTEGER PRIMARY KEY,
  file INTEGER NOT NULL,
  updated_ms INTEGER NOT NULL
);
