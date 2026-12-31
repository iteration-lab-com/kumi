def seed(con):
    """Three new invoices for user 1's oldest customer, as in the report."""
    for i, invoice in enumerate((10001, 10002, 10003)):
        con.execute("INSERT INTO invoices (id, owner_id, customer_id, status, total, created_ms) VALUES (?, 1, 1, 'draft', 5000, ?)", (invoice, 1790010001000 + i * 1000))
        con.execute("INSERT INTO lines (id, invoice_id, description, quantity, unit_price) VALUES (?, ?, 'Consulting', 1, 5000)", (30001 + i, invoice))
    # And two for a newer customer of user 2, the other way round.
    con.execute("INSERT INTO invoices (id, owner_id, customer_id, status, total, created_ms) VALUES (10004, 2, 12, 'draft', 0, 1790010004000)")
    con.execute("INSERT INTO invoices (id, owner_id, customer_id, status, total, created_ms) VALUES (10005, 2, 20, 'draft', 0, 1790010005000)")
