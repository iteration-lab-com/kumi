Agents need to pick from the canned responses. Add `GET /canned`.

It answers `200` with all canned responses of the caller's organization, in alphabetical order of their titles:

```json
{"canned":[{"id":1,"title":"Ask for a screenshot","body":"Hi {{customer_name}}, could you send us a screenshot of what you see?"}]}
```

Agents and admins may use it. Customers get `403`. An organization that has none gets an empty list.
