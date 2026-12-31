We promise our customers how fast a ticket is solved, and nobody can see which promises are broken. Add `GET /reports/sla-breaches`.

The table `sla_policies` says for an organization and a priority within how many hours after its creation a ticket should be closed. The ticket is due at `created_at` plus those hours. The report lists the organization's tickets that are not closed (so open and pending ones) and whose due time has passed, the one that has been due the longest first (`due_at` ascending, then `id`), all of them:

```json
{"breaches":[{"id":16,"subject":"Invoice shows the wrong amount","priority":"urgent","assignee_name":null,"due_at":1790024000000}]}
```

Rules:

- `due_at` is in Unix milliseconds, like every time in this app.
- A priority for which the organization has no policy has no due time: its tickets are never in the report.
- Agents and admins may use it. Customers get `403`.
