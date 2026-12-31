Invoices need a due date.

- Every invoice gets `due_ms`: a time in milliseconds since 1970, like `created_ms`. For the invoices that exist today it is 30 days after they were created (`created_ms + 2592000000`). No invoice may be without one.
- `GET /invoices/:id` returns it inside `invoice`, and `GET /invoices` returns it for each invoice in the list: `"due_ms":1792592001000`.
- The invoice page shows it as a calendar date in UTC, written `YYYY-MM-DD`: for example `Due 2026-10-22`.
- `PUT /invoices/:id/due` with a JSON body `{"due_ms": 1795000000000}` changes it, and answers `200` with `{"id": 1, "due_ms": 1795000000000}`. The value is required, must be a number, and must not be earlier than the invoice's `created_ms`; otherwise `422`. An invoice that is not the caller's is `404`, and a caller who is not signed in gets `401`.

Everything that is in the database today has to still be there afterwards.
