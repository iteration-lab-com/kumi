# Working in this project

The invoice app of [SPEC.md](SPEC.md), written with Hono on Bun, TypeScript, SQLite through `bun:sqlite`.

## Commands

| Command | What it does |
|---|---|
| `./build.sh` | installs the locked dependencies (`bun install --frozen-lockfile`); Bun runs the sources, nothing is compiled |
| `./check.sh` | the fast check of an edit: the type check (`tsc --noEmit`) |
| `./test.sh` | `bun test` |
| `./run.sh` | the server on `127.0.0.1:$PORT` with the database file `$DB` |
| `./migrate.sh` | applies the migrations the database at `$DB` has not seen |

One test: `bun test -t "<part of its name>"`.

## Layout

```
src/index.ts       reads PORT and DB; what Bun serves
src/app.ts         the app: /ping, the invoice routes, the error answers
src/auth.ts        the caller, from the x-kumi-actor header
src/db.ts          opens the database with its settings
src/invoices.ts    the invoice handlers, their statements and validation
src/views.ts       the layout, the invoice page, the money format
src/migrate.ts     applies migrations/*.sql in name order, once per database
migrations/        0001_init.sql is the schema the app started with
test/app.test.ts   the tests; each builds an in-memory database with the migrations
```

## Adding an endpoint

1. Add the route in `src/invoices.ts` (or a new file mounted in `src/app.ts` with `app.route`), with its prepared statements next to the others.
2. Validate the query or body with Hono's `validator`, answering `422 {"error":"invalid",…}`.
3. Add tests in `test/app.test.ts` for the success and each refusal.
4. `./check.sh`, then `./test.sh`.

## Changing the schema

1. Add `migrations/NNNN_name.sql` with the next number: plain SQL that also carries existing rows over. It runs in one transaction; foreign keys are not enforced while it runs and are checked before it commits.
2. Never edit a migration that has been applied; add a new one.
3. The tests build their database from the migrations, so `./test.sh` runs the new file. `./migrate.sh` applies it to a real database.

## Conventions

- The caller is `c.var.actor` (set by `requireActor` from the header `x-kumi-actor: <user id>:<role>`). Every statement that touches a user's rows is scoped by owner; a row of another user is `404 not_found`, never `403`.
- Errors are JSON `{"error": code, "message": text}`; an invalid input is `422 invalid`.
- Money is integer cents; totals are recomputed from the lines in SQL.
- A write is one `db.transaction(...).immediate(...)`.

## Done means

`./check.sh` and `./test.sh` pass, and what changed has tests.
