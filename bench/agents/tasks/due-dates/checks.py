import datetime
import html

import invoice_common as app
from invoice_common import ME, OTHER

THIRTY_DAYS = 30 * 24 * 3600 * 1000


def day(ms):
    return datetime.datetime.fromtimestamp(ms / 1000, datetime.timezone.utc).strftime("%Y-%m-%d")


def checks(t):
    con = t.db()
    created = dict(con.execute("SELECT id, created_ms FROM invoices"))
    changed = {}

    def with_due(body_of):
        def expected(con, *args):
            body = body_of(con, *args)
            for invoice in [body["invoice"]] if "invoice" in body else body["invoices"]:
                invoice["due_ms"] = changed.get(invoice["id"], invoice["created_ms"] + THIRTY_DAYS)
            return body
        return expected

    with t.group("existing invoices"):
        t.eq("every row is still there", [con.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0] for table in ("users", "customers", "invoices", "lines")], [100, 1000, 10000, 30000])
        for actor, invoice in ((ME, 1), (ME, 64), (OTHER, 101), (OTHER, 200), (57, 5601)):
            r = t.get(f"/invoices/{invoice}", actor)
            t.eq(f"invoice {invoice} is due 30 days after it was created", (r.status, r.get("invoice", "due_ms")), (200, created[invoice] + THIRTY_DAYS))
        r = t.get("/invoices?limit=100", ME)
        dues = {i.get("id"): i.get("due_ms") for i in r.get("invoices", default=[])}
        t.eq("the list has due_ms for each of its invoices", dues, {i: created[i] + THIRTY_DAYS for i in range(1, 101)})
        page = html.unescape(t.get("/invoices/1", ME, accept="text/html").text)
        t.check("the page shows the due date", f"Due {day(created[1] + THIRTY_DAYS)}" in page, f"`Due {day(created[1] + THIRTY_DAYS)}` is not on the page")

    with t.group("changing it"):
        new = created[2] + 45 * 24 * 3600 * 1000 + 123
        r = t.put("/invoices/2/due", ME, {"due_ms": new})
        t.eq("answers 200 with the invoice and the new value", (r.status, r.json), (200, {"id": 2, "due_ms": new}))
        if r.status == 200:
            changed[2] = new
        t.eq("the invoice has it", t.get("/invoices/2", ME).get("invoice", "due_ms"), new)
        t.eq("the list has it", {i.get("id"): i.get("due_ms") for i in t.get("/invoices?limit=100", ME).get("invoices", default=[])}.get(2), new)
        page = html.unescape(t.get("/invoices/2", ME, accept="text/html").text)
        t.check("the page shows the new date", f"Due {day(new)}" in page, f"`Due {day(new)}` is not on the page")
        r = t.put("/invoices/4/due", ME, {"due_ms": created[4]})
        t.eq("the day it was created is allowed", (r.status, r.get("due_ms")), (200, created[4]))
        if r.status == 200:
            changed[4] = created[4]
        t.eq("earlier than created_ms is rejected", t.put("/invoices/5/due", ME, {"due_ms": created[5] - 1}).status, 422)
        t.eq("a body without due_ms is rejected", t.put("/invoices/5/due", ME, {}).status, 422)
        t.eq("a due_ms that is not a number is rejected", t.put("/invoices/5/due", ME, {"due_ms": "tomorrow"}).status, 422)
        t.status("another user's invoice is not found", t.put("/invoices/101/due", ME, {"due_ms": new}), 404, "not_found")
        t.status("an invoice that does not exist is not found", t.put("/invoices/999999/due", ME, {"due_ms": new}), 404, "not_found")
        t.status("signed out", t.put("/invoices/5/due", None, {"due_ms": new}), 401, "unauthorized")
        t.eq("the refused requests changed nothing", (t.get("/invoices/5", ME).get("invoice", "due_ms"), t.get("/invoices/101", OTHER).get("invoice", "due_ms")), (created[5] + THIRTY_DAYS, created[101] + THIRTY_DAYS))
    con.close()

    app.spec(t, skip=("invoice_json", "invoice_list"))
    app.invoice_json(t, expected=with_due(app.expected_invoice), exact=False)
    app.invoice_list(t, expected=with_due(app.expected_list), exact=False)
