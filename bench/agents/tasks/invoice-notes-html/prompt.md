Add internal notes for invoices with both a browser HTML form flow and a JSON API.

### 1. View invoice notes (HTML and JSON)

`GET /invoices/:id/notes` lists notes on the caller's invoice newest first (`id DESC`).
- With `Accept: application/json`: `200` with:
```json
{"invoice_id": 1, "notes": [{"id": 1, "body": "Called customer", "created_ms": 1790000000000}]}
```
- With `Accept: text/html`: `200` HTML page containing a `<form method="post" action="/invoices/1/notes">` with a `body` field and all existing notes HTML-escaped.
- Another user's or missing invoice returns `404` with `{"error": "not_found"}`. Signed out returns `401`.

### 2. Add a note (HTML form and JSON)

`POST /invoices/:id/notes` accepts `body` (trimmed, 1..500 chars) as either `application/json` or `application/x-www-form-urlencoded`:
- With `Accept: application/json`: returns `200` with `{"id": 1, "invoice_id": 1, "body": "Called customer"}` (or `422` on invalid body).
- With `Accept: text/html`:
  - Valid post returns `303` redirecting to `/invoices/:id/notes`.
  - Invalid post (e.g. blank `body`) returns `422` HTML re-rendering the notes page with the form and a visible error message.
- Another user's or missing invoice returns `404` with `{"error": "not_found"}`. Signed out returns `401`.
