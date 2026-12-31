# The comparison app in Express on Node

The app of [../SPEC.md](../SPEC.md) as a team would ship it on Node today: Express 5, plain JavaScript, SQLite through better-sqlite3, EJS templates.

```
package.json, package-lock.json, eslint.config.js
src/server.js      reads PORT and DB, listens, closes on SIGTERM
src/cluster.js     one worker per hardware thread, for run-all-cores.sh
src/app.js         the app: settings, /ping, the invoice router, the error answers
src/db.js          opens the database with the SQLite settings
src/auth.js        the caller, from the x-kumi-actor header
src/invoices.js    the router with the three invoice handlers, their statements and validation
views/             invoice.ejs with header.ejs and footer.ejs
test/app.test.js   the eleven tests of the SPEC
```

## Versions

Node 26.13.1 (the current LTS line), Express 5.3.0, better-sqlite3 13.2.0 (it brings SQLite 3.54.1), EJS 7.0.2. For the check and the tests: ESLint 10.16 with `@eslint/js`, supertest 7.3. Exact versions in `package-lock.json`.

## Choices, one line each

- **Plain JavaScript with CommonJS `require`**: what Express's own guide and generator use. Many teams add TypeScript; it would change the check (to `tsc`) and nothing the server does.
- **better-sqlite3**: the most used synchronous SQLite library for Node, and faster than the asynchronous ones. Node's built-in `node:sqlite` is still marked "release candidate" in Node 26, so a team shipping today would not build on it yet.
- **One connection, statements prepared once** when the router is built, and reused for every request.
- **SQLite settings**: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`. Nothing else.
- **The write is `db.transaction(...).immediate(...)`** (`BEGIN IMMEDIATE`), three statements: find the invoice, insert, `UPDATE … RETURNING total`.
- **EJS**: the most downloaded template engine for Express. Express caches compiled views when `NODE_ENV=production`.
- **`NODE_ENV=production`**, as Express's performance guide says.
- **`express.Router()`** for everything under `/invoices`, with a middleware that reads the caller.
- **`express.json()` on the one route that has a body.**
- **`res.format`** chooses between JSON and HTML for `GET /invoices/:id`.
- **Validation by hand**: three range checks do not need a validation library.
- **JSON straight from the rows**: the statements name the columns in the order of the SPEC and `res.json` writes them in that order.
- **`x-powered-by` off**, as Express's security guide says. Every other Express setting is the default, weak ETags on responses included.
- **Errors** are JSON `{"error": …, "message": …}` for every route, also for the page.
- **Closes on SIGTERM**, as Express's guide on graceful shutdown shows.
- **`node --test` with supertest**: Node's built-in test runner, with the HTTP test client Express's own tests use. Jest and Vitest are as common and start more slowly.
- **ESLint with its recommended rules** as the check: JavaScript has no compile step, and this is what a team runs to catch a wrong name or a syntax error before the tests.

## What a specialist might do differently

- **`app.disable("etag")`.** Express hashes every body to make an ETag. An API whose clients never send `If-None-Match` gains nothing from it. It is Express's default and its guides do not say to turn it off, so it is on.
- **A faster JSON or template path** (a schema-based serializer, a precompiled template function called directly). Outside what Express documents.
- **A reverse proxy in front** (nginx), which Express's guide recommends for TLS, compression and load balancing. None of the implementations has one here.
- **PM2 or systemd instead of the cluster module**, as process manager. Express's guide names all three; the cluster module needs nothing installed.
- **One writer for all workers.** With one worker per core each has its own connection, and writers wait on SQLite's file lock (`busy_timeout`). Node offers no standard way around it.
- **`node --check` as the check.** Faster than ESLint and finds only syntax errors.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `npm ci` |
| `run.sh` | `NODE_ENV=production node src/server.js` (reads `PORT` and `DB`) |
| `run-all-cores.sh` | `NODE_ENV=production node src/cluster.js`: one worker per hardware thread |
| `test.sh` | `node --test` |
| `check.sh` | `eslint .` |

What is deployed, and counted as the size: the Node binary, `package.json`, `src/`, `views/` and the production packages (`npm ls --omit=dev`).

## Tests

`test/app.test.js` sends requests to the app with supertest under `node --test`. Each test opens a new in-memory database, creates the tables from `../schema.sql` and inserts its own rows. All eleven tests of the SPEC are there; test 11 adds a trigger that makes the update of the total fail and checks that the inserted line is gone.
