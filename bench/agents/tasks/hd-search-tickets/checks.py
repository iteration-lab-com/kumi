from urllib.parse import quote

import helpdesk_common as app
from helpdesk_common import ADMIN, AGENT, CUSTOMER, OTHER_AGENT, get


def expected(t, q, where, arg, limit=20):
    """Compared in Python, so that no pattern language is involved."""
    texts = {i: (s + "\0" + b).lower() for i, s, b in t.rows("SELECT id, subject, body FROM tickets")}
    return {"tickets": [x for x in app.listed(t, where, (arg,), limit=100000) if q.lower() in texts[x["id"]]][:limit]}


def checks(t):
    org, own = "tickets.org_id = ?", "customer_id = ?"

    def search(name, q, who, where, arg, more="", limit=20):
        want = expected(t, q.strip(), where, arg, limit)
        r = get(t, f"/tickets/search?q={quote(q)}{more}", who)
        t.eq(name, (r.status, r.json), (200, want))
        return want["tickets"]

    with t.group("search"):
        found = search("a word of the subject, in another case", "pRINTER", AGENT, org, 1)
        t.check("the limit is 20 unless given", len(found) == 20, f"the seed gives {len(found)}")
        search("a word of the text", "reset mail", ADMIN, org, 1, "&limit=100", 100)
        search("with a limit", "export", AGENT, org, 1, "&limit=3", 3)
        search("another organization finds its own", "printer", OTHER_AGENT, org, 2, "&limit=100", 100)
        found = search("a customer finds only their own tickets", "printer", CUSTOMER, own, CUSTOMER.id, "&limit=100", 100)
        t.check("(the customer has some)", 0 < len(found) < 20, f"{len(found)}")
        search("spaces around the text do not count", "  invoice ", AGENT, org, 1)
        search("a text nobody wrote", "zebra crossing", AGENT, org, 1)

    with t.group("taken literally"):
        for q in ("100%", "a_b", "%", "_", "it's", "\\"):
            search(f"{q}", q, AGENT, org, 1, "&limit=100", 100)

    with t.group("refusals"):
        for what, query in (("no text", ""), ("a blank text", "?q=%20%20"), ("a text of 101 characters", "?q=" + "x" * 101), ("limit 0", "?q=x&limit=0"), ("limit 101", "?q=x&limit=101"), ("a limit that is text", "?q=x&limit=many")):
            app.invalid(t, what, get(t, f"/tickets/search{query}", AGENT))
        app.refuses_callers(t, "GET", "/tickets/search?q=x", forbidden=())

    app.spec(t)
