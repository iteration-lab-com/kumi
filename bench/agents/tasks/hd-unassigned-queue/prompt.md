Agents need to see what nobody has picked up yet. Add `GET /queues/unassigned`.

It answers `200` with the organization's tickets that are `open` and have no assignee, in the order in which they should be picked up: the most urgent priority first (`urgent`, `high`, `normal`, `low`), and among tickets of the same priority the one created first; if even that is the same, the lower `id`.

```json
{"tickets":[{"id":16,"subject":"Invoice shows the wrong amount","priority":"urgent","customer_name":"Margaret North","created_at":1790009600000}]}
```

Rules:

- Agents and admins may use it. Customers get `403`.
- Pending and closed tickets are not in the queue.
- `limit` is an integer from 1 to 100, default 20; anything else is `422`.
