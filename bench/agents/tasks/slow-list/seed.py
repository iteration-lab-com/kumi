BIG_USER, BIG_CUSTOMER, COUNT = 101, 1001, 4_000_000
T0 = 1_700_000_000_000


def created(n):
    """Imported invoices: creation times scattered over three years, in no relation to the ids."""
    return T0 + (n * 7_919_003) % 94_608_000_000


def seed(con):
    con.execute("INSERT INTO users (id, email, name) VALUES (?, 'big@example.com', 'Big account')", (BIG_USER,))
    con.execute("INSERT INTO customers (id, owner_id, name, email) VALUES (?, ?, 'Imported customer', 'imported@example.com')", (BIG_CUSTOMER, BIG_USER))
    statuses = ("draft", "sent", "paid")
    rows = ((10_000 + n, BIG_USER, BIG_CUSTOMER, statuses[n % 3], 0, created(n)) for n in range(1, COUNT + 1))
    con.executemany("INSERT INTO invoices (id, owner_id, customer_id, status, total, created_ms) VALUES (?, ?, ?, ?, ?, ?)", rows)
    # A few of user 1's invoices get a creation time out of id order too, so that sorting by id is visibly not the same.
    con.execute("UPDATE invoices SET created_ms = created_ms + 500000000 WHERE id IN (5, 17, 42)")
    con.execute("ANALYZE")
