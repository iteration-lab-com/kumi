Add invoice lifecycle actions to send and void invoices.

### 1. Send a draft invoice

`POST /invoices/:id/send` marks the caller's `draft` invoice as `sent` and returns `200` with:

```json
{"id": 3, "status": "sent"}
```

Rules:
- Only `draft` invoices can be sent. If the invoice's status is not `draft`, return `409` with `{"error": "invalid_status"}`.
- A draft invoice with zero lines cannot be sent: return `409` with `{"error": "empty_invoice"}`.
- Another user's or missing invoice returns `404` with `{"error": "not_found"}`. Signed out returns `401`.

### 2. Void an unpaid invoice

`POST /invoices/:id/void` marks the caller's `draft` or `sent` invoice as `void` and returns `200` with:

```json
{"id": 1, "status": "void"}
```

Rules:
- Only `draft` or `sent` invoices can be voided. A `paid` or already `void` invoice returns `409` with `{"error": "invalid_status"}`.
- Another user's or missing invoice returns `404` with `{"error": "not_found"}`. Signed out returns `401`.
