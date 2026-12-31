We need to send multiple draft invoices at once and view a summary of invoices by status.

### 1. Bulk send draft invoices

`POST /invoices/bulk-send` with JSON body `{"ids": [3, 6, 9]}` atomically transitions all listed invoices from `draft` to `sent` in a single database transaction. The answer is `200` with:

```json
{"sent": [3, 6, 9], "count": 3}
```

where `sent` is the list of invoice ids sorted in ascending order and `count` is how many were sent.

Rules:

- `ids` is required and must be a non-empty array of between 1 and 50 distinct positive integers (no duplicates, no zero/negative numbers, no non-integers). Otherwise `422`.
- All-or-nothing atomicity: if ANY id in `ids` fails validation below, the entire request fails and **zero** invoices are changed:
  - If any id does not exist or belongs to another user: `404` with `{"error": "not_found"}`.
  - If any id does not have status `draft`: `409` with `{"error": "not_draft"}`.
  - If any id has `total <= 0`: `409` with `{"error": "empty_invoice"}`.
- A caller who is not signed in gets `401`.

### 2. Status summary (JSON and HTML)

`GET /invoices/summary` returns the counts and total cents of the caller's own invoices grouped by status (`draft`, `sent`, `paid`).

- With `Accept: application/json`: `200` with:

```json
{
  "draft_count": 34,
  "draft_total": 125000,
  "sent_count": 34,
  "sent_total": 210000,
  "paid_count": 33,
  "paid_total": 180000
}
```

- With `Accept: text/html`: `200` server-rendered HTML page displaying the counts and totals for `draft`, `sent`, and `paid`.
- A caller who is not signed in gets `401`.
