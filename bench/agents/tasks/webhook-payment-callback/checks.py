import hashlib
import hmac
import invoice_common as app
from invoice_common import ME, OTHER


def sign(secret, event_id, invoice_id):
    mac = hmac.new(secret.encode(), f"{event_id}:{invoice_id}".encode(), hashlib.sha256).hexdigest()
    return f"sha256={mac}"


def checks(t):
    with t.group("configure webhook secret"):
        t.status("signed out config is 401", t.post("/webhooks/config", None, {"secret": "whsec_12345678"}), 401, "unauthorized")
        t.eq("too short secret is 422", t.post("/webhooks/config", ME, {"secret": "short"}).status, 422)
        rc = t.post("/webhooks/config", ME, {"secret": "whsec_secret_alpha"})
        t.eq("stores secret", (rc.status, rc.json), (200, {"configured": True}))

    with t.group("signed payment callback"):
        # Invoice 4 is sent (4 % 3 == 1), owned by ME.
        sig_ok = sign("whsec_secret_alpha", "evt_001", 4)
        # Wrong signature -> 401
        t.status("wrong signature rejected 401", t.post("/webhooks/payment", None, {"event_id": "evt_001", "invoice_id": 4, "signature": "sha256=" + "0" * 64}), 401, "unauthorized")
        # Owner without secret (invoice 101 belongs to OTHER) -> 401
        t.status("unconfigured owner rejected 401", t.post("/webhooks/payment", None, {"event_id": "evt_002", "invoice_id": 101, "signature": sign("whsec_secret_alpha", "evt_002", 101)}), 401, "unauthorized")

        # Valid signed callback marks sent invoice paid
        r1 = t.post("/webhooks/payment", None, {"event_id": "evt_001", "invoice_id": 4, "signature": sig_ok})
        t.eq("valid signed callback marks paid", (r1.status, r1.json), (200, {"invoice_id": 4, "status": "paid", "duplicate": False}))
        t.eq("db status is paid", t.value("SELECT status FROM invoices WHERE id = 4"), "paid")

        # Replay of same event_id is idempotent 200 duplicate=true
        r2 = t.post("/webhooks/payment", None, {"event_id": "evt_001", "invoice_id": 4, "signature": sig_ok})
        t.eq("replayed event_id returns duplicate=true", (r2.status, r2.json), (200, {"invoice_id": 4, "status": "paid", "duplicate": True}))

        # New event_id on already-paid invoice -> 409 not_payable
        r3 = t.post("/webhooks/payment", None, {"event_id": "evt_003", "invoice_id": 4, "signature": sign("whsec_secret_alpha", "evt_003", 4)})
        t.status("new event on already-paid invoice is 409 not_payable", r3, 409, "not_payable")

        # New event_id on draft invoice 12 -> 409 not_payable
        r4 = t.post("/webhooks/payment", None, {"event_id": "evt_004", "invoice_id": 12, "signature": sign("whsec_secret_alpha", "evt_004", 12)})
        t.status("draft invoice is 409 not_payable", r4, 409, "not_payable")

    app.spec(t)
