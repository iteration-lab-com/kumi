import invoice_common as app
from invoice_common import ME, OTHER


def checks(t):
    with t.group("create, list, and run recurring template"):
        rc = t.post("/recurring", ME, {"customer_id": 2, "description": "  Monthly hosting  ", "quantity": 2, "unit_price": 15000, "interval_days": 30})
        tid = rc.get("id")
        first_next = rc.get("next_run_ms")
        t.check(
            "creates recurring template",
            rc.status == 200 and isinstance(tid, int) and isinstance(first_next, int) and rc.get("description") == "Monthly hosting",
            f"got {rc!r}",
        )
        rl = t.get("/recurring", ME)
        tmpls = rl.get("templates") or []
        t.eq("lists caller's templates", (rl.status, len(tmpls), tmpls[0]["id"], tmpls[0]["interval_days"]), (200, 1, tid, 30))
        t.eq("other user sees empty list", t.get("/recurring", OTHER).get("templates"), [])

        rr = t.post(f"/recurring/{tid}/run", ME)
        inv_id = rr.get("invoice_id")
        t.check(
            "run creates draft invoice and advances next_run_ms",
            rr.status == 200
            and isinstance(inv_id, int)
            and rr.get("total") == 30000
            and rr.get("next_run_ms") == first_next + 30 * 86_400_000,
            f"got {rr!r}",
        )
        inv = t.get(f"/invoices/{inv_id}", ME)
        t.eq("materialized invoice is draft with 1 line", (inv.status, inv.get("invoice", "status"), inv.get("invoice", "total"), len(inv.get("lines"))), (200, "draft", 30000, 1))
        t.eq("invariant holds", t.value("SELECT COUNT(*) FROM invoices WHERE total != (SELECT COALESCE(SUM(quantity * unit_price), 0) FROM lines WHERE invoice_id = invoices.id)"), 0)

    with t.group("refusals"):
        t.status("other user's customer is 404 customer_not_found", t.post("/recurring", ME, {"customer_id": 11, "description": "X", "quantity": 1, "unit_price": 100, "interval_days": 7}), 404, "customer_not_found")
        t.status("other user's template run is 404", t.post(f"/recurring/{tid}/run", OTHER), 404, "not_found")
        t.status("signed out POST is 401", t.post("/recurring", None, {"customer_id": 2, "description": "X", "quantity": 1, "unit_price": 100, "interval_days": 7}), 401, "unauthorized")
        t.status("signed out GET is 401", t.get("/recurring", None), 401, "unauthorized")
        t.eq("interval_days 0 is 422", t.post("/recurring", ME, {"customer_id": 2, "description": "X", "quantity": 1, "unit_price": 100, "interval_days": 0}).status, 422)
        t.eq("interval_days 400 is 422", t.post("/recurring", ME, {"customer_id": 2, "description": "X", "quantity": 1, "unit_price": 100, "interval_days": 400}).status, 422)

    app.spec(t)
