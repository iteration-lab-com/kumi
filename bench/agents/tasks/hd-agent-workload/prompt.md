Admins want to see how the work is spread. Add `GET /reports/workload`.

It answers `200` with every agent of the organization and how many tickets they have:

```json
{"agents":[{"id":3,"name":"Alan North","open":53,"urgent":14},{"id":5,"name":"Barbara North","open":0,"urgent":0}]}
```

- `open` counts the tickets assigned to the agent that are not closed (so open and pending ones), `urgent` how many of those have the priority `urgent`.
- Users with the role `agent` are listed, all of them, also those with nothing to do. Admins are not.
- The agent with the most open tickets comes first; with the same number, the lower `id`.

Only admins may use it. Agents and customers get `403`.
