def seed(con):
    """A tag of organization 1 without tickets, and one that only organization 2 has, on its ticket 401."""
    con.execute("INSERT INTO tags (id, org_id, name) VALUES (901, 1, 'unused'), (902, 2, 'vip')")
    con.execute("INSERT INTO ticket_tags (ticket_id, tag_id) VALUES (401, 902)")
