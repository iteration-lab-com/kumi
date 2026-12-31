CREATE TABLE users (
  id INTEGER PRIMARY KEY,
  email TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL
);

CREATE TABLE boards (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  version INTEGER NOT NULL
);

CREATE TABLE tasks (
  id INTEGER PRIMARY KEY,
  board_id INTEGER NOT NULL REFERENCES boards (id),
  assignee_id INTEGER NOT NULL REFERENCES users (id),
  status TEXT NOT NULL,
  title TEXT NOT NULL
);
CREATE INDEX tasks_board ON tasks (board_id, id);
