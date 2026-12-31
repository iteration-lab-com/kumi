import time


def seed(con):
    # One empty draft invoice (total = 0, no lines) owned by user 1 for testing empty_invoice rollback.
    con.execute(
        "INSERT INTO invoices (id, owner_id, customer_id, status, total, created_ms) VALUES (99002, 1, 1, 'draft', 0, ?)",
        (int(time.time() * 1000),),
    )
    con.commit()
