import time


def seed(con):
    now = int(time.time() * 1000)
    # Customer 99001 belongs to user 1 and has only a paid invoice (no open draft/sent invoices), so archiving succeeds.
    con.execute(
        "INSERT INTO customers (id, owner_id, name, email) VALUES (99001, 1, 'Quiet <Archive> & Co', 'archive@example.com')",
    )
    con.execute(
        "INSERT INTO invoices (id, owner_id, customer_id, status, total, created_ms) VALUES (99001, 1, 99001, 'paid', 42000, ?)",
        (now,),
    )
    con.execute(
        "INSERT INTO lines (invoice_id, description, quantity, unit_price) VALUES (99001, 'Final settlement', 1, 42000)",
    )
    con.commit()
