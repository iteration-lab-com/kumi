Add an endpoint to merge a duplicate customer into a surviving customer: `POST /customers/:source_id/merge`.

Request JSON body: `{"target_id": 2}`

Behavior:
- Reassigns all invoices whose `customer_id = source_id` (and `owner_id = caller`) to `target_id`.
- Deletes the `source_id` customer row.
- Both steps execute atomically in a single transaction.
- Returns `200` with:

```json
{"source_id": 10, "target_id": 9, "invoices_moved": 10}
```

Rules:
- If `source_id == target_id`, return `422`.
- If either `source_id` or `target_id` does not exist or belongs to another user, return `404` with `{"error": "not_found"}` and change nothing.
- Signed out returns `401`.
