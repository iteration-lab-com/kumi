-- Feature flags. A row says whether `name` is on: for everyone (scope 'all', subject_id 0),
-- or for one user or one team, whose row then counts for them instead of the one for
-- everyone. The server keeps this table in memory and reads it again when it changes.
CREATE TABLE feature_flags (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  scope TEXT NOT NULL DEFAULT 'all' CHECK (scope IN ('all', 'user', 'team')),
  subject_id INTEGER NOT NULL DEFAULT 0,
  -- 1 for on, 0 for off.
  enabled INTEGER NOT NULL DEFAULT 0,
  updated_ms INTEGER NOT NULL DEFAULT 0,
  UNIQUE (name, scope, subject_id)
);
