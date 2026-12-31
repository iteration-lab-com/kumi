import invoice_common as app
from invoice_common import ME, OTHER


def checks(t):
    with t.group("edit line on draft invoice"):
        # Invoice 12 is draft (12 % 3 == 0).
        before = t.get("/invoices/12", ME)
        lines = before.get("lines")
        line = lines[0]
        other_sum = sum(l["amount"] for l in lines[1:])

        r = t.patch(f"/invoices/12/lines/{line['id']}", ME, {"description": "  Revised work  ", "quantity": 4})
        want_amount = 4 * line["unit_price"]
        want_total = other_sum + want_amount
        t.eq(
            "partial update updates description and quantity only",
            (r.status, r.json),
            (200, {"id": 12, "line_id": line["id"], "description": "Revised work", "quantity": 4, "unit_price": line["unit_price"], "amount": want_amount, "total": want_total}),
        )
        r2 = t.patch(f"/invoices/12/lines/{line['id']}", ME, {"unit_price": 2500})
        t.eq("second partial update changes unit_price only", (r2.status, r2.get("description"), r2.get("quantity"), r2.get("unit_price"), r2.get("amount"), r2.get("total")), (200, "Revised work", 4, 2500, 10000, other_sum + 10000))
        t.eq("db total matches sum of lines", t.value("SELECT COUNT(*) FROM invoices WHERE total != (SELECT COALESCE(SUM(quantity * unit_price), 0) FROM lines WHERE invoice_id = invoices.id)"), 0)

    with t.group("refusals"):
        sent_line = t.get("/invoices/1", ME).get("lines")[0]["id"]
        t.status("sent invoice returns 409 not_draft", t.patch(f"/invoices/1/lines/{sent_line}", ME, {"quantity": 2}), 409, "not_draft")
        t.status("line from another invoice returns 404", t.patch(f"/invoices/12/lines/{sent_line}", ME, {"quantity": 2}), 404, "not_found")
        t.status("other user's invoice returns 404", t.patch("/invoices/102/lines/1", ME, {"quantity": 2}), 404, "not_found")
        t.status("signed out returns 401", t.patch(f"/invoices/12/lines/{line['id']}", None, {"quantity": 2}), 401, "unauthorized")
        t.eq("zero quantity is 422", t.patch(f"/invoices/12/lines/{line['id']}", ME, {"quantity": 0}).status, 422)
        t.eq("blank description is 422", t.patch(f"/invoices/12/lines/{line['id']}", ME, {"description": "   "}).status, 422)
        t.eq("negative price is 422", t.patch(f"/invoices/12/lines/{line['id']}", ME, {"unit_price": -1}).status, 422)

    app.spec(t)
