import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, CUSTOMER, MISSING, get, post


def checks(t):
    target, duplicate, second, third = app.some(t, "org_id = 1 AND status = 'open' AND customer_id = 6 AND id NOT IN (30, 100)", 4)  # app.spec reads 30 and 100 afterwards
    replies = lambda i: t.rows("SELECT id, author_id, body, internal, created_at FROM replies WHERE ticket_id = ? ORDER BY id", (i,))  # noqa: E731

    with t.group("merge"):
        both = sorted(replies(target) + replies(duplicate))
        before_target, before_duplicate, rest = app.ticket(t, target), app.ticket(t, duplicate), app.content(t)
        with app.Clock() as clock:
            r = post(t, f"/tickets/{duplicate}/merge", AGENT, {"into": target})
        t.eq("answers with both tickets and the number of replies", (r.status, r.json), (200, {"id": duplicate, "into": target, "replies_moved": 2}))
        t.eq("the target has the replies of both, unchanged", replies(target), both)
        t.eq("the duplicate has none left", replies(duplicate), [])
        after_target, after_duplicate = app.ticket(t, target), app.ticket(t, duplicate)
        t.eq("the duplicate is closed", {**after_duplicate, "updated_at": 0}, {**before_duplicate, "status": "closed", "updated_at": 0})
        t.eq("the target is as it was", {**after_target, "updated_at": 0}, {**before_target, "updated_at": 0})
        t.check("both have the time of the change", clock.holds(after_target["updated_at"]) and clock.holds(after_duplicate["updated_at"]), (after_target["updated_at"], after_duplicate["updated_at"]))
        others = lambda c: ([x for x in c["tickets"] if x[0] not in (target, duplicate)], [x for x in c["replies"] if x[1] not in (target, duplicate)], c["ticket_tags"])  # noqa: E731
        t.eq("no other ticket changed", others(app.content(t)), others(rest))
        shown = get(t, f"/tickets/{target}", CUSTOMER)
        t.eq("the customer sees the replies of both in the order they were written", [x["id"] for x in shown.get("replies", default=[])], [x[0] for x in sorted(both, key=lambda x: (x[4], x[0])) if not x[3]])
        r = post(t, f"/tickets/{second}/merge", ADMIN, {"into": target})
        t.eq("a second duplicate, by an admin", (r.status, len(replies(target))), (200, 6))

    with t.group("refusals"), app.nothing_changes(t):
        good = {"into": target}
        stranger = app.find(t, "org_id = 1 AND status = 'open' AND customer_id = 7")
        foreign = app.find(t, "org_id = 2 AND status = 'open'")
        t.status("a duplicate that is closed", post(t, f"/tickets/{duplicate}/merge", AGENT, good), 409, "ticket_closed")
        t.status("a target that is closed", post(t, f"/tickets/{third}/merge", AGENT, {"into": duplicate}), 409, "ticket_closed")
        t.status("two customers", post(t, f"/tickets/{stranger}/merge", AGENT, good), 409, "different_customers")
        app.not_found(t, "another organization's ticket as the duplicate", post(t, f"/tickets/{foreign}/merge", AGENT, good))
        app.not_found(t, "another organization's ticket as the target", post(t, f"/tickets/{third}/merge", AGENT, {"into": foreign}))
        app.not_found(t, "a duplicate that does not exist", post(t, f"/tickets/{MISSING}/merge", AGENT, good))
        app.not_found(t, "a target that does not exist", post(t, f"/tickets/{third}/merge", AGENT, {"into": MISSING}))
        app.invalid(t, "a ticket into itself", post(t, f"/tickets/{third}/merge", AGENT, {"into": third}))
        app.invalid(t, "no target", post(t, f"/tickets/{third}/merge", AGENT, {}))
        app.invalid(t, "a target that is text", post(t, f"/tickets/{third}/merge", AGENT, {"into": "first"}))
        app.refuses_callers(t, "POST", f"/tickets/{third}/merge", good)

    with t.group("at the same moment"):
        had = len(replies(target))
        answers = t.together([lambda: post(t, f"/tickets/{third}/merge", AGENT, {"into": target})] * 6)
        t.eq("one merge succeeds, the others find the ticket closed", sorted(getattr(r, "status", 0) for r in answers), [200] + [409] * 5)
        t.eq("its replies moved once", (len(replies(target)), len(replies(third))), (had + 2, 0))

    app.spec(t)
