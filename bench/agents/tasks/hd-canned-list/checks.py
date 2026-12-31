import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, NEW_ADMIN, OTHER_AGENT, get


def expected(t, org):
    return {"canned": [dict(zip(("id", "title", "body"), r)) for r in sorted(t.rows("SELECT id, title, body FROM canned_responses WHERE org_id = ?", (org,)), key=lambda r: r[1])]}


def checks(t):
    with t.group("list"):
        for who in (AGENT, ADMIN, OTHER_AGENT):
            r = get(t, "/canned", who)
            t.eq(f"the {who.role} of organization {who.org}", (r.status, r.json), (200, expected(t, who.org)))
        r = get(t, "/canned", NEW_ADMIN)
        t.eq("an organization that has none", (r.status, r.json), (200, {"canned": []}))

    with t.group("refusals"):
        app.refuses_callers(t, "GET", "/canned")

    app.spec(t)
