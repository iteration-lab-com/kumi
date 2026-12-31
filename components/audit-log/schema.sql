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
