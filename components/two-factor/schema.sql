-- Who has a second step. `secret` is what the authenticator app and this server both hold
-- (base32); it has to be stored as it is, because every code is computed from it.
-- `confirmed_ms` is NULL until the user typed a first code: only then is the step on.
-- `last_step` is the thirty-second step of the last code that was taken: a code works once.
CREATE TABLE two_factor (
  user_id INTEGER PRIMARY KEY,
  secret TEXT NOT NULL,
  confirmed_ms INTEGER,
  last_step INTEGER NOT NULL DEFAULT 0,
  created_ms INTEGER NOT NULL
);

-- Recovery codes, for when the phone is gone: each works once, and only its SHA-256 is here.
CREATE TABLE two_factor_recovery (
  id INTEGER PRIMARY KEY,
  user_id INTEGER NOT NULL,
  code_hash TEXT NOT NULL UNIQUE,
  used_ms INTEGER
);
CREATE INDEX two_factor_recovery_user ON two_factor_recovery (user_id);

-- A sign-in whose first step passed and whose second is still owed. The script that checked
-- the password (or the outside account, or the mailed link) writes the row and hands the
-- browser its token; `role` is what the session will be given. Five wrong codes end it.
CREATE TABLE two_factor_challenges (
  id INTEGER PRIMARY KEY,
  user_id INTEGER NOT NULL,
  role TEXT NOT NULL,
  token_hash TEXT NOT NULL UNIQUE,
  attempts INTEGER NOT NULL DEFAULT 0,
  created_ms INTEGER NOT NULL,
  expires_ms INTEGER NOT NULL,
  used_ms INTEGER
);
