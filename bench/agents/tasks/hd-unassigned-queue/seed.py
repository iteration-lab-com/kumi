def seed(con):
    """Creation times that do not follow the ids, some of them the same."""
    con.execute("UPDATE tickets SET created_at = created_at - 90000000 WHERE id % 7 = 0")
    con.execute("UPDATE tickets SET created_at = 1789000000000 WHERE id % 13 = 0")
