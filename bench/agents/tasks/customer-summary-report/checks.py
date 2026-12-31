import html
import invoice_common as app
from invoice_common import ME, OTHER, TRICKY


def expected_summary(con, owner):
    by_status = {s: (0, 0) for s in ("draft", "sent", "paid")}
    for status, cnt, tot in con.execute(
        "SELECT status, COUNT(*), COALESCE(SUM(total), 0) FROM invoices WHERE owner_id = ? GROUP BY status",
        (owner,),
    ):
        if status in by_status:
            by_status[status] = (cnt, tot)
    top = [
        {"customer_id": cid, "customer_name": name, "invoice_count": cnt, "total_amount": tot}
        for cid, name, cnt, tot in con.execute(
            "SELECT c.id, c.name, COUNT(i.id), COALESCE(SUM(i.total), 0) AS tot "
            "FROM customers c JOIN invoices i ON i.customer_id = c.id "
            "WHERE c.owner_id = ? GROUP BY c.id, c.name ORDER BY tot DESC, c.id ASC LIMIT 5",
            (owner,),
        )
    ]
    return {
        "draft_count": by_status["draft"][0],
        "draft_total": by_status["draft"][1],
        "sent_count": by_status["sent"][0],
        "sent_total": by_status["sent"][1],
        "paid_count": by_status["paid"][0],
        "paid_total": by_status["paid"][1],
        "top_customers": top,
    }


def checks(t):
    with t.group("summary JSON and HTML"):
        con = t.db()
        want_me = expected_summary(con, ME)
        want_other = expected_summary(con, OTHER)
        con.close()

        r = t.get("/reports/summary", ME)
        t.eq("ME summary matches database exactly", (r.status, r.json), (200, want_me))
        ro = t.get("/reports/summary", OTHER)
        t.eq("OTHER summary scoped to OTHER", (ro.status, ro.json), (200, want_other))

        rh = t.get("/reports/summary", ME, accept="text/html")
        t.eq("HTML status and content-type", (rh.status, rh.type), (200, "text/html"))
        t.check("HTML escapes customer names", "<1>" not in rh.text, rh.text[:400])
        unesc = html.unescape(rh.text)
        t.check("HTML shows top customer name", want_me["top_customers"][0]["customer_name"] in unesc, unesc[:400])

    with t.group("refusals"):
        t.status("signed out is 401", t.get("/reports/summary", None), 401, "unauthorized")

    app.spec(t)
