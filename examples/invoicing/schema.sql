CREATE TABLE users (
  id INTEGER PRIMARY KEY,
  email TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  role TEXT NOT NULL DEFAULT 'user',
  -- What cx.password.hash returned, never the password. An account with '' cannot sign in.
  password_hash TEXT NOT NULL DEFAULT ''
);

CREATE TABLE customers (
  id INTEGER PRIMARY KEY,
  owner_id INTEGER NOT NULL REFERENCES users (id),
  name TEXT NOT NULL,
  email TEXT NOT NULL,
  created_ms INTEGER NOT NULL
);
CREATE INDEX customers_owner ON customers (owner_id, id);

CREATE TABLE invoices (
  id INTEGER PRIMARY KEY,
  owner_id INTEGER NOT NULL REFERENCES users (id),
  customer_id INTEGER NOT NULL REFERENCES customers (id),
  status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'sent', 'paid', 'void')),
  total INTEGER NOT NULL DEFAULT 0,
  note TEXT,
  created_ms INTEGER NOT NULL,
  sent_ms INTEGER,
  paid_ms INTEGER
);
CREATE INDEX invoices_owner ON invoices (owner_id, id);
CREATE INDEX invoices_customer ON invoices (customer_id);
-- The daily reminder job looks for sent invoices by when they were sent.
CREATE INDEX invoices_sent ON invoices (sent_ms) WHERE status = 'sent';

CREATE TABLE lines (
  id INTEGER PRIMARY KEY,
  invoice_id INTEGER NOT NULL REFERENCES invoices (id),
  description TEXT NOT NULL,
  quantity INTEGER NOT NULL,
  unit_price INTEGER NOT NULL
);
CREATE INDEX lines_invoice ON lines (invoice_id);

CREATE TABLE payments (
  id INTEGER PRIMARY KEY,
  invoice_id INTEGER NOT NULL REFERENCES invoices (id),
  amount INTEGER NOT NULL,
  received_ms INTEGER NOT NULL
);
CREATE INDEX payments_invoice ON payments (invoice_id);

CREATE TABLE reminders (
  id INTEGER PRIMARY KEY,
  invoice_id INTEGER NOT NULL REFERENCES invoices (id),
  queued_ms INTEGER NOT NULL,
  delivered_ms INTEGER
);
CREATE INDEX reminders_invoice ON reminders (invoice_id);

-- A file attached to an invoice. `file` is the id kumi gave the kept file; the name and
-- the size are kept here to be shown without asking for the file.
CREATE TABLE attachments (
  id INTEGER PRIMARY KEY,
  invoice_id INTEGER NOT NULL REFERENCES invoices (id),
  file INTEGER NOT NULL,
  name TEXT NOT NULL,
  size INTEGER NOT NULL,
  added_ms INTEGER NOT NULL
);
CREATE INDEX attachments_invoice ON attachments (invoice_id);
