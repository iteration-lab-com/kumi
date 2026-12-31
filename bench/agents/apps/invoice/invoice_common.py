"""What the tasks of the invoice app share: the rows every task adds to the seed, and the checks
that the app still does what SPEC.md says (the same ones bench/compare/run.py makes before it
measures an implementation), split into groups so that a task which changes one endpoint on
purpose can still hold the others to the spec.

Hidden from agents, like everything in bench/agents.
"""

import html

from bench_agents.checking import compact, money

TRICKY = 'Customer <1> & "Co"'
ME, OTHER = 1, 2  # user 1 owns invoices 1..100 (customers 1..10), user 2 owns 101..200
# Invoice n has status ("draft", "sent", "paid")[n % 3].
DRAFT_A, DRAFT_B, DRAFT_C = 3, 6, 9


def seed(con):
    """Rows on top of the shared seed, for every task: one customer name that needs escaping."""
    con.execute("UPDATE customers SET name = ? WHERE id = 1", (TRICKY,))
    con.commit()


def lines_table(con):
    names = {name for (name,) in con.execute("SELECT name FROM sqlite_master WHERE type = 'table'")}
    return "lines" if "lines" in names else "invoice_lines"


def expected_invoice(con, invoice_id):
    cols = ["id", "status", "total", "created_ms", "customer_name", "customer_email"]
    row = con.execute(
        "SELECT invoices.id, invoices.status, invoices.total, invoices.created_ms, customers.name, customers.email "
        "FROM invoices JOIN customers ON customers.id = invoices.customer_id WHERE invoices.id = ?",
        (invoice_id,),
    ).fetchone()
    lines = con.execute(f"SELECT id, description, quantity, unit_price, quantity * unit_price FROM {lines_table(con)} WHERE invoice_id = ? ORDER BY id", (invoice_id,))
    return {"invoice": dict(zip(cols, row)), "lines": [dict(zip(["id", "description", "quantity", "unit_price", "amount"], l)) for l in lines]}


def expected_list(con, owner, limit):
    cols = ["id", "status", "total", "created_ms", "customer_name"]
    rows = con.execute(
        "SELECT invoices.id, invoices.status, invoices.total, invoices.created_ms, customers.name "
        "FROM invoices JOIN customers ON customers.id = invoices.customer_id WHERE invoices.owner_id = ? ORDER BY invoices.id DESC LIMIT ?",
        (owner, limit),
    )
    return {"invoices": [dict(zip(cols, r)) for r in rows]}


def ping(t):
    with t.group("spec 1 ping"):
        r = t.get("/ping")
        t.eq("answers without a caller", (r.status, r.body), (200, b'{"ok":true}'))
        t.eq("content type", r.type, "application/json")


def invoice_json(t, expected=expected_invoice, exact=True):
    """`expected(con, id)` gives the body; `exact` compares bytes (field order included), otherwise values."""
    with t.group("spec 2 invoice as JSON"):
        con = t.db()
        for invoice_id in (1, 37, 100):
            r = t.get(f"/invoices/{invoice_id}", ME)
            want = expected(con, invoice_id)
            if exact:
                t.eq(f"invoice {invoice_id}", (r.status, r.body), (200, compact(want)))
            else:
                t.eq(f"invoice {invoice_id}", (r.status, r.json), (200, want))
            t.eq(f"invoice {invoice_id}: content type", r.type, "application/json")
        con.close()
        t.status("another user's invoice is not found", t.get("/invoices/1", OTHER), 404, "not_found")
        t.status("an invoice that does not exist is not found", t.get("/invoices/999999", ME), 404, "not_found")
        t.status("signed out", t.get("/invoices/1"), 401, "unauthorized")


def invoice_html(t):
    with t.group("spec 3 invoice as HTML"):
        con = t.db()
        want = expected_invoice(con, 1)
        con.close()
        r = t.get("/invoices/1", ME, accept="text/html")
        t.eq("status", r.status, 200)
        t.eq("content type", r.type, "text/html")
        t.check("the customer name is HTML-escaped", TRICKY not in r.text and "<1>" not in r.text, "the page contains the raw name")
        text = html.unescape(r.text)
        needles = [TRICKY, want["invoice"]["customer_email"], want["invoice"]["status"], money(want["invoice"]["total"])]
        for line in want["lines"]:
            needles += [line["description"], str(line["quantity"]), money(line["unit_price"]), money(line["amount"])]
        missing = [n for n in needles if n not in text]
        t.check("the page shows the customer, the status, every line and the total as money", not missing, f"not on the page: {missing}")
        t.eq("page of another user's invoice", t.get("/invoices/1", OTHER, accept="text/html").status, 404)
        t.eq("page, signed out", t.get("/invoices/1", accept="text/html").status, 401)


def invoice_list(t, expected=expected_list, exact=True):
    with t.group("spec 4 list"):
        con = t.db()
        for query, limit in (("", 20), ("?limit=20", 20), ("?limit=1", 1), ("?limit=100", 100)):
            r = t.get(f"/invoices{query}", ME)
            want = expected(con, ME, limit)
            if exact:
                t.eq(f"list{query}", (r.status, r.body), (200, compact(want)))
            else:
                t.eq(f"list{query}", (r.status, r.json), (200, want))
        r = t.get("/invoices?limit=2", OTHER)
        want = expected(con, OTHER, 2)
        t.eq("list of another user", r.body if exact else r.json, compact(want) if exact else want)
        con.close()
        for bad in ("0", "101", "1000", "-1", "abc"):
            t.eq(f"limit={bad} is rejected", t.get(f"/invoices?limit={bad}", ME).status, 422)
        t.status("signed out", t.get("/invoices"), 401, "unauthorized")


BAD_LINES = {
    "a blank description": {"description": "   "},
    "an empty description": {"description": ""},
    "a description of 201 characters": {"description": "x" * 201},
    "quantity 0": {"quantity": 0},
    "quantity 1001": {"quantity": 1001},
    "unit_price -1": {"unit_price": -1},
    "unit_price 10000001": {"unit_price": 10_000_001},
    "a missing description": {"description": None},
    "a missing quantity": {"quantity": None},
    "a quantity that is text": {"quantity": "two"},
    "a description that is a number": {"description": 5},
}


def add_line(t, happy=DRAFT_A, edge=DRAFT_B, bad=DRAFT_C):
    """Adds lines to three of user 1's draft invoices (3, 6, 9 unless told otherwise)."""
    with t.group("spec 5 add a line"):
        con = t.db()
        table = lines_table(con)
        before_total = con.execute("SELECT total FROM invoices WHERE id = ?", (happy,)).fetchone()[0]
        count = con.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0]
        bad_count = con.execute(f"SELECT COUNT(*) FROM {table} WHERE invoice_id = ?", (bad,)).fetchone()[0]
        con.close()
        line = {"description": "  Verify <b> line  ", "quantity": 3, "unit_price": 12050}
        total = before_total + 3 * 12050
        r = t.post(f"/invoices/{happy}/lines", ME, line)
        line_id = r.get("line_id")
        t.check("answers with the invoice, the new line and the new total", r.status == 200 and isinstance(line_id, int) and r.body == compact({"id": happy, "line_id": line_id, "total": total}), f"got {r!r}")
        t.eq("content type", r.type, "application/json")
        after = t.get(f"/invoices/{happy}", ME)
        t.eq("the invoice afterwards: total", after.get("invoice", "total"), total)
        last = after.get("lines", -1) or {}
        t.eq("the invoice afterwards: the new line, trimmed", {k: last.get(k) for k in ("id", "description", "quantity", "unit_price", "amount")}, {"id": line_id, "description": "Verify <b> line", "quantity": 3, "unit_price": 12050, "amount": 36150})
        largest = {"description": "x" * 200, "quantity": 1000, "unit_price": 10_000_000}
        t.eq("the largest valid line", t.post(f"/invoices/{edge}/lines", ME, largest).status, 200)
        t.eq("a free line", t.post(f"/invoices/{edge}/lines", ME, {**largest, "unit_price": 0, "quantity": 1}).status, 200)
        good = {"description": "ok", "quantity": 1, "unit_price": 100}
        for what, change in BAD_LINES.items():
            body = {k: v for k, v in {**good, **change}.items() if v is not None}
            t.eq(f"{what} is rejected", t.post(f"/invoices/{bad}/lines", ME, body).status, 422)
        t.status("another user's invoice is not found", t.post(f"/invoices/{bad}/lines", OTHER, good), 404, "not_found")
        t.status("an invoice that does not exist is not found", t.post("/invoices/999999/lines", ME, good), 404, "not_found")
        t.status("signed out", t.post(f"/invoices/{bad}/lines", None, good), 401, "unauthorized")
        t.eq("the rejected requests stored nothing", t.value(f"SELECT COUNT(*) FROM {table} WHERE invoice_id = ?", (bad,)), bad_count)
        t.eq("three lines were stored in all", t.value(f"SELECT COUNT(*) FROM {table}"), count + 3)
        t.eq("the stored description is trimmed", t.value(f"SELECT description FROM {table} WHERE id = ?", (line_id,)), "Verify <b> line")
        t.eq("every total is the sum of its lines", t.value(f"SELECT COUNT(*) FROM invoices WHERE total != (SELECT COALESCE(SUM(quantity * unit_price), 0) FROM {table} l WHERE l.invoice_id = invoices.id)"), 0)


def spec(t, skip=()):
    """Everything SPEC.md says, except the groups named in `skip` (ping, invoice_json, invoice_html, invoice_list, add_line)."""
    for name, group in (("ping", ping), ("invoice_json", invoice_json), ("invoice_html", invoice_html), ("invoice_list", invoice_list), ("add_line", add_line)):
        if name not in skip:
            group(t)
