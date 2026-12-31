import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, MISSING, post


def checks(t):
    ids = app.some(t, "org_id = 1 AND status != 'closed'", 120)
    states = lambda chosen: {s for (s,) in t.rows(f"SELECT DISTINCT status FROM tickets WHERE id IN ({','.join(map(str, chosen))})")}  # noqa: E731

    with t.group("close"):
        batch = ids[:5]
        before = app.content(t)
        with app.Clock() as clock:
            r = post(t, "/tickets/bulk-close", AGENT, {"ids": batch})
        t.eq("answers with the number", (r.status, r.json), (200, {"closed": 5}))
        after = app.content(t)
        t.eq("those tickets are closed, open and pending ones alike", states(batch), {"closed"})
        t.eq("no other ticket changed", [row for row in after["tickets"] if row[0] not in batch], [row for row in before["tickets"] if row[0] not in batch])
        t.eq("nothing else about them changed", [row[:6] + row[7:9] for row in after["tickets"]], [row[:6] + row[7:9] for row in before["tickets"]])
        t.check("updated_at is the time of the change", all(clock.holds(app.ticket(t, i)["updated_at"]) for i in batch), [app.ticket(t, i)["updated_at"] for i in batch])
        r = post(t, "/tickets/bulk-close", ADMIN, {"ids": [ids[5], ids[6], ids[5]]})
        t.eq("an id that comes twice counts once", (r.status, r.json, states(ids[5:7])), (200, {"closed": 2}, {"closed"}))
        r = post(t, "/tickets/bulk-close", AGENT, {"ids": ids[7:107]})
        t.eq("a hundred at once", (r.status, r.json, states(ids[7:107])), (200, {"closed": 100}, {"closed"}))

    with t.group("all or nothing"), app.nothing_changes(t):
        left = ids[107:]
        foreign = app.find(t, "org_id = 2 AND status = 'open'")
        for what, odd, status, error in (("a ticket that does not exist", MISSING, 404, "not_found"), ("another organization's ticket", foreign, 404, "not_found"), ("a ticket that is closed already", ids[0], 409, "already_closed")):
            t.status(f"{what} at the end of the list", post(t, "/tickets/bulk-close", AGENT, {"ids": left[:3] + [odd]}), status, error)
            t.status(f"{what} at its start", post(t, "/tickets/bulk-close", AGENT, {"ids": [odd] + left[:3]}), status, error)

    with t.group("refusals"), app.nothing_changes(t):
        for what, body in (("an empty list", {"ids": []}), ("no list", {}), ("101 ids", {"ids": list(range(1, 102))}), ("a list with text in it", {"ids": [left[0], "x"]}), ("something that is no list", {"ids": "all"})):
            app.invalid(t, what, post(t, "/tickets/bulk-close", AGENT, body))
        app.refuses_callers(t, "POST", "/tickets/bulk-close", {"ids": left[:2]})

    app.spec(t)
