Add a manager/admin approval gate for high-value invoices (`total >= 100000`, i.e. 1,000.00).

### 1. Approve a draft invoice (manager or admin only)

`POST /invoices/:id/approve` is restricted to callers with role `manager` or `admin`:
- A caller with role `user` (or any other role) gets `403` with `{"error": "forbidden"}`. Signed out gets `401`.
- Managers and admins may approve any user's `draft` invoice (not limited to their own `owner_id`).
- Records `approved_by = actor.id` and `approved_ms = now` on the invoice.
- Returns `200` with `{"id": 12, "approved_by": 99, "approved_ms": ...}`.
- Non-draft invoice returns `409` with `{"error": "not_draft"}`.
- Already-approved invoice returns `409` with `{"error": "already_approved"}`.
- Missing invoice returns `404` with `{"error": "not_found"}`.

### 2. Send a draft invoice (owner, with approval threshold check)

`POST /invoices/:id/send` marks the caller's `draft` invoice as `sent` and returns `200` with `{"id": 12, "status": "sent"}`:
- If `total >= 100000` and the invoice has not been approved yet, return `409` with `{"error": "approval_required"}`.
- If `total < 100000`, or if the invoice has been approved, mark it `sent`.
- Non-draft returns `409` with `{"error": "not_draft"}`. Other user's or missing invoice returns `404` with `{"error": "not_found"}`. Signed out returns `401`.
