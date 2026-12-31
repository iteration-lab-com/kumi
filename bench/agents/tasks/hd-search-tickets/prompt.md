Add a search: `GET /tickets/search?q=printer`.

It answers `200` with the tickets the caller may see whose subject or text (`body`) contains `q`, newest first (`id` descending), each with the same fields as in `GET /tickets`:

```json
{"tickets":[{"id":396,"subject":"Printer label is cut off","status":"open","priority":"urgent","customer_name":"Margaret North","assignee_name":"Barbara North","created_at":1790237600000}]}
```

Rules:

- Agents and admins search their organization's tickets, a customer only the tickets they wrote.
- Upper and lower case do not matter (it is enough that this holds for the letters a to z).
- `q` is taken literally: `100%` finds the tickets with the text `100%` in them, and `_` is an underscore.
- `q` is 1 to 100 characters after trimming, otherwise (or when it is missing) `422`. `limit` is an integer from 1 to 100, default 20; anything else is `422`.
