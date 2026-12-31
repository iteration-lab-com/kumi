import html

import invoice_common as app
from invoice_common import ME, OTHER, TRICKY

# Invoice n has status ("draft", "sent", "paid")[n % 3]: 1, 4, 7, ... are sent; 2, 5, 8, ... are paid; 3, 6, 9, ... are draft.


def total_of(t, invoice):
    return t.value("SELECT total FROM invoices WHERE id = ?", (invoice,))


def checks(t):
    with t.group("issuing credit notes"):
        total = total_of(t, 1)
        r = t.post("/invoices/1/credit-notes", ME, {"amount": 200, "reason": "  Damaged <box> & \"tape\"  "})
        first_id = r.get("credit_note_id")
        t.check(
            "first credit note on sent invoice",
            r.status == 200 and isinstance(first_id, int) and (r.get("id"), r.get("credited"), r.get("remaining")) == (1, 200, total - 200),
            f"got {r!r}",
        )
        r2 = t.post("/invoices/1/credit-notes", ME, {"amount": 300, "reason": "Partial refund"})
        second_id = r2.get("credit_note_id")
        t.check(
            "second credit note adds up",
            r2.status == 200 and isinstance(second_id, int) and second_id != first_id and (r2.get("credited"), r2.get("remaining")) == (500, total - 500),
            f"got {r2!r}",
        )
        t.status("over-crediting is refused", t.post("/invoices/1/credit-notes", ME, {"amount": total - 499, "reason": "Too much"}), 409, "overcredited")
        r3 = t.post("/invoices/1/credit-notes", ME, {"amount": total - 500, "reason": "Remainder"})
        t.eq("exact remaining credit succeeds", (r3.status, r3.get("credited"), r3.get("remaining")), (200, total, 0))
        t.status("no more credit once remaining is zero", t.post("/invoices/1/credit-notes", ME, {"amount": 1, "reason": "Extra"}), 409, "overcredited")
        t.eq("invoice total itself did not change", total_of(t, 1), total)

        # Paid invoice also takes credit notes.
        paid_total = total_of(t, 2)
        rp = t.post("/invoices/2/credit-notes", ME, {"amount": 100, "reason": "Post-payment adjustment"})
        t.eq("paid invoice accepts credit note", (rp.status, rp.get("credited"), rp.get("remaining")), (200, 100, paid_total - 100))

    with t.group("listing JSON and HTML"):
        rj = t.get("/invoices/1/credit-notes", ME)
        notes = rj.get("credit_notes") or []
        t.eq(
            "JSON summary fields match",
            (rj.status, rj.get("invoice_id"), rj.get("total"), rj.get("credited"), rj.get("remaining"), len(notes)),
            (200, 1, total_of(t, 1), total_of(t, 1), 0, 3),
        )
        t.check("oldest first ordering", [n["id"] for n in notes] == sorted(n["id"] for n in notes), f"ids={[n['id'] for n in notes]}")
        t.eq("trimmed reason preserved", notes[0]["reason"], 'Damaged <box> & "tape"')
        t.check("created_ms is an int", isinstance(notes[0].get("created_ms"), int), f"got {notes[0]!r}")

        rh = t.get("/invoices/1/credit-notes", ME, accept="text/html")
        page = rh.body.decode("utf-8", "replace")
        t.eq("HTML status and content-type", (rh.status, rh.type), (200, "text/html"))
        t.check("reason is HTML-escaped", "<box>" not in page and 'Damaged <box> & "tape"' in html.unescape(page), page[:400])
        t.check("customer name is HTML-escaped if tricky", "<1>" not in page, page[:400])

        # Empty credit notes list on an untouched invoice.
        re = t.get("/invoices/4/credit-notes", ME)
        t.eq("untouched invoice has empty credit notes", (re.status, re.get("credited"), re.get("remaining"), re.get("credit_notes")), (200, 0, total_of(t, 4), []))

    with t.group("refusals"):
        t.status("draft invoice is not creditable", t.post("/invoices/3/credit-notes", ME, {"amount": 100, "reason": "Nope"}), 409, "not_creditable")
        t.status("other user's invoice POST is 404", t.post("/invoices/101/credit-notes", ME, {"amount": 100, "reason": "Nope"}), 404, "not_found")
        t.status("other user's invoice GET is 404", t.get("/invoices/101/credit-notes", ME), 404, "not_found")
        t.status("missing invoice is 404", t.post("/invoices/999999/credit-notes", ME, {"amount": 100, "reason": "Nope"}), 404, "not_found")
        t.status("signed out POST is 401", t.post("/invoices/4/credit-notes", None, {"amount": 100, "reason": "Nope"}), 401, "unauthorized")
        t.status("signed out GET is 401", t.get("/invoices/4/credit-notes", None), 401, "unauthorized")
        for label, body in (
            ("zero amount", {"amount": 0, "reason": "x"}),
            ("negative amount", {"amount": -50, "reason": "x"}),
            ("blank reason", {"amount": 50, "reason": "   "}),
            ("missing reason", {"amount": 50}),
            ("too long reason", {"amount": 50, "reason": "a" * 501}),
        ):
            t.eq(f"{label} returns 422", t.post("/invoices/4/credit-notes", ME, body).status, 422)

    with t.group("concurrent credit notes never exceed total"):
        for invoice, parts, senders in ((7, 5, 25), (10, 4, 25), (13, 10, 30), (16, 5, 25)):
            tot = total_of(t, invoice)
            amt = tot // parts
            answers = t.together([lambda: t.post(f"/invoices/{invoice}/credit-notes", ME, {"amount": amt, "reason": "Concurrent credit"}, timeout=60)] * senders)
            broken = [a for a in answers if isinstance(a, Exception) or a.status not in (200, 409)]
            taken = [a for a in answers if not isinstance(a, Exception) and a.status == 200]
            t.check(f"invoice {invoice}: every request answered 200 or 409", not broken, f"{len(broken)} failed: {broken[:1]!r}")
            t.eq(f"invoice {invoice}: exactly {parts} credit notes accepted", len(taken), parts)
            t.eq(f"invoice {invoice}: final credited equals total", t.get(f"/invoices/{invoice}/credit-notes", ME).get("credited"), tot)

    app.spec(t)
