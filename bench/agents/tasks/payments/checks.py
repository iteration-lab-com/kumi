import invoice_common as app
from invoice_common import ME, OTHER

# Invoice n has status ("draft", "sent", "paid")[n % 3]: 1, 4, 7, ... are sent. Totals are multiples of 100.


def total_of(t, invoice):
    return t.value("SELECT total FROM invoices WHERE id = ?", (invoice,))


def checks(t):
    with t.group("paying"):
        total = total_of(t, 1)
        r = t.post("/invoices/1/payments", ME, {"amount": 100})
        first = r.get("payment_id")
        t.check("a first payment", r.status == 200 and isinstance(first, int) and (r.get("id"), r.get("paid"), r.get("status")) == (1, 100, "sent"), f"got {r!r}")
        r = t.post("/invoices/1/payments", ME, {"amount": 250})
        t.check("a second payment adds up", r.status == 200 and r.get("paid") == 350 and r.get("status") == "sent" and r.get("payment_id") != first, f"got {r!r}")
        t.status("a payment above what is left is refused", t.post("/invoices/1/payments", ME, {"amount": total - 349}), 409, "overpaid")
        t.eq("the invoice is still sent", t.get("/invoices/1", ME).get("invoice", "status"), "sent")
        r = t.post("/invoices/1/payments", ME, {"amount": total - 350})
        t.eq("the payment of exactly what is left is taken, and was the refused one not recorded", (r.status, r.get("paid"), r.get("status")), (200, total, "paid"))
        t.eq("the invoice is now paid", (t.get("/invoices/1", ME).get("invoice", "status"), t.value("SELECT status FROM invoices WHERE id = 1")), ("paid", "paid"))
        t.eq("its total has not changed", total_of(t, 1), total)
        r = t.post("/invoices/1/payments", ME, {"amount": 1})
        t.check("a paid invoice takes no more", r.status == 409 and r.get("error") in ("not_payable", "overpaid"), f"got {r!r}")
        r = t.post("/invoices/103/payments", OTHER, {"amount": total_of(t, 103)})
        t.eq("another user pays an invoice of theirs in one go", (r.status, r.get("status")), (200, "paid"))

    with t.group("refusals"):
        t.status("a draft is not payable", t.post("/invoices/3/payments", ME, {"amount": 100}), 409, "not_payable")
        t.status("an invoice that came as paid is not payable", t.post("/invoices/2/payments", ME, {"amount": 100}), 409, "not_payable")
        t.status("another user's invoice is not found", t.post("/invoices/106/payments", ME, {"amount": 100}), 404, "not_found")
        t.status("an invoice that does not exist is not found", t.post("/invoices/999999/payments", ME, {"amount": 100}), 404, "not_found")
        for what, body in (("an amount of 0", {"amount": 0}), ("a negative amount", {"amount": -500}), ("an amount that is not a number", {"amount": "all of it"}), ("a body without amount", {})):
            t.eq(f"{what} is rejected", t.post("/invoices/4/payments", ME, body).status, 422)
        t.status("signed out", t.post("/invoices/4/payments", None, {"amount": 100}), 401, "unauthorized")
        r = t.post("/invoices/4/payments", ME, {"amount": 100})
        t.eq("none of the refused requests on invoice 4 recorded anything", (r.status, r.get("paid")), (200, 100))
        t.eq("the statuses are what they were", t.rows("SELECT id, status FROM invoices WHERE id IN (2, 3, 4, 106) ORDER BY id"), [(2, "paid"), (3, "draft"), (4, "sent"), (106, "sent")])

    with t.group("many payments at the same moment"):
        for invoice, parts, senders in ((7, 10, 20), (10, 5, 25), (13, 4, 30), (16, 10, 30), (19, 5, 30), (22, 2, 30), (25, 4, 30), (28, 10, 40)):
            total = total_of(t, invoice)
            amount = total // parts
            answers = t.together([lambda: t.post(f"/invoices/{invoice}/payments", ME, {"amount": amount}, timeout=60)] * senders)
            broken = [a for a in answers if isinstance(a, Exception) or a.status not in (200, 409)]
            taken = [a for a in answers if not isinstance(a, Exception) and a.status == 200]
            t.check(f"invoice {invoice}: every one of {senders} requests is answered 200 or 409", not broken, f"{len(broken)} were not, for example {broken[:1]!r}")
            t.eq(f"invoice {invoice}: exactly {parts} payments of a {parts}th of the total are taken", len(taken), parts)
            t.eq(f"invoice {invoice}: the highest `paid` anyone was told is the total", max([a.get("paid", default=0) or 0 for a in taken], default=0), total)
            t.eq(f"invoice {invoice}: every payment taken got its own id and its own `paid`", (len({a.get("payment_id") for a in taken}), sorted(a.get("paid") for a in taken)), (len(taken), [amount * (i + 1) for i in range(len(taken))]))
            t.eq(f"invoice {invoice}: it ends up paid", t.value("SELECT status FROM invoices WHERE id = ?", (invoice,)), "paid")
            late = t.post(f"/invoices/{invoice}/payments", ME, {"amount": 1})
            t.check(f"invoice {invoice}: and takes no more", late.status == 409, f"got {late!r}")

    app.spec(t)
