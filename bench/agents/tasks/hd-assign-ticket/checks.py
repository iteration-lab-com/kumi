import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, AGENT_B, CUSTOMER, MISSING, OTHER_AGENT, post


def checks(t):
    free = app.find(t, "org_id = 1 AND status = 'open' AND assignee_id IS NULL")
    name = lambda user: t.value("SELECT name FROM users WHERE id = ?", (user,))  # noqa: E731

    with t.group("assign"):
        before = app.ticket(t, free)
        with app.nothing_changes(t, "nothing but the ticket changed", skip=free), app.Clock() as clock:
            r = post(t, f"/tickets/{free}/assign", AGENT, {"assignee_id": AGENT_B.id})
        t.eq("an agent assigns a free ticket", (r.status, r.json), (200, {"id": free, "assignee_id": AGENT_B.id, "assignee_name": name(AGENT_B.id)}))
        after = app.ticket(t, free)
        t.eq("only the assignee is new", {**after, "updated_at": 0}, {**before, "assignee_id": AGENT_B.id, "updated_at": 0})
        t.check("updated_at is the time of the change", clock.holds(after["updated_at"]), after["updated_at"])
        t.eq("the ticket shows it", app.get(t, f"/tickets/{free}", AGENT).get("ticket", "assignee_name"), name(AGENT_B.id))
        r = post(t, f"/tickets/{free}/assign", ADMIN, {"assignee_id": ADMIN.id})
        t.eq("an admin takes over a ticket somebody has", (r.status, r.get("assignee_id"), app.ticket(t, free)["assignee_id"]), (200, ADMIN.id, ADMIN.id))
        pending = app.find(t, "org_id = 1 AND status = 'pending'")
        t.eq("a pending ticket can be assigned", post(t, f"/tickets/{pending}/assign", AGENT, {"assignee_id": AGENT.id}).status, 200)

    with t.group("refusals"), app.nothing_changes(t):
        closed = app.find(t, "org_id = 1 AND status = 'closed'")
        foreign = app.find(t, "org_id = 2 AND status = 'open'")
        good = {"assignee_id": AGENT.id}
        for what, body in (("a customer as assignee", {"assignee_id": CUSTOMER.id}), ("an agent of another organization", {"assignee_id": OTHER_AGENT.id}), ("a user that does not exist", {"assignee_id": MISSING}), ("a missing assignee", {}), ("an assignee that is text", {"assignee_id": "Alan"})):
            app.invalid(t, what, post(t, f"/tickets/{free}/assign", AGENT, body))
        t.status("a closed ticket", post(t, f"/tickets/{closed}/assign", AGENT, good), 409, "ticket_closed")
        app.not_found(t, "another organization's ticket", post(t, f"/tickets/{foreign}/assign", AGENT, good))
        app.not_found(t, "a ticket that does not exist", post(t, f"/tickets/{MISSING}/assign", AGENT, good))
        app.refuses_callers(t, "POST", f"/tickets/{free}/assign", good)

    app.spec(t)
