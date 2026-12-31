Add recurring invoice templates that can be materialized into draft invoices on demand.

### 1. Create a recurring template

`POST /recurring` with JSON:
```json
{"customer_id": 1, "description": "Monthly retainer", "quantity": 1, "unit_price": 50000, "interval_days": 30}
```
- `description`: trimmed, 1..200 chars; `quantity`: 1..1000; `unit_price`: 0..10000000; `interval_days`: 1..365 (`422` otherwise).
- `customer_id` must exist and belong to the caller (`404` `{"error": "customer_not_found"}` otherwise).
- Sets `next_run_ms` to the current timestamp (`now`).
- Returns `200` with `{"id": 1, "customer_id": 1, "description": "Monthly retainer", "quantity": 1, "unit_price": 50000, "interval_days": 30, "next_run_ms": ...}`.

### 2. List caller's recurring templates

`GET /recurring` returns `200` JSON `{"templates": [...]}` (oldest first by `id ASC`, scoped to caller), each containing `id`, `customer_id`, `customer_name`, `description`, `quantity`, `unit_price`, `interval_days`, `next_run_ms`.

### 3. Materialize a template into a draft invoice

`POST /recurring/:id/run`:
- Creates a new `draft` invoice for the template's `customer_id` with one line (`description`, `quantity`, `unit_price`) and `total = quantity * unit_price`.
- Advances `next_run_ms` by `interval_days * 86400000`.
- Returns `200` with `{"template_id": 1, "invoice_id": 10001, "total": 50000, "next_run_ms": ...}`.
- Another user's or missing template returns `404` with `{"error": "not_found"}`. Signed out on any endpoint returns `401`.
