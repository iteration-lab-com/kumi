def seed(con):
    # An invoice of user 1 without lines.
    con.execute("INSERT INTO invoices (id, owner_id, customer_id, status, total, created_ms) VALUES (10001, 1, 1, 'draft', 0, 1790010001000)")
