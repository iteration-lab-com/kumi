def seed(con):
    """A name that holds a placeholder and signs that replacement functions give a meaning to, and a text with everything twice."""
    con.execute("UPDATE users SET name = ? WHERE id = 7", ("Cash $& {{agent_name}} \\0 Carry",))
    con.execute(
        "INSERT INTO canned_responses (id, org_id, title, body) VALUES (901, 1, 'Everything', ?)",
        ("{{customer_name}}, {{customer_name}}! This is {{agent_name}} about {{ticket_id}} (again: {{ticket_id}}). {{unknown}} {{ customer_name }} {customer_name} Bye, {{agent_name}}",),
    )
