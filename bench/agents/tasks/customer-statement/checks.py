import html

import invoice_common as app
from invoice_common import ME, OTHER, TRICKY


def expected_statement(t, cid, status=None):
    c = t.rows("SELECT id, name, email, archived_ms FROM customers WHERE id = ?", (cid,))[0]
    if status:
        invs = t.rows("SELECT id, status, total, created_ms FROM invoices WHERE customer_id = ? AND status = ? ORDER BY id DESC", (cid, status))
    else:
        invs = t.rows("SELECT id, status, total, created_ms FROM invoices WHERE customer_id = ? ORDER BY id DESC", (cid,))
    return {
        "customer": {"id": c[0], "name": c[1], "email": c[2], "archived_ms": c[3]},
        "count": len(invs),
        "total": sum(r[2] for r in invs),
        "paid": sum(r[2] for r in invs if r[1] == "paid"),
        "outstanding": sum(r[2] for r in invs if r[1] == "sent"),
        "invoices": [{"id": r[0], "status": r[1], "total": r[2], "created_ms": r[3]} for r in invs],
    }


def checks(t):
    with t.group("statement JSON and filtering"):
        r = t.get("/customers/1/statement", ME)
        t.eq("unfiltered statement JSON matches DB", (r.status, r.json), (200, expected_statement(t, 1)))
        for st in ("draft", "sent", "paid"):
            rf = t.get(f"/customers/1/statement?status={st}", ME)
            t.eq(f"filtered statement ({st}) matches DB", (rf.status, rf.json), (200, expected_statement(t, 1, st)))
        t.eq("bad status returns 422", t.get("/customers/1/statement?status=void", ME).status, 422)
        t.status("other user's customer statement is 404", t.get("/customers/11/statement", ME), 404, "not_found")
        t.status("missing customer statement is 404", t.get("/customers/999999/statement", ME), 404, "not_found")
        t.status("signed out statement is 401", t.get("/customers/1/statement", None), 401, "unauthorized")

    with t.group("statement HTML and escaping"):
        rh = t.get("/customers/1/statement", ME, accept="text/html")
        page = rh.body.decode("utf-8", "replace")
        t.eq("statement HTML status and type", (rh.status, rh.type), (200, "text/html"))
        t.check("tricky customer name is HTML-escaped", "<1>" not in page and TRICKY in html.unescape(page), page[:400])

    with t.group("archiving customers"):
        # Customer 1 has open draft & sent invoices -> refused 409.
        t.status("customer with open invoices cannot be archived", t.post("/customers/1/archive", ME), 409, "has_open_invoices")
        t.eq("customer 1 archived_ms stays NULL", t.value("SELECT archived_ms FROM customers WHERE id = 1"), None)

        # Customer 99001 has only a paid invoice -> succeeds!
        ra = t.post("/customers/99001/archive", ME)
        t.eq("archiving clean customer succeeds", (ra.status, ra.json), (200, {"id": 99001, "archived": True}))
        ams = t.value("SELECT archived_ms FROM customers WHERE id = 99001")
        t.check("archived_ms stored as positive int", isinstance(ams, int) and ams > 0, f"got {ams!r}")

        # Statement now reflects archived_ms.
        rs = t.get("/customers/99001/statement", ME)
        t.eq("statement shows archived_ms", (rs.status, rs.get("customer", "archived_ms")), (200, ams))

        # Archiving again returns 409 already_archived.
        t.status("archiving twice returns 409 already_archived", t.post("/customers/99001/archive", ME), 409, "already_archived")

        # Tenant isolation & auth.
        t.status("other user cannot archive customer 99001", t.post("/customers/99001/archive", OTHER), 404, "not_found")
        t.status("missing customer archive is 404", t.post("/customers/999999/archive", ME), 404, "not_found")
        t.status("signed out archive is 401", t.post("/customers/99001/archive", None), 401, "unauthorized")

    app.spec(t)
