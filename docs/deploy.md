# Running an app in production

## Build

```
kumi build --release
```

The result is one binary at `.kumi/release/<app name>`. It contains the server, the scripts, SQLite, the schema, the migrations and the static files. Copy it to the server; no other file of the app is needed at run time.

It is built for the system `kumi build` ran on, and it is not statically linked: it uses that system's C library.

- **Linux.** The binary loads `libc`, `libm` and `libgcc_s` from the system (`ldd` shows them), which every glibc distribution has. Build on the same architecture as the server, and on a system whose glibc is not newer than the server's: the oldest release you deploy to, or a container of it. A release built where glibc is 2.36 or newer asks for at least 2.36 (its relocations are packed, which makes it about 100 KB smaller), and one linked with `mold` where glibc is 2.39 or newer asks for 2.39; `KUMI_LINKER=default` builds one that asks for 2.34. There is no musl build and no cross-compiling.
- **macOS.** The binary links the system libraries dynamically, as every macOS program does; macOS has no static form of them. A binary built on a Mac is for Macs of the same architecture.

A release binary carries no symbols it does not need. On Linux the compiler's `strip=symbols` sees to that. On macOS the linker is told to leave them out (`-x`, `-S`), because the compiler would otherwise call a tool of its toolchain after linking (`rust-objcopy`) that does not run in every install; with it, two Macs could build different binaries from the same sources, and the release manifest records the binary's hash. The result is what the system's `strip -x` gives: the example app is 3.5 MB instead of 4.0 MB.

Besides the binary, an app on PostgreSQL needs its database, and `KUMI_MAIL=smtp` needs an SMTP server it can reach. Outbound HTTPS, HTTP mail webhooks, SMTP TLS, and PostgreSQL TLS run in-process with `rustls` (no external `curl` binary is required).

Ready-to-copy deployment templates live in [examples/deploy/](../examples/deploy/README.md): a multi-stage [Dockerfile](../examples/deploy/Dockerfile), a [fly.toml](../examples/deploy/fly.toml) for Fly.io with a persistent SQLite volume, a hardened [systemd unit](../examples/deploy/kumi.service) (`LimitNOFILE=65536`), and a [Caddyfile](../examples/deploy/Caddyfile) for automatic TLS with unbuffered SSE live pages. Run `kumi doctor` on any build host to verify `rustc`, `cc`, fast linker, and prebuilt cache status.

## Releases: what a deploy changes

`kumi build --release` also writes a manifest next to the binary, `.kumi/release/<app name>.manifest.toml`, and prints its path on the line before the binary's:

```toml
kumi_manifest = 1
app = "invoicing"
database = "sqlite"
cli = "0.0.1"
build = "442d3a81…"            # a checksum of everything the CLI and the runtime were built from
runtime = "997a6407…"          # the cache key of the runtime the shards were compiled against
rustc = "rustc 1.98.1 (48a229cea 2026-09-01)"
binary = "dae32339…"           # the cache key of the binary
binary_sha256 = "f7400b57…"    # of the file itself, to tell which manifest belongs to a binary
binary_bytes = 3177728
schema_file = "schema.sql"

[source]
git = "d8f57d475c04dcf698c99d9ef8d592cdd1ec6271"   # the commit it was built from
path = ""                                          # the app's folder inside the repository
clean = true                                       # every file of the app was committed

[files]                        # app-wide files: kumi.toml, the schema, the seed, layouts, static files
"schema.sql" = "f7c321ee…"

[migrations]
"0001_init.sql" = "39b5ecb5…"

[shards]                       # the artifact each shard was compiled into
"invoices" = "36916d65…"

[scripts."invoices/send"]      # one table per script
spec = "36b792f3…"             # SHA-256 of spec.toml
body = "ac365257…"             # of body.rs
view = "…"                     # of view.html, for a page
hash = "01a1b896…"             # the three together
artifact = "36916d65…"         # its shard's
```

It holds hashes and no source, so it can lie next to the binary on a server. Keep the manifest of every release you deploy: it is what the two commands below work from. An app that is not in a git repository gets a manifest without `[source]`.

**What a deploy changes.** Two manifests say it exactly:

```
$ kumi release diff releases/41.manifest.toml .kumi/release/invoicing.manifest.toml
kumi release diff: invoicing · 04e569b0a1 → 5b13e904a7
  1 script changed: invoices/send (spec, body)
  1 script added: invoices/void
  database: unchanged (same schema.sql, same migrations)
  shards compiled anew: 1 of 5 (invoices)
```

- Scripts are listed as changed (with the parts that differ), added and removed. Every other script is byte for byte what is running now.
- `database: unchanged` means the same schema file and the same migrations: the start does nothing to the database. Otherwise the line says `CHANGES` and what: the schema, migrations added, and, in capitals because the server will refuse to start, a migration that was `CHANGED` or `REMOVED` since the older release.
- App-wide files that differ (`kumi.toml`, layouts, static files, the seed) are listed, and so is a change of the CLI, the runtime or `rustc`, which compiles every shard again whatever its source.
- `shards compiled anew` counts the shard artifacts that differ. A change of schema makes every shard new, because the schema is an input of each shard's tests.
- `--json` prints the same as one object. The exit code is 0 whenever both files could be read.

**Taking one script back.** Scripts share no code, so one script of a release can be replaced by its older self while everything else stays:

```
$ kumi release rollback releases/42.manifest.toml --script invoices/send --to releases/41.manifest.toml
kumi release rollback: ok · release 5b13e904a7 with `invoices/send` as it was in 04e569b0a1 · checks and 109 tests passed · 1 of 5 shards compiled anew (invoices)
/path/to/app/.kumi/rollback/invoicing
/path/to/app/.kumi/rollback/invoicing.manifest.toml
```

- It builds release 42 exactly as its manifest describes it, with the folder of that one script as release 41 had it, and writes the binary and a manifest of its own to `.kumi/rollback/`. Deploy it like any release. The checkout you run it in is not touched: the work happens in `.kumi/rollback-src/`.
- **Sources come from git**, by the commits the two manifests record, and every file is compared with the manifest's hash before it is used. So what is rebuilt is what was built, or the command refuses. Run it in a clone that has both commits. This was chosen over storing sources with the manifest: the manifest stays small and free of source, and git already holds every version by content. The price is that a release built from uncommitted files (`clean = false`) cannot be rebuilt, and is refused.
- **It is refused when the older script no longer fits** (`E320`): the script as it was must pass `kumi check` and the tests against the release it goes back into, with that release's schema and its other scripts. A script that read a column the newer schema dropped is the usual case; the message carries the check's own diagnostic. Then fix the script as it is now, or go back a whole release by deploying the older binary (mind what [changing the schema](#changing-the-schema) says about a database that has moved on).
- `E321` means the sources cannot be recovered or the request makes no sense: a commit that is not in this repository, a release built outside git or from uncommitted files, files in the commit that do not match the manifest, a script one of the two releases does not have.
- The new manifest records the script under `[overrides]`, with the commit it was taken from, so a second script can be taken back from the first rollback's manifest.

A rollback is a build, not a switch in a running server: the new binary is deployed like any other. The first release build of a shard after a change takes longer than a development build (it is optimized); every shard the rollback does not touch comes from the cache.

## Configure

Settings are environment variables. The table has every one a built app reads. The `kumi` command has a few of its own for building, testing and updating, which a running app never looks at: `KUMI_CACHE`, `KUMI_CACHE_MAX_MB`, `KUMI_MIN_FREE_MB`, `KUMI_INCREMENTAL`, `KUMI_LINKER`, `KUMI_TEST_PG`, `KUMI_PG_WAIT_SECS`, `KUMI_TEST_BOUNDS`, `KUMI_INTERP_UNTAUGHT`, `KUMI_KOTLINC` and `KUMI_RELEASE_URL` are in the table of [how-it-works.md](how-it-works.md), "The build driver", beside the ones for the command's own PostgreSQL server and `kumi self-update` ([guide.md](guide.md), "Versions and upgrades").

| Variable | Default | Meaning |
|---|---|---|
| `KUMI_SECRET` | none; required in production if the app uses sessions, non-public routes, kept files, `request_meta`, or `KUMI_DASHBOARD=role:...` | Signs session cookies, kept-file URLs, and `request_meta` IP hashes. At least 16 characters. Changing it signs everyone out. Public-only apps without those features need no `KUMI_SECRET` (matching `kumi secrets`). |
| `KUMI_ENCRYPTION_KEY` | dev: built-in; prod: required if any script sets `[effects] crypto = true` | Encrypts and authenticates values stored with `cx.crypto.seal` / `cx.crypto.open` (ChaCha20 + HMAC-SHA256). At least 16 characters (32+ random bytes recommended). |
| `KUMI_ENCRYPTION_KEY_OLD` | none | Previous encryption key accepted by `cx.crypto.open` during zero-downtime key rotation (new calls to `seal` always use `KUMI_ENCRYPTION_KEY`). |
| `KUMI_FILES` | SQLite: `<database file>.files`. PostgreSQL: none, required | The folder kept files live in, for an app that takes or keeps files ("Kept files", below), or `s3` for a bucket of S3-compatible object storage ("Kept files in R2 or S3", below). An app without them reads nothing of this. |
| `KUMI_S3_BUCKET` | none, required with `KUMI_FILES=s3` | The bucket kept files live in. |
| `KUMI_S3_ENDPOINT` | `https://s3.<region>.amazonaws.com` | Where the bucket is: `https://<account id>.r2.cloudflarestorage.com` for R2, `http://127.0.0.1:9000` for a MinIO beside the server. Scheme, host and port; no path. |
| `KUMI_S3_REGION` | `us-east-1` | The region signatures are made for: `auto` for R2, the bucket's region for S3. |
| `KUMI_S3_ACCESS_KEY_ID` | none, required with `KUMI_FILES=s3` | The key id of a token that may read, write, list and delete in the bucket. |
| `KUMI_S3_SECRET_ACCESS_KEY` | none, required with `KUMI_FILES=s3` | Its secret. |
| `KUMI_S3_PREFIX` | none | Put in front of every key (`files/`): one bucket for several apps or environments, each under its own prefix. |
| `KUMI_FILES_PUBLIC_URL` | none | With `KUMI_FILES=s3`: where the bucket's objects can be read without a signature (a CDN or a public bucket), `https://media.example.com`. A kept file's lasting address (`cx.files.public_url`) leads there. |
| `KUMI_FILES_PROXY` | `auto` | With `KUMI_FILES=s3`: controls whether `/_kumi/files/<id>` streams bytes directly through the server (`200 OK`, with Kumi's `[cors]` headers) or redirects (`302`) to S3/R2. `auto` (default) redirects normal `<img>`/`<a>`/navigation requests and large (> 16 MiB) or `Range` requests, but streams cross-origin CORS requests (`Origin` header present, no `Range`, ≤ 16 MiB) directly so browsers never hit the Fetch cross-origin `302` → `Origin: null` downgrade. Set `1`/`true` to always proxy, or `0`/`false` to always redirect (requiring `GET`/`HEAD` `AllowedOrigins: ["*"]` on the bucket for cross-origin `fetch()`). |
| `KUMI_FILE_DOWNLOADS` | `64` | Kept files that may be on their way to callers at once, by their address or as a script's answer (`FileAnswer::kept`). One more is answered `503` with `Retry-After: 1`. |
| `KUMI_FILES_MIN_FREE` | `536870912` (512 MB) | Free space, in bytes, that uploads and kept files leave alone on the disk `KUMI_FILES` is on. With less, a request to a script that takes files is answered `507` before its body is read. `0`: no floor. Measured with `df`; where there is none, the server says at start that the floor is not held. |
| `KUMI_UPLOAD_SPACE` | `1073741824` (1 GB) | The most bytes that uploads still arriving may hold on the disk together; a quarter of it for callers who are not signed in. An upload beyond it is answered `503`. Never less than one request of the app's largest file script. |
| `KUMI_SESSION_ENDS` | off | `1` makes the server check every session cookie against the users whose sessions were ended (`kumi_session_ends`) and puts the button that ends one user's sessions on the dashboard, in an app none of whose scripts calls `cx.session.end_all`. An app with such a script has both without this setting. |
| `KUMI_ADDR` | `127.0.0.1:8080` | Address to listen on. `kumi serve` passes it on: `KUMI_ADDR=127.0.0.1:3000 kumi serve`. |
| `KUMI_DB` | `<app name>.db` | SQLite: path of the database file, created on first start. PostgreSQL: a `postgres://` URL, required (see below). |
| `KUMI_DB_POOL_MAX` | unset | PostgreSQL only. A positive integer limits concurrent route handlers holding a database connection. Allow separate headroom for authentication, rate limiting, background workers, listeners and idle connections when sizing PostgreSQL `max_connections` across replicas. |
| `KUMI_MAX_BODY` | From specs | App-wide body limit in bytes. The largest HTTP text input `max` plus 256 KiB, clamped to 1–64 MiB. An explicit setting wins even when smaller. Account for extra fields, escaping and multibyte text. Larger bodies get `413`. |
| `KUMI_MAX_CONNECTIONS` | `2048` | Connections that may send requests. Each has a thread. See [Limits and timeouts](#limits-and-timeouts). |
| `KUMI_MAX_LIVE` | `100000` | Open live pages. They have no thread, only a socket, and a budget of their own: they cannot use up the room for connections. One costs a file descriptor and about 3 KB (below), so the default is about 300 MB when full; the open-file limit usually bounds it long before. |
| `KUMI_LIVE_THREADS` | hardware threads, at most `4` | Threads that render and write live pages when one round of the streamer's pushes is too much for one (four pages or more to render, a page with 64 frames or more to write). They exist only for that round. A page with at most 32 watchers is pushed by the connection that changed it and needs none. |
| `KUMI_LIVE_MEMORY` | `64` | Megabytes of rendered pages kept so that the next push can be a patch instead of the whole page: one page per group of streams that show the same. Beyond it, pushes are whole pages. |
| `KUMI_MAX_LIVE_PER_CALLER` | `64` | Open live pages per signed-in actor, and per client address for callers who are not signed in. A WebSocket changing identity moves its slot to the new caller or closes if that caller is at the limit. `off` for no such limit. |
| `KUMI_LIVE_LIFETIME` | `600` | Seconds after which the server ends a live page's stream. The page opens a new one by itself, which is checked like the first. |
| `KUMI_CONCURRENCY` | SQLite: 1 per CPU, 4 to 32; PostgreSQL: 4 per CPU, 8 to 64 | Requests running at once; the rest wait in line. On SQLite, concurrent database reader connections are bounded separately (1 per CPU, 4 to 16) and released before JSON/HTML rendering so higher request concurrency overlaps parsing, rendering and sockets without duplicating SQLite page caches. |
| `KUMI_IDLE_TIMEOUT` | `75` | Seconds a connection may sit between requests before the server closes it. |
| `KUMI_REQUEST_TIMEOUT` | `30` | Seconds a whole request, body included, may take to arrive. Its head must arrive within 10 of them. |
| `KUMI_RUN_TIMEOUT` | `30` | Seconds a script may run. Past that the call is abandoned: the client gets `504` and nothing the call did is committed. See [Scripts that run too long](#scripts-that-run-too-long). |
| `KUMI_SHUTDOWN_TIMEOUT` | `15` | Seconds the server waits after `SIGTERM` or `SIGINT` for in-flight requests and queued writes to finish cleanly before exiting. New connections are refused at once and idle keep-alive sockets and live streams close immediately. |
| `KUMI_MAX_ABANDONED` | `4` | Abandoned calls of one script that may still be running before new calls to that script are refused with `503`. |
| `KUMI_SQLITE_CHECKPOINT` | behind the writers | SQLite only. By default a thread of its own copies the write-ahead log into the database while writers go on. With 4 KB pages the log usually stays near 16 MB. Under continuous load the thread tries to restart it at about 256 MB, or 64 MB when writers compete. Long readers can delay the restart. After a power failure the commits of the last few thousand log pages can be missing, where SQLite's own checkpoints bound that at 1,000 pages. `inline` leaves checkpoints to SQLite, inside commits: a log file of about 4 MB, and every writer waits when one runs. On macOS a checkpoint's syncs are full ones (`F_FULLFSYNC`) in both modes, so that the database is whole after a power failure there too. See [how it works](how-it-works.md#the-connection-layer). |
| `KUMI_MAIL` | `log` | `log` prints each message as a JSON line. `smtp` hands it to any SMTP server. `webhook` POSTs each message as JSON over HTTPS to `KUMI_MAIL_WEBHOOK_URL`. `resend` posts it to Resend. Any other value is refused at start. In production (`KUMI_DEV` unset) on an app with `mail = true` scripts, leaving `KUMI_MAIL` unset logs a startup warning (set `KUMI_MAIL=log` explicitly to silence it). |
| `KUMI_SMTP`, `KUMI_MAIL_FROM` | none | Needed with `KUMI_MAIL=smtp`: the server's `host:port` and the sender's address. Without them the server does not start. See [Jobs and mail](#jobs-and-mail). |
| `KUMI_SMTP_TLS` | `auto` | TLS mode for `KUMI_MAIL=smtp`: `auto` (implicit TLS on port 465, `STARTTLS` on port 587 or when advertised by `EHLO`, plain otherwise), `starttls` (require `STARTTLS`), `implicit` (TLS from byte 0), or `off` (plain only). |
| `KUMI_SMTP_USER`, `KUMI_SMTP_PASS` | none | Optional credentials for `KUMI_MAIL=smtp` (`AUTH PLAIN`, with `AUTH LOGIN` fallback). Must be set together. Refused over plain text on non-loopback hosts unless `KUMI_SMTP_TLS=off` is set explicitly. |
| `KUMI_MAIL_WEBHOOK_URL`, `KUMI_MAIL_WEBHOOK_TOKEN` | none | Used with `KUMI_MAIL=webhook` (alongside `KUMI_MAIL_FROM`): `KUMI_MAIL_WEBHOOK_URL` must be an `https://` endpoint (or loopback `http://` for local relays/tests) that receives `{from, to, subject, text, html?, reply_to?, headers?, tags?}` JSON plus `Idempotency-Key` when set and optionally returns `{"id":"..."}` (stored in `kumi_outbox.provider_id`). `KUMI_MAIL_WEBHOOK_TOKEN` is optional and sent as `Authorization: Bearer <token>`. |
| `KUMI_TLS_CA` | none | Optional path to a PEM file of extra CA certificates trusted alongside Mozilla's WebPKI roots (`webpki-roots`) for PostgreSQL TLS, SMTP TLS, and outbound HTTPS. |
| `RESEND_API_KEY`, `KUMI_MAIL_FROM` | none | Needed with `KUMI_MAIL=resend`: without them the server does not start. Delivery uses the built-in pooled HTTPS client. |
| `KUMI_SEED` | none | A SQL file run once when the database is created (logged on stderr with file path and statement count). |
| `KUMI_MIGRATE` | on | `off`: write nothing to a database that exists. When it needs anything (pending migrations, a record of what it already has, new columns in the runtime's own tables), say what and exit. |
| `KUMI_BASELINE` | none | For one start: what a database without a history already has, as the file name of its last migration, or `schema.sql` for all of it. See "A database older than the migrations" and "A database the app did not create". |
| `KUMI_DEV` | off | `1` enables the `x-kumi-actor` test header and drops the `Secure` cookie flag. The header is honoured only when the server listens on a loopback address and the request's `Host` is `localhost`, `127.0.0.1` or `[::1]`. Without `KUMI_SECRET` it signs sessions with a built-in secret, on a loopback address only: on any other address the server does not start until `KUMI_SECRET` is set. Never set it in production. |
| `KUMI_DEV_STATIC` | unset | Set automatically by `kumi serve`, not by you: path to the app's `static/` directory so `/static/*` files are served live from disk with `Cache-Control: public, no-cache` and a fresh `ETag` (instant CSS/JS/asset edits without recompiling). Only honoured when `KUMI_DEV=1`. |
| `KUMI_DESKTOP_TOKEN` | unset | Set automatically by a local desktop shell (`kumi desktop`, `mode = "local"`): a random per-launch token (at least 16 characters). Every request must carry the matching `__kumi_desktop` cookie (set via `GET /_kumi/desktop-auth?token=...`) or `x-kumi-desktop-token` header; requests without it are answered `403`. When set (or when `KUMI_ADDR` ends in `:0`), the server prints `KUMI_READY http://<bound-addr>` on stdout once listening. |
| `KUMI_DESKTOP_STDIN_WATCH` | off | Set to `1` by a local desktop shell: the server watches standard input and shuts down cleanly as soon as stdin closes (EOF), so no background server is left running if the desktop window exits or crashes. |
| `KUMI_SERVING` | not set | A file the server creates if need be and keeps locked for as long as it lives. `kumi serve --env <name>` sets it to a file in the environment's folder; `kumi env list`, `remove` and `copy` ask that lock whether the environment is being served. A second server given the same file does not start. |
| `KUMI_CALL_LOG` | off | `1` records every script call and job run in the table `kumi_calls`. A release needs `call_log = true` under [`[ops]`](#what-a-release-carries-ops). See [The call log](#the-call-log). |
| `KUMI_RECORD` | `off` (`errors` under `kumi serve`) | `errors` records the input and seed of calls that ended in an internal error or a panic, `all` of every call, so that `kumi replay` can run them again. A release needs `call_log = true` under [`[ops]`](#what-a-release-carries-ops). See [Recorded calls](#recorded-calls). Any other value stops the server at start. |
| `KUMI_REPLAY_BY` | unset | Set by `kumi serve` for an app on PostgreSQL, not by you: the `kumi` program (and the environment) the dashboard's "Replay on a copy" asks for the copy. Read in development mode only. |
| `KUMI_REPLAY` | unset | Set by `kumi replay`, not by you: the id of one recorded call (`<id>:json` for the answer as one JSON object). An app started with it serves nothing; it runs that call again in the database `KUMI_DB` names, rolls it back, prints what it came to and exits. A release built without `replay = true` under [`[ops]`](#what-a-release-carries-ops) stops and says so. |
| `KUMI_RECORD_BYTES` | `65536` | The most bytes one call's recorded input may take. A larger one is noted and not stored. |
| `KUMI_RECORD_DAYS` | `7` | How long recorded input is kept. Older input is removed; its row of the call log stays. |
| `KUMI_RETAIN_DAYS` | `30` | How long completed jobs (`kumi_jobs`), sent mail (`kumi_outbox`) and sent outbound HTTP requests (`kumi_http`) are kept before automatic hourly pruning. Pending and failed rows are never removed. Set `0` to keep finished rows forever. |
| `KUMI_CALL_LOG_ROWS` | `100000` | How many calls the table keeps. Older ones are deleted as new ones are written. |
| `KUMI_DASHBOARD` | off | `role:admin` lets signed-in actors with that role use the built-in dashboard under `/_kumi/`; everyone else gets a 404. `off` closes it under `kumi serve` too. A release needs `dashboard = true` under [`[ops]`](#what-a-release-carries-ops). See [The dashboard](#the-dashboard). |
| `KUMI_RETRIES` | `12` | PostgreSQL only: how often a call is run again after the database stopped it for colliding with another one (`SQLSTATE 40001`/`40P01`). `0` switches that off. |
| `KUMI_JOB_TIMEOUT` | `300` | Seconds a job may run. Past that the run is given up on: nothing it did is committed, and it counts as one failed attempt. See [Jobs and mail](#jobs-and-mail). |
| `KUMI_SCHEDULES` | `all` (or `off` if `[jobs] schedules_default = "off"` in `kumi.toml`) | Which scheduled jobs this server process runs: `all`, `off`/`none` (disable all schedules on this instance), or a comma-separated allow-list of declared scheduled script IDs. Unknown script names are refused at start; filtering never deletes other servers' `kumi_schedules` rows. |
| `KUMI_HTTP` | `send` | For apps whose scripts declare `http`: `send` (default) reaches every declared host; `send:host1,host2` reaches only those hosts (case-insensitive, optional `:port`) and suppresses every other host; `off` sends nothing to other servers. Suppressed stored requests are printed and counted as sent, suppressed waited-for requests get the answer their host declares for tests, and secrets for suppressed hosts are not required at start. Any other value is refused at start. |
| `KUMI_HTTP_TIMEOUT` | `10` | Seconds one request to another server may take (1 to 120). |
| `KUMI_HTTP_ROUTE` | — | Dev-only host rerouting (`api.stripe.com=http://127.0.0.1:8792,*=http://127.0.0.1:8793`) for pointing declared HTTPS hosts (or any unlisted public host via `*`) at local fake servers during end-to-end tests. Exact host entries take precedence over `*`; private/loopback addresses are never matched by `*`. Preserves the original `Host` header so one local server can serve multiple routed domains. Requires `KUMI_DEV=1` and loopback targets (`127.0.0.1` or `localhost`); refused at startup otherwise. |
| a script's `secret` (for example `STRIPE_KEY`) | none | Every variable a script names as `secret` under `http` in `[effects]`. Without one of them the server does not start and says which script wants it for which host. Its value is sent to that host only. See [capabilities.md](capabilities.md#requests-to-other-servers). |
| a script's webhook `secret` (for example `STRIPE_WEBHOOK_SECRET`) | none | Every variable a script names as `secret` under `[webhook]`: the signing secret its sender gave you. Without one of them the server does not start and says which script checks its requests with it. See [capabilities.md](capabilities.md#signed-webhooks). |
| `KUMI_ETAG` | off | `1` gives every successful `GET` of a page or a JSON answer a strong `ETag` and answers `304` to a matching `If-None-Match`. Costs one SHA-256 hash per answer. Static files are tagged always. See [capabilities.md](capabilities.md#etags-and-conditional-gets). |
| `KUMI_RESPONSE_CACHE_MB` | `16` | Memory budget (MiB) for the response cache on public `GET` pages that declare `cache = true` or `cache = { until = "minute" | "hour" | "day" | "midnight" }`. Entries keep the raw response and a strong `ETag`, and compress on first gzip request. Local commits invalidate affected tables immediately. On SQLite, cacheable reads also check the writer’s `PRAGMA data_version` every 250 ms for commits by other connections. If the writer is busy or has been replaced, the cache invalidates all tables on that check. Set `0` to disable response caching. |
| `KUMI_GZIP` | public | By default compresses public/unauthenticated text answers and static files of 1,024 bytes and more with gzip for requests that accept it (authenticated answers stay uncompressed for BREACH safety). `1` compresses authenticated answers too; `0` turns compression off (use behind a compressing proxy). Static files are compressed once. See [capabilities.md](capabilities.md#compression). |
| `KUMI_RATE_LIMITS` | `on` | `off` switches off every `limit` the app's scripts declare, for a load test. Any other value is refused at start. See [capabilities.md](capabilities.md#rate-limits). |
| `KUMI_RATELIMIT_STORE` | `memory` | `memory` keeps rate-limit counts in process memory (zero DB overhead). `db` stores counts atomically in `kumi_ratelimits` so multiple server replicas share one limit with zero Redis. Any other value is refused at start. |
| `KUMI_RATELIMIT_ALLOW_IPS` | none | Comma-separated IPv4/IPv6 addresses and CIDRs (for example `66.249.64.0/19,10.0.0.0/8,::1`) exempt from rate limits (verified crawlers, office egress, internal monitors). Invalid CIDRs are refused at start. |
| `KUMI_RATELIMIT_ALLOW_HEADER` | none | Trusted reverse-proxy / verified-bot bypass header as `Header-Name: expected-value` (for example `cf-verified-bot: true`), matched in constant time. Only set behind a proxy that strips/replaces the header from untrusted clients. |
| `KUMI_PASSWORD_COST` | `15` | For apps whose scripts use `cx.password`: the cost of a new password hash, as the base-2 logarithm of scrypt's N, from 10 to 20. 15 is 32 MiB and about 55 ms per hash or check; each step doubles both. Hashes made at a lower cost keep verifying. Any other value is refused at start. See [capabilities.md](capabilities.md#passwords). |
| `KUMI_ERRORS_DSN` | unset | Optional Sentry-compatible DSN (`https://<key>@<host>/<project_id>`, or `http://127.0.0.1:...` for local proxies). When set, Kumi posts standard Sentry v7 envelopes asynchronously on a bounded background thread for script panics, 5xx script errors, and final/timed-out job failures (with `script`, `route`, `error_code`, `call_id`/`job_id`, `release`, and `environment`). Never blocks request handling. Malformed DSNs are refused at start. A release needs `errors = true` under [`[ops]`](#what-a-release-carries-ops), unless the app speaks TLS anyway (PostgreSQL, mail, requests to other servers). |
| `KUMI_RELEASE` | `<app>@<kumi-version>` | Optional release identifier attached to `KUMI_ERRORS_DSN` error envelopes (for example a git SHA or deploy tag). |
| `KUMI_ENVIRONMENT` | `production` (or `development` under `KUMI_DEV=1`) | Optional environment tag attached to `KUMI_ERRORS_DSN` error envelopes (for example `staging` or `production`). |
| `KUMI_CLOUD_URL`, `KUMI_CLOUD_PROJECT_ID`, `KUMI_CLOUD_TOKEN` | none | CLI-only settings for `kumi deploy`, `kumi preview`, `kumi logs`, and `kumi env pull`: override `[cloud] url` / `project_id` from `kumi.toml` and supply the API token for the hosting control plane. |

## Put it behind a proxy

The server speaks plain HTTP/1.1: no TLS and no HTTP/2 (public text answers and static files compress with gzip by default; set `KUMI_GZIP=0` behind a compressing proxy). Run it behind something that does TLS and HTTP/2, such as Caddy, nginx or Cloudflare.

- Live pages use server-sent events, so the proxy must not buffer responses (`X-Accel-Buffering: no` is sent for nginx) and must allow a response that stays open. A quiet stream gets a comment line every 20 seconds, so a proxy read timeout of a minute is enough.
- Let the proxy keep connections to the app open (`keepalive` in an nginx `upstream`; Caddy does it by default). The server keeps an idle connection for 75 seconds, longer than the 60 seconds most proxies do, so the proxy is the one that closes it. If your proxy keeps them longer, raise `KUMI_IDLE_TIMEOUT` above its value.
- The proxy should send `Content-Length` or chunked request bodies; both are read. Requests whose length is ambiguous are refused with `400` rather than guessed at.
- A rule in the proxy that allows or denies by path (`deny /_kumi/`) sees the same path the app does. The app splits a path on its slashes before it decodes anything, and refuses with `400` what could be read two ways: an escaped slash (`%2F`) or backslash, a control character, `.` and `..` segments, two slashes in a row. A proxy that rewrites such paths before passing them on changes what your rule matched; let it pass the path as it came.
- The limit of live pages per caller counts callers who are not signed in by address. Behind a proxy every connection comes from the proxy, so when the peer is on the same machine or a private network, the app takes the last address in `X-Forwarded-For`, the one your proxy added. Make sure the proxy sets it (nginx: `proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for`; Caddy does by default). A peer on a public address is never believed about it.
- A script's rate limit that counts `per address` uses the same rule and the same header: without `X-Forwarded-For` from the proxy, every caller behind it shares one count. The counts are per server process; a limit that must hold across several processes belongs in the proxy.
- Public text answers and static files compress with gzip by default (`KUMI_GZIP=0` turns it off when the proxy compresses, so both do not compress twice; `KUMI_GZIP=1` compresses authenticated answers too). The app compares `If-None-Match` weakly, so a proxy that compresses and marks the tag weak (nginx) still gets a `304` for a static file or, with `KUMI_ETAG=1`, a page. For public pages cached at a CDN, set `[headers] "Cache-Control" = "public, s-maxage=3600, stale-while-revalidate=86400"` on the page spec (see [recipes.md](recipes.md#4-public-page-cdn-caching)).
- The server ends a live page's stream after `KUMI_LIVE_LIFETIME` and the browser opens a new one. Nothing needs configuring for that. What travels on the stream is in [how-it-works.md](how-it-works.md#the-live-page-protocol).
- Pass the `Host` header on as the browser sent it. The app compares it with `Origin` to refuse posts from other sites, and with `Referer` to decide where a form post without a `redirect` goes back to: with another `Host`, such a post goes to `/`.
- Outside development mode the session cookie is `__Host-kumi_session`: `Secure`, `Path=/`, no `Domain`, a name a browser accepts only from the host itself, so a sibling subdomain cannot set one. A browser sends it back only over HTTPS (browsers make an exception for `localhost`). The proxy's TLS is what makes sign-in work: over plain HTTP on any other host name the browser does not keep the cookie, and nobody stays signed in.

## Limits and timeouts

What the server does on its own, and the status a client sees:

| Situation | What happens |
|---|---|
| Headers over 64 KB, or more than 100 header lines | `431`, connection closed |
| Request line over 8 KB | `414`, connection closed |
| Body over `KUMI_MAX_BODY` | `413`, connection closed. With `Expect: 100-continue` the client learns before it sends the body. |
| A malformed request, or one whose length two parsers could read differently | `400` (`501` for a transfer coding other than chunked, `505` for a version other than HTTP/1.0 or 1.1), connection closed |
| A path with an escaped slash or backslash, a control character, a `.` or `..` segment, two slashes in a row or a broken `%` escape; a target with a fragment; a whole-URL target for another host than `Host`; `*` | `400`, connection closed |
| A text field with a zero byte or another control character (tab, line feed and carriage return aside) | `422`, error `invalid`. The script does not run. |
| A request that cannot be read at all: a body that is not valid JSON, not a JSON object or not UTF-8; a query string or form with more than 1,000 fields | `400`, error `bad_request`, with the reason as `detail`. The script does not run. |
| A request head not complete 10 s after its first byte, or a body not complete after `KUMI_REQUEST_TIMEOUT` | `408`, connection closed |
| A connection idle for `KUMI_IDLE_TIMEOUT` between requests | closed, nothing sent |
| A client that does not read its response for 30 s | closed |
| More requests at once than `KUMI_CONCURRENCY` | they wait in arrival order; `503` with `Retry-After: 1` after 10 s in line |
| Connections above seven eighths of `KUMI_MAX_CONNECTIONS` | responses carry `Connection: close`, and connections idle for over a second are closed, oldest first |
| A new connection at `KUMI_MAX_CONNECTIONS` | it takes the place of the longest-idle connection; if none has been idle for a second: `503` with `Retry-After: 1`, closed |
| More calls to a script than its `limit` allows one caller in the window | `429`, error `rate_limited`, with `Retry-After` (seconds until the window ends). The script does not run. |
| A script still running after `KUMI_RUN_TIMEOUT` | `504`, error `run_timeout`, connection closed. Nothing the call did is committed. |
| PostgreSQL: a call's connection was dead before its first statement, and the call had already sent a request it waited for | `503`, error `connection_lost`, with `Retry-After: 1`. Nothing was saved and the call was not run again; the other server got the request once |
| A script with `KUMI_MAX_ABANDONED` abandoned calls that have not returned | `503`, error `script_stuck`, with `Retry-After: 30`, at once, for that script only |
| A live page asked for as a stream by a caller the page does not accept | the page's own error (`401`, `403`, `404`, `422`), no stream |
| More live pages than `KUMI_MAX_LIVE` | `503` for the stream; the page itself still loads, and its script asks again after a pause that grows to a minute |
| More live pages for one caller than `KUMI_MAX_LIVE_PER_CALLER` | `429` for the stream, error `too_many_live_pages_per_caller`; otherwise as above |
| A live stream open for `KUMI_LIVE_LIFETIME`, or whose session cookie has run out, or whose actor signed out, or whose page no longer renders for its caller | ended by the server. The page opens a new one, which is answered like a first request. |
| A live client that disconnects | its stream and subscription are dropped within a second while its page is being pushed (a stream is looked at for two seconds after anything was written to it), and otherwise when its next ping is due: within 21 seconds of the last frame written to it |

**Open files.** Every connection and every live page is a file descriptor. At start the server reads its open-file limit, keeps some for the database (four per request that may run at once, plus 64), and divides what is left: when there is not room for `KUMI_MAX_CONNECTIONS` and `KUMI_MAX_LIVE` both, live pages get a quarter and connections the rest, and it says so on standard error. Each has its own share, so open live pages can never use up the room for connections. With the usual default of 1,024 open files and 12 CPUs that is 684 connections and 228 live pages on SQLite, 576 and 192 on PostgreSQL. An app without live pages keeps everything for connections. On macOS the default is 256 open files, which leaves room for far fewer. For more, raise the limit: `LimitNOFILE=65536` in a systemd unit, or `ulimit -n 65536` before starting.

**Memory.** Measured on the example app: about 1.3 KB for a connection that waits, also one that has served a page (5,000 open, release build; the kernel's socket memory is not in it), about 3 KB per open live page (measured with 20,000 open: 1 KB in the server process and about 2 KB of socket memory in the kernel; a page that reads the actor also keeps its last render per caller, within `KUMI_LIVE_MEMORY`), and a SQLite page cache per connection (`cache_size=-500`, a target of 500 KiB; the server's one write connection has `-2000`, SQLite's own default).

For databases larger than 8000 KiB, a server reader starts with a small four-page cache and asks SQLite to map up to 32 MiB of the main file only once it becomes busy (16 calls within a second, between transactions). That keeps quiet sites and first requests at minimal memory and disk I/O while matching full mapped throughput under load. SQLite still consults the WAL and manages all locks. The operating system shares clean pages between connections. They count toward each mapping's RSS, even when they occupy physical memory just once. On systems without mapping support SQLite uses ordinary reads. Use local storage and SQLite's backup tools. Truncating a live database outside SQLite or a storage fault on a mapped page can crash the process.

### Scripts that run too long

A script may run for `KUMI_RUN_TIMEOUT` seconds. A thread cannot be stopped from outside, so past the deadline the call is *abandoned* rather than killed:

- The client is answered `504` (`run_timeout`) and its connection is closed.
- The call's database connection refuses every further statement and the commit, so **an abandoned call commits nothing**: a `504` with this error means none of its writes, mail or jobs happened. A call whose commit had already begun at the deadline is left to finish and answers normally.
- Its place among the requests that may run at once goes to the next request in line.
- One line is logged, with the script's name: `"source":"script"`, `still running after 30 s (KUMI_RUN_TIMEOUT)`.
- When the script does return (at its next statement, usually), its database connection is closed, never reused.

What cannot be taken back is the thread and the database connection of a script that never returns: a query that never ends, or a computation that does not stop. Each such call keeps one of both until the process is restarted, and on SQLite a write that hangs keeps the one writer's place, so every other write fails after five seconds. To keep that from growing, a script with `KUMI_MAX_ABANDONED` abandoned calls still running gets no new calls: they are answered `503` (`script_stuck`) at once, and the rest of the app keeps working. The log line is the signal to fix the script; restart the process to free what it holds.

The deadline is checked four times a second, so a call may run up to a quarter of a second longer than the setting. It covers scripts called over HTTP and the renders of live pages. Jobs run by the background worker have a deadline of their own, `KUMI_JOB_TIMEOUT` ([Jobs and mail](#jobs-and-mail)).

Deep recursion is a different failure: threads that run scripts have a stack of 2 MB, and a script that recurses past it does not fail, it ends the whole process. `kumi check` refuses recursion in a script body.

**Stopping.** On `SIGTERM` or `SIGINT` the server refuses new connections, closes idle connections and live streams, and exits when the requests in flight and the queued writes are done, or after `KUMI_SHUTDOWN_TIMEOUT` (15 s). A request still running then is cut: a script's writes are one transaction, so it has either happened completely or not at all, but its client gets no answer. New connections are refused from the first moment, so take the instance out of the proxy before stopping it.

How these numbers were measured, and what the server did under load before and after this design: [bench/load/RESULTS.md](../bench/load/RESULTS.md).

What all of this defends against, what it does not, and what is left to you (TLS, rate limiting, the database user's rights): [security.md](security.md).

## The database

An app is written for one database: `database = "sqlite"` (the default) or `database = "postgres"` in `kumi.toml`.

### SQLite

- The file named by `KUMI_DB`, plus its `-wal` and `-shm` companions, is the whole state of the app, including the job queue, the mail outbox, when each scheduled job is next due, and the call log.
- Back it up with a tool that understands SQLite's write-ahead log, such as Litestream or `sqlite3 .backup`. Copying the file while the server writes to it can produce a corrupt copy.
- One server process should own the file. Live updates are published inside that process, and one worker works its jobs and mail: it holds a lock on `<database>-lock`, an empty file beside the database that is no part of the app's state. A second server process started on the same file answers requests, but its worker waits until the first process is gone and says so in the log (`another server process is working the jobs and mail of ...`); what is queued through the second is run by the first one's worker when that next looks.

### PostgreSQL

Point the app at a database with a URL:

```
KUMI_DB='postgres://app:p%40ssword@db.internal:5432/shop'
```

- Every part is percent-decoded, so write `%40` for `@`, `%2F` for `/`, `%3A` for `:` and `%25` for `%` in the password. The port defaults to 5432 and the database name to the user name. `postgresql://` works too.
- Settings go after a `?`, joined with `&`: `connect_timeout=5` (seconds, default 10), `application_name=shop`, `options=-c%20search_path%3Dshop` (passed to the server as start-up options; this example puts the app in the schema `shop`), `sslmode` (`disable` by default, `prefer`, `require`, `verify-ca`, or `verify-full`), `channel_binding` (`prefer` by default, `disable`, or `require` for RFC 5929 `SCRAM-SHA-256-PLUS` over TLS, as used by Neon and similar hosts), and `auth` (below).
- The database must exist. On first start the server creates its own tables (their names start with `kumi_`) and the tables of `schema.sql` in the first schema of the `search_path`, which is `public` unless you set it. The user needs the right to create tables, functions and triggers there; making it the owner of the database or of its schema is the simple way.
- **Sign-in.** With a password in the URL, the server has to sign the app in with `scram-sha-256` (the default of current PostgreSQL), in which the password never leaves the app and the server proves that it knows it too. The connection is not encrypted, so anything weaker would hand the password, or the app's trust, to whoever answers at the database's address. A server that asks for something weaker is refused, and the error names the setting that allows it: `auth=md5` (an MD5 answer too), `auth=password` (the password in clear text too), `auth=any` (whatever the server asks, including nothing at all). Better: set the user to `scram-sha-256` in `pg_hba.conf` and store its password again so it is kept as SCRAM. Without a password in the URL the default is `auth=any`: that is `trust`. Two more things are refused whatever `auth` says: a server that says it is ready without having said the app is signed in, and, from a database on another machine, a SCRAM exchange with fewer than 4,096 hashing rounds (PostgreSQL's default; `scram_iterations` on the server). If your database is set lower, raise it and set the user's password again. Sign-in as a whole has `connect_timeout`.
- **When the database restarts** (or fails over, or a pooler closes idle sessions), the connections the app keeps are dead. One that has waited more than a moment is looked at before it is used again and replaced if it is closed, and a call that finds its connection dead before the database acknowledged anything is run once more on a new one. The one call that is not run again is a call that had already sent a request to another server and waited for its answer (`cx.http.get`, `post_json`, `post_form`): the second run would send it again, so the caller gets `503`, error `connection_lost`, with `Retry-After: 1`. Nothing of that call is in the database; the request to the other server was made once. So requests that arrive after the database is back succeed; only those that were in the middle of a transaction when it went away fail, and those during the outage.
- A server process opens one connection per request in flight, keeps up to 64 of them for reuse, and holds one more for live updates. The background worker uses three (its own, one for the job it is running, and one that does nothing but hold the advisory lock that says this worker lives). Leave room for that in `max_connections`.
- Connect to PostgreSQL itself or to a pooler in session mode. A pooler in transaction mode breaks prepared statements, `LISTEN` and the worker's advisory lock.
- Several server processes can serve one database: live updates reach every process, because the database sends them; a job is run and a message is sent by one process only, because a worker claims each before it starts ([Jobs and mail](#jobs-and-mail)); and processes that start at the same moment set the database up one after the other ([More than one process](#more-than-one-process)).
- A script that declares no writes runs in a read-only transaction: the server itself refuses a write from it, also one made by a function its query calls.
- Writes run as serializable transactions. When two calls collide, PostgreSQL stops one with `SQLSTATE 40001` (or `40P01` for a deadlock), and the server runs that call again by itself, up to `KUMI_RETRIES` times (default `12`) with a short random exponential pause. Nothing of the stopped attempt remains: its writes are rolled back and its mail and jobs were never stored. If a call is still colliding after every retry, it returns HTTP `503` (`"busy"`, with `Retry-After: 1`) and logs a `database` line; under sustained hot-row contention (like a shared counter), append one row per request and fold it into totals in a background job, or raise `KUMI_RETRIES`.
- A seed file (`KUMI_SEED`) may give its rows ids of its own, and so may a migration (reference rows, a table copied into a new one); after loading a seed and after each applied migration, the server moves every identity and serial sequence past the highest id its table holds.
- The whole state of the app is in that database. Back it up the way you back up any PostgreSQL database.

### The database user

Every statement of the app runs as the user in `KUMI_DB`: the tables of `schema.sql`, a seed, each migration, every query of every script, and the dashboard's views of the tables. What that user may do in the server, a script's SQL may do. Give the app a role of its own:

```
CREATE ROLE shop LOGIN PASSWORD '...' NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
CREATE SCHEMA shop AUTHORIZATION shop;
ALTER ROLE shop SET search_path = shop;
```

- **No `SUPERUSER`.** A superuser's SQL reads and writes files of the database server's machine (`pg_read_file`, `COPY ... TO '/path'`), runs programs there (`COPY ... TO PROGRAM`) and changes the server (`ALTER SYSTEM`, `CREATE EXTENSION`).
- **No `CREATEROLE`, no `CREATEDB`**, and not a member of `pg_read_server_files`, `pg_write_server_files`, `pg_execute_server_program`, `pg_read_all_data` or `pg_write_all_data`: each gives back a part of the above.
- **Owner of the app's schema and of nothing else.** The app creates its tables there at its first start. It needs no right on the database beyond connecting: not `CREATE`, which would let it make schemas and install extensions.
- Live pages (`LISTEN`/`NOTIFY`), the advisory locks of a start and of the workers, and serializable transactions need nothing more than this.

The app looks once at start and writes a warning to its log when the user it was given is a superuser. It does not refuse to run.

In development this is done for you: on the private server `kumi` runs, `check`, `test` and `serve` sign the app's SQL in as roles of exactly this kind, one per checkout for checking and testing and one per development database, and `kumi` keeps the server's superuser for making those roles and their schemas. A development schema made by a kumi from before this is handed to its role, rows included, the first time it is served. A server you name with `KUMI_PG` is used as the user in that URL; name one that is no superuser and may create schemas (`GRANT CREATE ON DATABASE ... TO ...`), and `kumi` warns when it is one.

**TLS.** The PostgreSQL driver speaks TLS in-process via `SSLRequest` (`rustls` + `webpki-roots`). Set `sslmode=require` (encrypt without verifying the server certificate, matching libpq), `sslmode=verify-ca` (verify the certificate chain against WebPKI roots and `KUMI_TLS_CA`), `sslmode=verify-full` (verify both certificate chain and hostname), `sslmode=prefer` (try TLS, fall back to plain TCP if the server declines), or `sslmode=disable` (plain TCP, the default when omitted). Set `KUMI_TLS_CA` to trust a private CA bundle.

In development none of this needs setting up: `kumi check`, `kumi test` and `kumi serve` use a private server that kumi creates from the local PostgreSQL installation and keeps in its cache folder (`kumi pg status|url|stop`; `kumi clean` deletes it; `KUMI_PG=<url>` makes them use a server of yours instead). `KUMI_PG_DIR`, `KUMI_PG_PORT` and `KUMI_PG_BIN` say where that server keeps its files, which port it takes and where PostgreSQL's programs are; [AGENTS.md](../AGENTS.md), "Writing for PostgreSQL", has the table.

To try a built binary, give it a database of its own. In the server kumi runs:

```
psql "$(kumi pg url)" -c 'CREATE DATABASE shop_try'
KUMI_SECRET=... KUMI_DB="$(kumi pg url | sed 's#/postgres$#/shop_try#')" .kumi/release/shop
```

`kumi pg url` ends in `/postgres`, the database the server starts with; the second line swaps that name. Or `scripts/dev-postgres.sh start`, which runs another throwaway server and prints its URL; `scripts/dev-postgres.sh rm` deletes it.

## Kept files

An app whose scripts take or keep files (`type = "file"`, `files = true`) stores the bytes of every kept file in a folder, under the SHA-256 of the bytes (`<folder>/<first two characters>/<hash>`), and one row per kept file in the table `kumi_files` of its database (id, hash, size, content type, name, the script that kept it, when).

- **Where.** `KUMI_FILES` names the folder. On SQLite it defaults to `<database file>.files`, beside the database. On PostgreSQL there is no default and the server does not start without it: several servers of one database must be given the same folder (a shared volume), and nothing about a database URL says where that is. `kumi serve --env <name>` gives every environment a folder of its own.
- **Back it up with the database.** A row names bytes in the folder: a database restored without the folder shows files whose address answers `404`, and a folder restored without the database holds bytes nothing names (they are removed, below). Copy the folder after the database, never before: bytes are written before their row is committed, so a folder that is newer than the database only holds a few files too many.
- **What is removed.** Bytes that no row names are deleted by the server at start and every hour, once they have lain there for an hour. A row goes when a script forgets the file (`cx.files.forget`); the same bytes kept twice are stored once and stay while one row names them.
- **Sizes.** A script says how large each of its files may be (`max_bytes`), and a form with files may be as large as its script's files together plus `KUMI_MAX_BODY` for its other fields; a file that is larger is refused while it arrives. Files are written to `<KUMI_FILES>/tmp` as they arrive (beyond 64 kB each), on the disk the kept files are on: keeping one is then a second name for the file and no copy, and one free-space figure covers both. A JSON caller's file travels as base64 inside the body and is bound by `KUMI_MAX_BODY` as any body is. So is a form with files that is sent in chunks (`Transfer-Encoding: chunked`) instead of with a length: it is read into memory first, and a file that would be taken with a `Content-Length` is `413` there. Browsers send a length; a proxy in front should pass it on (buffer the request) for routes that take files. The time a request may take to arrive (`KUMI_REQUEST_TIMEOUT`, 30 s) holds for an upload too: raise it where large files come over slow lines.
- **What an upload may cost before anyone keeps it.** A form with files for a script that is not for the caller (nobody signed in, or without the role) is answered `401` or `403` before its body is read; a browser that only has to sign in is sent to the app's sign-in page (`login` in `kumi.toml`) instead, as early. Uploads still arriving hold at most `KUMI_UPLOAD_SPACE` on the disk together (default 1 GB), a quarter of it for callers who are not signed in; one more is answered `503`, also in the middle. With less than `KUMI_FILES_MIN_FREE` free on that disk (default 512 MB) a script that takes files answers `507`, whichever way the file came, so that uploads cannot fill the disk the database is on. An upload whose connection ends is off the disk at once; what a killed server left is removed within a day.
- **Serving.** A kept file is served from `/_kumi/files/<id>` under an address the server signed with `KUMI_SECRET`, good for one to two hours, to whoever has the address. The file is sent from the disk a piece at a time, so a large one costs a buffer and not its size (no ranges: a download that breaks starts over), and at most `KUMI_FILE_DOWNLOADS` files are on their way to callers at once (64 unless set; one more is answered `503` with `Retry-After: 1`). A proxy in front must pass that path on and should not cache it for longer than the address lives.

### Kept files in R2 or S3

With `KUMI_FILES=s3` kept files live in a bucket of S3-compatible object storage (Cloudflare R2, AWS S3, MinIO) instead of a folder, and a server needs no disk of its own for them: several servers of one database share the bucket.

```
KUMI_FILES=s3
KUMI_S3_ENDPOINT=https://<account id>.r2.cloudflarestorage.com
KUMI_S3_REGION=auto
KUMI_S3_BUCKET=media
KUMI_S3_ACCESS_KEY_ID=...
KUMI_S3_SECRET_ACCESS_KEY=...
```

- **The same rules.** One object per kept file under `<KUMI_S3_PREFIX><hash>`, put before its row is committed, removed by the sweep once no row has named it for an hour. Every request is signed (AWS Signature Version 4) over the file's SHA-256; a put streams the upload and a get hands the bytes on a piece at a time, so a large file costs a buffer. The bucket's addresses are path-style (`<endpoint>/<bucket>/<key>`). Settings that do not describe a bucket stop the server at start.
- **Serving.** A kept file's address (`{{ file_url(id) }}`, `cx.files.url(id)`) is answered with a `302` to a presigned GET of the object, good for five minutes, that carries the type and name the file is served with from the app (a page or a script is still a download of `application/octet-stream`): the bytes go from the bucket to the browser. For cross-origin `fetch()` / XHR / WebGL requests (`Origin` header present, no `Range` header, up to 16 MiB), Kumi automatically streams the bytes directly (`200 OK`, `Vary: Origin`, with Kumi's own `[cors]` headers) so browsers never hit the Fetch Standard's cross-origin `302` → `Origin: null` downgrade; set `KUMI_FILES_PROXY=1` to always stream directly or `KUMI_FILES_PROXY=0` to always redirect (if you redirect large > 16 MiB or `Range` cross-origin `fetch()` requests to S3/R2, the bucket's CORS rule must allow `GET`/`HEAD` from `"*"` because cross-origin redirects send `Origin: null`). A file a script answers (`FileAnswer::kept`) is sent by the server, read from the bucket as it goes.
- **Public files.** `cx.files.public_url(id)` gives a lasting address signed by the server, for what anyone may see (an avatar, a picture in a post). With `KUMI_FILES_PUBLIC_URL` it is answered with a redirect there (`<KUMI_FILES_PUBLIC_URL>/<prefix><hash>`, cached for a day), so a CDN in front of the bucket serves the bytes; without it the server sends the file itself.
- **Back it up with the database**, as a folder: R2 and S3 keep the objects; turning on the bucket's versioning keeps those the sweep removes for a while.
- **What differs from a folder.** Uploads still arrive on the server's own disk, in its temp folder, and `KUMI_FILES_MIN_FREE` holds there. The sweep looks at an object's age and then deletes it, in two requests: the same bytes kept again in the instant between them are lost with the old object, where a folder moves the file aside first.

## Requests to other servers

An app whose scripts declare `http` under `[effects]` talks to other servers ([capabilities.md](capabilities.md#requests-to-other-servers)). What that needs and what it does on a server:

- **Built-in HTTP/1.1 + TLS client.** Requests run in-process with `rustls` (WebPKI roots plus optional `KUMI_TLS_CA`) and a bounded keep-alive connection pool per `(scheme, host, port)` (up to 8 idle sockets per host, 30 s idle TTL), with automatic single retry if a pooled socket was closed by the peer. No external `curl` binary is required.
- **The secrets** scripts name, as environment variables. They are read once at start.
- **What is defended.** A script reaches only the hosts its spec lists, checked for every request. The secret of a host goes to that host only. A body sets only the headers its host's entry lists, and never one that carries a credential. Nothing a request holds is passed on a command line or written to the log. Redirects are not followed, so a declared host cannot send a request and its secret on to another one. A transaction is never open while a request is waited for.
- **What is not.** The host is checked by name, not by address: a declared name that resolves to a private address reaches it (do not declare hosts you do not trust to stay where they are). A script that builds a path from input can reach any path on a declared host. A slow host holds one of the server's request places per waiting call, up to `KUMI_HTTP_TIMEOUT`: rate-limit public scripts that wait for another server. Stored requests, bodies included, stay in the table `kumi_http`.
- **Delivery.** Stored requests are sent by the background worker, one at a time, by one process when several share a database (a claim on the row, as for mail). After a failure the next try comes 1, 4, 16 and 64 minutes later, then the request is given up on and stays in `kumi_http` with its last outcome: `SELECT id, script, url, attempts, error FROM kumi_http WHERE sent_ms IS NULL`. To send one again, set its `attempts` to 0.

## Scheduled jobs

Jobs with a `schedule` in their spec need nothing set up: the server queues them when they are due. `kumi routes` lists them.

- Schedules default to UTC and accept an optional IANA time zone (`tz = "Europe/Copenhagen"` in the job's spec), independent of the server's local clock.
- When each job is next due is stored in the table `kumi_schedules`, so stopping and starting the server does not run a job twice or skip its turn. If the server was down while a job came due, however often, the job runs once on the next start.
- A schedule that is new, or whose text changed in this release, first runs the next time it comes round, not at start-up.
- On SQLite, run one server process per database file. On PostgreSQL several processes may share a database: a scheduled job is queued once and run once, and live updates reach every process.
- If the server's clock jumped far ahead and was corrected, a schedule planned meanwhile is brought back to its next time at the following start.
- The queue keeps one finished row per schedule: queueing a run deletes the finished row of the run before. So `kumi_jobs` says how the last run went, not how last Tuesday's did. For a history of runs turn the call log on; every job run is a row there.

## Jobs and mail

Both live in the app's database (`kumi_jobs`, `kumi_outbox`) and are worked off by one background worker per server process.

- **Once, with any number of processes.** A worker claims a job, or a message, before it runs or sends it: one statement that only one worker can win. A job's own transaction then starts by taking its queue row and holds it until it commits, so no other worker can take the job while it runs, however long that is; the job's writes, the mail it queues and the mark that it is done commit together or not at all.
- **A job that fails** (it returned an error, hit a database failure, or panicked) is rolled back and tried again after 1, 2, 4 and 8 seconds. After the fifth failure it is given up on, which for a job that fails at once is 15 seconds after its first run. Each failure is a `job` line in the log; the fifth reads `job #41 failed (attempt 5 of 5, giving up): ...`.
- **Given up** means: the row stays in `kumi_jobs` with `done_ms` empty, `attempts` at 5 and the last error, and no worker takes it again, at a restart or ever. Nothing it did was committed. It leaves that state when someone acts: on the dashboard's Jobs page "Run again" gives it five new attempts starting now and "Delete" removes it. Without the dashboard, `SELECT id, script, error FROM kumi_jobs WHERE done_ms IS NULL AND attempts >= 5` lists them, and a migration may change or delete the rows. A scheduled job that was given up on is queued again at its next due time, as a new row.
- **A job that can never succeed** is not told apart from one that failed for a moment. A payload its script no longer accepts (a required input field added while jobs were queued) fails five times in 15 seconds like any other error. The four delays are enough for a locked database or a collision, not for an outage of minutes: work that has to outlast one belongs in a scheduled job that looks at the data each time it runs.
- **A job whose script this build does not have** is not failed: during a rolling deploy it belongs to the other release, whose worker runs it. This worker leaves it alone for a minute at a time and logs a warning. If it is there because a job was renamed, rename the queued rows in a migration (`UPDATE kumi_jobs SET script = 'new/name' WHERE script = 'old/name'`); until then it waits in the queue with that note as its error.
- **A job that runs too long.** After `KUMI_JOB_TIMEOUT` seconds the worker gives the run up and goes on with the next job. Nothing the run did is committed, then or later: from that moment its connection refuses every statement and the commit. On PostgreSQL its session is ended, which also releases every lock it held. On SQLite the statement it is running is stopped; a script that is computing rather than waiting for the database cannot be stopped, and its transaction holds the database's one write lock until it returns (the log says so). The run counts as a failed attempt (`timeout: still running after 300 s (KUMI_JOB_TIMEOUT)`), so a job that always overruns is given up on after five.
- **A server that stops in the middle of a job** (a crash, a kill) leaves its claims behind: on the job it was running, on the jobs it had taken with it and not begun (SQLite takes up to eight at once), on the messages it was sending. Nothing of the interrupted run was committed. Nobody waits for those claims to grow old, because a worker shows that it lives with something that goes when its process does:
  - **SQLite**: the worker holds a lock on the file `<database>-lock` (an empty file beside the database; the operating system frees the lock when the process ends, however it ends, and the file never needs removing). The server that is started again gets the lock, so it knows that every claim in the file was left by a process that is gone, and releases them before its first pass: the job that was running counts one failed attempt and runs again, the others run with nothing counted, the messages go out. Measured on the jobs app of `bench/compare` (AMD Ryzen 5 3600, server and load together on four hardware threads beside other work; 1,500 requests a second, four that queue a report and one sign-up, the server killed 0.4 to 1.1 s in and started again a second later; eight rounds before and eight after, the worst of each): the last acknowledged job was done 0.4 s after the restart (14.0 s before this), and the last acknowledged sign-up had its mail 0.6 s after it (59.0 s before).
  - **PostgreSQL**: each worker keeps one session of its own that holds an advisory lock, and the name of every claim carries that lock's key. A claim whose lock nobody holds is a dead worker's: any worker that looks releases it at once (a job) or takes it over (a message, a stored request), and a server that is started again does so in its first pass. A worker that has seen another worker's claim looks again every second for as long as the claim stands, so a server that dies in the middle of a job is noticed by the others within about a second; one whose claims no other worker had seen is noticed at their next look (below). A job that was inside its transaction stays locked until the database has ended the dead server's session, which it does when the statement that session was running returns.
  - **The age of a claim still decides where none of that can be known**: a file system that cannot lock, a database that cannot take one more session, a claim made by an earlier version, a server whose machine vanished without closing its connections (the database then still holds its session). There a job's claim is released after 15 seconds and a message's after a minute, as before.
- **Mail** is sent after the transaction that queued it has committed. A delivery that fails is tried again after 1, 4, 16 and 64 minutes, so the five tries cover an outage of more than an hour; then the message stays in the outbox as failed until someone sends it again from the dashboard. A message goes out twice in one case only: the server stops after the provider accepted it and before that was recorded (the message is still claimed, the claim is released like any other a stopped server leaves, and the message is sent again).
- **Mail by SMTP** (`KUMI_MAIL=smtp`) hands the messages that are due to `KUMI_SMTP` over one connection (at most fifty on it, and a new one when the server closes it or answers `421`), says who each is from (`KUMI_MAIL_FROM`), and negotiates TLS per `KUMI_SMTP_TLS` (`auto` by default: implicit TLS on port 465, `STARTTLS` on port 587 or whenever `EHLO` advertises `STARTTLS`, plain otherwise; or explicitly `starttls`, `implicit`, or `off`). When `KUMI_SMTP_USER` and `KUMI_SMTP_PASS` are set, it authenticates with `AUTH PLAIN` (falling back to `AUTH LOGIN`), and refuses to send credentials in clear text to a non-loopback host unless `KUMI_SMTP_TLS=off` is explicitly set. A recipient or sender that is not one address in plain ASCII is refused, and the hand-over of one message has a minute: a server that takes longer, or answers without end, is given up on and the message is tried again later. A message carries UTF-8 plain text plus optional HTML alternative (`multipart/alternative` via `Mail::new(..).html(..)`), `Reply-To`, and RFC 8058 `List-Unsubscribe` / `List-Unsubscribe-Post` alongside `From`, `To`, `Subject`, `Date` and `Message-ID`; a script cannot add arbitrary raw headers. It counts as sent when the server answers `250` to the text; any other answer, or none within 20 seconds, is a failed delivery with the server's words as its error.
- On PostgreSQL a worker with nothing to do looks at the queue once a minute, so work that another process stored and could not finish is picked up, and once a second while another worker's claim stands. On SQLite the worker sleeps until the server itself stores work or a schedule is due.

## Logs

The server writes one line to stdout when it starts listening. Everything that goes wrong afterwards is one JSON object per line on stderr:

```
{"at_ms":1796292000123,"level":"error","source":"job","script":"billing/deliver_invoice","msg":"job #41 failed (attempt 1 of 5): internal: database is locked"}
```

`source` says which part spoke: `script` (a script panicked), `panic` (the panic's own message and where it happened), `database` (a query failed, or no connection could be opened), `job` (a job run failed and will be retried or was given up on), `schedule`, `calls` (the call log could not be written) and `worker`. `script` is present when the line is about one script. Point your log collector at stderr; a closed stderr is ignored. With `KUMI_MAIL=log`, mail is printed to stdout, also as JSON lines.

## What a release carries: `[ops]`

A release binary holds what the app uses and nothing else. Four parts are for whoever runs the app, and a release has them only when `kumi.toml` asks:

```toml
[ops]
dashboard = true   # the dashboard under /_kumi/; brings the call log and replay with it
call_log = true    # KUMI_CALL_LOG and KUMI_RECORD
errors = true      # KUMI_ERRORS_DSN, with the TLS client that sends to it
replay = true      # KUMI_REPLAY: this binary can run a recorded call again
```

- Each part still needs its setting on the server; the key only puts the code into the binary. The dashboard with the call log and replay adds about 0.5 MB to a release, `errors` 1.4 MB to one that has no TLS client yet, and the call log or replay alone 50 to 60 KB.
- A server that is given a setting for a part its release lacks starts, and its log says at `warn` which key to add. `KUMI_REPLAY` stops with the same sentence, since there is nothing else to do.
- Development builds (`kumi serve`, `kumi test`) always have all of it.

## The call log

Off by default, and when off it costs nothing. In a release it needs `call_log = true` (or `dashboard = true`) under [`[ops]`](#what-a-release-carries-ops). `KUMI_CALL_LOG=1` records every script call over HTTP and every job run in the table `kumi_calls`: the time, the script, `http` or `job`, the caller's id, the HTTP status (200 or 500 for a job), the error code if the script returned one (`panic` if it panicked) and how long it took in microseconds. Requests that reach no script (a 404, a static file) are not recorded, and neither is what a call was given as input.

- Calls are collected in memory and written by the background worker in one transaction, a second after the first of them or as soon as 500 are waiting. A request never waits for the log, and a request that only reads stays read-only. Calls still in memory when the process is stopped or crashes are lost: at most the last second.
- The table keeps the newest `KUMI_CALL_LOG_ROWS` rows. At 100,000 rows it adds about 10 MB to the database file (measured).
- Measured on the example app on a 6-core AMD Ryzen 5 3600 running other work, with `wrk -t4 -c32`: the sign-in page, which reads no data, served 134,000 requests a second with the log off and 127,000 with it on (the median of five runs each); the invoice page, with four queries, served 5,200 a second either way.
- If the database cannot be written, up to 20,000 calls wait and the write is tried again every five seconds; beyond that, new calls are dropped and a `calls` line in the log says how many.

## Recorded calls

Off by default on a server you start yourself, and in a release only with `call_log = true` (or `dashboard = true`) under [`[ops]`](#what-a-release-carries-ops); `kumi serve` records `errors`, since in development the data is the developer's own (`KUMI_RECORD=off` turns that off). The server's second line at start says which it is. In development mode a call that fails inside is written at once and its answer names it: `"call": 17, "replay": "kumi replay 17"` in a JSON error, a sentence on an error page, the header `x-kumi-call`, a line in the log.

`KUMI_RECORD=errors` writes the input and the seed of every call that ended in an internal error or a panic into its row of the call log (`kumi_calls.input`, `seed`); `KUMI_RECORD=all` does so for every call. A job's run is recorded the same way, with a copy of its payload. With it set and `KUMI_CALL_LOG` not, the log holds only the calls whose input was recorded.

- **What is stored:** the fields the script was given (path, query, form or JSON), the caller's id and role, the seed, the time, and the SHA-256 of the answer. **What never is:** an input marked `secret = true` in its spec, the bytes of a file, cookies and headers (so no session, API key or signature), the body of a signed webhook unless its script says `record = true`, and anything of a script whose spec says `record = false`. What was left out is named in the record.
- **Who can read it:** whoever can read the database, and whoever can sign in to the dashboard (`KUMI_DASHBOARD`), which shows a recorded call's input. Recorded input is personal data of your callers: turn it on for the calls you need (`errors`), keep the days short, and mark every secret.
- **Bounds:** `KUMI_RECORD_BYTES` per call, `KUMI_RECORD_DAYS` of age (looked at when the server starts and every ten minutes while it records), and the call log's own `KUMI_CALL_LOG_ROWS`. To remove all of it: `UPDATE kumi_calls SET input = NULL, seed = NULL`.
- **Running one again:** `kumi replay <call id> --db <copy>` from the app's folder, with a copy of the database (a SQLite file is snapshotted and not written to; a PostgreSQL URL is taken to be a copy and the call is rolled back in it). On SQLite the dashboard's page of a recorded call has a "Replay on a copy" button that copies the database to a temporary file (it needs that much room in the temp folder for a moment), runs the call there and removes the copy. On PostgreSQL a serving app's role may not make a schema, so a server you deploy shows the command instead of the button; under `kumi serve` the button is there and has `kumi replay` make the copy of the environment's schema and drop it. A replay sends no mail, runs no job and makes no request to another server.

## The dashboard

With `dashboard = true` under [`[ops]`](#what-a-release-carries-ops) in `kumi.toml` a release carries a dashboard under `/_kumi/`: its tables with forms to add, change and delete a row, its scripts with their call statistics, the job queue and schedules, the mail outbox, the runtime's log lines and the migrations applied. It is off unless `KUMI_DASHBOARD` names a role:

```
KUMI_DASHBOARD=role:admin KUMI_CALL_LOG=1 ./app
```

- The role is the one your sign-in script gives the session. Sign in to the app, then open `/_kumi/`. Anyone without the role, signed in or not, gets the 404 of an unknown path.
- Script statistics come from the call log, so turn that on with it.
- Whoever gets in can read every table and change any row, past your scripts' rules. Every change is recorded in the table `kumi_audit` with the row before and after.
- Behind a proxy, the `Host` header must reach the app as the browser sent it, as for every form post: the server refuses a post whose `Origin` names another host.

[dashboard.md](dashboard.md) has the rest: what each page shows, what can be changed, the audit trail, how forged requests are kept out, and its limits.

## Changing the schema

The binary carries `schema.sql` and every file in `migrations/`. `kumi check` has proved, before the binary could be built, that the migrations applied in order to an empty database give exactly `schema.sql`. Writing them is covered in [AGENTS.md](../AGENTS.md), "Changing the schema". To release a schema change you deploy the new binary; there is no separate migration step.

Run `kumi migrate new init` before the first deploy, so the app has a history from the start.

### What a start does

1. **A new database** (one with no tables) is created from `schema.sql`, the seed (`KUMI_SEED`) is loaded, and every migration is recorded as applied. None is run. All of that, the server's own `kumi_` tables included, is one transaction: a first start that fails (a seed that does not load) leaves the database empty.
- **Health checks:** every built server answers `GET` / `HEAD` `/_kumi/health` (and `/health` unless the app defines its own `/health` route) with `200 {"ok":true}` (`cache-control: no-store`) without hitting the database.
2. **An existing database** gets every unrecorded migration, ordered by number then full filename. A file can arrive after one that sorts later. Keep parallel migrations independent and test both upgrade paths on database copies, since the checker tests one order. Each runs in its own transaction together with its record in the table `kumi_migrations` (name, checksum of the file, time, and how it got there: `run`, `created` or `baseline`). Each one is logged: `kumi: applied migration 0004_add_tags.sql (12 ms)`.
3. Then the server listens. Requests are never served by a binary whose queries were checked against another schema.

The server refuses to start, changing nothing, when:

- **a migration fails.** Its transaction is rolled back, and the message names the file and the database's error. Migrations before it in the same start stay applied, each being complete in itself. Fix the cause in the data, or change the failed file (it is not recorded, so it may still change), build and start again.
- **an applied migration changed.** A file's checksum differs from the one recorded when it ran. Restore the file and put the new change in a new migration.
- **the database is ahead of the binary:** it has a migration recorded that the binary does not carry. This is what starting an older build after a newer one looks like. Schema changes are not undone by going back a build: write a new migration that reverses the change, or restore a backup.
- **the database has tables but the app never set it up** (below, "A database the app did not create").

While a migration runs the server is not listening, so a long one is downtime. The old process can keep serving until you stop it only if the migration leaves its queries working (adding a table, an index, or a column with a default does).

### Looking before applying

```
KUMI_MIGRATE=off ./app        # prints "app.db has 2 pending migrations: ..." and exits; nothing is changed
sqlite3 app.db ".backup copy.db"
KUMI_DB=copy.db ./app         # apply them to a copy first and watch the log
```

`KUMI_MIGRATE=off` writes nothing to a database that exists. Besides pending migrations that covers the two other things a start may write: the record that a database older than the migrations already has some of them, and columns a newer version of the runtime adds to its own `kumi_` tables. In each case the server says what it would do and exits. With nothing of the kind to do it starts as usual, so the setting can stay where migrations are applied by a separate step. (An empty database is still created: there is nothing in it to protect.)

`kumi serve` is no rehearsal: its database is thrown away and built from `schema.sql` and the seed whenever either, or a migration, changes. Migrations meet real rows for the first time on a copy or in production.

### SQLite specifics

- A migration runs with foreign keys unenforced, because SQLite changes most things about a table by building a new one and swapping it in. Before it commits, the whole database is checked for rows that point at nothing (`PRAGMA foreign_key_check`); any such row rolls the migration back. On a large database that check reads every table that has a foreign key.
- `kumi migrate new` writes such rebuilds as commented SQL to review. It never writes a statement that drops data.

### PostgreSQL specifics

- A migration runs inside one transaction, and so does everything in it, definitions included: a failed migration leaves nothing behind. For the same reason it cannot contain `CREATE INDEX CONCURRENTLY` or `VACUUM`, and an index built in a migration blocks writes to its table while it is built.
- That transaction is serializable. If a process of the previous release is still writing to the tables the migration changes, PostgreSQL may stop the migration for colliding with it; the server then runs it again, up to five times, and if it is stopped every time says so (nothing is wrong with the migration then: stop the other process, or start again).
- A migration that inserts rows with ids of their own does not leave the table's sequence behind: after each migration the server moves every sequence past the highest id.
- `kumi migrate new` writes the `ALTER TABLE` for what SQLite would rebuild a table for. It never writes a statement that drops data, and it leaves a change of column type to you.
- Looking before applying works the same, with PostgreSQL's tools: `KUMI_MIGRATE=off ./app` lists what is pending; apply to a copy first with `createdb -T shop shop_copy` and `KUMI_DB=.../shop_copy ./app`.

### A database older than the migrations

A database created by a build that had no `migrations/` folder has no history, so the server has to learn what it already has. It holds the checksum of the `schema.sql` it was created from, and that is the evidence used:

- **The usual case.** `kumi migrate new init` was run while `schema.sql` was still what the database was created from. That first file carries the line `-- kumi:baseline <checksum>`. The server finds the same checksum in the database, records the file as applied without running it (`how = baseline`), and applies the rest.
- **`schema.sql` has already moved on.** Get the old file back and make it the first migration, then let the tool write the change:

  ```
  git show <released commit>:schema.sql > /tmp/old-schema.sql
  kumi migrate baseline /tmp/old-schema.sql     # writes migrations/0001_baseline.sql
  kumi migrate new <name>                       # the change from it to today's schema.sql
  ```

- **Neither fits** (the database was altered by hand, or environments were created from different versions). The server refuses and prints the checksum it found. If you know which migrations the database already has, state it for one start: `KUMI_BASELINE=0003_add_tags.sql ./app` records everything up to and including that file as applied without running it, then applies the rest. Nothing verifies that statement, so check the tables first. The variable is ignored, with a line that says so, once the database has a history and on a new, empty database; remove it after the start.

A database created from exactly the current `schema.sql` is taken to have every migration, since that is what the check proves.

### A database the app did not create

A database that already has tables but no `kumi_` tables (a backup restored without them, a schema loaded with `psql -f schema.sql` or `sqlite3`) carries no record of where it stands, and the server does not guess. It refuses to start, names the tables it found, and changes nothing:

```
kumi: app.db already has tables (customers, invoices, ...) but was not set up by this app: it holds no record of a schema or of migrations. Nothing was changed. If these are this app's tables ..., say for one start what the database already has: KUMI_BASELINE=<the last migration it already has> ..., or KUMI_BASELINE=schema.sql if its tables are exactly this build's schema.sql.
```

Say what it has, for one start:

```
KUMI_BASELINE=schema.sql ./app            # its tables are exactly this build's schema.sql
KUMI_BASELINE=0003_add_tags.sql ./app     # it has everything up to and including that migration; the rest is applied now
```

The server then creates its own tables, records those migrations as already there (`how = baseline`) and applies the later ones. Nothing checks the statement against the tables, so compare them first (`pg_dump --schema-only`, `sqlite3 app.db .schema`). An app without migrations takes `KUMI_BASELINE=schema.sql` only. The jobs, mail and schedules of the database's earlier life are gone with the `kumi_` tables it lacks; schedules start again from their next time.

### An existing database managed outside Kumi (`[db]`)

When Kumi attaches to a database whose tables and migrations are owned by another tool (such as Drizzle, Prisma, Flyway, or an existing application), declare `[db]` in `kumi.toml`:

```toml
database = "postgres"
schema = "schema.sql"

[db]
migrations = "external"
runtime_schema = "kumi"    # optional (PostgreSQL): keep Kumi's own kumi_* tables out of public
```

- `schema.sql` stays the read-only schema snapshot that `kumi check` and `kumi test` verify every SQL query against; Kumi never runs `schema.sql`, never checks its checksum at runtime, never creates `kumi_migrations`, and never requires `KUMI_BASELINE`.
- With `runtime_schema = "kumi"`, Kumi appends `kumi` to `search_path` (`public,kumi`) and creates its own `kumi_*` runtime tables (and `kumi_notify()` if live pages are used) strictly inside the `kumi` schema, leaving the application's schema untouched.
- **Multiple Kumi apps sharing one PostgreSQL database**: give each app its own distinct `runtime_schema` (for example `kumi_admin`, `kumi_api`, `kumi_app`) so their `kumi_jobs`, `kumi_outbox`, `kumi_sessions`, and startup advisory locks never collide.
- With `KUMI_MIGRATE=off` on a read-only app (no jobs, files, call log, session revocation, or dashboard), startup runs zero DDL and zero writes — suitable for pointing directly at a read-only database role or replica.

### An app without migrations

Without a `migrations/` folder the database is created from `schema.sql` on first start, and a later build whose `schema.sql` differs, even by a comment, refuses to start against it. Nothing waves that through: give the app a history as above. The old binary keeps working against the database in the meantime.

### More than one process

Processes started at the same moment against one database set it up one after the other, and each migration is applied once.

- **PostgreSQL.** The whole of a start's work on the database (creating it, recording what it has, every pending migration) runs under one lock per schema. The second process prints `kumi: another process is setting <database> up; waiting for it to finish`, waits however long the first one's migrations take, then finds nothing left to do and starts. If the first process dies, the lock goes with its connection and the second does the work.
- **SQLite.** Each step takes the database's write lock and looks again, under the lock, at what the other process did meanwhile. A process that cannot get the lock within five seconds refuses to start; start it again.

### What the check cannot see

`kumi check` proves that the migrations give `schema.sql` on an **empty** database. Whether a migration also runs on the rows a real database holds is a different question, and it is only partly answered before a release:

- Statements that fail when rows do not fit are warned about from the migration's text (`warning[E208]`): a NOT NULL column added without a default, `SET NOT NULL` on a column the migration did not fill first, a CHECK, a UNIQUE constraint or a unique index on a table whose rows the migration did not touch.
- When the app has a seed file, each migration is also run on a database that holds the seed's rows, wherever those rows fit the tables as the earlier migrations leave them. A migration that fails there is a warning too, with the database's message.
- Neither sees what only your data has: a duplicate that the seed does not contain, a value a new CHECK forbids, a statement that takes an hour on a large table. Apply to a copy of a real database first ("Looking before applying").

Warnings do not stop the build, because a migration that real databases have applied can no longer be changed. They are printed when the check runs and by `kumi migrate status`.

### Not there yet

- No down migrations.
- For `database = "postgres"`, functions, types, extensions and sequences that belong to no column are not compared with `schema.sql`.
