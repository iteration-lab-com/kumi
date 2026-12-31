import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, MISSING


def checks(t):
    ticket_id = app.find(t, "org_id = 1 AND id IN (SELECT ticket_id FROM ticket_tags)")
    names = [n for (n,) in t.rows("SELECT name FROM tags JOIN ticket_tags ON tag_id = tags.id WHERE ticket_id = ? ORDER BY name", (ticket_id,))]
    remove = lambda ticket, tag, who: app.call(t, "DELETE", f"/tickets/{ticket}/tags/{tag}", who)  # noqa: E731

    with t.group("remove"):
        before = app.content(t)
        r = remove(ticket_id, names[0], AGENT)
        t.eq("answers with the tags that are left", (r.status, r.json), (200, {"id": ticket_id, "tags": names[1:]}))
        after = app.content(t)
        gone = set(before["ticket_tags"]) - set(after["ticket_tags"])
        t.eq("one tag of one ticket is gone", (len(before["ticket_tags"]) - len(after["ticket_tags"]), {ticket for ticket, _ in gone}), (1, {ticket_id}))
        t.eq("every tag is still there", after["tags"], before["tags"])
        t.eq("the ticket's replies are too", after["replies"], before["replies"])
        r = remove(ticket_id, names[1], ADMIN)
        t.eq("the last one", (r.status, r.json), (200, {"id": ticket_id, "tags": []}))

    with t.group("refusals"), app.nothing_changes(t):
        tagged = app.find(t, "org_id = 1 AND id IN (SELECT ticket_id FROM ticket_tags)")
        own = [n for (n,) in t.rows("SELECT name FROM tags JOIN ticket_tags ON tag_id = tags.id WHERE ticket_id = ?", (tagged,))]
        absent = t.value("SELECT name FROM tags WHERE org_id = 1 AND id NOT IN (SELECT tag_id FROM ticket_tags WHERE ticket_id = ?) ORDER BY id", (tagged,))
        foreign = app.find(t, "org_id = 2 AND id IN (SELECT ticket_id FROM ticket_tags)")
        foreign_tag = t.value("SELECT name FROM tags JOIN ticket_tags ON tag_id = tags.id WHERE ticket_id = ?", (foreign,))
        app.not_found(t, "a tag removed before", remove(ticket_id, names[0], AGENT))
        app.not_found(t, "a tag of the organization that is not on the ticket", remove(tagged, absent, AGENT))
        app.not_found(t, "a tag nobody has", remove(tagged, "no-such-tag", AGENT))
        app.not_found(t, "a tag on another organization's ticket", remove(foreign, foreign_tag, AGENT))
        app.not_found(t, "a ticket that does not exist", remove(MISSING, own[0], AGENT))
        app.refuses_callers(t, "DELETE", f"/tickets/{tagged}/tags/{own[0]}")

    app.spec(t)
