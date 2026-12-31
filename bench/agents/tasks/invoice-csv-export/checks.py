import csv
import io
import invoice_common as app
from invoice_common import ME, OTHER, TRICKY


def checks(t):
    with t.group("CSV export"):
        r = t.get("/invoices/export.csv", ME, accept="text/csv")
        t.eq("status 200", r.status, 200)
        t.eq("content-type text/csv", r.type, "text/csv")
        cd = r.headers.get("content-disposition", "")
        t.check("content-disposition is attachment", "attachment" in cd.lower() and "invoices.csv" in cd, cd)
        text = r.text.lstrip("\ufeff")
        rows = list(csv.reader(io.StringIO(text)))
        t.eq("header row matches", rows[0], ["id", "customer_name", "status", "total", "created_ms"])
        t.eq("exports all 100 owned invoices", len(rows) - 1, 100)
        ids = [int(row[0]) for row in rows[1:]]
        t.check("ordered newest first", ids == sorted(ids, reverse=True), f"first 5: {ids[:5]}")
        # TRICKY customer name preserved properly in CSV
        tricky_rows = [row for row in rows[1:] if row[1] == TRICKY]
        t.check("quotes in customer name parsed cleanly", len(tricky_rows) > 0, f"sample: {rows[1:4]}")

        # Status filter
        rp = t.get("/invoices/export.csv?status=paid", ME, accept="text/csv")
        p_rows = list(csv.reader(io.StringIO(rp.text.lstrip("\ufeff"))))
        t.check("status=paid filters rows", rp.status == 200 and len(p_rows) > 1 and all(row[2] == "paid" for row in p_rows[1:]), f"count={len(p_rows)}")

        # Owner isolation
        ro = t.get("/invoices/export.csv", OTHER, accept="text/csv")
        o_rows = list(csv.reader(io.StringIO(ro.text.lstrip("\ufeff"))))
        t.check("other user sees own invoices only", all(101 <= int(row[0]) <= 200 for row in o_rows[1:]), f"sample: {o_rows[1:3]}")

    with t.group("refusals"):
        t.status("signed out is 401", t.get("/invoices/export.csv", None, accept="text/csv"), 401, "unauthorized")
        t.eq("invalid status is 422", t.get("/invoices/export.csv?status=bogus", ME, accept="text/csv").status, 422)

    app.spec(t)
