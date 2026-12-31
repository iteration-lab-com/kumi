def seed(con):
    """Subjects a careless CSV breaks on."""
    for ticket, subject in ((11, 'One, two and "three"'), (12, "First line\nsecond line"), (13, '=HYPERLINK("http://example.com","x")'), (14, "+1 for this"), (15, "@all: help"), (16, "Not - a formula = here")):
        con.execute("UPDATE tickets SET subject = ? WHERE id = ?", (subject, ticket))
    con.execute("UPDATE users SET name = 'Zoë Ångström' WHERE id = (SELECT assignee_id FROM tickets WHERE id = 30)")
