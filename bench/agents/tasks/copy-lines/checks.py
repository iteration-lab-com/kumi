import invoice_common as app
from invoice_common import ME, OTHER


def lines_of(t, invoice):
    return t.rows("SELECT description, quantity, unit_price FROM lines WHERE invoice_id = ? ORDER BY id", (invoice,))


def state(t, invoices):
    marks = ",".join(str(i) for i in invoices)
    return t.rows(f"SELECT id, total, (SELECT COUNT(*) FROM lines WHERE invoice_id = invoices.id) FROM invoices WHERE id IN ({marks}) ORDER BY id")


def checks(t):
    with t.group("copy"):
        target, source = lines_of(t, 15), lines_of(t, 18)
        total = sum(q * p for _, q, p in target + source)
        r = t.post("/invoices/15/lines/copy", ME, {"from": 18})
        t.eq("answers 200 with the invoice, the number copied and the new total", (r.status, r.json), (200, {"id": 15, "copied": 3, "total": total}))
        t.eq("the lines are appended in the same order", lines_of(t, 15), target + source)
        t.eq("the stored total is the sum of the lines", t.value("SELECT total FROM invoices WHERE id = 15"), total)
        t.eq("the invoice copied from is unchanged", lines_of(t, 18), source)
        got = t.get("/invoices/15", ME)
        t.eq("the invoice shows six lines and the total", (len(got.get("lines", default=[])), got.get("invoice", "total")), (6, total))
        r = t.post("/invoices/15/lines/copy", ME, {"from": 10001})
        t.eq("an invoice without lines copies 0", (r.status, r.json), (200, {"id": 15, "copied": 0, "total": total}))
        r = t.post("/invoices/10001/lines/copy", ME, {"from": 21})
        t.eq("into an invoice without lines", (r.status, r.get("copied"), lines_of(t, 10001)), (200, 3, lines_of(t, 21)))
        r = t.post("/invoices/105/lines/copy", OTHER, {"from": 108})
        t.eq("another user copies between invoices of theirs", (r.status, r.get("copied")), (200, 3))

    with t.group("other users' invoices"):
        before = state(t, (24, 27, 111, 114))
        t.status("copying from another user's invoice is not found", t.post("/invoices/24/lines/copy", ME, {"from": 111}), 404, "not_found")
        t.eq("and none of their lines arrived in the caller's invoice", len(lines_of(t, 24)), 3)
        t.status("copying into another user's invoice is not found", t.post("/invoices/114/lines/copy", ME, {"from": 27}), 404, "not_found")
        t.status("both invoices of another user", t.post("/invoices/114/lines/copy", ME, {"from": 111}), 404, "not_found")
        t.eq("nothing changed", state(t, (24, 27, 111, 114)), before)

    with t.group("refusals"):
        before = state(t, (30, 33))
        t.status("an invoice to copy from that does not exist", t.post("/invoices/30/lines/copy", ME, {"from": 999999}), 404, "not_found")
        t.status("an invoice to copy into that does not exist", t.post("/invoices/999999/lines/copy", ME, {"from": 30}), 404, "not_found")
        t.eq("copying an invoice into itself is rejected", t.post("/invoices/30/lines/copy", ME, {"from": 30}).status, 422)
        t.eq("a body without from is rejected", t.post("/invoices/30/lines/copy", ME, {}).status, 422)
        t.eq("a from that is not a number is rejected", t.post("/invoices/30/lines/copy", ME, {"from": "abc"}).status, 422)
        t.status("signed out", t.post("/invoices/30/lines/copy", None, {"from": 33}), 401, "unauthorized")
        t.eq("nothing changed", state(t, (30, 33)), before)

    app.spec(t)
