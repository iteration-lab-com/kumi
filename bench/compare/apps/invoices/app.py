"""The invoice app (SPEC.md next to this file), as the harness needs to know it.

run.py loads this file and calls `verify` and `check_load` with itself as `h`, for its helpers
(h.request, h.start_server, h.Fail, ...). report.py reads the constants. See ../../README.md,
"Adding an app".
"""

import html
import json
import sqlite3

ORDER = 1  # the first app of the suite
TITLE = "Invoices"
SUMMARY = "A small JSON API with one HTML page over one SQLite file: read an invoice, list invoices, add a line in a transaction."
# The endpoints that are loaded with wrk through load.lua: (key the load script takes, label in the report).
ENDPOINTS = [
    ("ping", "1. `GET /ping`"),
    ("invoice_json", "2. `GET /invoices/:id` as JSON"),
    ("invoice_html", "3. `GET /invoices/:id` as HTML"),
    ("list", "4. `GET /invoices?limit=20`"),
    ("add_line", "5. `POST /invoices/:id/lines`"),
]
# Rows of gen_seed.py per table: the harness checks every seeded database against these.
SEED_ROWS = {"users": 100, "customers": 1000, "invoices": 10000, "lines": 30000}
HEADLINE_CHARTS = ("requests", "edit")

HOW_TO_READ = [
    "**The app** is the one in [SPEC.md](../apps/invoices/SPEC.md): five endpoints over one SQLite file, the same schema, the same 41,100 rows, the same SQLite settings (WAL, `synchronous=NORMAL`, foreign keys on).",
    "**Requests per second** is how many requests the server finished with 64 connections kept busy, on one machine that also ran the load generator. It measures the framework, its SQLite driver and its HTTP layer together. Endpoint 1 touches no database; 2 and 3 run two queries; 4 runs one; 5 is a write transaction, and SQLite allows one writer at a time whatever the framework.",
    "A run fails, and nothing is written, if any response under load is not 2xx, if a socket error occurs, or if the writes found in the database afterwards do not match the requests answered.",
]
CAVEATS = [
    "It has no large responses, no slow queries, no sessions, no TLS, no outbound calls, and five routes.",
    "SQLite only. Throughput of endpoint 5 is bounded by SQLite's single writer and by `synchronous=NORMAL` on this disk, for every implementation.",
    "Authentication is a header the server trusts, so no session or token work is measured.",
]


def compact(value):
    return json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode()


def expected_invoice(con, invoice_id):
    cols = ["id", "status", "total", "created_ms", "customer_name", "customer_email"]
    row = con.execute(
        "SELECT invoices.id, invoices.status, invoices.total, invoices.created_ms, customers.name, customers.email "
        "FROM invoices JOIN customers ON customers.id = invoices.customer_id WHERE invoices.id = ?",
        (invoice_id,),
    ).fetchone()
    lines = con.execute("SELECT id, description, quantity, unit_price, quantity * unit_price FROM lines WHERE invoice_id = ? ORDER BY id", (invoice_id,))
    return {"invoice": dict(zip(cols, row)), "lines": [dict(zip(["id", "description", "quantity", "unit_price", "amount"], l)) for l in lines]}


def expected_list(con, owner, limit):
    cols = ["id", "status", "total", "created_ms", "customer_name"]
    rows = con.execute(
        "SELECT invoices.id, invoices.status, invoices.total, invoices.created_ms, customers.name "
        "FROM invoices JOIN customers ON customers.id = invoices.customer_id WHERE invoices.owner_id = ? ORDER BY invoices.id DESC LIMIT ?",
        (owner, limit),
    )
    return {"invoices": [dict(zip(cols, r)) for r in rows]}


def money(cents):
    return f"{cents // 100:,}.{cents % 100:02d}"


def verify(h, impl, work, ports):
    """Check the running implementation against SPEC.md, byte for byte where the SPEC gives the bytes.

    Returns the size of a typical response body per endpoint. Raises h.Fail with every difference found.
    """
    db = h.fresh_db(impl, work)
    tricky = "Customer <1> & \"Co\""
    con = sqlite3.connect(db)
    con.execute("UPDATE customers SET name = ? WHERE id = 1", (tricky,))
    con.commit()
    con.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    wrong = []
    sizes = {}
    me, other = {"x-kumi-actor": "1:user"}, {"x-kumi-actor": "2:user"}
    as_json, as_html = {"Accept": "application/json"}, {"Accept": "text/html"}
    request = h.request

    def check(what, got, want):
        if got != want:
            wrong.append(f"{what}: got {str(got)[:300]!r}, expected {str(want)[:300]!r}")

    def error(what, method, path, headers, status, code=None, body=None, json_body=True):
        got_status, ctype, got = request(port, method, path, headers, body)
        check(f"{what}: status", got_status, status)
        if json_body and got_status == status:
            try:
                answer = json.loads(got)
            except ValueError:
                answer = None
            if not isinstance(answer, dict) or not isinstance(answer.get("error"), str):
                wrong.append(f"{what}: the error body is not JSON with an `error` field: {got[:200]!r}")
            elif code:
                check(f"{what}: error code", answer["error"], code)

    port = ports.take()
    p, _ = h.start_server(impl, db, port, work)
    try:
        # 1. ping
        status, ctype, body = request(port, "GET", "/ping", as_json)
        check("1 ping", (status, body), (200, b'{"ok":true}'))
        check("1 ping: content type", ctype.split(";")[0], "application/json")
        sizes["ping"] = len(body)

        # 2. the invoice as JSON
        for invoice_id in (1, 37, 100):
            status, ctype, body = request(port, "GET", f"/invoices/{invoice_id}", {**me, **as_json})
            check(f"2 invoice {invoice_id} as JSON", (status, body), (200, compact(expected_invoice(con, invoice_id))))
            check("2 content type", ctype.split(";")[0], "application/json")
        sizes["invoice_json"] = len(compact(expected_invoice(con, 50)))
        error("2 another user's invoice", "GET", "/invoices/1", {**other, **as_json}, 404, "not_found")
        error("2 an invoice that does not exist", "GET", "/invoices/999999", {**me, **as_json}, 404, "not_found")
        error("2 signed out", "GET", "/invoices/1", as_json, 401, "unauthorized")

        # 3. the invoice as HTML
        status, ctype, body = request(port, "GET", "/invoices/1", {**me, **as_html})
        page = body.decode("utf-8", "replace")
        text = html.unescape(page)
        want = expected_invoice(con, 1)
        check("3 invoice page: status", status, 200)
        check("3 invoice page: content type", ctype.split(";")[0], "text/html")
        if tricky in page or "<1>" in page:
            wrong.append("3 invoice page: the customer name is not HTML-escaped")
        needles = [tricky, want["invoice"]["customer_email"], want["invoice"]["status"], "1", money(want["invoice"]["total"])]
        for line in want["lines"]:
            needles += [line["description"], str(line["quantity"]), money(line["unit_price"]), money(line["amount"])]
        for needle in needles:
            if needle not in text:
                wrong.append(f"3 invoice page: {needle!r} is not on the page")
        sizes["invoice_html"] = len(request(port, "GET", "/invoices/50", {**me, **as_html})[2])
        error("3 page of another user's invoice", "GET", "/invoices/1", {**other, **as_html}, 404, json_body=False)
        error("3 page, signed out", "GET", "/invoices/1", as_html, 401, json_body=False)

        # 4. the list
        for query, limit in (("", 20), ("?limit=20", 20), ("?limit=1", 1), ("?limit=100", 100)):
            status, ctype, body = request(port, "GET", f"/invoices{query}", {**me, **as_json})
            check(f"4 list{query}", (status, body), (200, compact(expected_list(con, 1, limit))))
        check("4 list of another user", request(port, "GET", "/invoices?limit=2", {**other, **as_json})[2], compact(expected_list(con, 2, 2)))
        sizes["list"] = len(compact(expected_list(con, 1, 20)))
        for bad in ("0", "101", "1000", "-1", "abc"):
            error(f"4 limit={bad}", "GET", f"/invoices?limit={bad}", {**me, **as_json}, 422)
        error("4 signed out", "GET", "/invoices", as_json, 401, "unauthorized")

        # 5. add a line
        post = {**me, "Content-Type": "application/json", "Accept": "application/json"}
        line = {"description": "  Verify <b> line  ", "quantity": 3, "unit_price": 12050}
        total = con.execute("SELECT total FROM invoices WHERE id = 7").fetchone()[0] + 3 * 12050
        status, ctype, body = request(port, "POST", "/invoices/7/lines", post, compact(line))
        check("5 add a line", (status, body), (200, compact({"id": 7, "line_id": 30001, "total": total})))
        check("5 content type", ctype.split(";")[0], "application/json")
        sizes["add_line"] = len(body)
        after = json.loads(request(port, "GET", "/invoices/7", {**me, **as_json})[2])
        check("5 the invoice afterwards: total", after.get("invoice", {}).get("total"), total)
        check("5 the invoice afterwards: last line", (after.get("lines") or [None])[-1], {"id": 30001, "description": "Verify <b> line", "quantity": 3, "unit_price": 12050, "amount": 36150})
        edge = {"description": "x" * 200, "quantity": 1000, "unit_price": 10_000_000}
        check("5 the largest valid line: status", request(port, "POST", "/invoices/8/lines", post, compact(edge))[0], 200)
        check("5 a free line: status", request(port, "POST", "/invoices/8/lines", post, compact({**edge, "unit_price": 0, "quantity": 1}))[0], 200)
        good = {"description": "ok", "quantity": 1, "unit_price": 100}
        bad_bodies = {
            "a blank description": {**good, "description": "   "},
            "an empty description": {**good, "description": ""},
            "a description of 201 characters": {**good, "description": "x" * 201},
            "quantity 0": {**good, "quantity": 0},
            "quantity 1001": {**good, "quantity": 1001},
            "unit_price -1": {**good, "unit_price": -1},
            "unit_price 10000001": {**good, "unit_price": 10_000_001},
            "a missing description": {"quantity": 1, "unit_price": 100},
            "a missing quantity": {"description": "ok", "unit_price": 100},
            "a quantity that is text": {**good, "quantity": "two"},
            "a description that is a number": {**good, "description": 5},
        }
        for what, bad in bad_bodies.items():
            error(f"5 {what}", "POST", "/invoices/9/lines", post, 422, body=compact(bad))
        error("5 another user's invoice", "POST", "/invoices/9/lines", {**post, **other}, 404, "not_found", compact(good))
        error("5 an invoice that does not exist", "POST", "/invoices/999999/lines", post, 404, "not_found", compact(good))
        error("5 signed out", "POST", "/invoices/9/lines", {"Content-Type": "application/json", "Accept": "application/json"}, 401, "unauthorized", compact(good))
    finally:
        h.stop(p)
    check("5 lines in the database after the rejected requests", con.execute("SELECT COUNT(*) FROM lines WHERE invoice_id = 9").fetchone()[0], 3)
    check("5 lines in the database", con.execute("SELECT COUNT(*) FROM lines").fetchone()[0], 30003)
    check("5 the stored description is trimmed", con.execute("SELECT description FROM lines WHERE id = 30001").fetchone(), ("Verify <b> line",))
    check("the journal mode", con.execute("PRAGMA journal_mode").fetchone()[0], "wal")
    con.close()
    if wrong:
        raise h.Fail(f"{impl.id} does not follow SPEC.md:\n  " + "\n  ".join(wrong))
    return sizes


def check_load(h, impl, endpoint, db, measured, warm, opts):
    """After a load run on `endpoint`: is the database what the answered requests say it must be?

    `measured` and `warm` are what wrk reported for the measured run and for the warm-up before it.
    """
    if endpoint != "add_line":
        return
    con = sqlite3.connect(db)
    added = con.execute("SELECT COUNT(*) FROM lines").fetchone()[0] - SEED_ROWS["lines"]
    answered = measured["requests"] + warm["requests"]
    broken = con.execute(
        "SELECT COUNT(*) FROM invoices WHERE total != (SELECT COALESCE(SUM(quantity * unit_price), 0) FROM lines WHERE lines.invoice_id = invoices.id)"
    ).fetchone()[0]
    con.close()
    # Requests in flight when wrk stops are stored without being counted: at most one per connection and run.
    if not answered <= added <= answered + 2 * opts.connections:
        raise h.Fail(f"{impl.id} add_line: {answered} requests were answered but {added} lines are in the database")
    if broken:
        raise h.Fail(f"{impl.id} add_line: {broken} invoices have a total that is not the sum of their lines")
