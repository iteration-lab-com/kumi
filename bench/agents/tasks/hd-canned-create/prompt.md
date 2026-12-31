Agents type the same answers again and again. The table `canned_responses` is there, but nothing writes to it. Add `POST /canned` with the body `{"title": "Password reset", "body": "Hi {{customer_name}}, ..."}`.

It stores a canned response for the caller's organization and answers `201`:

```json
{"id":26,"title":"Password reset","body":"Hi {{customer_name}}, ..."}
```

Rules:

- Agents and admins may do it. Customers get `403`.
- `title` is 1 to 80 characters and `body` 1 to 2000, both after trimming, and they are stored trimmed. Otherwise, or when one is missing, `422`. The placeholders in the body are stored as they are.
- A title exists once per organization: another one with exactly the same title is `409` with `{"error":"title_taken"}`. Two organizations may use the same title.
