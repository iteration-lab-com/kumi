-- One row per API key. The key itself is never stored: `key_hash` is its SHA-256, and
-- `prefix` its first characters, which is all a list can show.
CREATE TABLE api_keys (
  id INTEGER PRIMARY KEY,
  user_id INTEGER NOT NULL,
  name TEXT NOT NULL,
  prefix TEXT NOT NULL,
  key_hash TEXT NOT NULL UNIQUE,
  created_ms INTEGER NOT NULL,
  last_used_ms INTEGER,
  revoked_ms INTEGER
);
CREATE INDEX api_keys_user ON api_keys (user_id, id);
