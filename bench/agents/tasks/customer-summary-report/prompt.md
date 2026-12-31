Add a revenue summary report page for the signed-in caller: `GET /reports/summary`.

- With `Accept: application/json`: `200` with:
```json
{
  "draft_count": 33,
  "draft_total": 120000,
  "sent_count": 34,
  "sent_total": 250000,
  "paid_count": 33,
  "paid_total": 310000,
  "top_customers": [
    {"customer_id": 1, "customer_name": "Northwind", "invoice_count": 10, "total_amount": 95000}
  ]
}
```
where `top_customers` contains up to 5 of the caller's customers ordered by `total_amount DESC, customer_id ASC`.

- With `Accept: text/html`: `200` HTML page displaying the counts/totals for `draft`, `sent`, and `paid`, plus a table of the top 5 customers with customer names HTML-escaped and totals formatted as money.
- Signed out returns `401`.
