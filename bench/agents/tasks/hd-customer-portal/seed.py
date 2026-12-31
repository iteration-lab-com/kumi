def seed(con):
    """For customer 6: a ticket without replies, one with only a note, a reply with markup, and a reply that is later than one with a higher id."""
    con.execute("INSERT INTO users (id, org_id, email, name, role) VALUES (901, 1, 'idle@example.com', 'Ira Idle', 'customer')")
    own = [i for (i,) in con.execute("SELECT id FROM tickets WHERE customer_id = 6 AND id != 30 ORDER BY id")]
    con.execute("DELETE FROM replies WHERE ticket_id = ?", (own[1],))
    con.execute("UPDATE replies SET internal = 1 WHERE ticket_id = ?", (own[2],))
    con.execute("UPDATE replies SET internal = 0, author_id = 2, body = 'Try <script>alert(1)</script> & tell us' WHERE ticket_id = ?", (own[3],))
    con.execute("UPDATE replies SET internal = 0, body = 'Written ' || (CASE id % 2 WHEN 1 THEN 'last' ELSE 'first' END), created_at = 1791000000000 - (id % 2 = 0) * 1000 WHERE ticket_id = ?", (own[4],))
