def seed(con):
    """Texts with the signs a LIKE pattern gives a meaning to, next to texts that only match when it does."""
    for ticket, subject in ((11, "Discount of 100% missing"), (12, "Discount of 100 euros missing"), (13, "Field a_b is empty"), (14, "Field axb is empty"), (15, "It's broken"), (16, "Path C:\\temp is gone")):
        con.execute("UPDATE tickets SET subject = ? WHERE id = ?", (subject, ticket))
