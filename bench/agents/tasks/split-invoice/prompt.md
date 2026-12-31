Add an endpoint to split specific lines off a draft invoice into a new draft invoice: `POST /invoices/:id/split`.

Request JSON body: `{"line_ids": [10, 11]}` (1..100 positive integers, deduplicated; `422` if empty or invalid).

Behavior:
- Moves the specified lines from invoice `:id` onto a newly created `draft` invoice for the same `customer_id` and `owner_id`.
- Recomputes the stored `total` on BOTH the source invoice and the new invoice atomically so the total invariant holds on both.
- Returns `200` with:

```json
{"source_id": 12, "source_total": 1000, "new_id": 10001, "new_total": 2500, "moved_count": 2}
```

Rules:
- Only `draft` invoices can be split (`409` `{"error": "not_draft"}`).
- Every requested line id must belong to invoice `:id`; if any does not, return `404` with `{"error": "line_not_found"}` and change nothing.
- You cannot move ALL lines off the source invoice (at least 1 line must remain on the source invoice); otherwise return `409` with `{"error": "cannot_empty_source"}` and change nothing.
- Another user's or missing invoice returns `404` with `{"error": "not_found"}`. Signed out returns `401`.
