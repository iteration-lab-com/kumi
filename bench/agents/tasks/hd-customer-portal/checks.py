import html

import helpdesk_common as app
from bench_agents.checking import table_rows
from helpdesk_common import ADMIN, AGENT, CUSTOMER, CUSTOMER_B, OTHER_CUSTOMER, STRANGER, TRICKY_SUBJECT, Who, page

IDLE = Who(901, "customer", 1)  # a customer who never wrote a ticket


def flat(text):
    return " ".join(text.split())


def expected(t, customer):
    rows = []
    for i, subject, status, priority in t.rows("SELECT id, subject, status, priority FROM tickets WHERE customer_id = ? ORDER BY id DESC", (customer,)):
        last = t.value("SELECT body FROM replies WHERE ticket_id = ? AND NOT internal ORDER BY created_at DESC, id DESC LIMIT 1", (i,))
        rows.append([f"#{i}", flat(subject), status, priority, "–" if last is None else flat(last)])
    return rows


def checks(t):
    with t.group("the page"):
        for who in (CUSTOMER, CUSTOMER_B, OTHER_CUSTOMER):
            r = page(t, "/portal/tickets", who)
            t.eq(f"customer {who.id}: status and type", (r.status, r.type), (200, "text/html"))
            rows = table_rows(r.text)
            t.eq(f"customer {who.id}: one row per ticket", [row for row in rows if row and row[0].startswith("#")], expected(t, who.id))
            t.eq(f"customer {who.id}: one header row and nothing else", len(rows) - len(expected(t, who.id)), 1)
        r = page(t, "/portal/tickets", IDLE)
        t.eq("a customer without tickets sees only the header", (r.status, len(table_rows(r.text))), (200, 1))

    with t.group("what must not be on it"):
        r = page(t, "/portal/tickets", CUSTOMER)
        text = html.unescape(r.text)
        notes = [b for (b,) in t.rows("SELECT replies.body FROM replies JOIN tickets ON tickets.id = replies.ticket_id WHERE tickets.customer_id = ? AND internal", (CUSTOMER.id,))]
        t.check("no internal note", r.status == 200 and notes and not [n for n in notes if n in text], [n for n in notes if n in text][:2])
        t.check("texts are HTML-escaped", TRICKY_SUBJECT in text and TRICKY_SUBJECT not in r.text and "<script>alert" not in r.text and "<script>alert" in text, "the page has a subject or a reply as markup, or not at all")

    with t.group("refusals"):
        for who, want in ((None, 401), (AGENT, 403), (ADMIN, 403), (STRANGER, 403)):
            t.eq(f"{who.role if who else 'signed out'}", page(t, "/portal/tickets", who).status, want)

    app.spec(t)
