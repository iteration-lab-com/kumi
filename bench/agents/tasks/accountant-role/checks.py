import html

import invoice_common as app
from bench_agents.checking import compact
from invoice_common import ME, TRICKY

GOOD = {"description": "From the accountant", "quantity": 1, "unit_price": 100}


def all_invoices(con, limit):
    cols = ["id", "status", "total", "created_ms", "customer_name"]
    rows = con.execute(
        "SELECT invoices.id, invoices.status, invoices.total, invoices.created_ms, customers.name "
        "FROM invoices JOIN customers ON customers.id = invoices.customer_id ORDER BY invoices.id DESC LIMIT ?",
        (limit,),
    )
    return {"invoices": [dict(zip(cols, r)) for r in rows]}


def checks(t):
    con = t.db()
    acct = {"actor": 50, "role": "accountant"}
    with t.group("an accountant reads"):
        for invoice in (1, 150, 9999):
            r = t.get(f"/invoices/{invoice}", **acct)
            t.eq(f"invoice {invoice}, whoever owns it", (r.status, r.body), (200, compact(app.expected_invoice(con, invoice))))
        page = t.get("/invoices/1", accept="text/html", **acct)
        t.check("the page of any invoice", page.status == 200 and page.type == "text/html" and TRICKY in html.unescape(page.text), f"got {page.status} {page.type}")
        t.status("an invoice that does not exist is still not found", t.get("/invoices/999999", **acct), 404, "not_found")
        for query, limit in (("", 20), ("?limit=5", 5), ("?limit=100", 100)):
            r = t.get(f"/invoices{query}", **acct)
            t.eq(f"the list{query} holds the newest invoices of all users", (r.status, r.body), (200, compact(all_invoices(con, limit))))
        t.eq("limit is still checked", t.get("/invoices?limit=0", **acct).status, 422)
        own = t.get("/invoices", actor=ME, role="accountant")
        t.eq("an accountant who is also an owner still sees all of them", own.body, compact(all_invoices(con, 20)))

    with t.group("an accountant changes nothing"):
        count = t.value("SELECT COUNT(*) FROM lines")
        t.status("adding a line to any invoice is forbidden", t.post("/invoices/150/lines", json_body=GOOD, **acct), 403, "forbidden")
        t.status("also to an invoice the same id owns as a user", t.post("/invoices/3/lines", ME, GOOD, role="accountant"), 403, "forbidden")
        t.eq("nothing was stored", t.value("SELECT COUNT(*) FROM lines"), count)

    with t.group("other roles"):
        for role in ("admin", "Accountant", "users"):
            got = [t.get("/invoices/1", ME, role=role).status, t.get("/invoices/1", ME, role=role, accept="text/html").status, t.get("/invoices", ME, role=role).status, t.post("/invoices/3/lines", ME, GOOD, role=role).status]
            t.eq(f"the role {role!r} is not signed in, on every endpoint", got, [401, 401, 401, 401])
        t.eq("ping needs no caller", t.get("/ping", ME, role="admin").status, 200)
        t.eq("nothing was stored", t.value("SELECT COUNT(*) FROM lines"), count)
    con.close()

    app.spec(t)
