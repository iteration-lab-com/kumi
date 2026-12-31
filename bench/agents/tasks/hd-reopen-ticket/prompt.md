Customers sometimes find that their problem is not solved after all. Add `POST /tickets/:id/reopen` (no body).

It sets a closed ticket back to `open` and answers `200` with the ticket's new state:

```json
{"id":4,"status":"open","updated_at":1790300000000}
```

Everything else about the ticket stays as it was, its assignee and its priority included; `updated_at` is the time it was reopened.

Rules:

- Agents and admins may reopen every ticket of their organization, a customer the tickets they wrote. Any other ticket is `404`.
- A ticket that is not closed, so an open or a pending one, is `409` with `{"error":"not_closed"}`.
