When something is on fire an agent should be able to escalate a ticket. Add `POST /tickets/:id/escalate` with the body `{"reason": "The whole shop is down"}`.

It does two things together: it sets the ticket's priority to `urgent`, and it adds an internal note by the caller to the ticket with the text `Escalated: ` followed by the reason. The answer is `200` with the ticket's new priority and the id of the note:

```json
{"id":2,"priority":"urgent","note_id":4001}
```

Rules:

- Agents and admins may do it, for tickets of their organization. Customers get `403`, and they never see the note.
- `reason` is 1 to 500 characters after trimming; otherwise `422`.
- A closed ticket is `409` with `{"error":"ticket_closed"}`. One that is urgent already is `409` with `{"error":"already_urgent"}`.
