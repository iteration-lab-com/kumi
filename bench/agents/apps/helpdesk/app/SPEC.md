# The helpdesk app

A support desk that several organizations share. Customers write tickets, agents answer them, and every organization sees only its own.

## Who is calling

Every request but `GET /ping` carries one header: `x-kumi-actor: <user id>:<role>`. It is trusted: the id is a row of `users` and the role is that user's. No header means nobody is signed in.

| Role | Sees |
|---|---|
| `customer` | the tickets they wrote themselves (`tickets.customer_id`) |
| `agent` | every ticket of their organization |
| `admin` | the same as an agent, and what is meant for admins only |

- Signed out: `401 {"error":"unauthorized"}`.
- A role that may not use an endpoint at all, any other role than these three included: `403 {"error":"forbidden"}`.
- A ticket the caller may not see (another customer's, another organization's) is answered like one that does not exist: `404 {"error":"not_found"}`. The same goes for every other row of another organization.
- An input that is missing, mistyped or out of range: `422 {"error":"invalid"}`.
- An action the state of the ticket does not allow: `409` with an error code of its own.

An error is JSON with at least the field `error`; more fields are allowed. For a page only the status of an error is fixed. The caller is checked first (`401`, then `403`), and a refused request changes nothing.

## Data

`schema.sql` has the tables. All times are integers: Unix time in milliseconds.

- `users`: `role` is `customer`, `agent` or `admin`. A user belongs to one organization.
- `tickets`: `status` is `open`, `pending` or `closed`; `priority` is `low`, `normal`, `high` or `urgent`. `customer_id` is who wrote it, `assignee_id` the agent or admin who has it, or null. Whatever changes a ticket, a new reply included, sets its `updated_at` to the time of the change.
- `replies`: an answer to a ticket. One with `internal` set is a note among agents and admins: **a customer is never shown one**.
- `tags` and `ticket_tags`: labels, each organization has its own; a name exists once per organization.
- `canned_responses`: answers that agents use again; a title exists once per organization.
- `sla_policies`: how many hours after it was created a ticket of a priority should be closed. A priority without a row has no such limit.

## Endpoints

| # | Request | Who | Success |
|---|---|---|---|
| 1 | `GET /ping` | anyone | `200 {"ok":true}` |
| 2 | `GET /tickets?status=S&limit=N` | all three roles | the newest tickets the caller sees |
| 3 | `GET /tickets/:id` | all three roles | the ticket with its replies, as JSON or as a page |
| 4 | `POST /tickets` | customers | the new ticket |
| 5 | `POST /tickets/:id/replies` | all three roles | the new reply |

**2. The list.** Newest first (`id` descending). `status` keeps one status; `limit` is an integer from 1 to 100, default 20.

```json
{"tickets":[{"id":400,"subject":"Cannot sign in","status":"open","priority":"urgent","customer_name":"Radia North","assignee_name":null,"created_at":1790240000000}]}
```

**3. One ticket.** The replies are in the order they were written (`created_at`, then `id`). A customer gets the ticket without its internal notes.

```json
{"ticket":{"id":2,"subject":"Invoice shows the wrong amount","body":"Last month's invoice has the old price on it.","status":"open","priority":"low","customer_id":7,"customer_name":"Margaret North","assignee_id":2,"assignee_name":"Grace North","created_at":1790001200000,"updated_at":1790001500000},"replies":[{"id":3,"author_id":7,"author_name":"Margaret North","body":"One more thing about ticket 2: it started this week.","internal":false,"created_at":1790001320000}]}
```

With `Accept: text/html` the same as a page: a heading with the number and the subject, the status, the priority, the customer, the assignee, the text of the ticket, and every reply with its author. An internal note is marked as one. All text is HTML-escaped.

**4. A new ticket.** Body `{"subject": text, "body": text, "priority": text}`. `subject` is 1 to 200 characters after trimming and `body` 1 to 5000, both stored trimmed; `priority` may be left out and is then `normal`. The ticket is the caller's, in the caller's organization, open and assigned to nobody. The answer is `201`:

```json
{"id":2001,"status":"open","priority":"normal"}
```

**5. A new reply.** Body `{"body": text, "internal": bool}`. `body` is 1 to 5000 characters after trimming, stored trimmed; `internal` may be left out and is then false. A customer who asks for an internal reply gets `403`. A closed ticket takes no replies: `409 {"error":"ticket_closed"}`. The answer is `201`:

```json
{"id":4001,"ticket_id":2,"internal":false}
```
