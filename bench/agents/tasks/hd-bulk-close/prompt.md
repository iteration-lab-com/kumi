Agents want to clean up after an incident. Add `POST /tickets/bulk-close` with the body `{"ids": [1, 2, 5]}`.

It closes all those tickets together, as one change, and answers `200` with how many tickets were closed:

```json
{"closed":3}
```

All of them get the status `closed` and the time of the change as `updated_at`. It is all or nothing: when one of them cannot be closed, none is.

Rules:

- Agents and admins may do it. Customers get `403`.
- `ids` is a list of 1 to 100 whole numbers; anything else is `422`. An id that is in the list more than once counts once.
- If one of the tickets does not exist or belongs to another organization: `404`.
- If one of them is closed already: `409` with `{"error":"already_closed"}`. (When a list has both kinds, either answer is fine.)
