A line that was added by mistake cannot be removed. Add that.

`DELETE /invoices/:id/lines/:line_id` removes that line from that invoice and brings the invoice's total up to date. The answer is `200` with the invoice and its new total:

```json
{"id":3,"total":18200}
```

Rules:

- The invoice must be the caller's, and the line must be one of that invoice's lines. Everything else is `404` with `{"error":"not_found"}` and removes nothing: an invoice or a line that does not exist, an invoice of another user, a line that belongs to a different invoice.
- A caller who is not signed in gets `401`.
