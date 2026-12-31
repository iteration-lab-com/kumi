INSERT INTO accounts (id, email, name, created_ms, last_seen_ms, welcomed, dormant) VALUES
  (1, 'ada@example.com', 'Ada', 1781360000000, 1782224000000, 1, 0),
  (2, 'grace@example.com', 'Grace', 1781360001000, 1790000002000, 1, 0),
  (3, 'new@example.com', 'New', 1790000003000, 1790000003000, 0, 0);
INSERT INTO orders (id, account_id, amount) VALUES (1, 1, 500), (2, 1, 1250), (3, 2, 13500);
INSERT INTO reports (id, account_id, status, queued_ms, done_ms, orders, total, runs) VALUES
  (1, 1, 'done', 1790000004000, 1790000004100, 2, 1750, 1),
  (2, 2, 'queued', 1790000005000, NULL, NULL, NULL, 0);
