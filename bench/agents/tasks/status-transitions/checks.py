import invoice_common as app
from invoice_common import ME, OTHER


def status_of(t, invoice_id):
    return t.value("SELECT status FROM invoices WHERE id = ?", (invoice_id,))


def checks(t):
    with t.group("send invoice"):
        # Invoice 12 is draft (12 % 3 == 0) with lines.
        r = t.post("/invoices/12/send", ME)
        t.eq("sends draft invoice with lines", (r.status, r.json), (200, {"id": 12, "status": "sent"}))
        t.eq("status updated in db", status_of(t, 12), "sent")
        t.status("sending already sent invoice is 409 invalid_status", t.post("/invoices/12/send", ME), 409, "invalid_status")
        t.status("sending paid invoice is 409 invalid_status", t.post("/invoices/2/send", ME), 409, "invalid_status")
        t.status("other user's invoice is 404", t.post("/invoices/102/send", ME), 404, "not_found")
        t.status("signed out is 401", t.post("/invoices/15/send", None), 401, "unauthorized")

    with t.group("void invoice"):
        # Invoice 15 is draft, invoice 13 is sent (13 % 3 == 1), invoice 14 is paid (14 % 3 == 2).
        r1 = t.post("/invoices/15/void", ME)
        t.eq("voids draft invoice", (r1.status, r1.json), (200, {"id": 15, "status": "void"}))
        t.status("voiding already void invoice is 409", t.post("/invoices/15/void", ME), 409, "invalid_status")
        r2 = t.post("/invoices/13/void", ME)
        t.eq("voids sent invoice", (r2.status, r2.json), (200, {"id": 13, "status": "void"}))
        t.status("voiding paid invoice is 409", t.post("/invoices/14/void", ME), 409, "invalid_status")
        t.status("sending void invoice is 409", t.post("/invoices/15/send", ME), 409, "invalid_status")
        t.status("other user's invoice void is 404", t.post("/invoices/103/void", ME), 404, "not_found")
        t.status("signed out void is 401", t.post("/invoices/16/void", None), 401, "unauthorized")

    with t.group("concurrent send vs send"):
        # Invoice 18 is draft (18 % 3 == 0). Exactly one of 20 concurrent sends succeeds.
        res = t.together([lambda: t.post("/invoices/18/send", ME, timeout=60)] * 20)
        ok = [r for r in res if not isinstance(r, Exception) and r.status == 200]
        c409 = [r for r in res if not isinstance(r, Exception) and r.status == 409]
        t.eq("exactly 1 send wins under concurrency", len(ok), 1)
        t.eq("all other 19 return 409", len(c409), 19)
        t.eq("final status is sent", status_of(t, 18), "sent")

    app.spec(t)
