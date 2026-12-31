import invoice_common as app
from invoice_common import ME, OTHER


def checks(t):
    with t.group("merge customer"):
        # User 1 owns customers 1..10. Merge customer 10 into customer 9 (leaves customer 1 TRICKY untouched for app.spec!).
        src_count = t.value("SELECT COUNT(*) FROM invoices WHERE customer_id = 10")
        tgt_count = t.value("SELECT COUNT(*) FROM invoices WHERE customer_id = 9")
        r = t.post("/customers/10/merge", ME, {"target_id": 9})
        t.eq("merges customer 10 into 9", (r.status, r.json), (200, {"source_id": 10, "target_id": 9, "invoices_moved": src_count}))
        t.eq("source customer deleted", t.value("SELECT COUNT(*) FROM customers WHERE id = 10"), 0)
        t.eq("all invoices moved to target", t.value("SELECT COUNT(*) FROM invoices WHERE customer_id = 9"), tgt_count + src_count)
        t.status("merging deleted source again is 404", t.post("/customers/10/merge", ME, {"target_id": 9}), 404, "not_found")

    with t.group("refusals"):
        t.eq("self merge is 422", t.post("/customers/9/merge", ME, {"target_id": 9}).status, 422)
        t.status("other user's target is 404", t.post("/customers/8/merge", ME, {"target_id": 11}), 404, "not_found")
        t.status("other user's source is 404", t.post("/customers/11/merge", ME, {"target_id": 8}), 404, "not_found")
        t.status("signed out is 401", t.post("/customers/8/merge", None, {"target_id": 9}), 401, "unauthorized")
        t.eq("customer 8 untouched after refusals", t.value("SELECT COUNT(*) FROM customers WHERE id = 8"), 1)

    with t.group("concurrent merge"):
        # Merge customer 7 into customer 6 concurrently 15 times: exactly 1 succeeds (200), rest get 404.
        res = t.together([lambda: t.post("/customers/7/merge", ME, {"target_id": 6}, timeout=60)] * 15)
        ok = [x for x in res if not isinstance(x, Exception) and x.status == 200]
        nf = [x for x in res if not isinstance(x, Exception) and x.status == 404]
        t.eq("exactly 1 concurrent merge succeeds", len(ok), 1)
        t.eq("remaining 14 return 404", len(nf), 14)
        t.eq("customer 7 deleted", t.value("SELECT COUNT(*) FROM customers WHERE id = 7"), 0)

    app.spec(t)
