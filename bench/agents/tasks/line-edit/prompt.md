Add an endpoint to edit an existing line on a draft invoice.

`PATCH /invoices/:id/lines/:line_id` accepts a JSON object with any subset of:
- `description` (optional string, trimmed, 1..200 chars)
- `quantity` (optional integer, 1..1000)
- `unit_price` (optional integer, 0..10000000)

Fields omitted from the request keep their current values. After updating the line, the invoice's stored `total` is recalculated so it stays equal to the sum of `quantity * unit_price` across its lines.

Returns `200` with:

```json
{"id": 3, "line_id": 10, "description": "Updated", "quantity": 2, "unit_price": 500, "amount": 1000, "total": 4500}
```

Rules:
- Only `draft` invoices can have lines edited. Otherwise return `409` with `{"error": "not_draft"}`.
- If the invoice does not exist, belongs to another user, or `:line_id` does not belong to `:id`, return `404` with `{"error": "not_found"}`.
- Invalid field values return `422`. Signed out returns `401`.
