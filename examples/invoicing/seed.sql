-- Every demo account's password is `invoicing-demo`. The hash is what `kumi password invoicing-demo` prints.
INSERT INTO users (id, email, name, role, password_hash) VALUES
  (1, 'ada@example.com', 'Ada', 'user', '$scrypt$ln=4,r=8,p=1$lNjIJqa7c21v6OZFuofWOw$7KUwKYThv1FOMeA9LKgBM5eXIf3Nb3Huvrb39rHd+SE'),
  (2, 'grace@example.com', 'Grace', 'user', '$scrypt$ln=4,r=8,p=1$lNjIJqa7c21v6OZFuofWOw$7KUwKYThv1FOMeA9LKgBM5eXIf3Nb3Huvrb39rHd+SE'),
  (3, 'admin@example.com', 'Admin', 'admin', '$scrypt$ln=4,r=8,p=1$lNjIJqa7c21v6OZFuofWOw$7KUwKYThv1FOMeA9LKgBM5eXIf3Nb3Huvrb39rHd+SE');
INSERT INTO customers (id, owner_id, name, email, created_ms) VALUES
  (1, 1, 'Northwind', 'billing@northwind.example', 1790000000000),
  (2, 1, 'Fabrikam', 'accounts@fabrikam.example', 1790000000000),
  (3, 2, 'Contoso', 'pay@contoso.example', 1790000000000);
INSERT INTO invoices (id, owner_id, customer_id, status, total, note, created_ms, sent_ms, paid_ms) VALUES
  (1, 1, 1, 'draft', 150000, 'Website work', 1790000000000, NULL, NULL),
  (2, 1, 2, 'sent', 48000, NULL, 1790000000000, 1790000100000, NULL),
  (3, 2, 3, 'paid', 20000, NULL, 1790000000000, 1790000100000, 1790000200000);
INSERT INTO lines (id, invoice_id, description, quantity, unit_price) VALUES
  (1, 1, 'Design', 10, 9000),
  (2, 1, 'Build', 5, 12000),
  (3, 2, 'Support hours', 6, 8000),
  (4, 3, 'Audit', 1, 20000);
INSERT INTO payments (id, invoice_id, amount, received_ms) VALUES (1, 3, 20000, 1790000200000);
INSERT INTO reminders (id, invoice_id, queued_ms, delivered_ms) VALUES (1, 2, 1790600000000, 1790600001000);
