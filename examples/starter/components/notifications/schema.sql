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
