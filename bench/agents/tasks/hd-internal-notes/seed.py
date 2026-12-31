def seed(con):
    """More notes on ticket 2, whose times do not follow their ids."""
    con.execute("INSERT INTO replies (id, ticket_id, author_id, body, internal, created_at) VALUES (4001, 2, 3, 'Second <thought>', 1, 1790009000000), (4002, 2, 1, 'First thought', 1, 1790001300000), (4003, 2, 4, 'Same time as the first', 1, 1790001300000)")
