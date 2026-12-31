import invoice_common as app
from invoice_common import ME, OTHER


def checks(t):
    with t.group("split draft invoice"):
        # Ensure draft invoice 15 has at least 3 lines
        t.post("/invoices/15/lines", ME, {"description": "Split A", "quantity": 1, "unit_price": 1100})
        t.post("/invoices/15/lines", ME, {"description": "Split B", "quantity": 2, "unit_price": 700})
        before = t.get("/invoices/15", ME)
        lines = before.get("lines")
        move = lines[-2:]
        keep = lines[:-2]
        want_new = sum(l["amount"] for l in move)
        want_src = sum(l["amount"] for l in keep)

        r = t.post("/invoices/15/split", ME, {"line_ids": [move[0]["id"], move[1]["id"], move[0]["id"]]})
        new_id = r.get("new_id")
        t.check(
            "splits lines into new draft with exact totals",
            r.status == 200
            and isinstance(new_id, int)
            and new_id != 15
            and (r.get("source_id"), r.get("source_total"), r.get("new_total"), r.get("moved_count")) == (15, want_src, want_new, 2),
            f"got {r!r}",
        )
        t.eq("new invoice is draft with 2 lines", (t.get(f"/invoices/{new_id}", ME).get("invoice", "status"), len(t.get(f"/invoices/{new_id}", ME).get("lines"))), ("draft", 2))
        t.eq("invariant holds on all invoices", t.value("SELECT COUNT(*) FROM invoices WHERE total != (SELECT COALESCE(SUM(quantity * unit_price), 0) FROM lines WHERE invoice_id = invoices.id)"), 0)

        # Splitting all remaining lines off new_id -> 409 cannot_empty_source
        rem_ids = [l["id"] for l in t.get(f"/invoices/{new_id}", ME).get("lines")]
        t.status("splitting all lines is 409 cannot_empty_source", t.post(f"/invoices/{new_id}/split", ME, {"line_ids": rem_ids}), 409, "cannot_empty_source")

    with t.group("refusals"):
        sent_line = t.get("/invoices/1", ME).get("lines")[0]["id"]
        t.status("sent invoice is 409 not_draft", t.post("/invoices/1/split", ME, {"line_ids": [sent_line]}), 409, "not_draft")
        t.status("foreign line id is 404 line_not_found", t.post("/invoices/15/split", ME, {"line_ids": [sent_line]}), 404, "line_not_found")
        t.status("other user's invoice is 404 not_found", t.post("/invoices/102/split", ME, {"line_ids": [1]}), 404, "not_found")
        t.status("signed out is 401", t.post("/invoices/15/split", None, {"line_ids": [1]}), 401, "unauthorized")
        t.eq("empty line_ids is 422", t.post("/invoices/15/split", ME, {"line_ids": []}).status, 422)

    app.spec(t)
