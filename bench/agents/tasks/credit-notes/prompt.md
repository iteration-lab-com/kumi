We need to issue and view credit notes against invoices.

### 1. Issue a credit note

`POST /invoices/:id/credit-notes` with a JSON body `{"amount": 500, "reason": "Damaged goods"}` records a credit note of `amount` cents on the caller's invoice. The answer is `200` with:

```json
{"id": 1, "credit_note_id": 4, "credited": 500, "remaining": 2500}
```

where `credited` is the sum of all credit notes recorded on the invoice (this one included) and `remaining` is `invoice.total - credited`.

Rules:

- Only invoices with status `sent` or `paid` take credit notes. A `draft` invoice returns `409` with `{"error": "not_creditable"}`.
- Total credit notes on an invoice may never exceed the invoice's `total`. A credit note that would take `credited` above `total` returns `409` with `{"error": "overcredited"}` and is not recorded.
- `amount` is required and must be a whole number of at least `1`; `reason` is required, trimmed of leading/trailing whitespace, non-empty, and at most 500 characters. Otherwise `422`.
- An invoice that does not exist or belongs to another user returns `404` with `{"error": "not_found"}`. A caller who is not signed in gets `401`.

### 2. List credit notes for an invoice (JSON and HTML)

`GET /invoices/:id/credit-notes` returns the credit notes for the caller's invoice, oldest first (`id ASC`).

- With `Accept: application/json`: `200` with:

```json
{
  "invoice_id": 1,
  "customer_name": "Northwind",
  "total": 3000,
  "credited": 500,
  "remaining": 2500,
  "credit_notes": [
    {"id": 4, "amount": 500, "reason": "Damaged goods", "created_ms": 1790000000000}
  ]
}
```

- With `Accept: text/html`: `200` server-rendered HTML page showing the invoice id, the customer's name, the totals, and each credit note's amount and reason (all user-controlled text properly HTML-escaped).
- Another user's or missing invoice returns `404` with `{"error": "not_found"}`. Signed out returns `401`.
