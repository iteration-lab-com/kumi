We need customer account statements and the ability to archive inactive customers.

### 1. Schema change

Add a nullable integer column `archived_ms` to `customers` (existing rows start with `NULL`). This must migrate cleanly on an existing database.

### 2. Customer statement (JSON and HTML)

`GET /customers/:id/statement` (optional query parameter `status=draft|sent|paid`) returns the statement for one of the caller's customers, with their invoices newest first (`id DESC`).

- With `Accept: application/json`: `200` with:

```json
{
  "customer": {"id": 1, "name": "Northwind", "email": "billing@northwind.example", "archived_ms": null},
  "count": 10,
  "total": 250000,
  "paid": 90000,
  "outstanding": 100000,
  "invoices": [
    {"id": 91, "status": "sent", "total": 15000, "created_ms": 1790000000000}
  ]
}
```

where `count`, `total`, `paid` (sum of `total` of `paid` invoices), and `outstanding` (sum of `total` of `sent` invoices) are computed over the returned (filtered) invoice set.
- With `Accept: text/html`: `200` server-rendered HTML page showing the customer's name (HTML-escaped), email, totals, and invoices.
- If `status` is provided and is not one of `draft`, `sent`, `paid`: `422`.
- Another user's or missing customer: `404` with `{"error": "not_found"}`. Signed out: `401`.

### 3. Archive a customer

`POST /customers/:id/archive` archives one of the caller's customers by setting `archived_ms` to the current timestamp in milliseconds. Returns `200`:

```json
{"id": 9001, "archived": true}
```

Rules:

- If the customer is already archived (`archived_ms IS NOT NULL`): `409` with `{"error": "already_archived"}`.
- If the customer has any invoice with status `draft` or `sent`: `409` with `{"error": "has_open_invoices"}` and leaves `archived_ms` `NULL`.
- Another user's or missing customer: `404` with `{"error": "not_found"}`. Signed out: `401`.
