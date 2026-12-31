Before answering, agents want to read only what colleagues noted. Add `GET /tickets/:id/notes`.

It answers `200` with the ticket's internal notes and nothing else, in the order they were written (`created_at`, then `id`):

```json
{"id":4,"notes":[{"id":8,"author_id":3,"author_name":"Alan North","body":"Note on ticket 4: seen this before, check the log.","created_at":1790002700000}]}
```

Rules:

- Agents and admins may use it, for tickets of their organization; any other ticket is `404`. A ticket without notes gives an empty list.
- Customers get `403`, also for their own tickets.
