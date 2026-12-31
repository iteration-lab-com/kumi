# Support desk — comparison app specification

A realistic multi-feature customer support product over one SQLite file: role-scoped authentication (`customer` vs `agent`), server-rendered HTML pages and JSON API, indexed prefix search, live ticket updates over Server-Sent Events (SSE), and transactional replies that atomically queue background notification jobs.

Every implementation of this app serves the same endpoints, uses the same SQLite schema and seeded rows, follows the same SQLite settings (WAL, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`), and passes the same `verify` and `check_load` checks in `app.py`.

## Authentication

As in the other comparison apps, authentication is carried by the `x-kumi-actor: <user_id>:<role>` header (a positive integer id and a role name: `customer` or `agent`).

- Missing or malformed header on a protected endpoint: `401` (`{"error":"unauthorized"}` for JSON).
- Valid header with a role not allowed by the endpoint (including any role other than `customer` or `agent`): `403` (`{"error":"forbidden"}` for JSON).
- A `customer` requesting or replying to another customer's ticket: `404` (`{"error":"not_found"}` for JSON) — never `403`.

## Schema

`schema.sql` defines four tables (`users`, `tickets`, `replies`, `notifications`) seeded deterministically by `gen_seed.py`:

- **500 users**: ids `1..=450` (`role = 'customer'`), ids `451..=500` (`role = 'agent'`).
- **10,000 tickets**: ids `1..=10000`, distributed evenly across customers (`customer_id = ((id - 1) % 450) + 1`), 80% `'open'` (`id % 5 != 0`), 20% `'closed'` (`id % 5 == 0`), each starting with `reply_count = 3`.
- **30,000 replies**: 3 replies per ticket in ascending id order.
- **0 notifications** initially: populated asynchronously by the background worker after each new reply.

**Invariant:** for every ticket, `tickets.reply_count` equals `COUNT(*)` of rows in `replies` for that ticket.

## Endpoints

### 1. `GET /ping` (public)
Returns `200 application/json` with exact body `{"ok":true}`.

### 2. `GET /tickets` (`customer` or `agent`)
Query parameters:
- `status` (optional): `"open"` or `"closed"`; any other non-empty value is `422`.
- `limit` (optional, default `20`): integer `1..=100`; otherwise `422`.

Behaviour:
- `customer`: only tickets where `customer_id = actor.id` (filtered by `status` if given).
- `agent`: all tickets (filtered by `status` if given).
- Ordered by `updated_ms DESC, id DESC`, limited to `limit`.
- Joins `users` for `customer_name`.
- JSON (`Accept: application/json`): `{"tickets":[{"id":...,"subject":...,"status":...,"reply_count":...,"updated_ms":...,"customer_name":...}]}`.
- HTML (`Accept: text/html`): server-rendered page containing the escaped subject, status, reply count, customer name, and `/tickets/:id` link for every returned ticket.

### 3. `GET /tickets/:id` (`customer` or `agent`)
- `id`: positive integer (`>= 1`), else `422` (or `404` if not found).
- `customer` sees only own ticket (`customer_id = actor.id`), else `404`. `agent` sees any ticket.
- JSON (`Accept: application/json`):
  `{"ticket":{"id":...,"customer_id":...,"subject":...,"body":...,"status":...,"reply_count":...,"created_ms":...,"updated_ms":...,"customer_name":...,"customer_email":...},"replies":[{"id":...,"author_id":...,"author_name":...,"author_role":...,"body":...,"created_ms":...}]}`
  with replies ordered by `replies.id ASC`.
- HTML (`Accept: text/html`): server-rendered ticket thread with HTML-escaped subject, body, status, customer name/email, and every reply with its author name and body.
- SSE (`Accept: text/event-stream`): opens a live stream for ticket `:id` and pushes an SSE event containing the updated reply text whenever a new reply is posted to that ticket.

### 4. `GET /search` (`agent` only)
- `customer` gets `403 forbidden`; signed-out gets `401 unauthorized`.
- Query parameter `q`: trimmed text of length `1..=100`, else `422`.
- Indexed prefix match on `tickets.subject_lower`: `subject_lower >= lower(q) AND subject_lower < prefix_end(lower(q))`, ordered by `subject_lower ASC, id DESC LIMIT 20`, joined with `users` for `customer_name`.
- JSON (`Accept: application/json`): `{"tickets":[{"id":...,"subject":...,"status":...,"reply_count":...,"updated_ms":...,"customer_name":...}]}`.
- HTML (`Accept: text/html`): server-rendered search results page with every matching ticket's escaped subject, status, customer name, and `/tickets/:id` link.

### 5. `POST /tickets/:id/replies` (`customer` or `agent`)
- JSON body `{"body":"..."}`: trimmed text `1..=2000` characters, else `422`.
- `customer` may reply only to own ticket, else `404`. `agent` may reply to any ticket.
- If `tickets.status != 'open'`: `409` with `{"error":"ticket_closed","message":"..."}`.
- In **one atomic transaction**:
  1. Insert the reply into `replies` (`created_ms = now_ms`).
  2. Update `tickets SET reply_count = reply_count + 1, updated_ms = now_ms WHERE id = :id`.
  3. Enqueue a background notification job for `(ticket_id, reply_id)`.
- After commit:
  - Push the update to any open SSE stream on `/tickets/:id`.
  - Background worker runs the notification job and inserts one row into `notifications (ticket_id, reply_id, recipient_email, sent_ms)` with `recipient_email` set to the ticket customer's email (if an agent replied) or `"support@example.com"` (if the customer replied), idempotently (`UNIQUE(reply_id)`).
- Response: `200 application/json` with `{"id":<ticket_id>,"reply_id":<reply_id>,"reply_count":<new_count>}`.

## What the harness measures

1. **Standard suite measures**: build, edit-to-check, edit-to-tested, deploy size, hand-written code, start-up time, idle memory, peak memory under load, and CPU per request on the main endpoint (`GET /tickets/:id` as HTML).
2. **Load endpoints**:
   - `1. GET /tickets?status=open&limit=20` (agent inbox HTML)
   - `2. GET /tickets/:id` (ticket thread HTML, main endpoint)
   - `3. GET /search?q=prefix` (agent prefix search HTML)
   - `4. POST /tickets/:id/replies` (transactional reply + background notification job queued)
3. **End-to-end notification throughput**: after `POST /tickets/:id/replies` finishes under load, the harness waits until every queued notification row has been written to `notifications` and records `notifications_per_second` (`COUNT(*)` divided by `(MAX(sent_ms) - MIN(created_ms)) / 1000`).
