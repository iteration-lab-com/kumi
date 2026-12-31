import helpdesk_common as app
from helpdesk_common import AGENT, CUSTOMER, MISSING, post


def checks(t):
    ticket_id = app.find(t, "org_id = 1 AND status = 'open' AND priority = 'low' AND customer_id = 6")
    pending = app.find(t, "org_id = 1 AND status = 'pending' AND priority = 'normal'")

    with t.group("escalate"):
        before, notes = app.ticket(t, ticket_id), t.value("SELECT COUNT(*) FROM replies")
        with app.nothing_changes(t, "no other ticket changed", skip=ticket_id), app.Clock() as clock:
            r = post(t, f"/tickets/{ticket_id}/escalate", AGENT, {"reason": "  The <shop> is down "})
        note = r.get("note_id")
        after = app.ticket(t, ticket_id)
        t.eq("answers with the new priority and the note", (r.status, r.json), (200, {"id": ticket_id, "priority": "urgent", "note_id": note}))
        t.eq("only the priority is new", {**after, "updated_at": 0}, {**before, "priority": "urgent", "updated_at": 0})
        t.check("updated_at is the time of the change", clock.holds(after["updated_at"]), after["updated_at"])
        t.eq("the note is internal, by the caller, with the trimmed reason", t.rows("SELECT ticket_id, author_id, body, internal FROM replies WHERE id = ?", (note,)), [(ticket_id, AGENT.id, "Escalated: The <shop> is down", 1)])
        t.check("the note has the time of the change", clock.holds(t.value("SELECT created_at FROM replies WHERE id = ?", (note,))), "created_at of the note")
        t.eq("it is one note", t.value("SELECT COUNT(*) FROM replies"), notes + 1)
        t.check("the customer does not see it", "Escalated" not in app.get(t, f"/tickets/{ticket_id}", CUSTOMER).text, "the note is in the customer's answer")
        t.eq("a pending ticket stays pending", (post(t, f"/tickets/{pending}/escalate", AGENT, {"reason": "x" * 500}).status, app.ticket(t, pending)["status"], app.ticket(t, pending)["priority"]), (200, "pending", "urgent"))

    with t.group("refusals"), app.nothing_changes(t):
        good = {"reason": "Now"}
        calm = app.find(t, "org_id = 1 AND status = 'open' AND priority = 'low'")
        closed = app.find(t, "org_id = 1 AND status = 'closed' AND priority = 'low'")
        foreign = app.find(t, "org_id = 2 AND status = 'open' AND priority = 'low'")
        t.status("a ticket that is urgent already", post(t, f"/tickets/{ticket_id}/escalate", AGENT, good), 409, "already_urgent")
        t.status("a closed ticket", post(t, f"/tickets/{closed}/escalate", AGENT, good), 409, "ticket_closed")
        for what, body in (("a blank reason", {"reason": "  "}), ("no reason", {}), ("a reason of 501 characters", {"reason": "x" * 501})):
            app.invalid(t, what, post(t, f"/tickets/{calm}/escalate", AGENT, body))
        app.not_found(t, "another organization's ticket", post(t, f"/tickets/{foreign}/escalate", AGENT, good))
        app.not_found(t, "a ticket that does not exist", post(t, f"/tickets/{MISSING}/escalate", AGENT, good))
        app.refuses_callers(t, "POST", f"/tickets/{calm}/escalate", good)

    app.spec(t)
