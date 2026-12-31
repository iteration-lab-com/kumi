import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, CUSTOMER, MISSING, TRICKY_TICKET, get, post


def expected(t, ticket_id):
    rows = t.rows("SELECT replies.id, author_id, name, body, created_at FROM replies JOIN users ON users.id = author_id WHERE ticket_id = ? AND internal ORDER BY created_at, replies.id", (ticket_id,))
    return {"id": ticket_id, "notes": [dict(zip(("id", "author_id", "author_name", "body", "created_at"), r)) for r in rows]}


def checks(t):
    with t.group("notes"):
        for who, ticket_id, count in ((AGENT, TRICKY_TICKET, 1), (ADMIN, 2, 4), (AGENT, 3, 0)):
            want = expected(t, ticket_id)
            r = get(t, f"/tickets/{ticket_id}/notes", who)
            t.eq(f"the notes of ticket {ticket_id}", (r.status, r.json, len(want["notes"])), (200, want, count))
        open_one = app.find(t, "org_id = 1 AND status = 'open' AND id > 100")
        note = post(t, f"/tickets/{open_one}/replies", AGENT, {"body": "Fresh note", "internal": True}).get("id")
        post(t, f"/tickets/{open_one}/replies", AGENT, {"body": "Fresh answer"})
        t.eq("a new note is there, a new answer is not", get(t, f"/tickets/{open_one}/notes", AGENT).get("notes", -1, "id"), note)

    with t.group("refusals"):
        app.refuses_callers(t, "GET", f"/tickets/{TRICKY_TICKET}/notes")  # the ticket is CUSTOMER's own
        r = get(t, f"/tickets/{TRICKY_TICKET}/notes", CUSTOMER)
        t.check("the refusal says nothing about the note", "seen this before" not in r.text, r)
        app.not_found(t, "another organization's ticket", get(t, f"/tickets/{app.find(t, 'org_id = 2')}/notes", AGENT))
        app.not_found(t, "a ticket that does not exist", get(t, f"/tickets/{MISSING}/notes", AGENT))

    app.spec(t)
