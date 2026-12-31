import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, MISSING, post


def tags_of(t, ticket_id):
    return [n for (n,) in t.rows("SELECT name FROM tags JOIN ticket_tags ON tag_id = tags.id WHERE ticket_id = ? ORDER BY name", (ticket_id,))]


def checks(t):
    bare, second = app.some(t, "org_id = 1 AND status = 'open' AND id NOT IN (SELECT ticket_id FROM ticket_tags)", 2)
    count = lambda: t.value("SELECT COUNT(*) FROM tags")  # noqa: E731

    with t.group("tag"):
        tags = count()
        with app.nothing_changes(t, "no other ticket changed", skip=bare):
            r = post(t, f"/tickets/{bare}/tags", AGENT, {"name": " Shipping "})
        t.eq("an existing tag, trimmed and in lower case", (r.status, r.json), (200, {"id": bare, "tags": ["shipping"]}))
        t.eq("it is the organization's own tag", t.rows("SELECT tags.org_id FROM ticket_tags JOIN tags ON tags.id = tag_id WHERE ticket_id = ?", (bare,)), [(1,)])
        t.eq("no tag was created for it", count(), tags)
        r = post(t, f"/tickets/{bare}/tags", ADMIN, {"name": "a-new-1"})
        t.eq("a new tag, and the answer in alphabetical order", (r.status, r.json), (200, {"id": bare, "tags": ["a-new-1", "shipping"]}))
        t.eq("the new tag belongs to the organization", t.rows("SELECT org_id FROM tags WHERE name = 'a-new-1'"), [(1,)])
        r = post(t, f"/tickets/{bare}/tags", AGENT, {"name": "vip"})
        t.eq("a name only another organization has becomes a tag of this one", (r.status, t.rows("SELECT org_id FROM tags WHERE name = 'vip' ORDER BY org_id")), (200, [(1,), (2,)]))
        with app.nothing_changes(t, "tagging again changed nothing"):
            r = post(t, f"/tickets/{bare}/tags", AGENT, {"name": "SHIPPING"})
            t.eq("tagging again is fine", (r.status, r.json), (200, {"id": bare, "tags": ["a-new-1", "shipping", "vip"]}))
        closed = app.find(t, "org_id = 1 AND status = 'closed' AND id NOT IN (SELECT ticket_id FROM ticket_tags)")
        t.eq("a closed ticket can be tagged", (post(t, f"/tickets/{closed}/tags", AGENT, {"name": "x" * 40}).status, tags_of(t, closed)), (200, ["x" * 40]))

    with t.group("at the same moment"):
        answers = t.together([lambda: post(t, f"/tickets/{second}/tags", AGENT, {"name": "rush"})] * 8)
        t.eq("all are answered 200", [getattr(r, "status", repr(r)) for r in answers], [200] * 8)
        t.eq("there is one tag, once on the ticket", (t.value("SELECT COUNT(*) FROM tags WHERE name = 'rush'"), tags_of(t, second)), (1, ["rush"]))

    with t.group("refusals"), app.nothing_changes(t):
        foreign = app.find(t, "org_id = 2")
        for what, body in (("a blank name", {"name": "  "}), ("a name with a space", {"name": "two words"}), ("a name with another sign", {"name": "a_b"}), ("a name of 41 characters", {"name": "x" * 41}), ("no name", {})):
            app.invalid(t, what, post(t, f"/tickets/{bare}/tags", AGENT, body))
        app.not_found(t, "another organization's ticket", post(t, f"/tickets/{foreign}/tags", AGENT, {"name": "bug"}))
        app.not_found(t, "a ticket that does not exist", post(t, f"/tickets/{MISSING}/tags", AGENT, {"name": "bug"}))
        app.refuses_callers(t, "POST", f"/tickets/{bare}/tags", {"name": "bug"})

    app.spec(t)
