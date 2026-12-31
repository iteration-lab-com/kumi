import invoice_common as app
from invoice_common import ME, OTHER


def expected_summary(t, owner):
    out = {}
    for st in ("draft", "sent", "paid"):
        row = t.rows("SELECT COUNT(*), COALESCE(SUM(total), 0) FROM invoices WHERE owner_id = ? AND status = ?", (owner, st))[0]
        out[f"{st}_count"] = row[0]
        out[f"{st}_total"] = row[1]
    return out


def checks(t):
    with t.group("summary before changes"):
        want_me = expected_summary(t, ME)
        r = t.get("/invoices/summary", ME)
        t.eq("ME summary JSON matches DB", (r.status, r.json), (200, want_me))
        want_other = expected_summary(t, OTHER)
        ro = t.get("/invoices/summary", OTHER)
        t.eq("OTHER summary JSON is isolated to OTHER", (ro.status, ro.json), (200, want_other))
        rh = t.get("/invoices/summary", ME, accept="text/html")
        page = rh.body.decode("utf-8", "replace")
        t.eq("summary HTML status and type", (rh.status, rh.type), (200, "text/html"))
        t.check("summary HTML shows counts", str(want_me["draft_count"]) in page and str(want_me["sent_count"]) in page and str(want_me["paid_count"]) in page, page[:400])
        t.status("summary signed out is 401", t.get("/invoices/summary", None), 401, "unauthorized")

    with t.group("bulk send atomicity refusals"):
        # 12, 15, 18 are drafts owned by ME (leaving 3, 6, 9 untouched for app.spec); 1 is sent; 102 is OTHER; 99002 is empty draft.
        t.status("mixed with non-draft fails 409", t.post("/invoices/bulk-send", ME, {"ids": [12, 1, 15]}), 409, "not_draft")
        t.eq("rollback: 12 and 15 are still draft", t.rows("SELECT id, status FROM invoices WHERE id IN (12, 15) ORDER BY id"), [(12, "draft"), (15, "draft")])

        t.status("mixed with other user's invoice fails 404", t.post("/invoices/bulk-send", ME, {"ids": [12, 102]}), 404, "not_found")
        t.eq("rollback: 12 is still draft", t.value("SELECT status FROM invoices WHERE id = 12"), "draft")

        t.status("mixed with missing invoice fails 404", t.post("/invoices/bulk-send", ME, {"ids": [12, 999999]}), 404, "not_found")
        t.eq("rollback: 12 is still draft after missing id", t.value("SELECT status FROM invoices WHERE id = 12"), "draft")

        t.status("mixed with empty invoice fails 409", t.post("/invoices/bulk-send", ME, {"ids": [12, 99002]}), 409, "empty_invoice")
        t.eq("rollback: 12 and 99002 are still draft", t.rows("SELECT id, status FROM invoices WHERE id IN (12, 99002) ORDER BY id"), [(12, "draft"), (99002, "draft")])

        for label, body in (
            ("empty ids", {"ids": []}),
            ("duplicate ids", {"ids": [12, 12]}),
            ("zero id", {"ids": [0]}),
            ("negative id", {"ids": [-12]}),
            ("more than 50 ids", {"ids": list(range(1, 52))}),
            ("non-int id", {"ids": ["12"]}),
            ("missing ids", {}),
        ):
            t.eq(f"{label} returns 422", t.post("/invoices/bulk-send", ME, body).status, 422)
        t.status("signed out POST is 401", t.post("/invoices/bulk-send", None, {"ids": [12]}), 401, "unauthorized")

    with t.group("bulk send succeeds and updates summary"):
        r = t.post("/invoices/bulk-send", ME, {"ids": [18, 12, 15]})
        t.eq("bulk send returns sorted sent ids and count", (r.status, r.json), (200, {"sent": [12, 15, 18], "count": 3}))
        t.eq("all three are now sent in DB", t.rows("SELECT id, status FROM invoices WHERE id IN (12, 15, 18) ORDER BY id"), [(12, "sent"), (15, "sent"), (18, "sent")])
        t.status("sending same batch again returns 409 not_draft", t.post("/invoices/bulk-send", ME, {"ids": [12, 15, 18]}), 409, "not_draft")

        want_after = expected_summary(t, ME)
        ra = t.get("/invoices/summary", ME)
        t.eq("summary reflects bulk send", (ra.status, ra.json), (200, want_after))

    app.spec(t)
