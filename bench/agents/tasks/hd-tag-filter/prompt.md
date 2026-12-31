Agents want to see everything with a certain tag. Add `GET /tags/:tag/tickets`, where `:tag` is the tag's name.

It answers `200` with the organization's tickets that have the tag, newest first (`id` descending), all of them, each with the same fields as in `GET /tickets`:

```json
{"tag":"billing","tickets":[{"id":397,"subject":"How do I add a colleague?","status":"open","priority":"urgent","customer_name":"Ken North","assignee_name":null,"created_at":1790238200000}]}
```

Rules:

- Agents and admins may use it. Customers get `403`.
- `?status=open` (or `pending`, `closed`) keeps the tickets with that status; any other value is `422`.
- A tag that no ticket has gives an empty list. A tag the organization does not have is `404`, also when another organization has one of that name.
