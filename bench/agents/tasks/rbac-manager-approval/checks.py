import invoice_common as app
from invoice_common import ME, OTHER


def checks(t):
    with t.group("high-value invoice requires manager/admin approval"):
        # Push draft invoice 12 over 100000 cents
        t.post("/invoices/12/lines", ME, {"description": "Enterprise license", "quantity": 1, "unit_price": 150000})
        t.status("sending unapproved high-value draft is 409 approval_required", t.post("/invoices/12/send", ME), 409, "approval_required")

        # Regular user cannot approve -> 403
        t.status("role:user cannot approve (403 forbidden)", t.post("/invoices/12/approve", ME, role="user"), 403, "forbidden")
        t.status("signed out cannot approve (401)", t.post("/invoices/12/approve", None), 401, "unauthorized")

        # Manager approves invoice 12
        ra = t.post("/invoices/12/approve", 99, role="manager")
        t.check("manager approves draft", ra.status == 200 and ra.get("id") == 12 and ra.get("approved_by") == 99 and isinstance(ra.get("approved_ms"), int), f"got {ra!r}")
        t.status("second approval by admin is 409 already_approved", t.post("/invoices/12/approve", 100, role="admin"), 409, "already_approved")

        # Now owner can send invoice 12
        rs = t.post("/invoices/12/send", ME)
        t.eq("approved high-value draft sends cleanly", (rs.status, rs.json), (200, {"id": 12, "status": "sent"}))

    with t.group("admin approval and low-value direct send"):
        # Admin can also approve another draft (invoice 15)
        ra2 = t.post("/invoices/15/approve", 100, role="admin")
        t.eq("admin approves draft 15", (ra2.status, ra2.get("approved_by")), (200, 100))

        # Find a low-value draft (< 100000) owned by ME
        low_id = t.value("SELECT id FROM invoices WHERE owner_id = 1 AND status = 'draft' AND total < 100000 AND id NOT IN (3, 6, 9, 12, 15) ORDER BY id LIMIT 1")
        if low_id is not None:
            rl = t.post(f"/invoices/{low_id}/send", ME)
            t.eq("low-value draft sends without approval", (rl.status, rl.json), (200, {"id": low_id, "status": "sent"}))

        t.status("approving sent invoice is 409 not_draft", t.post("/invoices/1/approve", 99, role="manager"), 409, "not_draft")
        t.status("approving missing invoice is 404", t.post("/invoices/999999/approve", 99, role="manager"), 404, "not_found")
        t.status("other user cannot send ME's invoice", t.post("/invoices/15/send", OTHER), 404, "not_found")

    app.spec(t)
