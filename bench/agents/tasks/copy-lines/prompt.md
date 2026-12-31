Users often bill the same things again. Let them copy the lines of one invoice into another.

`POST /invoices/:id/lines/copy` with a JSON body `{"from": 42}` appends a copy of every line of invoice 42 to invoice `:id`, in the same order, and brings the total of `:id` up to date. Invoice 42 is not changed. The answer is `200` with:

```json
{"id":3,"copied":3,"total":41300}
```

where `copied` is the number of lines that were copied (it can be 0).

- `from` is required and must be a number, and it must not be the invoice itself: otherwise `422`.
- An invoice that does not exist is `404` with `{"error":"not_found"}`.
- A caller who is not signed in gets `401`.

As everywhere in this app, users work with their own invoices only.
