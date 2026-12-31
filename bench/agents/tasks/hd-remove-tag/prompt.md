A tag that was put on the wrong ticket cannot be removed. Add `DELETE /tickets/:id/tags/:tag`, where `:tag` is the tag's name.

It takes that tag off that ticket and answers `200` with the tags the ticket still has, in alphabetical order:

```json
{"id":2,"tags":["bug"]}
```

Rules:

- Agents and admins may do it, for tickets of their organization. Customers get `403`.
- The tag itself stays, and so do the other tickets that have it.
- A tag that is not on the ticket is `404`, whether or not the organization has a tag of that name.
