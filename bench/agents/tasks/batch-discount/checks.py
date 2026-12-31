import invoice_common as app
from invoice_common import ME, OTHER


def checks(t):
    with t.group("apply discount"):
        before = t.get("/invoices/12", ME)
        prev_total = before.get("invoice", "total")
        want_total = sum(l["quantity"] * ((l["unit_price"] * 80) // 100) for l in before.get("lines"))
        r = t.post("/invoices/12/discount", ME, {"percent": 20})
        t.eq("applies 20% discount to lines and updates total", (r.status, r.json), (200, {"id": 12, "percent": 20, "previous_total": prev_total, "total": want_total}))
        t.eq("invariant holds after discount", t.value("SELECT COUNT(*) FROM invoices WHERE total != (SELECT COALESCE(SUM(quantity * unit_price), 0) FROM lines WHERE invoice_id = invoices.id)"), 0)
        t.status("second discount is 409 already_discounted", t.post("/invoices/12/discount", ME, {"percent": 10}), 409, "already_discounted")

    with t.group("refusals"):
        t.status("sent invoice is 409 not_draft", t.post("/invoices/1/discount", ME, {"percent": 10}), 409, "not_draft")
        t.status("other user's invoice is 404", t.post("/invoices/102/discount", ME, {"percent": 10}), 404, "not_found")
        t.status("signed out is 401", t.post("/invoices/15/discount", None, {"percent": 10}), 401, "unauthorized")
        for bad in (0, -5, 51, 100):
            t.eq(f"percent={bad} is 422", t.post("/invoices/15/discount", ME, {"percent": bad}).status, 422)

    app.spec(t)
