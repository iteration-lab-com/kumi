

-- Tables of the component `accounts` (version 5), added by `kumi add`. They are this app's now.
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

-- Tables of the component `teams` (version 2), added by `kumi add`. They are this app's now.
-- A team: a group of users who share something of the app's.
CREATE TABLE teams (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  created_by INTEGER NOT NULL,
  created_ms INTEGER NOT NULL
);
CREATE INDEX teams_created_by ON teams (created_by, id);

-- Who is in a team, and as what. A team has exactly one owner.
CREATE TABLE team_members (
  id INTEGER PRIMARY KEY,
  team_id INTEGER NOT NULL REFERENCES teams (id),
  user_id INTEGER NOT NULL,
  role TEXT NOT NULL DEFAULT 'member' CHECK (role IN ('owner', 'admin', 'member')),
  joined_ms INTEGER NOT NULL,
  UNIQUE (team_id, user_id)
);
CREATE INDEX team_members_user ON team_members (user_id, team_id);

-- An invitation: a link mailed to an address, good until it is used or runs out. The
-- token in the link is never stored: `token_hash` is its SHA-256.
CREATE TABLE team_invitations (
  id INTEGER PRIMARY KEY,
  team_id INTEGER NOT NULL REFERENCES teams (id),
  email TEXT NOT NULL,
  role TEXT NOT NULL DEFAULT 'member' CHECK (role IN ('admin', 'member')),
  token_hash TEXT NOT NULL UNIQUE,
  invited_by INTEGER NOT NULL,
  created_ms INTEGER NOT NULL,
  expires_ms INTEGER NOT NULL,
  accepted_ms INTEGER
);
CREATE INDEX team_invitations_team ON team_invitations (team_id, id);

-- Tables of the component `api-keys` (version 2), added by `kumi add`. They are this app's now.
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

-- Tables of the component `audit-log` (version 1), added by `kumi add`. They are this app's now.
-- What was done, by whom, to what. Rows are only ever added.
CREATE TABLE audit_log (
  id INTEGER PRIMARY KEY,
  at_ms INTEGER NOT NULL,
  -- The user who did it; NULL when a job did.
  actor_id INTEGER,
  -- A short name for what happened, such as 'invoice.void'.
  action TEXT NOT NULL,
  -- What it happened to, as '<kind>:<id>', such as 'invoice:17'.
  subject TEXT NOT NULL,
  detail TEXT NOT NULL DEFAULT ''
);
CREATE INDEX audit_log_subject ON audit_log (subject, id);

-- Tables of the component `notifications` (version 3), added by `kumi add`. They are this app's now.
-- What a user was told, newest last. `read_ms` is NULL until they have seen it.
CREATE TABLE notifications (
  id INTEGER PRIMARY KEY,
  user_id INTEGER NOT NULL,
  -- A short name for what happened, such as 'invoice.paid': what a user chooses mail by.
  kind TEXT NOT NULL,
  title TEXT NOT NULL,
  -- Where in the app it leads: a path, or ''.
  link TEXT NOT NULL DEFAULT '',
  created_ms INTEGER NOT NULL,
  read_ms INTEGER
);
CREATE INDEX notifications_user ON notifications (user_id, id);

-- The kinds a user also wants by mail, and the address to send them to once it is confirmed.
CREATE TABLE notification_mail (
  user_id INTEGER NOT NULL,
  kind TEXT NOT NULL,
  email TEXT NOT NULL,
  -- The address was typed by the user, so nothing is mailed to it until whoever reads that
  -- mailbox said so: a code is mailed there once, and stored here as its SHA-256.
  confirm_hash TEXT,
  confirmed_ms INTEGER,
  PRIMARY KEY (user_id, kind)
);

-- Tables of the component `feature-flags` (version 1), added by `kumi add`. They are this app's now.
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
-- CREATE TABLE statements. Every query in every script is checked against this file.
