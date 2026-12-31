import time

import invoice_common as app
from invoice_common import ME, OTHER, TRICKY


def checks(t):
    with t.group("create"):
        count = t.value("SELECT COUNT(*) FROM invoices")
        before = int(time.time() * 1000)
        r = t.post("/invoices", ME, {"customer_id": 1})
        after = int(time.time() * 1000)
        new = r.get("id")
        t.check("answers 200 with the new invoice", r.status == 200 and isinstance(new, int) and r.get("status") == "draft" and r.get("total") == 0, f"got {r!r}")
        created = r.get("created_ms")
        t.check("created_ms is the time of the call, in milliseconds", isinstance(created, int) and before - 5000 <= created <= after + 5000, f"got {created!r}, the call was made at {before}")
        t.eq("one invoice was stored", t.value("SELECT COUNT(*) FROM invoices"), count + 1)
        t.eq("it belongs to the caller and the customer", t.rows("SELECT owner_id, customer_id, status, total FROM invoices WHERE id = ?", (new,)), [(ME, 1, "draft", 0)])
        got = t.get(f"/invoices/{new}", ME)
        t.eq("it can be fetched", (got.status, got.get("invoice", "customer_name"), got.get("lines")), (200, TRICKY, []))
        t.eq("it is at the top of the caller's list", t.get("/invoices?limit=1", ME).get("invoices", 0, "id"), new)
        t.eq("it is not in another user's list", new in [i["id"] for i in t.get("/invoices?limit=100", OTHER).get("invoices", default=[])], False)
        t.status("another user cannot fetch it", t.get(f"/invoices/{new}", OTHER), 404, "not_found")
        added = t.post(f"/invoices/{new}/lines", ME, {"description": "First", "quantity": 2, "unit_price": 250})
        t.eq("a line can be added to it", (added.status, added.get("total")), (200, 500))
        second = t.post("/invoices", OTHER, {"customer_id": 11})
        t.check("another user can create one for a customer of theirs", second.status == 200 and isinstance(second.get("id"), int) and second.get("id") != new, f"got {second!r}")

    with t.group("refusals"):
        count = t.value("SELECT COUNT(*) FROM invoices")
        t.status("a customer of another user is not found", t.post("/invoices", ME, {"customer_id": 11}), 404, "not_found")
        t.status("a customer that does not exist is not found", t.post("/invoices", ME, {"customer_id": 999999}), 404, "not_found")
        t.eq("a body without customer_id is rejected", t.post("/invoices", ME, {}).status, 422)
        t.eq("a customer_id that is not a number is rejected", t.post("/invoices", ME, {"customer_id": "abc"}).status, 422)
        t.status("signed out", t.post("/invoices", None, {"customer_id": 1}), 401, "unauthorized")
        t.eq("none of them stored an invoice", t.value("SELECT COUNT(*) FROM invoices"), count)

    app.spec(t)
