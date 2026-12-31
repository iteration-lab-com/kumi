Add a per-account payment webhook configuration and a public signed callback endpoint.

### 1. Configure signing secret (authenticated)

`POST /webhooks/config` with JSON `{"secret": "whsec_my_secret_123"}` (trimmed, 8..128 chars; `422` otherwise) stores or replaces the signed-in caller's webhook signing secret and returns `200` `{"configured": true}`. Signed out returns `401`.

### 2. Receive signed payment callback (public)

`POST /webhooks/payment` (public — no login required) accepts JSON:
```json
{"event_id": "evt_1001", "invoice_id": 1, "signature": "sha256=<hex>"}
```
where `<hex>` is the lowercase hex HMAC-SHA256 of the string `"{event_id}:{invoice_id}"` using the invoice owner's configured webhook secret.

Rules:
- Look up the invoice and its owner's configured signing secret. If the invoice does not exist, the owner has no secret configured, or `signature` does not equal `"sha256=" + hmac_sha256_hex(secret, "{event_id}:{invoice_id}")`, return `401` with `{"error": "unauthorized"}` and change nothing.
- Idempotency: if `event_id` has already been processed, return `200` with `{"invoice_id": 1, "status": "paid", "duplicate": true}` without failing.
- If the invoice is not `sent` (and this `event_id` is new), return `409` with `{"error": "not_payable"}`.
- Otherwise, mark the invoice `paid`, record `event_id` as processed in the same transaction, and return `200` with `{"invoice_id": 1, "status": "paid", "duplicate": false}`.
