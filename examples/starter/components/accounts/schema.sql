-- The people who can sign in. `password_hash` is what cx.password.hash returned, never the
-- password. `role` is what a session is given at sign-in (actor = "role:admin").
CREATE TABLE users (
  id INTEGER PRIMARY KEY,
  email TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  role TEXT NOT NULL DEFAULT 'user',
  password_hash TEXT NOT NULL DEFAULT '',
  -- When the address was shown to be theirs, by a mailed link. NULL until then.
  verified_ms INTEGER,
  created_ms INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX users_role ON users (role);

-- One-time links that were mailed: to verify an address, or to reset a password. The token
-- in a link is never stored: `token_hash` is its SHA-256.
CREATE TABLE account_tokens (
  id INTEGER PRIMARY KEY,
  user_id INTEGER NOT NULL REFERENCES users (id),
  kind TEXT NOT NULL CHECK (kind IN ('verify', 'reset')),
  token_hash TEXT NOT NULL UNIQUE,
  created_ms INTEGER NOT NULL,
  expires_ms INTEGER NOT NULL,
  used_ms INTEGER
);
CREATE INDEX account_tokens_user ON account_tokens (user_id, kind);
