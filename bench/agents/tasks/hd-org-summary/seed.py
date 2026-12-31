def seed(con):
    """Averages with decimals (1.9175 and 1.9425 before rounding, and tickets without any reply), and an organization without pending or low tickets."""
    con.execute("DELETE FROM replies WHERE ticket_id BETWEEN 101 AND 116")
    con.execute("DELETE FROM replies WHERE ticket_id = 117 AND id % 2 = 0")
    con.execute("DELETE FROM replies WHERE ticket_id BETWEEN 501 AND 523 AND id % 2 = 0")
    con.execute("UPDATE tickets SET status = 'open' WHERE org_id = 2 AND status = 'pending'")
    con.execute("UPDATE tickets SET priority = 'high' WHERE org_id = 2 AND priority = 'low'")
