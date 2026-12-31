import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, OTHER_AGENT, post


def checks(t):
    stored = lambda i: t.rows("SELECT org_id, title, body FROM canned_responses WHERE id = ?", (i,))  # noqa: E731

    with t.group("create"):
        r = post(t, "/canned", AGENT, {"title": "  Verify <title> ", "body": "  Hi {{customer_name}},\nit is \"done\". "})
        text = 'Hi {{customer_name}},\nit is "done".'
        t.eq("answers 201 with what was stored", (r.status, r.json), (201, {"id": r.get("id"), "title": "Verify <title>", "body": text}))
        t.eq("is stored trimmed for the caller's organization", stored(r.get("id")), [(1, "Verify <title>", text)])
        r = post(t, "/canned", OTHER_AGENT, {"title": "Verify <title>", "body": "Ours"})
        t.eq("another organization may use the same title", (r.status, stored(r.get("id"))), (201, [(2, "Verify <title>", "Ours")]))
        r = post(t, "/canned", ADMIN, {"title": "x" * 80, "body": "y" * 2000})
        t.eq("an admin, with the longest texts", (r.status, stored(r.get("id"))), (201, [(1, "x" * 80, "y" * 2000)]))

    with t.group("refusals"), app.nothing_changes(t):
        t.status("a title the organization has", post(t, "/canned", AGENT, {"title": "Password reset", "body": "x"}), 409, "title_taken")
        t.status("the same with spaces around it", post(t, "/canned", AGENT, {"title": " Password reset ", "body": "x"}), 409, "title_taken")
        for what, body in (("a blank title", {"title": " ", "body": "x"}), ("a title of 81 characters", {"title": "x" * 81, "body": "x"}), ("a blank body", {"title": "New", "body": " "}), ("a body of 2001 characters", {"title": "New", "body": "x" * 2001}), ("no title", {"body": "x"}), ("no body", {"title": "New"})):
            app.invalid(t, what, post(t, "/canned", AGENT, body))
        app.refuses_callers(t, "POST", "/canned", {"title": "New", "body": "x"})

    with t.group("at the same moment"):
        answers = t.together([lambda: post(t, "/canned", AGENT, {"title": "Rush", "body": "x"})] * 8)
        t.eq("one is created, the others are conflicts", sorted(getattr(r, "status", 0) for r in answers), [201] + [409] * 7)
        t.eq("one is stored", t.value("SELECT COUNT(*) FROM canned_responses WHERE title = 'Rush'"), 1)

    app.spec(t)
