-- Sign-in links that were mailed. The token in a link is never stored: `token_hash` is its
-- SHA-256. A link is good until `expires_ms` and until `used_ms` is set, whichever is first.
-- (The same columns as the `accounts` component's `account_tokens`, without its `kind`: an
-- app with both can keep one table, see the README.)
CREATE TABLE magic_links (
  id INTEGER PRIMARY KEY,
  user_id INTEGER NOT NULL,
  token_hash TEXT NOT NULL UNIQUE,
  created_ms INTEGER NOT NULL,
  expires_ms INTEGER NOT NULL,
  used_ms INTEGER
);
CREATE INDEX magic_links_user ON magic_links (user_id, created_ms);
