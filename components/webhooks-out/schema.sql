-- Where a user wants to be told what happened: an address of theirs, and the secret every
-- delivery to it is signed with. `events` is the kinds they want, comma-separated, or '*'.
CREATE TABLE webhook_endpoints (
  id INTEGER PRIMARY KEY,
  user_id INTEGER NOT NULL,
  url TEXT NOT NULL,
  secret TEXT NOT NULL,
  events TEXT NOT NULL DEFAULT '*',
  created_ms INTEGER NOT NULL,
  disabled_ms INTEGER
);
CREATE INDEX webhook_endpoints_user ON webhook_endpoints (user_id, id);

-- One event for one endpoint: what is to be sent, how often it was tried, how it ended.
-- 'waiting' until it is 'delivered' or, after the last try, 'failed'.
CREATE TABLE webhook_deliveries (
  id INTEGER PRIMARY KEY,
  endpoint_id INTEGER NOT NULL REFERENCES webhook_endpoints (id),
  event TEXT NOT NULL,
  payload TEXT NOT NULL,
  state TEXT NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'delivered', 'failed')),
  attempts INTEGER NOT NULL DEFAULT 0,
  -- The status of the last answer; 0 when none came.
  last_status INTEGER,
  created_ms INTEGER NOT NULL,
  last_ms INTEGER,
  -- When it is next due, while it waits.
  next_ms INTEGER NOT NULL
);
CREATE INDEX webhook_deliveries_endpoint ON webhook_deliveries (endpoint_id, id);
CREATE INDEX webhook_deliveries_due ON webhook_deliveries (state, next_ms);
