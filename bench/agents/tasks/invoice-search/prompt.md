Add a search endpoint for the caller's invoices: `GET /invoices/search`.

Query parameters (all optional):
- `q`: text (trimmed, max 100 chars) — case-insensitive substring match against the customer's `name`
- `status`: one of `draft`, `sent`, `paid`
- `min_total`: integer >= 0
- `max_total`: integer >= 0
- `limit`: integer 1..100 (default `20`)

Results are ordered by `invoices.id DESC` and scoped to the signed-in caller (`owner_id`).

- With `Accept: application/json`: `200` with:
```json
{"invoices": [{"id": 100, "status": "sent", "total": 5000, "created_ms": 1790000000000, "customer_name": "Northwind"}]}
```
- With `Accept: text/html`: `200` HTML page displaying matching invoices (customer names HTML-escaped).
- Invalid `status`, negative `min_total`/`max_total`, or out-of-range `limit` returns `422`. Signed out returns `401`.
