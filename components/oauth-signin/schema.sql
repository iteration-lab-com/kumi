-- An outside account that is tied to a user here: who the provider says they are (`subject`
-- is the provider's own id for the account, which never changes; an address can).
CREATE TABLE oauth_identities (
  id INTEGER PRIMARY KEY,
  user_id INTEGER NOT NULL,
  provider TEXT NOT NULL,
  subject TEXT NOT NULL,
  email TEXT NOT NULL,
  created_ms INTEGER NOT NULL,
  UNIQUE (provider, subject)
);
CREATE INDEX oauth_identities_user ON oauth_identities (user_id);

-- A sign-in that was begun and has not come back yet. `state` travels through the browser
-- and is stored as its SHA-256; `verifier` never leaves the server until the code is
-- exchanged (PKCE); `browser_hash` is the hash of a value only the browser that began holds.
-- `user_id` is set when a signed-in user began, to tie another account to themselves.
CREATE TABLE oauth_states (
  id INTEGER PRIMARY KEY,
  provider TEXT NOT NULL,
  state_hash TEXT NOT NULL UNIQUE,
  verifier TEXT NOT NULL,
  browser_hash TEXT NOT NULL,
  user_id INTEGER,
  created_ms INTEGER NOT NULL,
  expires_ms INTEGER NOT NULL,
  used_ms INTEGER
);
