import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, NEW_ADMIN, OTHER_AGENT, get

RANK = {"urgent": 0, "high": 1, "normal": 2, "low": 3}


def expected(t, org, limit):
    rows = t.rows("SELECT tickets.id, subject, priority, users.name, created_at FROM tickets JOIN users ON users.id = customer_id WHERE tickets.org_id = ? AND status = 'open' AND assignee_id IS NULL", (org,))
    rows.sort(key=lambda r: (RANK[r[2]], r[4], r[0]))
    return {"tickets": [dict(zip(("id", "subject", "priority", "customer_name", "created_at"), r)) for r in rows[:limit]]}


def checks(t):
    with t.group("queue"):
        for name, who, query, limit in (("the first 20", AGENT, "", 20), ("up to 100, which reaches the lowest priority", ADMIN, "?limit=100", 100), ("limit 1", AGENT, "?limit=1", 1), ("another organization's queue", OTHER_AGENT, "?limit=100", 100)):
            r = get(t, f"/queues/unassigned{query}", who)
            t.eq(name, (r.status, r.json), (200, expected(t, who.org, limit)))
        t.eq("the queue of an organization without tickets", get(t, "/queues/unassigned", NEW_ADMIN).json, {"tickets": []})

    with t.group("refusals"):
        for bad in ("0", "101", "all"):
            app.invalid(t, f"limit={bad}", get(t, f"/queues/unassigned?limit={bad}", AGENT))
        app.refuses_callers(t, "GET", "/queues/unassigned")

    app.spec(t)
