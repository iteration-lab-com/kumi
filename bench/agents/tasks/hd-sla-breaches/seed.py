def seed(con):
    """Organization 1 allows a century for "high" and has no policy for "low"; organization 2 has only one policy."""
    con.execute("UPDATE sla_policies SET resolve_hours = 876000 WHERE org_id = 1 AND priority = 'high'")
    con.execute("DELETE FROM sla_policies WHERE org_id = 2 AND priority != 'high'")
    con.execute("UPDATE tickets SET created_at = created_at - 400000000 WHERE id % 11 = 0")
