def seed(con):
    """Agent 5 has nothing to do; agents 2 and 3 have different numbers; the admin holds a few tickets."""
    con.execute("UPDATE tickets SET assignee_id = 4 WHERE assignee_id = 5")
    con.execute("UPDATE tickets SET assignee_id = 1 WHERE assignee_id = 2 AND id % 4 = 1")
