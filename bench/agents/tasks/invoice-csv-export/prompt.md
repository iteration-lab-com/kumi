Add a CSV export endpoint for the caller's invoices: `GET /invoices/export.csv`.

Optional query parameter:
- `status`: one of `draft`, `sent`, `paid` (otherwise `422`)

Response:
- `200` with `Content-Type: text/csv` (charset optional) and `Content-Disposition: attachment; filename="invoices.csv"`.
- Header row: `id,customer_name,status,total,created_ms`
- One row per owned invoice matching the filter, ordered by `invoices.id DESC`.
- Properly RFC 4180 quoted (quotes inside fields doubled).
- Spreadsheet formula injection protection: any text cell starting with `=`, `+`, `-`, `@`, tab, or CR must be neutralized (e.g. prefixed with `'`) so spreadsheet apps cannot execute formulas.
- Signed out returns `401`.
