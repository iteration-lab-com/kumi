# The comparison app in Hono on Bun

The app of [../SPEC.md](../SPEC.md) as a team would ship it on Bun today: Hono, TypeScript run directly by Bun, SQLite through `bun:sqlite`, Hono's `html` helper for the page.

```
package.json, bun.lock, tsconfig.json
src/index.ts       reads PORT and DB; the object Bun serves
src/cluster.ts     one server per hardware thread, for run-all-cores.sh
src/app.ts         the app: /ping, the invoice routes, the error answers
src/db.ts          opens the database with the SQLite settings
src/auth.ts        the caller, from the x-kumi-actor header
src/invoices.ts    the three invoice handlers, their statements and validation
src/views.ts       the layout, the invoice page, the money format
test/app.test.ts   the eleven tests of the SPEC
```

## Versions

Bun 1.4.4 (it brings SQLite 3.53.4), Hono 4.13.23. For the check: TypeScript 7.0.2 and `@types/bun` 1.4.5. Exact versions in `bun.lock`.

## How it was set up

The files of Hono's Bun starter (`bun create hono@latest`, template `bun`): `package.json` with `hono` and `@types/bun`, `tsconfig.json` with `strict` and the Bun types, `src/index.ts`. Added: `typescript` for `tsc --noEmit`, and the files above.

## Choices, one line each

- **Bun runs the TypeScript sources**, with `NODE_ENV=production`: this is how Bun's own deployment guide starts an app (`bun run index.ts`). There is no bundle and no compile step.
- **`export default { hostname, port, fetch: app.fetch }`**: how Hono's Bun page says to set the port; Bun serves the object.
- **`bun:sqlite`**: Bun's built-in SQLite driver, the one its documentation recommends; synchronous, like every SQLite driver that is fast in JavaScript.
- **One connection, statements prepared once** with `db.query` when the app is built, and reused for every request.
- **SQLite settings**: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`. Nothing else.
- **The write is `db.transaction(...).immediate(...)`** (`BEGIN IMMEDIATE`), three statements: find the invoice, `INSERT … RETURNING id`, `UPDATE … RETURNING total`.
- **Hono's `html` helper for the page**, not JSX. Both are Hono's own and both escape by default. Rendering this page took about half the time with the helper when both were tried, so the faster one is used. A team that prefers JSX pays that difference on endpoint 3.
- **Hono's `validator`** for the query and the body, with the three range checks written by hand. Many Hono apps use Zod through `@hono/zod-validator`; that adds a dependency and time per request for three checks.
- **Hono's `accepts` helper** chooses between JSON and HTML for `GET /invoices/:id`.
- **A middleware** reads the caller for everything under `/invoices`; a sub-app holds those routes (`app.route`).
- **JSON straight from the rows**: the statements name the columns in the order of the SPEC and `c.json` writes them in that order.
- **Errors** are JSON `{"error": …, "message": …}` for every route, also for the page; a body that is not JSON is answered `422` like any other invalid body (Hono's default would be a plain-text `400`).
- **Money** with a cached `Intl.NumberFormat`.

## What a specialist might do differently

- **Compile to one executable** (`bun build --compile`) or bundle and minify. It changes how the app is shipped and how fast it starts, not how fast it answers; Bun's guide runs the sources, so this does too.
- **`node:cluster` instead of `reusePort`** for all cores. Bun's guide calls `reusePort` the faster of the two on Linux.
- **One writer for all processes.** With one process per core each has its own connection, and writers wait on SQLite's file lock (`busy_timeout`), which is what makes the tail latency of endpoint 5 long in the all-cores rows. Nothing in Bun's or Hono's documentation offers a standard way around it, so none is used.
- **Hono's `RegExpRouter` or `LinearRouter` chosen by hand.** The default router picks between them itself.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `bun install --frozen-lockfile` |
| `run.sh` | `NODE_ENV=production bun run src/index.ts` (reads `PORT` and `DB`) |
| `run-all-cores.sh` | `NODE_ENV=production bun run src/cluster.ts`: one of the above per hardware thread, same port |
| `test.sh` | `bun test` |
| `check.sh` | `tsc --noEmit`, run by Bun |

What is deployed, and counted as the size: the Bun binary, `package.json`, `src/` and `node_modules/hono` (all that `bun install --production` installs).

## Tests

`test/app.test.ts` calls the app in-process with `app.request()`, the way Hono's testing guide does, under `bun test`. Each test opens a new in-memory database, creates the tables from `../schema.sql` and inserts its own rows. All eleven tests of the SPEC are there; test 11 adds a trigger that makes the update of the total fail and checks that the inserted line is gone.
