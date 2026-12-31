There is no way to close a ticket. Add `POST /tickets/:id/close` (no body).

It sets the ticket's status to `closed` and answers `200` with the ticket's new state, `updated_at` being the time it was closed:

```json
{"id":2,"status":"closed","updated_at":1790300000000}
```

Rules:

- Agents and admins may close every ticket of their organization, a customer the tickets they wrote. Any other ticket is `404`.
- An open or a pending ticket can be closed. One that is closed already is `409` with `{"error":"already_closed"}` and keeps its `updated_at`.
