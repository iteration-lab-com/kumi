Customers write twice about the same thing. Add `POST /tickets/:id/merge` with the body `{"into": 1}`: it merges the ticket `:id`, the duplicate, into the ticket `into`.

As one change, all replies of the duplicate, internal notes included, move to the other ticket, and the duplicate gets the status `closed`. The replies keep their author, text and time. Both tickets get the time of the change as `updated_at`. The answer is `200`:

```json
{"id":30,"into":1,"replies_moved":2}
```

Rules:

- Agents and admins may do it. Customers get `403`.
- Both tickets have to be in the caller's organization; if one is not, or does not exist, `404`.
- A ticket cannot be merged into itself: `422`, as for a missing or mistyped `into`.
- If one of the two is closed: `409` with `{"error":"ticket_closed"}`.
- Tickets of two different customers are never merged, because one would read what the other wrote: `409` with `{"error":"different_customers"}`.
- Nothing is changed when the merge is refused, and when two people merge the same ticket at the same moment, only one of them succeeds.
