Add an endpoint to duplicate an existing invoice: `POST /invoices/:id/clone`.

Behavior:
- Creates a new `draft` invoice owned by the caller for the same `customer_id`, copying all lines from invoice `:id` in `id ASC` order with the same `description`, `quantity`, and `unit_price`.
- Sets the new invoice's `total` to the exact sum of its copied lines and `created_ms` to the current timestamp.
- Returns `200` with:

```json
{"id": 10001, "customer_id": 1, "status": "draft", "total": 3000, "lines_copied": 3}
```

Rules:
- Works on `draft`, `sent`, or `paid` source invoices (the clone is always `draft`).
- Another user's or missing invoice returns `404` with `{"error": "not_found"}`. Signed out returns `401`.
