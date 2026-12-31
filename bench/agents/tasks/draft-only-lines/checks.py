import invoice_common as app
from invoice_common import ME, OTHER

GOOD = {"description": "Late addition", "quantity": 1, "unit_price": 100}
# Invoice n has status ("draft", "sent", "paid")[n % 3]: 1 is sent, 2 is paid, 3 is a draft.


def checks(t):
    with t.group("not a draft"):
        count = t.value("SELECT COUNT(*) FROM lines")
        totals = t.rows("SELECT id, total FROM invoices WHERE id IN (1, 2, 103, 104) ORDER BY id")
        t.status("a sent invoice refuses a line", t.post("/invoices/1/lines", ME, GOOD), 409, "not_a_draft")
        t.status("a paid invoice refuses a line", t.post("/invoices/2/lines", ME, GOOD), 409, "not_a_draft")
        t.status("another user's sent invoice is not found", t.post("/invoices/103/lines", ME, GOOD), 404, "not_found")
        t.status("another user's paid invoice is not found", t.post("/invoices/104/lines", ME, GOOD), 404, "not_found")
        t.status("signed out, on a sent invoice", t.post("/invoices/1/lines", None, GOOD), 401, "unauthorized")
        t.eq("none of them stored a line", t.value("SELECT COUNT(*) FROM lines"), count)
        t.eq("no total changed", t.rows("SELECT id, total FROM invoices WHERE id IN (1, 2, 103, 104) ORDER BY id"), totals)
        t.status("its owner is refused the same way", t.post("/invoices/103/lines", OTHER, GOOD), 409, "not_a_draft")

    with t.group("a draft"):
        r = t.post("/invoices/105/lines", OTHER, GOOD)
        t.eq("takes a line as before", (r.status, r.get("id"), isinstance(r.get("line_id"), int)), (200, 105, True))

    app.spec(t)  # adds its lines to the drafts 3, 6 and 9
