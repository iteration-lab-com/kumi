# webhooks-out

Outgoing webhooks for a Kumi app: a user registers addresses of theirs, your scripts say what happened, and a job delivers each event to each endpoint that wants it, signed, with retries, and a log the user can read. The files are yours now: this folder (`components/webhooks-out/`) is only the copy they were made from.

## What was added

| Script | Route | What it does |
|---|---|---|
| `webhooks_out/endpoints` | `GET /webhooks` | The caller's endpoints, each with its signing secret, and the form that adds one. |
| `webhooks_out/add_endpoint` | `POST /webhooks` | Registers a public https address and makes its secret. At most ten per user. |
| `webhooks_out/remove_endpoint` | `POST /webhooks/:id/remove` | Stops an endpoint and gives up what still waited for it. |
| `webhooks_out/send_test` | `POST /webhooks/test` | Queues the event `ping` for the caller's endpoints. The pattern to copy. |
| `webhooks_out/deliver` | a job | Delivers the delivery that has waited longest; a failure waits 1 minute, 5, 30, 2 hours, 12 hours, then is given up. |
| `webhooks_out/deliveries` | `GET /webhooks/:id/deliveries` | What was sent to one endpoint and how it went, fifty to a page. |

Tables (at the end of `schema.sql`): `webhook_endpoints` and `webhook_deliveries`.

## What it reaches

`webhooks_out/deliver` declares `http = [{ host = "*", ... }]`: any host, because the addresses are your users'. That is the widest reach a script can have, so:

- the server sends to no address under `"*"` that names this machine or a private network (`localhost`, `10.x`, `192.168.x`, `169.254.x`, a name without a dot, a name with a dot at its end, names under `.internal`, `.local`, `.svc`, `.corp` and the like), and `add_endpoint` refuses such an address when it is registered;
- a public name that *resolves* to such an address is refused too: when a delivery is sent, the server resolves the name once, refuses it if any of its addresses is inside (IPv6 forms included), and connects to the address it checked, so a name cannot answer one thing to the check and another to the connection. What is left: your server's own view of "inside". If it can reach things by public addresses that the internet should not (an allow-listed admin of another service), run deliveries where it cannot;
- **what a user learns about an address they registered is one of two things**: `answered <status>` when a server outside answered, and `no answer` for everything else. An address that was refused because it leads inside, a name that does not exist, a closed port, a certificate that was not accepted and a timeout all read `no answer` on the deliveries page; which of them it was is in the server's log only. A user cannot use the log of their deliveries to find out which hosts exist inside your network;
- no secret of the app is ever sent with a delivery: the `"*"` entry cannot carry one.

## After adding

1. Say what happens: add the query and two lines to each script after which endpoints should hear something (below).
2. Link to `/webhooks` from your layout.
3. Give your users the section "What a receiver checks".

## Sending an event from a script

In the script's `spec.toml`: `"webhook_deliveries"` under `write`, `"webhook_endpoints"` under `read`, `jobs = ["webhooks_out/deliver"]`, and the query:

```toml
[query.queue]
sql = "INSERT INTO webhook_deliveries (endpoint_id, event, payload, created_ms, next_ms) SELECT id, :event, :payload, :now, :now FROM webhook_endpoints WHERE user_id = :user_id AND disabled_ms IS NULL AND (events = '*' OR (',' || events || ',') LIKE :wanted)"
args = { event = "text", payload = "text", now = "int", user_id = "int", wanted = "text" }
returns = "exec"
```

In its `body.rs`, after the change the event is about (the lines between the marks in `scripts/webhooks_out/send_test/body.rs`):

```rust
let (event, data) = ("invoice.paid", format!("{{\"invoice\":{}}}", invoice.id));
if cx.db.queue(event, &data, cx.now, cx.actor.id, &format!("%,{event},%"))? > 0 {
    cx.jobs.webhooks_out_deliver(0);
}
```

- `data` is JSON text you build (`json_text(&text)` for a text). The deliveries are rows of the script's own transaction and the job is queued with it: a call that fails sends nothing, and a call that commits has its events on record before anything is sent.
- The third argument of `queue` is whose endpoints hear it: the user the event belongs to.
- An event's name is a short fixed word (`invoice.paid`); users choose events by it.

## What a receiver checks

Every delivery is a `POST` with a JSON body `{"id": 17, "event": "invoice.paid", "created": 1800000000, "data": {...}}` and two headers:

```
x-webhook-timestamp: 1800000000
x-webhook-signature: sha256=<hex of HMAC-SHA-256 of "<timestamp>.<body>" under the endpoint's secret>
```

A receiver computes the same HMAC over the timestamp, a dot and the body exactly as received, compares, and refuses a timestamp more than a few minutes old. A receiver written with Kumi declares it and writes no code for it:

```toml
[webhook]
secret = "PARTNER_WEBHOOK_SECRET"
scheme = "hmac-sha256"
header = "x-webhook-signature"
prefix = "sha256="
timestamp = "x-webhook-timestamp"
```

A delivery may arrive twice (a try whose answer was lost is tried again): `id` is the same both times.

## What is safe to change

- The pauses between tries (`WAITS`), the limit of ten endpoints, the shape of the body, the page.
- Events for a team instead of a user: give `webhook_endpoints` a `team_id` and ask for it in `queue`.
- A button that sends a failed delivery again: an action that sets `state = 'waiting'`, `next_ms = :now` and queues the job.

Keep: the signature over time and body, the `"*"` entry without a secret, the check of an address in `add_endpoint`, `user_id = :user_id` wherever an endpoint is read for its owner, and one delivery per run of the job (a slow endpoint then holds up one run, not the queue).
