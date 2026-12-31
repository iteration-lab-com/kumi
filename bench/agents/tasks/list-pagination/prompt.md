The invoice list only ever returns the newest invoices: a client cannot get to the older ones. Add paging to `GET /invoices`.

- A new optional query parameter, `before`: an invoice id. Only invoices with a smaller id are returned. It follows the same rules as `limit`: a whole number, at least 1; anything else is `422`.
- The answer gets a second field, `next_before`: the value to send as `before` to get the following page, or `null` when there are no older invoices left.

```json
{"invoices":[{"id":100,"status":"sent","total":12300,"created_ms":1790000100000,"customer_name":"Customer 10"}],"next_before":100}
```

`limit`, the order (newest first) and the fields of each invoice stay as they are. Following `next_before` from page to page until it is `null` returns each of the caller's invoices exactly once.
