CREATE TABLE accounts (
  id INTEGER PRIMARY KEY,
  email TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  created_ms INTEGER NOT NULL,
  last_seen_ms INTEGER NOT NULL,
  welcomed INTEGER NOT NULL,
  dormant INTEGER NOT NULL
);
CREATE INDEX accounts_seen ON accounts (dormant, last_seen_ms);

CREATE TABLE orders (
  id INTEGER PRIMARY KEY,
  account_id INTEGER NOT NULL REFERENCES accounts (id),
  amount INTEGER NOT NULL
);
CREATE INDEX orders_account ON orders (account_id, id);

CREATE TABLE reports (
  id INTEGER PRIMARY KEY,
  account_id INTEGER NOT NULL REFERENCES accounts (id),
  status TEXT NOT NULL,
  queued_ms INTEGER NOT NULL,
  done_ms INTEGER,
  orders INTEGER,
  total INTEGER,
  runs INTEGER NOT NULL
);
CREATE INDEX reports_account ON reports (account_id, id);

CREATE TABLE sweeps (
  id INTEGER PRIMARY KEY,
  ran_ms INTEGER NOT NULL,
  marked INTEGER NOT NULL
);
