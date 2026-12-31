-- The picture a user gave themselves. `file` is the id kumi gave the kept file. One row a
-- user; no row, no picture.
CREATE TABLE avatars (
  user_id BIGINT PRIMARY KEY,
  file BIGINT NOT NULL,
  updated_ms BIGINT NOT NULL
);
