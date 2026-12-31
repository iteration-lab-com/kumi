Add an audit log for invoice mutations and a view to inspect it.

### 1. Record audit events

Whenever either of these succeeds, insert an audit row in the same transaction:
- Existing `POST /invoices/:id/lines`: action `"line_added"`, summary containing the trimmed line description (e.g. `"Added line: Build"`).
- New `POST /invoices/:id/send`: transitions a `draft` invoice to `sent` (returning `200` `{"id": 3, "status": "sent"}`; `409` `{"error": "not_draft"}` if not `draft`; `404` `{"error": "not_found"}` if missing/other user; `401` signed out), and records action `"invoice_sent"`, summary `"Invoice marked sent"`.

### 2. View audit history

`GET /invoices/:id/audit` returns the caller's invoice audit events newest first (`id DESC`):
- With `Accept: application/json`: `200` with:
```json
{
  "invoice_id": 3,
  "events": [
    {"id": 2, "actor_id": 1, "action": "invoice_sent", "summary": "Invoice marked sent", "created_ms": 1790000000000}
  ]
}
```
- With `Accept: text/html`: `200` HTML page displaying each event's action and summary (properly HTML-escaped).
- Another user's or missing invoice returns `404` with `{"error": "not_found"}`. Signed out returns `401`.
