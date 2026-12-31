INSERT INTO users (id, email, name) VALUES (1, 'ada@example.com', 'Ada'), (2, 'grace@example.com', 'Grace');
INSERT INTO customers (id, owner_id, name, email) VALUES (1, 1, 'Northwind', 'n@example.com'), (2, 2, 'Contoso', 'c@example.com');
INSERT INTO invoices (id, owner_id, customer_id, status, total, created_ms) VALUES
  (1, 1, 1, 'draft', 30000, 1790000001000),
  (2, 1, 1, 'sent', 0, 1790000002000),
  (3, 2, 2, 'draft', 500, 1790000003000);
INSERT INTO lines (id, invoice_id, description, quantity, unit_price) VALUES (1, 1, 'Design', 2, 15000), (2, 3, 'Hosting', 1, 500);
