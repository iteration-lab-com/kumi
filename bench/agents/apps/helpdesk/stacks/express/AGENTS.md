# Working in this project

The helpdesk app of [SPEC.md](SPEC.md), written with Express 5 on Node, plain JavaScript, SQLite through better-sqlite3, EJS views.

## Commands

| Command | What it does |
|---|---|
| `./build.sh` | installs the locked dependencies (`npm ci`); nothing is compiled |
| `./check.sh` | the fast check of an edit: ESLint (`eslint .`) |
| `./test.sh` | `node --test` |
| `./run.sh` | the server on `127.0.0.1:$PORT` with the database file `$DB` |
| `./migrate.sh` | applies the migrations the database at `$DB` has not seen |

One test: `node --test --test-name-pattern "<part of its name>"`.

## Layout

```
src/server.js          reads PORT and DB, listens
src/app.js             the app: settings, /ping, the routers, the error answers
src/auth.js            requireActor (the caller, from the x-kumi-actor header) and requireRole
src/errors.js          the refusals a handler throws: invalid, forbidden, notFound, conflict
src/db.js              opens the database with its settings
src/tickets.js         the ticket router: handlers, statements, validation
src/migrate.js         applies migrations/*.sql in name order, once per database
views/                 ticket.ejs with header.ejs and footer.ejs
migrations/            0001_init.sql is the schema the app started with
test/helper.js         setup(): the app on an in-memory database with a few rows
test/tickets.test.js   the tests of /ping and /tickets
```

## Adding an endpoint

1. A route under `/tickets` goes into `src/tickets.js`, with its prepared statements next to the others; anything else into a router of its own (`src/<name>.js`), mounted in `src/app.js`.
2. Validate by hand as the other handlers do; refuse with `throw notFound()` and the others of `src/errors.js`, which `src/app.js` turns into the answer.
3. Add tests in `test/tickets.test.js` or a new `test/<name>.test.js`, for the success and each refusal.
4. `./check.sh`, then `./test.sh`.

## Changing the schema

1. Add `migrations/NNNN_name.sql` with the next number: plain SQL that also carries existing rows over. It runs in one transaction; foreign keys are not enforced while it runs and are checked before it commits.
2. Never edit a migration that has been applied; add a new one.
3. The tests build their database from the migrations, so `./test.sh` runs the new file. `./migrate.sh` applies it to a real database.

## Conventions

- The caller is `req.actor` (`id`, `role`, `org_id`), from the header `x-kumi-actor: <user id>:<role>`. A customer sees their own tickets, an agent or admin those of their organization (`visibleTicket(req)`); any other row is `404 not_found`, never `403`.
- Errors are JSON `{"error": code, "message": text}`; an invalid input is `422 invalid`, a state that does not allow the action `409` with its own code.
- Times are Unix milliseconds (`Date.now()`). What changes a ticket sets its `updated_at`.
- An internal reply is never shown to a customer.
- A write of more than one statement is one `db.transaction(...).immediate(...)`. A refusal thrown in it undoes it; the answer is sent after it, when it is committed.

## Done means

`./check.sh` and `./test.sh` pass, and what changed has tests.
