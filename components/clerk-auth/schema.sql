-- Users synced from Clerk tokens and webhooks.
CREATE TABLE clerk_users (
  id INTEGER PRIMARY KEY,
  clerk_id TEXT NOT NULL UNIQUE,
  email TEXT NOT NULL DEFAULT '',
  role TEXT NOT NULL DEFAULT 'user',
  updated_ms INTEGER NOT NULL
);

-- Organizations synced from Clerk tokens and webhooks.
CREATE TABLE clerk_orgs (
  id INTEGER PRIMARY KEY,
  clerk_org_id TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL DEFAULT '',
  updated_ms INTEGER NOT NULL
);

-- Organization memberships synced from Clerk tokens and webhooks.
CREATE TABLE clerk_org_memberships (
  id INTEGER PRIMARY KEY,
  clerk_org_id TEXT NOT NULL REFERENCES clerk_orgs (clerk_org_id),
  clerk_user_id TEXT NOT NULL REFERENCES clerk_users (clerk_id),
  org_role TEXT NOT NULL DEFAULT 'org:member',
  updated_ms INTEGER NOT NULL,
  UNIQUE (clerk_org_id, clerk_user_id)
);
CREATE INDEX clerk_org_memberships_user ON clerk_org_memberships (clerk_user_id, clerk_org_id);

-- Webhook deliveries already handled (idempotency log).
CREATE TABLE clerk_webhook_events (
  event_id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  at_ms INTEGER NOT NULL
);
