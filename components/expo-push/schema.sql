-- Device push tokens registered by mobile clients.
CREATE TABLE expo_push_tokens (
  id INTEGER PRIMARY KEY,
  user_id INTEGER NOT NULL,
  token TEXT NOT NULL UNIQUE,
  platform TEXT NOT NULL DEFAULT 'unknown',
  active INTEGER NOT NULL DEFAULT 1,
  created_ms INTEGER NOT NULL,
  updated_ms INTEGER NOT NULL
);
CREATE INDEX expo_push_tokens_user_active ON expo_push_tokens (user_id, active);

-- Expo push tickets waiting for or finished with receipt verification.
CREATE TABLE expo_push_tickets (
  id INTEGER PRIMARY KEY,
  token_id INTEGER NOT NULL REFERENCES expo_push_tokens (id) ON DELETE CASCADE,
  ticket_id TEXT NOT NULL UNIQUE,
  status TEXT NOT NULL DEFAULT 'pending',
  error TEXT NOT NULL DEFAULT '',
  created_ms INTEGER NOT NULL,
  checked_ms INTEGER
);
CREATE INDEX expo_push_tickets_status_created ON expo_push_tickets (status, created_ms);
