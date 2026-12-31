# Capabilities

What a script can turn on beyond the core, and what a server can turn on around it. Each is off until asked for, and a script that does not ask is compiled and run exactly as before: nothing here costs a script that does not use it.

| Capability | Turned on by | Adds |
|---|---|---|
| [Passwords](#passwords) | `[effects] password = true` in a script | `cx.password` |
| [Requests to other servers](#requests-to-other-servers) | `[effects] http = ["<host>", ...]` in a script | `cx.http` |
| [Rate limits](#rate-limits) | `limit = "10/minute per actor"` in a script | `429` before the script runs |
| [Who a key is](#which-api-key-is-calling) | a third column in the `[api_keys]` query; `actor = "key"` in a script | `cx.actor.key_id` |
| [Sandboxed pages](#sandboxed-pages) | `sandbox = true` on a page | headers that seal it off |
| [ETags and conditional GETs](#etags-and-conditional-gets) | always for static files; `KUMI_ETAG=1` on the server for pages and JSON | `ETag`, `304` |
| [Compression](#compression) | on by default for public answers (`KUMI_GZIP=0` off, `KUMI_GZIP=1` all) | `Content-Encoding: gzip` for text answers of 1 KiB and more |

`kumi show <shard>/<name>` prints the methods a script has.

## Passwords

```toml
[input]
email = { type = "text", max = 200 }
password = { type = "text", min = 8, max = 200, secret = true }   # never written down (E082 without the mark)

[effects]
write = ["users"]
session = true
password = true
```

| In the body | What it does |
|---|---|
| `cx.password.hash(&input.password) -> String` | The string to store. Never store or log the password itself. |
| `cx.password.verify(&input.password, &user.password_hash) -> bool` | Whether this is the password the stored string was made from. A string that is not a hash (an empty column) is `false`. |
| `cx.password.verify_absent(&input.password) -> bool` | Always `false`, after doing the work of a `verify`. Call it when there is no such user, so that "no such account" takes as long as "wrong password". |
| `cx.password.outdated(&user.password_hash) -> bool` | The stored string was made at a lower cost than new ones get. After a successful `verify`, store `hash(password)` in its place. |

**What it is.** scrypt (RFC 7914) with N = 2^15, r = 8, p = 1, a 16-byte salt and a 32-byte result, written in safe Rust in the runtime on its own SHA-256; no dependency was added. It is tested against the RFC's published vectors for PBKDF2-HMAC-SHA-256, Salsa20/8 and scrypt. A stored value says how it was made, in the PHC string form:

```
$scrypt$ln=15,r=8,p=1$<salt, base64 without padding>$<hash, base64 without padding>
```

`ln` is the base-2 logarithm of N. Verifying reads the cost from the stored string, so raising the cost later does not lock anyone out: old hashes keep verifying, `outdated` says which they are, and a sign-in script can replace each at that user's next sign-in. The comparison of the two hashes takes the same time wherever they differ.

**What it costs.** One `hash`, `verify` or `verify_absent` takes 32 MiB of memory and about 55 ms of one core (measured on an Apple M4, release build; 85 ms in the build `kumi serve` runs). That is the point of it, and it is also the most expensive thing a script can do: a server answers at most about 18 sign-ins per second and core, and each one running holds 32 MiB. Put a [rate limit](#rate-limits) on scripts that take a password. `KUMI_PASSWORD_COST` sets `ln` for new hashes, from 10 to 20; each step doubles memory and time. 17 (128 MiB, about 230 ms) is the first scrypt setting in OWASP's password storage cheat sheet; the default of 15 is lower than that on purpose, for a server that runs several requests per core at once and holds the memory of every hash in flight.

**The transaction opens late in such a script.** A script that declares `password = true` opens its transaction at its first query, not before the body runs. So hash first and query after:

```rust
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let password_hash = cx.password.hash(&input.password);   // no transaction is open yet
    if cx.db.user_by_email(&input.email)?.is_some() {         // it opens here
        return Err(Error::EmailTaken);
    }
    let user_id = cx.db.insert_user(&input.email, &input.name, &password_hash)?;
    cx.session.sign_in(user_id, "user");
    Ok(Output { user_id })
}
```

On SQLite a script that writes holds the one writer's place from its first query to its commit. A hash made after the first query keeps every other writer waiting for those 55 ms; a hash made before it keeps nobody waiting. Where the stored hash has to be read first (changing a password: read, verify, write), the verify does run inside the transaction. Nothing else differs: the script is still one transaction, and an error still rolls everything back.

**Where the salt comes from.** From the call's seed, like every random number in a body, through a generator of its own (hashing does not move `cx.rng` along). In a test the seed is fixed, so the same call stores the same string on every run and a test can compare it. On a server the seed of each call is 64 fresh bits from the operating system, so two hashes of one password differ; the 16-byte salt is stretched from those 64 bits, which is enough for what a salt is for (no two users share one, and no table computed in advance fits).

**In tests** (`kumi test`) the cost is the lowest there is (`ln=4`, 16 KiB, well under a millisecond), so that a property test's 64 calls take no time. The script's code is the same; the cost is the server's setting, as the way mail is delivered is. A test therefore proves what the script does with `hash` and `verify`, not how long a guess takes.

**Seeds and examples** need a stored hash for accounts that exist before the first call:

```
kumi password invoicing-demo             # for a seed file or an example: the cost tests use, the same line every time
kumi password --release 'the password'   # for a real account: the server's cost and a salt of its own
```

```toml
[[example]]
name = "signs in with the right password"
seed = "INSERT INTO users (id, email, name, password_hash) VALUES (7, 'ada@example.com', 'Ada', '$scrypt$ln=4,r=8,p=1$7MGcoCvOTbBIdQyA6DiQJA$iIgDhRySVzppQzuFOTRZ7djSwBUOQVnLyEGEs8d0dvU')"
input = { email = "ada@example.com", password = "invoicing-demo" }
ok = { user_id = 7 }
session = "signed_in"
```

A hash made for a seed is cheap to guess against, by design. Do not use one for an account that matters; `outdated` reports it, so an app that replaces outdated hashes at sign-in repairs it by itself.

**The rules a sign-in script follows** (`examples/invoicing/scripts/auth/` has the three scripts: `signup`, `login`, `change_password`):

- One error for an unknown address and a wrong password, with one message. Which of the two it was is not the caller's to know.
- `verify_absent` on the unknown-address path. Without it that path answers in a fraction of a millisecond and the clock lists your users. The guard holds between accounts whose hashes were made at today's cost: an account whose hash is outdated (a seeded demo account, or one from before the cost was raised) answers faster until its hash is replaced.
- A `max` on the password input (the example uses 200) and a `min` where one is set (8 on sign-up and change, none on sign-in: an old short password must still be able to sign in and be changed).
- A password travels in the request body only: `password = true` on a page is error `E040`, because what a GET is given ends up in addresses and logs. Kumi does not log request bodies.

**Not there:** resetting a forgotten password by mail (a script of yours: a token from `cx.rng.token()`, stored hashed, mailed with `cx.mail`; on a server a token is 128 bits read from the operating system for that token, while every other number of `cx.rng` comes from a small generator and is no secret), a second factor, checking a password against lists of leaked ones, and ending the other sessions of a user who changed their password (a session is a signed cookie; see "A role is as old as the session" in [AGENTS.md](../AGENTS.md)).

## Requests to other servers

```toml
[effects]
write = ["orders"]
http = [
  "hooks.example.org",                                    # a host, nothing else
  { host = "api.stripe.com", secret = "STRIPE_KEY" },     # with a secret the server holds
]
```

A script can send requests only to the hosts it declares. An entry is a host name (lower case, no scheme, port or path), or a table:

| Key | Meaning |
|---|---|
| `host` | The host. Every request goes over `https`. Plain `http` is allowed for `127.0.0.1` and `localhost` only. Any port. |
| `secret` | The name of an environment variable (`STRIPE_KEY`). The server reads it at start and **refuses to start without it**. Its value is sent to this host with every request and to no other. It never appears in a spec, a body, a log line or the database (stored requests keep the name). |
| `header` | The header the secret is sent in, lower case (`header = "x-api-key"`). Left out: `authorization: Bearer <secret>`. |
| `answer` | `{ status = 200, body = "{}" }`: what a request to this host is answered with in tests, when the example gives no answer of its own. Left out: `200` and `{}`. |
| `headers` | `["x-request-id", "stripe-version"]`: the headers a body may set on a request to this host, in lower case. Left out: none. |
| `field` | `field = "client_secret"`: the secret is sent as this field of every form post (`post_form`) to the host, and in no header and no other request. How an OAuth client sends its secret to a token endpoint. Needs `secret`, excludes `header`. |
| `bearer` | `bearer = true`: the body may send this host a token the host itself gave out, as `authorization: Bearer <token>`, with `cx.http.bearer(&token)` chained in front of one request (an access token, to the provider's API). Never stored: a `post_json_later` with it fails the call. Not for `"*"`. |

There are two ways to send, and the body chooses per call:

| In the body | What happens |
|---|---|
| `cx.http.post_json_later(url, body)` | **Stored, sent after the commit.** The request is written in the script's own transaction, like mail: a script that returns an error sends nothing, and a request that was stored is sent. The worker delivers it and tries again after 1, 4, 16 and 64 minutes when no answer comes or the answer is `5xx`, `408`, `425` or `429`; any other status outside `2xx` means the other side refused it, and it is not sent again. Every try carries the same `Idempotency-Key` header, because a request can arrive twice (the server stopped after sending and before recording it). Use it for webhooks and notifications. |
| `cx.http.get(url)`, `cx.http.post_json(url, body)`, `cx.http.post_form(url, &[("amount", "500")])` | **Waited for.** The script gets an `HttpAnswer { status, body }`. `status` is `0` when no answer came (not reachable, or not in time). Use it when the script needs the answer: creating a payment, looking something up. |

**A waited-for request is sent once per call, and a call that fails after it has still sent it.** The database takes back what a failed call wrote; nobody takes back a request. Two cases follow. When the database stops a call for colliding with another (PostgreSQL), the call runs again and is handed the answers it already got: nobody is asked twice. When the call's database connection turns out to be dead after the request went out (the database restarted a moment ago), the call is **not** run again: the caller gets `503`, error `connection_lost`, with `Retry-After: 1`. A caller who sees that should assume: nothing of the call was saved, and the other server did get the request. Calling again is a new call, which makes the request again under a new `Idempotency-Key`. Where a second request would do harm (a charge), give the other server something of the caller's to tell the two apart by: an id from the input in the request's body, or in a header the host declares.

```rust
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(order) = cx.db.order(input.id, cx.actor.id)? else { return Err(Error::NotFound) };   // reading first is fine
    let answer = cx.http.post_form("https://api.stripe.com/v1/payment_intents", &[("amount", &order.total.to_string()), ("currency", "eur")]);
    if answer.status == 0 {
        return Err(Error::PaymentsDown);                 // no answer: say so, change nothing
    }
    let Some(intent) = answer.text("id").filter(|_| answer.ok()) else { return Err(Error::Declined) };
    cx.db.set_intent(&intent, order.id)?;                // every write comes after the last waited-for request
    cx.http.post_json_later("https://hooks.example.org/orders", &format!("{{\"order\":{},\"intent\":{}}}", order.id, json_text(&intent)));
    Ok(Output { intent })
}
```

`answer.ok()` is a status from 200 to 299. `answer.text("data.0.id")`, `.int(path)` and `.flag(path)` read a value out of a JSON body by keys and list positions joined with dots, and are `None` when it is not there. `json_text(s)` is `s` as a JSON string with its quotes: the way to put text into a body you build with `format!`. `post_form` encodes its fields itself. The content type follows from the method, and the only credential is the declared secret. A body sets a header of its own only when the host's entry allows that name (below).

**A key of the script's own.** Every request with a body carries an `Idempotency-Key`. By default it is the call's: the same when the server runs a call again by itself, another for every new call. A caller who tries again after an answer that never arrived therefore makes a second request with a second key, and a receiver that honours keys (Stripe does) does the work twice. `cx.http.key(text)`, chained in front of one request, sends a key the body made from what the request is *about*: `cx.http.key(&format!("order-{}", order.id)).post_form(url, &fields)`, or a hash of the caller, the thing and an id the caller sent. Every try is then the same request to the receiver. One to 255 printable characters without a space, on a request with a body; it is sent as written and is not a secret. Put into it everything that can make the request differ: a receiver refuses one key for two different requests. In an example it is a line of its own: `http_contains = ["idempotency-key: order-17"]`. The `stripe-billing` component's checkout is this, complete.

**Headers of the script's own.** `cx.http.header(name, value)` sets one header on the request that comes next, and on that one only; it is chained in front of the request: `cx.http.header("stripe-version", "2026-01-28").post_form(url, &fields)`. The name must be in the host's `headers` list. Any other name fails the call, as an undeclared host does, and so does a value that is more than one line or longer than 4,096 bytes. A stored request keeps its headers and is sent with them on every try. What can never be allowed, whatever the list says (`E041`): `authorization`, `proxy-authorization`, `cookie` and the header of the host's own secret, because a credential comes from `secret` and never from a body's text; and `host`, `content-type`, `content-length`, `content-encoding`, `transfer-encoding`, `connection`, `expect`, `user-agent` and `idempotency-key`, which the request decides itself. In an example, a header shows as a line `name: value` between the address and the body, so `http_contains = ["x-request-id: order-7"]` asserts it.

**A transaction never waits on the network.** That is the rule behind everything else here:

- A script that declares `http` opens its transaction at its first query (as a [password](#passwords) script does).
- Before a waited-for request goes out, the transaction the script has open is ended. That is allowed only while the script has **read and not yet written**: nothing is lost by ending it. What the script does after the answer runs in a new transaction.
- So a waited-for request after a write is refused: the call fails (a `500`, logged with the reason), whatever the body does with the empty answer it is handed. `kumi test` shows it, because examples and the property test run the same code.
- Everything a script writes is therefore still one transaction: the one after its last waited-for request. An error rolls it back. What was read before a request is as old as that read; where it matters, check again in the statement that writes (`UPDATE orders SET intent = :intent WHERE id = :id AND intent IS NULL`).
- A request that was made is made: an error the script returns afterwards rolls back its writes and its stored requests, and cannot take back what another server already received. Give the other server something to recognise a repeat by (an order id in the request), and make the request the last thing that can fail.
- `post_json_later` has none of these limits. It may come anywhere, also after writes.

**What is checked.** `kumi check`: an `http` entry that is not a host, a secret that is not an environment variable's name or starts with `KUMI_`, a header without a secret (`E041`); a call whose address is written out in the body, as a string or as the start of a `format!`, and names a host the script does not declare or is not `https` (`E042`, with the line); `http` on a page (`E040`). At run time, for every request: the host is declared, the address is `https://host/...` with no user name in it and at most 8,192 characters, the body is at most 1 MiB. A request that breaks one of these fails the call; it is not sent and not stored. An address the body puts together from input can therefore reach declared hosts only, on any path: decide the path yourself, do not pass one through from a caller.

**Deadlines.** One request may take `KUMI_HTTP_TIMEOUT` seconds (10 unless set; at most 5 of them to connect). A waited-for request also ends with the call's own deadline (`KUMI_RUN_TIMEOUT`), and in a job it waits 10 seconds at the most. An answer's body is read up to 1 MiB; a larger one counts as no answer. Redirects are not followed.

**What it costs the server.** A waited-for request holds one of the places for requests running at once (`KUMI_CONCURRENCY`) until the answer is in, with no transaction and, when the script has not queried yet, no database connection. A slow host can therefore fill the server with waiting calls: put a [rate limit](#rate-limits) on a public script that waits for another server, or do the work in a job.

**In-process HTTP/1.1 + TLS with connection pooling.** Requests run directly in-process over `rustls` (`ring` + Mozilla's `webpki-roots`, plus any PEM bundle named in `KUMI_TLS_CA`), with a bounded keep-alive connection pool per `(scheme, host, port)` (up to 8 idle connections per host, 30 s idle TTL) and an automatic single retry if a pooled socket was closed by the server. No external `curl` binary is needed, and secrets stay strictly inside the server process.

**What is logged and stored.** A request that got no answer, or a stored request that was not delivered, is one log line with the method, the host and the outcome (`status 410`, `timed out`). Never the path, a header, the body or the answer's body. Stored requests are rows of the table `kumi_http` until delivered and afterwards (address, body, the headers the body set, the secret's *name*, tries, the last outcome): what you put in a stored request's body is in your database.

**`KUMI_HTTP=off`** sends nothing: a stored request is printed as a JSON line (method, host, size) and counted as sent, a waited-for request gets the answer its host declares for tests, and no secret is needed. For a staging copy or a first look at an app. The default is `send`, under `kumi serve` too: set `KUMI_HTTP=off` there unless you mean to reach the real service.

**In tests nothing goes out.** An example says what its script's waited-for requests are answered, in order, and can assert what was sent:

```toml
[[example]]
name = "a refused charge stores nothing"
input = { id = 1 }
http = [{ status = 402, body = '{"error":{"code":"card_declined"}}' }]   # one answer per waited-for request; { status = 0 } is "no answer"
err = "declined"

[[example]]
name = "charges and tells the hook"
input = { id = 1 }
http = [{ status = 200, body = '{"id":"pi_1"}' }]
ok = { intent = "pi_1" }
http_sent = 2                                                  # requests made or stored by the call
http_contains = ["POST https://api.stripe.com/v1/payment_intents", "amount=500", "\"intent\":\"pi_1\""]   # each appears in one request's method and address, or its body
```

A request the example gives no answer for gets its host's `answer`. The property test answers a third of its calls with each host's `answer`, a third with `500` and an empty body, and a third with no answer at all, so a body that only handles the good case fails there. A call that fails gives a test nothing to look at, as with mail: `http_sent` and `http_contains` are for examples that succeed.

**Not there:** other methods than `GET` and `POST`, reading the headers of an answer, binary bodies, streaming, a page in the dashboard for `kumi_http`, and a script error with a `5xx` status for "the other server is down" (declared errors are `400` to `499`; the example uses `424`).

### Any host: addresses your users registered

```toml
[effects]
http = [{ host = "*", headers = ["x-webhook-signature", "x-webhook-timestamp"] }]
```

An app that sends its own webhooks does not know the hosts when it is written: they are whatever its users register. The entry `"*"` lets a script send to a host no other entry names. It is the widest reach a script can have, and `kumi add` says so in capitals when a component has it.

- **No secret travels under it.** A secret belongs to one host; `"*"` with `secret` is `E041`.
- **Not inside.** A request under `"*"` to an address that names this machine or a private network is not sent, and the script gets no answer (`status` 0), as from a host that is down (a `post_json_later` to one fails the call). That is judged twice. By the name as written: `localhost`; a name without a dot; a name with a dot at its end (`localhost.`); names under `.local`, `.internal`, `.localhost`, `.lan`, `.home.arpa`, `.svc`, `.corp`, `.home`, `.intranet`, `.private`, `.localdomain`, `.test`; `10.x`, `127.x`, `169.254.x`, `172.16`–`31.x`, `192.168.x`, `100.64`–`127.x`; an address written as one number, in hex or with leading zeros. And by where the name leads: when the request is sent the name is resolved once, the request is refused if any of its addresses is inside (IPv6 too: loopback, unique local, link-local, and every form that carries an IPv4 address), and the connection is made to the address that was checked, so a name cannot answer one thing to the check and another to the connection. An address in brackets (`[::1]`) is no address a script may use at all. A development server (`KUMI_DEV=1`) may send to itself.
- **Not seen: what a name resolves to.** A public name whose DNS answer is a private address passes this check. Where the server can reach what the internet must not (a cloud metadata address, an internal service), send through a proxy that refuses those, or run the deliveries on a machine that cannot reach them.
- **Signing is the script's**: `hmac_sha256_hex(key, text)` in the body, and the headers it sets from the entry's `headers`. The `webhooks-out` component is this, complete.

## Signed webhooks

```toml
kind = "action"
route = "POST /hooks/stripe"
actor = "public"

[webhook]
secret = "STRIPE_WEBHOOK_SECRET"
scheme = "stripe"
```

A webhook is a request another server sends when something happened there. Anyone can post to its address, so the sender signs each request with a secret both sides hold, and the receiver must check that signature over the exact bytes it was sent. That check has to happen before the body is parsed (a parser that reads the body first has already trusted it) and it has to be the same every time, so it is the server's, not the script's: a script declares how its requests are signed, and never sees one that is not.

- **`scheme = "stripe"`** reads `Stripe-Signature: t=<unix seconds>,v1=<hex>[,v1=<hex>]`. Each `v1` is HMAC-SHA-256 of `<t>.<body>` under the endpoint's signing secret; while a secret is being rolled the sender signs with both, and one that matches is enough. A signed time more than `tolerance` seconds from the server's clock, either way, is refused (300 unless the spec says otherwise): a recorded request cannot be sent again later.
- **`scheme = "hmac-kv"`** is the general form of that single-header timestamped HMAC protocol (`<header>: t=<unix seconds>,<key>=<hex>[,<key>=<hex>]`, HMAC-SHA-256 of `<t>.<body>` with multi-signature key-rotation support and replay protection): `header` names the lower-case header, optional `prefix` sets the signature key with its `=` (default `"v1="`, e.g. `"h1="` or `"s="`), and `tolerance` defaults to 300 s.
- **`scheme = "tiktok"`** reads `TikTok-Signature: t=<unix seconds>,s=<hex>[,s=<hex>]`, HMAC-SHA-256 of `<t>.<body>` using the app's client secret, with replay protection (`tolerance`, default 300 s; `header` overrides the header name).
- **`scheme = "svix"`** reads `svix-id`, `svix-timestamp` and `svix-signature` (or `webhook-*` aliases) as used by Clerk and Standard Webhooks: space-separated `v1,<base64>` HMAC-SHA-256 signatures over `<id>.<timestamp>.<body>` using the base64-decoded `whsec_` signing secret, with replay protection (`tolerance`, default 300 s).
- **`scheme = "hmac-sha256"`** is every sender that puts HMAC-SHA-256 of the body in a header: `header` names it, `encoding` is `"hex"` (the default) or `"base64"` (either alphabet, with or without padding), `prefix` is fixed text in front (`"sha256="`). With `timestamp = "x-timestamp"` the sender also sends the time of signing in Unix seconds, `<timestamp>.<body>` is what is signed, and `tolerance` applies. Without a signed time a request does not age, and nothing but the script's own record of what it has seen stops a replay.
- **`scheme = "token"`** is for senders that authenticate with a static shared secret header rather than a body HMAC (such as `X-Gitlab-Token` or `X-Telegram-Bot-Api-Secret-Token`): `header` names the lower-case header, optional `prefix` strips fixed leading text such as `"Bearer "`, and the remaining value is compared in constant time against `secret`.
- **Constant-time comparison.** Every signature or token in the header is compared with the expected value without stopping at the first difference, so the time the check takes says nothing about how nearly right a forgery was.
- **The secret** is the value of the environment variable the spec names, read once at start. By default the server refuses to start without it and says which script wants it. Setting `optional = true` allows the server to boot without that integration configured while refusing all incoming requests to that webhook with `401 unauthorized`.
- **What a refused request is told**: `401` with the error `unauthorized` and, as its detail, which of five things was wrong (no signature header, a header that cannot be read, no time of signing, a time too far from now, a signature that does not match). None of them says anything about the secret, and whoever sets a webhook up needs to know which it is.
- **`cx.payload`** is the body as JSON, read by path: `cx.payload.text("data.object.customer")`, `.int(..)`, `.flag(..)`. A sender's body is nested and its field names are its own (`type`), which `[input]` cannot declare. Top-level fields can still be declared as input and are then held to their rules.
- **What is signed is the body.** The address a request was sent to, its query string included, is not part of the signature. A field that the query string gives and the body gives too is refused as invalid (it used to be read from the query string: a signed request sent again with `?id=other` was another event to a script that tells events apart by `id`). A field only the query string gives is still read, and is anyone's word: do not decide anything by it.
- **In tests** an example's `payload` (or its `input`, as JSON) is signed with a fixed test secret by the generated test, which then runs the same check the server runs and calls the script only when it passes. An example may combine `input = { ... }` (for route parameters or query fields) with `payload = '{...}'` without altering the signed raw body. `signed = false` signs with another secret. So a script's examples prove that its `[webhook]` table and the check agree, and that a forged request stores nothing.

**What it costs.** One HMAC-SHA-256 over the body per request: the runtime's own SHA-256 (the one that signs sessions) over the body and two more blocks. What that hash takes per kilobyte is measured under [ETags](#etags-and-conditional-gets); the check itself has not been timed on its own.

**Not there:** schemes that sign something other than the body or `<time>.<body>` (a URL with its sorted form fields, a `v0:<time>:<body>` string), asymmetric signatures (Ed25519, RSA), reading other request headers in a script, and a list of delivered events: seeing an event twice is the script's to handle, with a table of event ids.

## Which API key is calling

`[api_keys]` in `kumi.toml` turns a key into a user. A third column says which of the user's keys it was:

```toml
[api_keys]
query = "SELECT user_id, role, name FROM devices WHERE key_hash = :key_hash"
```

```toml
kind = "action"
route = "POST /heartbeat"
actor = "key"                       # an API key and nobody else
```

```rust
let device = cx.actor.key_id.as_deref().ok_or(Error::Forbidden)?;
```

- **`cx.actor.key_id` is an `Option<String>`**: the column's text, or its number as text. `None` for a session, a JWT, an empty or `NULL` column, and a query of one or two columns, which works as before.
- **`actor = "key"`** answers a session `403`, whatever its role, and nobody `401`. It needs `[api_keys]` (`E003`), and works with a query of any number of columns.
- **In tests**: `actor = { id = 1, role = "bot", key_id = "mac-1" }`. On an `actor = "key"` script an example without `actor` is made by a key, and one with an `actor` that has no `key_id` is a session: `err = "forbidden"`.
- **Caches know the key.** A page with `cache = { per = "actor" }` is kept per key, and two keys never share a live render.
- **`cx.api_key` is as it was**, with one change: in a query of four columns whose third is text, that text is the key's id and the fourth is `scope`. With three columns a text is both.

## Sandboxed pages

```toml
kind = "page"
route = "GET /mails/:id/body"
actor = "user"
title = "Mail"
sandbox = true
```

For HTML you do not vouch for: a mail, a preview, what a model wrote. The page is answered with

```
Content-Security-Policy: sandbox allow-scripts; default-src 'none'; img-src data: blob:; font-src data:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; form-action 'none'; base-uri 'none'; frame-ancestors 'self'
X-Content-Type-Options: nosniff
Referrer-Policy: no-referrer
```

without a layout and without anything of the framework's. Its own scripts and styles run; they reach no cookie, no storage, no page of the app and no server. Show it in a frame: `<iframe src="/mails/7/body" title="Mail"></iframe>`.

`{{ html }}` in a view is escaped here as everywhere, so the document is handed over as data and written out by the page's own script:

```html
<script type="application/json" id="doc">{{ html | json_str }}</script>
<script>document.write(JSON.parse(document.getElementById("doc").textContent))</script>
```

- **Opening it a little**: `[security]` in the page's own spec (`img_src = ["https:"]` for a mail's pictures), `frame_ancestors`, or a whole `content-security-policy` of your own under `[headers]`, which must still be a sandbox and may not say `allow-same-origin` (`E047`). The app's `[security]` in `kumi.toml` does not reach the page.
- **Not with** `live = true` (`E047`): updates need a script of the framework's.
- **What it cannot stop** is in [security.md](security.md#pages-of-html-nobody-vouches-for): the document can still send its own frame elsewhere.

## Feature flags

```toml
[effects]
flags = "feature_flags"
```

```rust
if cx.flags.on_for_user("new-checkout", cx.actor.id) { /* the new way */ }
```

A flag is a row of a table of the app: a name, whom it is for (`all`, one `user`, one `team`), on or off. What makes it a capability and not a query is where the answer comes from: a server keeps the whole table in memory, so asking is a look into a map.

- **Kept current the way live pages are.** The table is read at start, and again when a commit changes a row of it: on SQLite the server sees the commit of its own connection, on PostgreSQL the database's notification reaches every server on the database. So a flag is the same in every server a moment after it was changed, and nothing polls.
- **Whose row counts.** `on_for_user(name, id)` and `on_for_team(name, id)` take the row for that user or team when there is one, otherwise the row for everyone; `on(name)` takes the row for everyone. No row: off. That gives "on for all but this customer" and "off for all but the team that tests it" with two rows.
- **A call sees one table.** The flags a call is handed are the ones in memory when it began; a change during the call is for the next one.
- **In tests** nothing is kept: each call reads the table through its own connection before it begins, so an example's seed decides its flags and two examples can differ.
- **One table per app**, with the columns `name`, `scope`, `subject_id`, `enabled` (`E045` otherwise). The `feature-flags` component brings it with an admin page.

**What it costs.** Memory for the table (a row is a name and three small values), one read of it per change, and per call the clone of a pointer.

**Not there:** percentages and schedules (compute them in the body from `cx.actor.id` and `cx.now`), flags in a view (put the answer in `[output]`), and a record of who changed a flag (add it to the script that changes it; the `audit-log` component's query fits).

## Rate limits

```toml
kind = "action"
route = "POST /login"
actor = "public"
limit = "60/minute per address"      # or: "10/minute per actor"
```

`limit = "<calls>/<second|minute|hour|day> per actor"` counts by the signed-in caller's id. `... per address` counts by where the request comes from (for IPv6 by the /64 network, since one line has all of its addresses). `... per key` counts by API key; a call without a key, or with one that is nobody's, counts by the signed-in caller, and by address when there is none. `per actor` on a `public` script is `E043`, like a limit that cannot be read, or a limit on a job.

- **A call over the limit is answered `429`** with the error `rate_limited`, the message "Too many requests. Try again in a moment." and a `Retry-After` header with the seconds until the window ends. A browser gets the error page. The script does not run: no input is read, no database connection is taken, nothing is hashed or sent. The call log records it as `rate_limited`.
- **Every call counts**, also one that then fails an input rule or returns an error: the limit is on asking, not on succeeding. A refused call does not count towards the next window.
- **The window is fixed**: a minute is a minute of the clock (12:00:00 to 12:01:00), not the sixty seconds after a caller's first call. A caller can therefore make up to twice the limit across the turn of a window. It is a bound on what one caller can cost, cheap to keep and easy to reason about, not a smooth rate.
- **`per actor` on a call from nobody** is not counted: the script answers `401` by itself, at no cost.
- **Behind a proxy** every connection comes from the proxy. The address counted is then the last one in `X-Forwarded-For`, under the same rule the limit of live pages per caller uses ([deploy.md](deploy.md#put-it-behind-a-proxy)): believed when the peer is on the same machine or a private network, never from a peer on a public address. Make sure the proxy sets the header, or everyone shares one count.
- **Counts live in memory by default (`KUMI_RATELIMIT_STORE=memory`).** Each process counts on its own with zero database overhead; past 100,000 entries finished windows are dropped. For multi-replica deployments that need one strict shared counter without Redis, set `KUMI_RATELIMIT_STORE=db` (uses a single atomic upsert on the `kumi_ratelimits` system table, swept automatically when windows expire).
- **Exemptions & shared buckets.** Declare `limit_unless_role = ["internal"]` on a script to exempt trusted roles, `limit_bucket = "api"` to share one counter across multiple routes, `KUMI_RATELIMIT_ALLOW_IPS=66.249.64.0/19,::1` to allow verified crawler CIDRs or internal networks, and `KUMI_RATELIMIT_ALLOW_HEADER=cf-verified-bot:true` when a trusted edge proxy verifies bots and strips client-supplied headers.
- **A live page's renders are not counted, asking for one is.** The page load is a call and counts. Opening its stream is counted by itself, up to the same limit, so that a page load does not count twice. A subscription over the WebSocket (`/_kumi/ws`) is a call: over the limit it gets the `429` as its answer and is not kept. The renders the server makes for what is open are its own doing.
- `KUMI_RATE_LIMITS=off` switches every limit off, for a load test.
- The cost: an app with no `limit` anywhere pays one pointer load per request. A limited script pays a lock and a table lookup, and a server with a `per address` limit asks each new connection for its address once.

What to put one on: anything that takes a password (each try costs 55 ms and 32 MiB, see [Passwords](#passwords)), anything `public` that writes or sends mail, and anything that waits for another server. `examples/invoicing` limits its sign-in, sign-up and change-password scripts.

**Not there:** sliding-window / token-bucket smoothing, and the `Retry-After` value as a field of the typed clients' error (they give `rate_limited` as a named error with its status and message).

## ETags and conditional GETs

**Static files, always.** Every file under `static/` (and the script live pages load) is answered with a strong `ETag`, the first 16 bytes of the SHA-256 of its content, worked out once per process. Quoted references to `"/static/<path>"` inside layouts, views, partials, and `head.html` — and `url(/static/<path>)` references inside served `.css` files — are automatically stamped with `?v=<12-hex>` at build time and served with `Cache-Control: public, max-age=31536000, immutable` (so preloaded fonts match CSS `url(...)` byte-for-byte, browsers cache them forever, and any byte change busts immediately). Direct unversioned requests (or mismatched `?v=`) receive `Cache-Control: public, no-cache` next to the strong `ETag`, so browsers revalidate with `If-None-Match` (`304` when unchanged) and never serve stale CSS or JS after a dev restart or deploy.

**Pages and JSON answers, with `KUMI_ETAG=1`.** Off unless the server is started with it. Then every successful `GET` of a script carries `ETag` (the same hash, of the bytes of that answer), `Cache-Control: private, no-cache` and `Vary: Accept`, and a request whose `If-None-Match` names the tag gets `304`. `private, no-cache` means: the browser may keep it, must ask every time, and no cache in between may keep it at all, since the answer belongs to whoever is signed in.

- **The cost of a tag.** The server hashes the uncompressed answer, even for a request it can answer with `304`. Dynamic tags are opt-in. The SHA-256 provider already linked for TLS can use hardware acceleration. On a Ryzen 5 3600, making a tag for 1, 4 and 16 KiB took about 0.74, 2.37 and 9.19 µs of CPU time respectively (release build, median of repeated batches). This measures the tag alone.
- **It saves the transfer, not the work.** The script runs, the page is rendered and hashed, and only then is the answer found to be the one the caller has. Worth it for large pages over slow links; not for small ones on a fast network.
- The tag is strong (the same bytes, nothing else, give the same tag). The HTML and the JSON of one address have different tags. An answer that sets a cookie, an error, a redirect, a `POST` and an empty answer are never tagged. `HEAD` carries the tag a `GET` would.
- `If-None-Match` is compared the way the header asks for: `W/"x"` matches `"x"`, a list matches when one of its tags does, `*` matches anything. A proxy that compresses and turns the tag into a weak one (nginx does) therefore still gets its `304`.
- Live pages: the page itself is tagged like any page; a stream is never tagged.

**Not there:** `Last-Modified`, `If-Match` and range requests; a tag a script sets itself (which would let it skip its own work); longer caching for static files by a hash in the file's address.

## Compression

**gzip (`KUMI_GZIP`).** By default (when unset), public static files and unauthenticated text answers (`!Cookie`, `!Authorization`, `!x-kumi-actor`) of at least 1,024 bytes are compressed with RFC 1951 dynamic/fixed Huffman deflate when the request's `Accept-Encoding` takes gzip (`gzip` or `*`, not `q=0`). Authenticated answers stay uncompressed by default to avoid BREACH exposure; `KUMI_GZIP=1` compresses authenticated answers too, and `KUMI_GZIP=0` switches compression off completely (for deployments behind a compressing proxy). Such an answer says `Content-Encoding: gzip` and `Vary: Accept-Encoding`. A live page's stream is never compressed: it is not an answer of this kind, and `text/event-stream` is refused by name as well.

- **What it is.** A deflate encoder (RFC 1951) in safe Rust in the runtime: LZ77 matching over the 32 KiB window with hash chains, and for each block whichever of dynamic and fixed Huffman codes comes out smaller, in a gzip wrapper (RFC 1952) with its CRC-32. No dependency.
- **How it is checked.** Against the system's `gunzip`: 251 inputs in the runtime's own test (empty, one byte, runs of every length around the longest match, the same piece again at every distance around the window's edge, random bytes, random text over small alphabets, and 150 inputs built from copies of their own earlier parts), plus the example's stylesheet, a page and its JSON end to end. Each must come back byte for byte. Without `gunzip` on the machine those tests say `skipped` and prove nothing.
- **What it saves and costs**, on the example app (Apple M4, release build, one connection, 5 × 20,000 requests, whole answer with its headers): the invoice list went from 1,615 to 1,131 bytes and from 21 µs to 30 to 32 µs per request; one invoice from 2,499 to 1,360 bytes and from 21 µs to 35 µs; the stylesheet (1,797 bytes of CSS) from 2,041 to 1,261 bytes at no measurable cost, because a static file is compressed once and the result kept. So a small page costs about half as much again to send a third to a half less. Pages with more rows save more: 400 table rows of 50 bytes compress to under a tenth.
- **What it holds in memory.** The matcher holds 256 KB while it compresses, for an answer of any size: the last place of each of 32,768 hashes, and for each place of one 32 KiB window the place before it, four bytes each. Beside it there is the compressed copy being written, in one piece, with room for half the answer to begin with. (It used to keep an earlier place for every byte of the answer: 80 MB beside a 20 MB answer, for each request that accepted gzip.) The time is the answer's length times at most 24 tries per place. An answer is still compressed whole and held whole: there is no cap on its size and nothing is streamed. `crates/kumi-rt/tests/gzip_memory.rs` counts the allocations for 1 MB and 8 MB and reads both back with `gunzip`.
- **Why authenticated answers stay uncompressed by default.** Compressing responses that carry both per-user secrets and attacker-controlled text enables BREACH side-channel attacks. Unauthenticated public pages and static assets compress automatically by default; set `KUMI_GZIP=0` when a reverse proxy in front already compresses, or `KUMI_GZIP=1` when you also want Kumi to compress authenticated responses. None of the other stacks in `bench/compare` compresses by default, so the comparison runs with `KUMI_GZIP=0`.
- **With ETags.** The compressed answer is other bytes, so its tag is the plain one with `-gzip` before the closing quote. `If-None-Match` with either tag gets the `304`.
- Not compressed: answers under 1,024 bytes, images and fonts, error pages the server writes itself (a `404` for an unknown path), the dashboard, and anything already carrying a `Content-Encoding`.

**Not there:** Brotli and zstd, compressing while streaming, and reading compressed request bodies.
