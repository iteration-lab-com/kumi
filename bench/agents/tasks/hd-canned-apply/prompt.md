Add `POST /tickets/:id/apply-canned` with the body `{"canned_id": 3}`: it answers the ticket with a canned response.

It adds a reply by the caller to the ticket, one the customer can see. Its text is the body of the canned response with these placeholders filled in:

| Placeholder | Becomes |
|---|---|
| `{{customer_name}}` | the name of the ticket's customer |
| `{{agent_name}}` | the caller's name |
| `{{ticket_id}}` | the ticket's id |

The answer is `201` with the reply as it was stored:

```json
{"id":4001,"ticket_id":2,"body":"Hi Margaret North, we have sent you a new reset link. Kind regards, Grace North"}
```

Rules:

- Every occurrence is filled in. Names go in exactly as they are, whatever signs they contain, and a placeholder that is part of a name is not filled in. Anything else in double braces is left as it is.
- Agents and admins may do it, for tickets of their organization. Customers get `403`.
- A ticket or a canned response that does not exist or belongs to another organization is `404`. A missing or mistyped `canned_id` is `422`.
- A closed ticket takes no replies: `409` with `{"error":"ticket_closed"}`.
