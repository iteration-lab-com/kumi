# The comparison app in Kumi

The app of [../SPEC.md](../SPEC.md), written the way [AGENTS.md](../../../../../AGENTS.md) says to write a Kumi app, with the `kumi` CLI of this repository.

```
kumi.toml                       name, schema, seed for the property tests, one invariant
schema.sql                        a copy of ../schema.sql (the harness checks the database it produces)
seed.sql                          a few rows for `kumi serve` and the property tests
layouts/main.html                 the page shell
scripts/health/ping/              GET /ping
scripts/invoices/show/            GET /invoices/:id          JSON or HTML, by the Accept header
scripts/invoices/list/            GET /invoices?limit=N
scripts/invoices/add_line/        POST /invoices/:id/lines
```

Each script is a `spec.toml` (route, input rules, queries, examples), a `body.rs` of two to five lines, and for pages a `view.html`. Everything else is generated.

## How it was set up

```
kumi init kumi
kumi new health/ping --kind page
kumi new invoices/show --kind page
kumi new invoices/list --kind page
kumi new invoices/add_line --kind action
```

then the specs, bodies and views were filled in, with `kumi show <script>` to see what each body can use and `kumi test` to check.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `kumi build --release` → `.kumi/release/compare`, one binary |
| `run.sh` | that binary with `KUMI_DEV=1`, `KUMI_ADDR=127.0.0.1:$PORT`, `KUMI_DB=$DB` |
| `test.sh` | `kumi test` |
| `check.sh` | `kumi check` |
| `quick.sh` | `kumi test --quick --json`: a quick answer after an edit that is not the verdict (the interpreter runs the examples and the property tests while the compiler type-checks). Timed beside `test.sh`, never compared |
| `seed.sh` | starts the binary once with `KUMI_SEED`, because a Kumi server creates its own database |

`env.sh` points the scripts at the CLI (`target/release/kumi` of this repository, built by the `prepare` step in `bench.json`) and moves Kumi's cache from `~/.cache/kumi` into `.cache/` here, so the harness can delete it for the cold build without touching the cache of other projects on the machine.

## Choices, and where they matter for the numbers

- **`KUMI_DEV=1`.** The SPEC's authentication is the header `x-kumi-actor: <user id>:user`. Kumi reads that header only in development mode; in production it reads a signed session cookie. So the server is the production build (`kumi build --release`) started with the development switch. The switch also drops the `Secure` flag on cookies and lifts the need for `KUMI_SECRET`; neither is on the measured path. Checking a session cookie is an HMAC per request, which this benchmark does not measure for any framework.
- **Nothing is tuned.** No environment variable or setting beyond the three above. The server is what `docs/deploy.md` describes: a pool of reactor workers with thread-local SQLite readers, every call in one transaction (`BEGIN` for pages, `BEGIN IMMEDIATE` for actions), prepared statements cached per connection.
- **SQLite settings** are the runtime's own: WAL, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`. It also sets `temp_store=MEMORY` and `cache_size=-500` (`-2000` on the one write connection). Server readers request `mmap_size=33554432` only when the database exceeds 8000 KiB on connection setup. It enables SQLite's query planner stability guarantee (`SQLITE_DBCONFIG_ENABLE_QPSG`), under which a statement keeps the plan it has before any value is bound. It is there because the statement cache clears a statement's bindings, and without the setting SQLite then plans a statement by key again on every call. What it costs: a `LIKE` or `GLOB` whose pattern is an argument does not use an index. Kumi compiles SQLite at `-Os` with `SQLITE_DEFAULT_MEMSTATUS=0` (no process-wide memory statistics) and `SQLITE_DEFAULT_PCACHE_INITSZ=0` (page-cache pages allocated on demand). How the runtime writes is its own too, in every app, and is not SQLite's default behaviour: one connection does every write transaction, with writers waiting in arrival order; checkpoints run on a thread of their own behind the writers (started every 1,000 log pages, SQLite's own interval), and the log is started over at most about once a second; once the log holds 2,000 pages that no checkpoint has seen, writers are slowed (100 to 500 microseconds a turn) so that they do not outrun the disk. After a power failure the last commits can be missing in either case, which is what `synchronous=NORMAL` means: up to 1,000 log pages of them with SQLite's own checkpoints, a few thousand pages with Kumi's (the database is whole either way, and a crash of the server alone loses nothing). `KUMI_SQLITE_CHECKPOINT=inline` gives SQLite's own checkpoints back; the benchmark does not set it. `docs/how-it-works.md` and `docs/deploy.md` describe all of it. SQLite is rusqlite 0.43 with its bundled SQLite, the same library and version the axum implementation uses.
- **Three statements for adding a line**: find the invoice, insert, `UPDATE … RETURNING total`.
- **An invariant** (`kumi.toml`): every invoice's total equals the sum of its lines. It is checked after every example and after each script's property test.

## Tests

`kumi test` runs 14 examples and 4 generated property tests (64 generated calls per script). The SPEC's eleven tests map onto the examples like this:

| SPEC test | Example |
|---|---|
| 1 | `health/ping`: answers without a caller |
| 2 | `invoices/show`: has the invoice, the customer and the lines with computed amounts |
| 3 | `invoices/show`: another user's invoice is not found |
| 4 | `invoices/show`: a signed-out caller gets 401 |
| 5 | `invoices/show`: the page escapes the customer name and shows the total as money |
| 6 | `invoices/list`: returns only the caller's invoices, newest first |
| 7 | `invoices/list`: respects limit; rejects limit 0; rejects limit 1000 |
| 8 | `invoices/add_line`: returns the new line id and updates the stored total |
| 9 | `invoices/add_line`: another user's invoice is not found and nothing changes |
| 10 | `invoices/add_line`: rejects a blank description; a zero quantity; a negative price |
| 11 | **not written**, see below |

## What Kumi could not express

- **Test 11** (a database failure after the insert rolls the transaction back). An example can expect a success, a declared error, `invalid` or `unauthorized`. It cannot expect the internal error a failing statement produces, so this test cannot be written as an example. The rollback itself is the runtime's behaviour for every script; it is not tested here.
- **A GET that always answers JSON.** A GET is a page: it answers HTML unless the client sends `Accept: application/json`, and it needs a `view.html` even when nobody will ask for HTML. `/ping` and the list have small views for that reason, and the SPEC now sends the header on `/ping`.
- **A JSON error for a page request.** Endpoint 3 answers a failed request with an HTML error page and the right status. The SPEC now fixes only the status there.
- **A seed file with its own transaction.** `KUMI_SEED` is loaded inside the transaction that creates the database, so `seed.sh` strips `BEGIN;` and `COMMIT;` from the shared seed.
