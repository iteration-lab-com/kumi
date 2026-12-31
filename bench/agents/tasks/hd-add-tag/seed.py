def seed(con):
    """A tag that only organization 2 has."""
    con.execute("INSERT INTO tags (id, org_id, name) VALUES (901, 2, 'vip')")
