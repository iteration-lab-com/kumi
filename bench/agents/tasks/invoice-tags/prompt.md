Add tagging to invoices and allow filtering the invoice list by tag.

### 1. Replace an invoice's tags

`PUT /invoices/:id/tags` with JSON `{"tags": ["Urgent", "  q4 ", "urgent"]}` replaces all tags on the caller's invoice.

Normalization & rules:
- Each tag is trimmed and converted to lowercase; duplicates are removed; the resulting list is sorted alphabetically.
- Maximum `10` tags in the input list (`422` if more than 10).
- Each tag must be 1..30 characters after trimming (`422` if blank or >30 chars).
- An empty list `{"tags": []}` clears all tags on the invoice.
- Returns `200` with `{"id": 1, "tags": ["q4", "urgent"]}`.
- Another user's or missing invoice returns `404` with `{"error": "not_found"}`. Signed out returns `401`.

### 2. Filter the invoice list by tag

Extend `GET /invoices` with an optional query parameter `tag` (trimmed, lowercased, max 30 chars):
- When `tag` is omitted, `GET /invoices` behaves identically to SPEC.md.
- When `tag` is provided (e.g. `GET /invoices?tag=Urgent&limit=20`), return only the caller's invoices carrying that tag (case-insensitive), newest first (`id DESC`), respecting `limit`.
