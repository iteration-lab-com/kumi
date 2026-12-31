Users can add lines to an invoice, but there is no way to create an invoice. Add one.

`POST /invoices` with a JSON body `{"customer_id": 7}` creates an invoice for that customer, owned by the caller. A new invoice is a draft, has a total of 0, and records the time it was created (milliseconds since 1970, like the others). The answer is `200` with:

```json
{"id":10001,"status":"draft","total":0,"created_ms":1790010001000}
```

Rules:

- The customer must be one of the caller's own. A customer that does not exist, or that belongs to someone else, is `404` with `{"error":"not_found"}`, and nothing is created.
- `customer_id` is required and must be a number. A body without it, or with something that is not a number, is `422`.
- A caller who is not signed in gets `401`, as everywhere else.

The new invoice appears at the top of its owner's list, and can be fetched and given lines like any other.
