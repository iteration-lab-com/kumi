INSERT INTO organizations (id, name) VALUES (1, 'Northwind'), (2, 'Contoso');
INSERT INTO users (id, org_id, email, name, role) VALUES
  (1, 1, 'ada@example.com', 'Ada', 'admin'), (2, 1, 'grace@example.com', 'Grace', 'agent'),
  (3, 1, 'carl@example.com', 'Carl', 'customer'), (4, 2, 'eve@example.com', 'Eve', 'admin'), (5, 2, 'finn@example.com', 'Finn', 'customer');
INSERT INTO tickets (id, org_id, customer_id, assignee_id, subject, body, status, priority, created_at, updated_at) VALUES
  (1, 1, 3, 2, 'Cannot sign in', 'The page says no.', 'open', 'normal', 1790000001000, 1790000003000),
  (2, 1, 3, NULL, 'Wrong amount', 'It is too high.', 'pending', 'low', 1790000002000, 1790000002000),
  (3, 1, 3, 2, 'Old question', 'Answered.', 'closed', 'high', 1790000003000, 1790000003000),
  (4, 2, 5, NULL, 'Export stops', 'After ten rows.', 'open', 'urgent', 1790000004000, 1790000004000);
INSERT INTO replies (id, ticket_id, author_id, body, internal, created_at) VALUES
  (1, 1, 3, 'Since Monday.', false, 1790000002000), (2, 1, 2, 'Seen before.', true, 1790000003000);
INSERT INTO tags (id, org_id, name) VALUES (1, 1, 'account'), (2, 1, 'billing'), (3, 2, 'billing');
INSERT INTO ticket_tags (ticket_id, tag_id) VALUES (1, 1), (4, 3);
INSERT INTO canned_responses (id, org_id, title, body) VALUES (1, 1, 'Thank you', 'Thank you, {{customer_name}}!'), (2, 2, 'Thank you', 'Thanks!');
INSERT INTO sla_policies (id, org_id, priority, resolve_hours) VALUES (1, 1, 'urgent', 4), (2, 1, 'normal', 72), (3, 2, 'urgent', 8);
