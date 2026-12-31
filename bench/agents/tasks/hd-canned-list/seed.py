def seed(con):
    """Titles that are not in the order of their ids, and a text that needs care in JSON."""
    con.execute("INSERT INTO canned_responses (id, org_id, title, body) VALUES (901, 1, 'Back on Monday', 'We are closed.'), (902, 2, 'Address change', 'Which \"new\" address?'), (903, 1, 'About our prices', 'See <our site>.')")
