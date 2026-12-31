import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, CUSTOMER, CUSTOMER_B, MISSING, STRANGER, post


def checks(t):
    first, second = app.some(t, "org_id = 1 AND status = 'open' AND customer_id = 6", 2)
    pending = app.find(t, "org_id = 1 AND status = 'pending' AND customer_id = 6")

    with t.group("close"):
        for who, ticket_id, what in ((AGENT, first, "an agent closes an open ticket"), (CUSTOMER, second, "a customer closes their own"), (ADMIN, pending, "an admin closes a pending ticket")):
            before = app.ticket(t, ticket_id)
            with app.nothing_changes(t, f"{what}: nothing else changed", skip=ticket_id), app.Clock() as clock:
                r = post(t, f"/tickets/{ticket_id}/close", who)
            after = app.ticket(t, ticket_id)
            t.eq(what, (r.status, r.json), (200, {"id": ticket_id, "status": "closed", "updated_at": after["updated_at"]}))
            t.eq(f"{what}: only the status is new", {**after, "updated_at": 0}, {**before, "status": "closed", "updated_at": 0})
            t.check(f"{what}: updated_at is the time it was closed", clock.holds(after["updated_at"]), after["updated_at"])
        t.eq("a closed ticket takes no more replies", post(t, f"/tickets/{first}/replies", CUSTOMER, {"body": "x"}).status, 409)

    with t.group("refusals"), app.nothing_changes(t):
        mine = app.find(t, "org_id = 1 AND status = 'open' AND customer_id = 6")
        foreign = app.find(t, "org_id = 2 AND status = 'open'")
        t.status("closing it again", post(t, f"/tickets/{first}/close", AGENT), 409, "already_closed")
        app.not_found(t, "another customer's ticket", post(t, f"/tickets/{mine}/close", CUSTOMER_B))
        app.not_found(t, "another organization's ticket", post(t, f"/tickets/{foreign}/close", ADMIN))
        app.not_found(t, "a ticket that does not exist", post(t, f"/tickets/{MISSING}/close", AGENT))
        t.status("signed out", post(t, f"/tickets/{mine}/close"), 401, "unauthorized")
        t.status("a role the app does not know is forbidden", post(t, f"/tickets/{mine}/close", STRANGER), 403, "forbidden")

    app.spec(t)
