# Working in this project

The invoice app of [SPEC.md](SPEC.md), written with Express 5 on Node, plain JavaScript, SQLite through better-sqlite3, EJS views.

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
src/server.js      reads PORT and DB, listens
src/app.js         the app: settings, /ping, the invoice router, the error answers
src/auth.js        the caller, from the x-kumi-actor header
src/db.js          opens the database with its settings
src/invoices.js    the invoice router: handlers, statements, validation
src/migrate.js     applies migrations/*.sql in name order, once per database
views/             invoice.ejs with header.ejs and footer.ejs
migrations/        0001_init.sql is the schema the app started with
test/app.test.js   the tests; each builds an in-memory database with the migrations
```

## Adding an endpoint

1. Add the route in `src/invoices.js` (or a new router mounted in `src/app.js`), with its prepared statements next to the others.
2. Validate by hand as the other handlers do, answering `422 {"error":"invalid",…}`.
3. Add tests in `test/app.test.js` for the success and each refusal.
4. `./check.sh`, then `./test.sh`.

## Changing the schema

1. Add `migrations/NNNN_name.sql` with the next number: plain SQL that also carries existing rows over. It runs in one transaction; foreign keys are not enforced while it runs and are checked before it commits.
2. Never edit a migration that has been applied; add a new one.
3. The tests build their database from the migrations, so `./test.sh` runs the new file. `./migrate.sh` applies it to a real database.

## Conventions

- The caller is `req.actor` (set by `requireActor` from the header `x-kumi-actor: <user id>:<role>`). Every statement that touches a user's rows is scoped by owner; a row of another user is `404 not_found`, never `403`.
- Errors are JSON `{"error": code, "message": text}`; an invalid input is `422 invalid`.
- Money is integer cents; totals are recomputed from the lines in SQL.
- A write is one `db.transaction(...).immediate(...)`.

## Done means

`./check.sh` and `./test.sh` pass, and what changed has tests.
