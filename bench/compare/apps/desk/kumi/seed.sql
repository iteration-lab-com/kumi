INSERT INTO users (id, name, email, role) VALUES
  (1, 'Ada Customer', 'customer1@example.com', 'customer'),
  (2, 'Ben Customer', 'customer2@example.com', 'customer'),
  (451, 'Cara Agent', 'agent1@example.com', 'agent');

INSERT INTO tickets (id, customer_id, subject, subject_lower, body, status, reply_count, created_ms, updated_ms) VALUES
  (1, 1, 'Billing question', 'billing question', 'Need help with invoice.', 'open', 1, 1790000001000, 1790000002000),
  (2, 2, 'Login trouble', 'login trouble', 'Cannot sign in.', 'open', 1, 1790000003000, 1790000004000),
  (3, 1, 'Closed billing issue', 'closed billing issue', 'All resolved.', 'closed', 1, 1790000005000, 1790000006000);

INSERT INTO replies (id, ticket_id, author_id, body, created_ms) VALUES
  (1, 1, 1, 'Initial message.', 1790000002000),
  (2, 2, 2, 'Help please.', 1790000004000),
  (3, 3, 451, 'Resolved.', 1790000006000);
