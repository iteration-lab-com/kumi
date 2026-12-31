import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, OTHER_AGENT, get

TAGGED = "tickets.org_id = ? AND tickets.id IN (SELECT ticket_id FROM ticket_tags JOIN tags ON tags.id = tag_id WHERE tags.org_id = ? AND tags.name = ?)"


def checks(t):
    with t.group("tickets of a tag"):
        for who, tag in ((AGENT, "billing"), (ADMIN, "how-to"), (OTHER_AGENT, "billing")):
            r = get(t, f"/tags/{tag}/tickets", who)
            t.eq(f"{tag} in organization {who.org}", (r.status, r.json), (200, {"tag": tag, "tickets": app.listed(t, TAGGED, (who.org, who.org, tag))}))
        for status in ("open", "pending", "closed"):
            r = get(t, f"/tags/bug/tickets?status={status}", AGENT)
            t.eq(f"only the {status} ones", (r.status, r.json), (200, {"tag": "bug", "tickets": app.listed(t, TAGGED + " AND tickets.status = ?", (1, 1, "bug", status))}))
        t.eq("a tag no ticket has", (lambda r: (r.status, r.json))(get(t, "/tags/unused/tickets", AGENT)), (200, {"tag": "unused", "tickets": []}))

    with t.group("refusals"):
        app.not_found(t, "a tag nobody has", get(t, "/tags/no-such-tag/tickets", AGENT))
        app.not_found(t, "a tag only another organization has", get(t, "/tags/vip/tickets", AGENT))
        t.eq("that organization finds it", len(get(t, "/tags/vip/tickets", OTHER_AGENT).get("tickets", default=[])), 1)
        app.invalid(t, "an unknown status", get(t, "/tags/bug/tickets?status=lost", AGENT))
        app.refuses_callers(t, "GET", "/tags/bug/tickets")

    app.spec(t)
