INSERT INTO users (id, email, name) VALUES (1, 'ada@example.com', 'Ada'), (2, 'grace@example.com', 'Grace');
INSERT INTO boards (id, name, version) VALUES (1, 'Launch', 0), (2, 'Hiring', 0);
INSERT INTO tasks (id, board_id, assignee_id, status, title) VALUES
  (1, 1, 1, 'todo', 'Write the plan'),
  (2, 1, 2, 'doing', 'Book a room'),
  (3, 1, 1, 'done', 'Pick a date'),
  (4, 2, 2, 'todo', 'Post the ad');
