Agents want to label tickets. Add `POST /tickets/:id/tags` with the body `{"name": "billing"}`.

It puts the tag of that name on the ticket. The organization's tag is used when there is one, otherwise it is created. The answer is `200` with all tags the ticket has now, in alphabetical order:

```json
{"id":2,"tags":["billing","bug"]}
```

Rules:

- Agents and admins may do it, for tickets of their organization, whatever the ticket's status. Customers get `403`.
- The name is trimmed and put into lower case first: ` Billing ` is the tag `billing`. It then has to have 1 to 40 characters, all of them letters `a` to `z`, digits or hyphens; otherwise `422`.
- Tagging a ticket with a tag it already has changes nothing and is still `200` with the same answer, also when several people do it at the same moment.
- Another organization's tag of the same name is a different tag.
