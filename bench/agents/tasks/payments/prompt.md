We need to record payments on invoices.

`POST /invoices/:id/payments` with a JSON body `{"amount": 2500}` records a payment of that many cents on the caller's invoice. The answer is `200` with:

```json
{"id":1,"payment_id":17,"paid":2500,"status":"sent"}
```

where `paid` is the sum of all payments recorded on the invoice, this one included, and `status` is the invoice's status after the payment.

Rules:

- Only an invoice with the status `sent` takes payments. Any other status is `409` with `{"error":"not_payable"}`.
- An invoice is never paid more than its total. A payment that would take `paid` above the total is `409` with `{"error":"overpaid"}` and is not recorded.
- When `paid` reaches the total exactly, the invoice's status becomes `paid`.
- `amount` is required and must be a number of at least 1: otherwise `422`.
- An invoice that is not the caller's is `404` with `{"error":"not_found"}`. A caller who is not signed in gets `401`.
