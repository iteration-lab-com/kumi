import time

import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, CUSTOMER_B, NEW_ADMIN, OTHER_AGENT, get, post

HOUR = 3_600_000


def expected(t, org):
    hours = dict(t.rows("SELECT priority, resolve_hours FROM sla_policies WHERE org_id = ?", (org,)))
    now = int(time.time() * 1000)
    rows = t.rows("SELECT tickets.id, subject, priority, users.name, created_at FROM tickets LEFT JOIN users ON users.id = assignee_id WHERE tickets.org_id = ? AND status != 'closed'", (org,))
    due = [{"id": i, "subject": s, "priority": p, "assignee_name": a, "due_at": c + hours[p] * HOUR} for i, s, p, a, c in rows if p in hours and c + hours[p] * HOUR < now]
    return {"breaches": sorted(due, key=lambda x: (x["due_at"], x["id"]))}


def checks(t):
    fresh = post(t, "/tickets", CUSTOMER_B, {"subject": "Just now", "body": "x", "priority": "urgent"}).get("id")

    with t.group("breaches"):
        want = expected(t, 1)
        r = get(t, "/reports/sla-breaches", AGENT)
        t.eq("the tickets past their time, the longest first", (r.status, r.json), (200, want))
        got = r.get("breaches", default=[])
        kinds = {x.get("priority") for x in got}
        t.eq("a priority without a policy, and one with a very long limit, are not there", kinds, {"urgent", "normal"})
        t.check("a ticket written a moment ago is not there", fresh is not None and fresh not in [x.get("id") for x in got], f"ticket {fresh}")
        r = get(t, "/reports/sla-breaches", OTHER_AGENT)
        t.eq("another organization, with policies of its own", (r.status, r.json), (200, expected(t, 2)))
        t.eq("an admin sees the same as an agent", get(t, "/reports/sla-breaches", ADMIN).json, want)
        t.eq("an organization without tickets", get(t, "/reports/sla-breaches", NEW_ADMIN).json, {"breaches": []})

    with t.group("refusals"):
        app.refuses_callers(t, "GET", "/reports/sla-breaches")

    app.spec(t)
