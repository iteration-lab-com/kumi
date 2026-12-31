import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, CUSTOMER, NEW_ADMIN, OTHER_ADMIN, get


def expected(t, org):
    agents = []
    for agent, name in t.rows("SELECT id, name FROM users WHERE org_id = ? AND role = 'agent'", (org,)):
        held = [p for (p,) in t.rows("SELECT priority FROM tickets WHERE assignee_id = ? AND status != 'closed'", (agent,))]
        agents.append({"id": agent, "name": name, "open": len(held), "urgent": held.count("urgent")})
    return {"agents": sorted(agents, key=lambda a: (-a["open"], a["id"]))}


def checks(t):
    with t.group("workload"):
        want = expected(t, 1)
        r = get(t, "/reports/workload", ADMIN)
        t.eq("every agent of the organization, the busiest first", (r.status, r.json), (200, want))
        t.check("an agent without tickets is there with zeros", {"open": 0, "urgent": 0}.items() <= next((a for a in r.get("agents", default=[]) if a.get("id") == 5), {}).items(), r)
        r = get(t, "/reports/workload", OTHER_ADMIN)
        t.eq("another organization", (r.status, r.json), (200, expected(t, 2)))
        r = get(t, "/reports/workload", NEW_ADMIN)
        t.eq("an organization without agents", (r.status, r.json), (200, {"agents": []}))

    with t.group("refusals"):
        app.refuses_callers(t, "GET", "/reports/workload", forbidden=(AGENT, CUSTOMER))

    app.spec(t)
