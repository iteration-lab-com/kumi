import invoice_common as app
from invoice_common import ME, OTHER


def checks(t):
    with t.group("clone invoice"):
        orig = t.get("/invoices/2", ME)  # paid invoice
        orig_lines = orig.get("lines")
        r = t.post("/invoices/2/clone", ME)
        new_id = r.get("id")
        t.check(
            "clones paid invoice into new draft with exact total and count",
            r.status == 200
            and isinstance(new_id, int)
            and new_id != 2
            and (r.get("status"), r.get("total"), r.get("lines_copied")) == ("draft", orig.get("invoice", "total"), len(orig_lines)),
            f"got {r!r}",
        )
        cloned = t.get(f"/invoices/{new_id}", ME)
        t.eq("cloned invoice customer matches", cloned.get("invoice", "customer_name"), orig.get("invoice", "customer_name"))
        t.eq(
            "cloned lines match in exact order",
            [(l["description"], l["quantity"], l["unit_price"]) for l in cloned.get("lines")],
            [(l["description"], l["quantity"], l["unit_price"]) for l in orig_lines],
        )
        t.eq("invariant holds", t.value("SELECT COUNT(*) FROM invoices WHERE total != (SELECT COALESCE(SUM(quantity * unit_price), 0) FROM lines WHERE invoice_id = invoices.id)"), 0)

    with t.group("refusals"):
        t.status("other user's invoice is 404", t.post("/invoices/101/clone", ME), 404, "not_found")
        t.status("missing invoice is 404", t.post("/invoices/999999/clone", ME), 404, "not_found")
        t.status("signed out is 401", t.post("/invoices/2/clone", None), 401, "unauthorized")

    app.spec(t)
