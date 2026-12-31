Add `GET /reports/summary`: the organization's tickets in numbers.

```json
{"tickets":400,"by_status":{"open":240,"pending":80,"closed":80},"by_priority":{"low":100,"normal":100,"high":100,"urgent":100},"avg_replies":1.92}
```

- `tickets` is the number of all tickets, `by_status` and `by_priority` how many there are of each. Every status and every priority is always there, with 0 when there is none.
- `avg_replies` is the number of replies per ticket over all tickets, internal notes included, rounded to two decimals. It is 0 for an organization without tickets.

Agents and admins may use it. Customers get `403`.
