# Working in this project

The helpdesk app of [SPEC.md](SPEC.md), written with Hono on Bun, TypeScript, SQLite through `bun:sqlite`.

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
src/index.ts           reads PORT and DB; what Bun serves
src/app.ts             the app: /ping, the routes, the error answers
src/auth.ts            requireActor (the caller, from the x-kumi-actor header) and requireRole
src/errors.ts          the answers of a refusal: invalid, forbidden, notFound, conflict
src/db.ts              opens the database with its settings
src/tickets.ts         the ticket routes: handlers, statements, validation
src/views.ts           the layout and the ticket page
src/migrate.ts         applies migrations/*.sql in name order, once per database
migrations/            0001_init.sql is the schema the app started with
test/helper.ts         setup(): the app on an in-memory database with a few rows
test/tickets.test.ts   the tests of /ping and /tickets
```

## Adding an endpoint

1. A route under `/tickets` goes into `src/tickets.ts`, with its prepared statements next to the others; anything else into a file of its own (`src/<name>.ts`), mounted in `src/app.ts` with `app.route`.
2. Validate the query or body with Hono's `validator`, answering through `src/errors.ts`.
3. Add tests in `test/tickets.test.ts` or a new `test/<name>.test.ts`, for the success and each refusal.
4. `./check.sh`, then `./test.sh`.

## Changing the schema

1. Add `migrations/NNNN_name.sql` with the next number: plain SQL that also carries existing rows over. It runs in one transaction; foreign keys are not enforced while it runs and are checked before it commits.
2. Never edit a migration that has been applied; add a new one.
3. The tests build their database from the migrations, so `./test.sh` runs the new file. `./migrate.sh` applies it to a real database.

## Conventions

- The caller is `c.var.actor` (`id`, `role`, `org_id`), from the header `x-kumi-actor: <user id>:<role>`. A customer sees their own tickets, an agent or admin those of their organization (`visibleTicket(id, actor)`); any other row is `404 not_found`, never `403`.
- Errors are JSON `{"error": code, "message": text}`; an invalid input is `422 invalid`, a state that does not allow the action `409` with its own code.
- Times are Unix milliseconds (`Date.now()`). What changes a ticket sets its `updated_at`.
- An internal reply is never shown to a customer.
- A write of more than one statement is one `db.transaction(...).immediate(...)`.

## Done means

`./check.sh` and `./test.sh` pass, and what changed has tests.
