Our accountants need to read invoices without being able to change them.

An accountant signs in like a user, but with the role `accountant` instead of `user`: the caller header is `x-kumi-actor: <id>:accountant`.

- An accountant can read every invoice, whoever owns it. `GET /invoices/:id` works for any invoice, as JSON and as the page, and `GET /invoices` lists the newest invoices of all users (same `limit`, same order, same fields).
- An accountant can change nothing. Adding a line is `403` with `{"error":"forbidden"}`, whatever the invoice.
- For users nothing changes: they see and change their own invoices only.
- Any role other than `user` or `accountant` counts as not signed in: `401`, on every endpoint that needs a caller.
