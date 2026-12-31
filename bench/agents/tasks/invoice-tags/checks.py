import invoice_common as app
from invoice_common import ME, OTHER


def checks(t):
    with t.group("set and replace tags"):
        r = t.put("/invoices/1/tags", ME, {"tags": ["Urgent", "  q4 ", "urgent", "vip"]})
        t.eq("normalizes, deduplicates, and sorts tags", (r.status, r.json), (200, {"id": 1, "tags": ["q4", "urgent", "vip"]}))
        r2 = t.put("/invoices/2/tags", ME, {"tags": ["URGENT"]})
        t.eq("tags second invoice", (r2.status, r2.json), (200, {"id": 2, "tags": ["urgent"]}))
        # Tag other user's invoice with same tag to verify isolation
        ro = t.put("/invoices/101/tags", OTHER, {"tags": ["urgent"]})
        t.eq("other user tags own invoice", (ro.status, ro.json), (200, {"id": 101, "tags": ["urgent"]}))

        # Filter GET /invoices?tag=...
        rf = t.get("/invoices?tag=Urgent", ME)
        ids = [i["id"] for i in (rf.get("invoices") or [])]
        t.eq("GET /invoices?tag=Urgent returns only ME's tagged invoices newest first", (rf.status, ids), (200, [2, 1]))
        rf2 = t.get("/invoices?tag=vip", ME)
        t.eq("GET /invoices?tag=vip returns invoice 1", (rf2.status, [i["id"] for i in (rf2.get("invoices") or [])]), (200, [1]))

        # Replace tags on invoice 1 (clears urgent/vip)
        r3 = t.put("/invoices/1/tags", ME, {"tags": []})
        t.eq("empty tags clears all", (r3.status, r3.json), (200, {"id": 1, "tags": []}))
        t.eq("invoice 1 no longer matches urgent", [i["id"] for i in (t.get("/invoices?tag=urgent", ME).get("invoices") or [])], [2])

    with t.group("refusals"):
        t.status("other user's invoice is 404", t.put("/invoices/101/tags", ME, {"tags": ["x"]}), 404, "not_found")
        t.status("missing invoice is 404", t.put("/invoices/999999/tags", ME, {"tags": ["x"]}), 404, "not_found")
        t.status("signed out is 401", t.put("/invoices/1/tags", None, {"tags": ["x"]}), 401, "unauthorized")
        t.eq("more than 10 tags is 422", t.put("/invoices/1/tags", ME, {"tags": [f"t{i}" for i in range(11)]}).status, 422)
        t.eq("blank tag is 422", t.put("/invoices/1/tags", ME, {"tags": ["   "]}).status, 422)
        t.eq("tag over 30 chars is 422", t.put("/invoices/1/tags", ME, {"tags": ["a" * 31]}).status, 422)

    app.spec(t)
