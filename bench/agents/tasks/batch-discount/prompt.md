Add a one-time percentage discount action for draft invoices: `POST /invoices/:id/discount`.

Request JSON body: `{"percent": 15}` (integer `1..=50`, otherwise `422`).

Behavior:
- Replaces every line's `unit_price` on invoice `:id` with integer floor `(unit_price * (100 - percent)) / 100`.
- Recomputes `invoices.total` so it equals the exact sum of `quantity * unit_price` across the updated lines.
- Records that a discount was applied so the same invoice cannot be discounted twice.
- Returns `200` with:

```json
{"id": 12, "percent": 15, "previous_total": 10000, "total": 8500}
```

Rules:
- Only `draft` invoices can be discounted (`409` `{"error": "not_draft"}` otherwise).
- An invoice with zero lines cannot be discounted (`409` `{"error": "empty_invoice"}`).
- An invoice already discounted returns `409` `{"error": "already_discounted"}`.
- Another user's or missing invoice returns `404` with `{"error": "not_found"}`. Signed out returns `401`.
