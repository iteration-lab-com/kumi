import html
import invoice_common as app
from invoice_common import ME, OTHER, TRICKY


def checks(t):
    with t.group("search filters"):
        r = t.get("/invoices/search?status=paid&limit=10", ME)
        invs = r.get("invoices") or []
        t.check("status=paid returns only paid owned invoices", r.status == 200 and len(invs) == 10 and all(i["status"] == "paid" for i in invs), f"got {r!r}")
        t.check("ordered newest first", [i["id"] for i in invs] == sorted([i["id"] for i in invs], reverse=True), f"ids={[i['id'] for i in invs]}")

        rq = t.get("/invoices/search?q=customer+%3C1%3E&limit=50", ME)
        q_invs = rq.get("invoices") or []
        t.check("case-insensitive customer substring matches TRICKY", rq.status == 200 and len(q_invs) > 0 and all(i["customer_name"] == TRICKY for i in q_invs), f"got {len(q_invs)}")
        t.eq("other user does not see ME's TRICKY customer", t.get("/invoices/search?q=customer+%3C1%3E", OTHER).get("invoices"), [])

        # Min/max total range
        hi = max(i["total"] for i in invs)
        lo = min(i["total"] for i in invs)
        rr = t.get(f"/invoices/search?min_total={lo}&max_total={hi}&limit=100", ME)
        r_invs = rr.get("invoices") or []
        t.check("min_total/max_total respected", rr.status == 200 and len(r_invs) > 0 and all(lo <= i["total"] <= hi for i in r_invs), f"got {len(r_invs)}")

    with t.group("HTML and refusals"):
        rh = t.get("/invoices/search?q=customer+%3C1%3E&limit=5", ME, accept="text/html")
        t.eq("HTML status and content-type", (rh.status, rh.type), (200, "text/html"))
        t.check("HTML escapes customer name", "<1>" not in rh.text and TRICKY in html.unescape(rh.text), rh.text[:400])
        t.status("signed out is 401", t.get("/invoices/search", None), 401, "unauthorized")
        for bad in ("status=unknown", "limit=0", "limit=101", "min_total=-1", "max_total=-5"):
            t.eq(f"{bad} is 422", t.get(f"/invoices/search?{bad}", ME).status, 422)

    app.spec(t)
