import helpdesk_common as app
from helpdesk_common import AGENT, CUSTOMER, CUSTOMER_B, MISSING, OTHER_ADMIN, STRANGER, post


def checks(t):
    assigned = app.find(t, "org_id = 1 AND status = 'closed' AND customer_id = 6 AND assignee_id IS NOT NULL")
    free = app.find(t, "org_id = 1 AND status = 'closed' AND customer_id = 6 AND assignee_id IS NULL")

    with t.group("reopen"):
        for who, ticket_id, what in ((AGENT, assigned, "an agent reopens a ticket"), (CUSTOMER, free, "a customer reopens their own")):
            before = app.ticket(t, ticket_id)
            with app.nothing_changes(t, f"{what}: nothing else changed", skip=ticket_id), app.Clock() as clock:
                r = post(t, f"/tickets/{ticket_id}/reopen", who)
            after = app.ticket(t, ticket_id)
            t.eq(what, (r.status, r.json), (200, {"id": ticket_id, "status": "open", "updated_at": after["updated_at"]}))
            t.eq(f"{what}: only the status is new", {**after, "updated_at": 0}, {**before, "status": "open", "updated_at": 0})
            t.check(f"{what}: updated_at is the time it was reopened", clock.holds(after["updated_at"]), after["updated_at"])
        t.eq("a reopened ticket takes replies again", post(t, f"/tickets/{free}/replies", CUSTOMER, {"body": "Still broken."}).status, 201)

    with t.group("refusals"), app.nothing_changes(t):
        closed = app.find(t, "org_id = 1 AND status = 'closed' AND customer_id = 7")
        pending = app.find(t, "org_id = 1 AND status = 'pending'")
        t.status("an open ticket", post(t, f"/tickets/{assigned}/reopen", AGENT), 409, "not_closed")
        t.status("a pending ticket", post(t, f"/tickets/{pending}/reopen", AGENT), 409, "not_closed")
        app.not_found(t, "another customer's ticket", post(t, f"/tickets/{closed}/reopen", CUSTOMER))
        app.not_found(t, "another organization's ticket", post(t, f"/tickets/{closed}/reopen", OTHER_ADMIN))
        app.not_found(t, "a ticket that does not exist", post(t, f"/tickets/{MISSING}/reopen", AGENT))
        t.status("signed out", post(t, f"/tickets/{closed}/reopen"), 401, "unauthorized")
        t.status("a role the app does not know is forbidden", post(t, f"/tickets/{closed}/reopen", STRANGER), 403, "forbidden")
        t.eq("the ticket is still closed", (app.ticket(t, closed)["status"], CUSTOMER_B.id), ("closed", app.ticket(t, closed)["customer_id"]))

    app.spec(t)
