def seed(con):
    # A customer of user 1 with no invoices, whose name sorts first and needs escaping.
    con.execute("INSERT INTO customers (id, owner_id, name, email) VALUES (1001, 1, 'Aardvark & Sons', 'aardvark@example.com')")
    # A user with exactly one customer.
    con.execute("INSERT INTO users (id, email, name) VALUES (101, 'solo@example.com', 'Solo')")
    con.execute("INSERT INTO customers (id, owner_id, name, email) VALUES (1002, 101, 'Only One Ltd', 'only@example.com')")
