import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, NEW_ADMIN, OTHER_AGENT, get

STATUSES, PRIORITIES = ("open", "pending", "closed"), ("low", "normal", "high", "urgent")


def expected(t, org):
    count = lambda col, value: t.value(f"SELECT COUNT(*) FROM tickets WHERE org_id = ? AND {col} = ?", (org, value))  # noqa: E731
    tickets = t.value("SELECT COUNT(*) FROM tickets WHERE org_id = ?", (org,))
    replies = t.value("SELECT COUNT(*) FROM replies JOIN tickets ON tickets.id = ticket_id WHERE org_id = ?", (org,))
    return {"tickets": tickets, "by_status": {s: count("status", s) for s in STATUSES}, "by_priority": {p: count("priority", p) for p in PRIORITIES}, "avg_replies": round(replies / tickets, 2) if tickets else 0}


def checks(t):
    with t.group("summary"):
        for what, who in (("an average that is not a whole number", AGENT), ("the same for an admin", ADMIN), ("another organization, without pending and low tickets", OTHER_AGENT), ("an organization without tickets", NEW_ADMIN)):
            r = get(t, "/reports/summary", who)
            t.eq(what, (r.status, r.json), (200, expected(t, who.org)))

    with t.group("refusals"):
        app.refuses_callers(t, "GET", "/reports/summary")

    app.spec(t)
