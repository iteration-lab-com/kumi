import html
import invoice_common as app
from invoice_common import ME, OTHER


def checks(t):
    with t.group("audit events recorded"):
        # Invoice 12 is draft.
        r1 = t.post("/invoices/12/lines", ME, {"description": "  Audit <item>  ", "quantity": 1, "unit_price": 500})
        t.eq("add_line still works", r1.status, 200)
        r2 = t.post("/invoices/12/send", ME)
        t.eq("send marks invoice sent", (r2.status, r2.json), (200, {"id": 12, "status": "sent"}))

        ra = t.get("/invoices/12/audit", ME)
        events = ra.get("events") or []
        t.eq("audit endpoint returns 2 events newest first", (ra.status, ra.get("invoice_id"), [e["action"] for e in events]), (200, 12, ["invoice_sent", "line_added"]))
        t.check("line_added summary contains line description", "Audit <item>" in events[1]["summary"], f"got {events[1]!r}")
        t.eq("actor_id recorded", [e["actor_id"] for e in events], [ME, ME])
        t.check("created_ms is int", all(isinstance(e.get("created_ms"), int) for e in events), repr(events))

        rh = t.get("/invoices/12/audit", ME, accept="text/html")
        t.eq("HTML status and type", (rh.status, rh.type), (200, "text/html"))
        t.check("HTML escapes summary", "<item>" not in rh.text and "Audit <item>" in html.unescape(rh.text), rh.text[:400])

    with t.group("refusals"):
        t.status("sending non-draft is 409 not_draft", t.post("/invoices/12/send", ME), 409, "not_draft")
        t.status("other user's audit is 404", t.get("/invoices/12/audit", OTHER), 404, "not_found")
        t.status("signed out audit is 401", t.get("/invoices/12/audit", None), 401, "unauthorized")

    app.spec(t)
