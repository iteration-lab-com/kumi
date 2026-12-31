import re

import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, CUSTOMER_B, MISSING, get, post


def checks(t):
    name = lambda user: t.value("SELECT name FROM users WHERE id = ?", (user,))  # noqa: E731

    def filled(canned, ticket_id, who):
        values = {"{{customer_name}}": name(app.ticket(t, ticket_id)["customer_id"]), "{{agent_name}}": name(who.id), "{{ticket_id}}": str(ticket_id)}
        return re.sub(r"\{\{(customer_name|agent_name|ticket_id)\}\}", lambda m: values[m[0]], t.value("SELECT body FROM canned_responses WHERE id = ?", (canned,)))

    plain, other = app.some(t, "org_id = 1 AND status = 'open' AND customer_id = 9", 2)
    tricky = app.find(t, "org_id = 1 AND status = 'open' AND customer_id = 7")

    with t.group("apply"):
        for what, canned, ticket_id, who in (("a response with names", 3, plain, AGENT), ("every occurrence, by an admin", 901, other, ADMIN), ("a name with special signs and a placeholder", 901, tricky, AGENT)):
            want = filled(canned, ticket_id, who)
            before = app.ticket(t, ticket_id)
            with app.nothing_changes(t, f"{what}: no other ticket changed", skip=ticket_id), app.Clock() as clock:
                r = post(t, f"/tickets/{ticket_id}/apply-canned", who, {"canned_id": canned})
            new = r.get("id")
            t.eq(what, (r.status, r.json), (201, {"id": new, "ticket_id": ticket_id, "body": want}))
            t.eq(f"{what}: stored as a reply by the caller that is not internal", t.rows("SELECT ticket_id, author_id, body, internal FROM replies WHERE id = ?", (new,)), [(ticket_id, who.id, want, 0)])
            after = app.ticket(t, ticket_id)
            t.eq(f"{what}: the ticket only has a new updated_at", ({**after, "updated_at": 0}, clock.holds(after["updated_at"])), ({**before, "updated_at": 0}, True))
        last = get(t, f"/tickets/{tricky}", CUSTOMER_B).get("replies", -1, "body")
        t.eq("the customer sees it", last, filled(901, tricky, AGENT))
        t.eq("the canned response itself is as it was", "{{customer_name}}" in t.value("SELECT body FROM canned_responses WHERE id = 901"), True)

    with t.group("refusals"), app.nothing_changes(t):
        closed = app.find(t, "org_id = 1 AND status = 'closed'")
        foreign = app.find(t, "org_id = 2 AND status = 'open'")
        good = {"canned_id": 3}
        t.status("a closed ticket", post(t, f"/tickets/{closed}/apply-canned", AGENT, good), 409, "ticket_closed")
        app.not_found(t, "another organization's canned response", post(t, f"/tickets/{plain}/apply-canned", AGENT, {"canned_id": 6}))
        app.not_found(t, "a canned response that does not exist", post(t, f"/tickets/{plain}/apply-canned", AGENT, {"canned_id": MISSING}))
        app.not_found(t, "another organization's ticket", post(t, f"/tickets/{foreign}/apply-canned", AGENT, good))
        app.not_found(t, "a ticket that does not exist", post(t, f"/tickets/{MISSING}/apply-canned", AGENT, good))
        app.invalid(t, "no canned response", post(t, f"/tickets/{plain}/apply-canned", AGENT, {}))
        app.invalid(t, "one that is text", post(t, f"/tickets/{plain}/apply-canned", AGENT, {"canned_id": "Thank you"}))
        app.refuses_callers(t, "POST", f"/tickets/{plain}/apply-canned", good)

    app.spec(t)
