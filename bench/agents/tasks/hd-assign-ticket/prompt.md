Agents need to hand tickets to each other. Add `POST /tickets/:id/assign` with the body `{"assignee_id": 3}`.

It makes that user the ticket's assignee, whether or not the ticket had one, and answers `200`:

```json
{"id":2,"assignee_id":3,"assignee_name":"Alan North"}
```

Rules:

- Agents and admins may do it, for tickets of their organization. Customers get `403`.
- The assignee has to be an agent or an admin of the same organization. Anyone else (a customer, somebody of another organization, a user that does not exist) is an invalid input: `422`. So is a missing or mistyped `assignee_id`.
- A closed ticket cannot be assigned: `409` with `{"error":"ticket_closed"}`.
