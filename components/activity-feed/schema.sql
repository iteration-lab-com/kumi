-- What happened, and whose feed shows it. `audience_kind` is 'user' or 'team' and
-- `audience_id` which one: an entry is in exactly one feed (record it once per feed it
-- belongs in). `actor_id` is who did it, NULL for the system. `summary` is the sentence
-- shown; `link` a path of the app, or ''.
CREATE TABLE activity (
  id INTEGER PRIMARY KEY,
  audience_kind TEXT NOT NULL CHECK (audience_kind IN ('user', 'team')),
  audience_id INTEGER NOT NULL,
  actor_id INTEGER,
  verb TEXT NOT NULL,
  summary TEXT NOT NULL,
  link TEXT NOT NULL DEFAULT '',
  created_ms INTEGER NOT NULL
);
CREATE INDEX activity_feed ON activity (audience_kind, audience_id, id);
