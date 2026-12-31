# Working in this project

The invoice app of [SPEC.md](SPEC.md), written in Blood 0.0.25 with `pkg/http`, `pkg/sql`, `pkg/sql.sqlite` (`bsqlite`), `pkg/html`, and `std.json`.

## Commands

| Command | What it does |
|---|---|
| `./build.sh` | the production build (`blood build --frozen --release -o .blood-build/compare-blood`) |
| `./check.sh` | the fast check of an edit (`blood check --frozen`) |
| `./test.sh` | `blood test --frozen` |
| `./run.sh` | the built server on `127.0.0.1:$PORT` with the database file `$DB` (`SHARDS=1`) |
| `./run-all-cores.sh` | same binary with `SHARDS=$(nproc)` (`SO_REUSEPORT` shards sharing one WAL pool) |
| `./migrate.sh` | applies the migrations the database at `$DB` has not seen (uses the release build) |

One test: `. ./env.sh && blood test --frozen -k <part of its name>`.

## Layout

```
package.blood        package manifest, dependencies and capabilities (locked in package.lock)
main.blood           types, auth, query/JSON validation, HTML renderer, InvoicesApp routes, main
migrate.blood        forward-only SQL migrations via sql.migrate
migrations/          0001_init.sql is the schema the app started with
invoices_tests.blood tests; each builds a fresh sql.sqlite.Memory database with run_migrations()
```

## Adding an endpoint

1. Add the route in `InvoicesApp.routes` and dispatch on `req.route_id()` in `InvoicesApp.handle` in `main.blood`.
2. Parse `x-kumi-actor` via `parse_actor(req)`, validate query/JSON inputs returning `json_error(422u16, "invalid", ...)`, and query via `sql"..."` or `sql.tx_write`.
3. Add tests in `invoices_tests.blood` for success and each refusal using `http.call`.
4. `./check.sh`, then `./test.sh`.

## Changing the schema

1. Add the new `sql.Migration { version: N, name: "...", up: """...""" }` entry to `app_migrations()` in `migrate.blood` (and keep matching SQL in `migrations/`). Never edit a migration that has been applied; add a new one.
2. `run_migrations()` runs `PRAGMA foreign_keys = OFF`, applies pending migrations via `sql.migrate(...)` (each in one `tx_write` transaction), and restores `PRAGMA foreign_keys = ON`.
3. The tests build their database with `run_migrations()`, so `./test.sh` runs the new migration. `./migrate.sh` applies it to a real database.

## Conventions

- The caller comes from `parse_actor(req)` (`x-kumi-actor: <user id>:<role>`). Every query touching a user's rows is scoped by `owner_id`; another user's row answers `404 {"error":"not_found"}`, never 403.
- Errors are JSON `{"error": code, "message": text}` via `json_error(...)`; invalid input is `422 invalid`.
- Money is integer cents; totals are recomputed from the lines in SQL.
- Reads use `sql"..."` directly; multi-statement writes run inside `sql.tx_write(|mut tx: sql.Tx| -> ...)` (`BEGIN IMMEDIATE`).

## Done means

`./check.sh`, `./test.sh`, and `./build.sh` pass, and what changed has tests.
