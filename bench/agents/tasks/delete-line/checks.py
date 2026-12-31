import invoice_common as app
from invoice_common import ME, OTHER

# Invoice n has the lines 3n-2, 3n-1 and 3n. User 1 owns invoices 1..100, user 2 owns 101..200.


def lines_of(t, invoice):
    return t.rows("SELECT id, quantity * unit_price FROM lines WHERE invoice_id = ? ORDER BY id", (invoice,))


def checks(t):
    with t.group("delete"):
        before = lines_of(t, 3)
        r = t.delete("/invoices/3/lines/8", ME)
        total = sum(amount for line, amount in before if line != 8)
        t.eq("answers 200 with the invoice and its new total", (r.status, r.json), (200, {"id": 3, "total": total}))
        t.eq("the line is gone and the others are not", [line for line, _ in lines_of(t, 3)], [7, 9])
        t.eq("the stored total is the sum of the lines left", t.value("SELECT total FROM invoices WHERE id = 3"), total)
        got = t.get("/invoices/3", ME)
        t.eq("the invoice shows it", (got.get("invoice", "total"), [l["id"] for l in got.get("lines", default=[])]), (total, [7, 9]))
        t.status("deleting it again is not found", t.delete("/invoices/3/lines/8", ME), 404, "not_found")
        own = t.delete("/invoices/101/lines/301", OTHER)
        t.eq("another user can delete a line of theirs", own.status, 200)

    with t.group("the last line"):
        for line in (34, 35, 36):
            r = t.delete(f"/invoices/12/lines/{line}", ME)
        t.eq("an invoice left without lines has a total of 0", (r.status, r.json), (200, {"id": 12, "total": 0}))
        t.eq("the stored total is 0", t.value("SELECT total FROM invoices WHERE id = 12"), 0)
        t.eq("the invoice can still be fetched", (t.get("/invoices/12", ME).get("lines")), [])

    with t.group("refusals"):
        count = t.value("SELECT COUNT(*) FROM lines")
        totals = t.rows("SELECT id, total FROM invoices WHERE id IN (6, 15, 102) ORDER BY id")
        t.status("a line of another of the caller's invoices", t.delete("/invoices/15/lines/16", ME), 404, "not_found")
        t.status("a line of another user's invoice, through an invoice of the caller", t.delete("/invoices/15/lines/304", ME), 404, "not_found")
        t.status("another user's invoice and its line", t.delete("/invoices/102/lines/304", ME), 404, "not_found")
        t.status("a line that does not exist", t.delete("/invoices/15/lines/999999", ME), 404, "not_found")
        t.status("an invoice that does not exist", t.delete("/invoices/999999/lines/16", ME), 404, "not_found")
        t.status("signed out", t.delete("/invoices/15/lines/43"), 401, "unauthorized")
        t.eq("none of them removed a line", t.value("SELECT COUNT(*) FROM lines"), count)
        t.eq("the lines they named are still there", t.value("SELECT COUNT(*) FROM lines WHERE id IN (16, 304, 43)"), 3)
        t.eq("no total changed", t.rows("SELECT id, total FROM invoices WHERE id IN (6, 15, 102) ORDER BY id"), totals)

    app.spec(t)
