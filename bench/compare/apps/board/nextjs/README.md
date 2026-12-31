# The live board in Next.js on Node

The board of [../SPEC.md](../SPEC.md) on Next.js 16 with the App Router, hosted as the standalone Node server that `next build` writes: Route Handlers for the JSON and the change, a Server Component for the page, a streaming Route Handler for the push, and a Client Component that follows it.

```
package.json, package-lock.json, tsconfig.json, eslint.config.mjs   as create-next-app generates them, plus the SQLite driver and Vitest
next.config.ts                          standalone output, the rewrite that chooses JSON or the page, authInterrupts
cluster.mjs                             one worker per hardware thread, and the relay of changes between them
app/layout.tsx                          the root layout
app/ping/route.ts                       GET /ping
app/boards/[id]/page.tsx                GET /boards/:id as a page (Server Component)
app/boards/[id]/live-board.tsx          the three columns (Client Component): rendered on the server, then follows the event stream
app/api/boards/[id]/route.ts            GET /boards/:id as JSON (reached through the rewrite)
app/boards/[id]/tasks/[task]/route.ts   POST /boards/:id/tasks/:task_id, with the largest title
app/boards/[id]/events/route.ts         GET /boards/:id/events, the push connection
lib/hub.ts                              who is watching which board
lib/boards.ts, db.ts                    the statements, prepared once, and the write transaction; the SQLite settings
lib/task.ts, auth.ts, answers.ts        what server and page share about a task; the caller; the JSON error answers
test/app.test.tsx                       the twelve tests of the SPEC
```

## How it pushes, and which documentation it follows

**Next.js has no feature for pushing from the server to an open page**, and its documentation has no guide for it: no channels, no subscription mechanism, and no way for a Route Handler to accept a WebSocket (it returns a `Response`; the documentation mentions WebSockets only to say that they do not work on hosts that run handlers as functions). What a team does on a single self-hosted server, and what this does, is put two documented pieces together:

- **A Route Handler that returns a stream** (the "Streaming" section of the Route Handlers reference, `route.js`): `GET /boards/:id/events` answers with a `ReadableStream` and `Content-Type: text/event-stream`, and stays open. The handler adds the stream to the set of its board (`lib/hub.ts`) and takes it out when the request is aborted.
- **A Client Component** (`"use client"`, the documented way to run code in the browser) that opens the browser's own `EventSource` in an effect.

The page is rendered on the server with all tasks. In the browser the component keeps the tasks in state; each event is the changed task as JSON (`data: {"id":7,"status":"doing","title":"…","version":1}`), which replaces that task's status and title in the state, and React moves it to its column. When the stream opens, and again whenever the browser has reconnected it, the component fetches the board as JSON once, so nothing that changed in between is missed.

## Versions

Node 26.13.1, Next.js 16.5.0 (pinned exactly), React 19.3.1, better-sqlite3 13.2.0 (SQLite 3.54.1), TypeScript 5.9; ESLint 10 with `eslint-config-next`, Vitest 5.1. Exact versions in `package-lock.json`.

## Choices, one line each

Everything said in the [invoice app's README](../../invoices/nextjs/README.md) holds here too: `create-next-app`'s defaults, the standalone server, Cache Components off so that the page can answer `401` and `404`, nothing cached, the rewrite on `Accept` for the two representations of `/boards/:id`, `unauthorized()` with `authInterrupts`, better-sqlite3 with one connection and prepared statements, the SQLite settings, telemetry off. In addition:

- **Server-sent events, not WebSockets**: a Route Handler cannot accept a WebSocket; a stream from a Route Handler is what Next.js documents.
- **One comment line (`: open`) at the start of every stream.** Next.js sends a response's status and headers together with its first bytes, so without it a page would not know its stream is open until the first change.
- **`Cache-Control: no-cache, no-transform`** on the stream, so that Next.js's gzip compression leaves it alone for a browser that offers gzip.
- **The set of streams is a module's variable** (`lib/hub.ts`), shared by the two handlers that use it in one long-lived server process. The documentation warns that on hosts which run Route Handlers as functions they cannot share data between requests; this is the self-hosted Node server, where they can.
- **A change is serialized once** and the same text put on every stream of the board, after the transaction has committed and without waiting for anyone.
- **No keep-alive pings**: nothing is sent while nothing changes.
- **Connection limits are Node's and Next.js's defaults.** Nothing was raised.
- **The write is `db.transaction(...).immediate(...)`**, three statements: find the task on its board, update it, `UPDATE … RETURNING version`.

## All cores

`run-all-cores.sh` starts `cluster.mjs`: one worker per hardware thread on one port with Node's cluster module, each the standalone server, as the Express implementation does. Each worker holds the streams of the pages that connected to it. A change is delivered by its worker to its own streams and sent to the primary (`process.send`), which passes it to the other workers. Next.js's documentation has no multi-process mode and says nothing on this; with several instances a production setup would add a message broker (Redis pub/sub or the database's `LISTEN`/`NOTIFY`), which the SPEC rules out.

## What a specialist might do differently

- **A hosted push service or a separate WebSocket server**, which is what most Next.js applications use for live updates, precisely because the framework has none. The SPEC allows no service besides the app.
- **`router.refresh()` on every event** instead of applying the JSON: the page would ask the server for the whole board again, rendered as Server Components. Simpler, and a request per watcher per change.
- **A custom server** (`server.js` with `ws`), which the documentation describes as a last resort and which cannot be combined with the standalone output.
- **Polling with SWR or React Query**, the usual answer when a few seconds of delay are acceptable.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `npm ci`, `next build`, copy `.next/static` into `.next/standalone` |
| `run.sh` | `NODE_ENV=production HOSTNAME=127.0.0.1 node .next/standalone/server.js` |
| `run-all-cores.sh` | `node cluster.mjs` |
| `test.sh` | `vitest run` |
| `check.sh` | `next typegen`, `tsc --noEmit`, `eslint` |

An edit costs what it costs in the invoice app: the check and the tests work from the sources; the production server has the edit after `next build`.

## Tests

`test/app.test.tsx`, under Vitest, each test on a new in-memory database with two boards. Route Handlers are called with a `NextRequest`; the page is called with `next/headers` mocked and rendered with `react-dom/server` (its Client Component renders there as it does on the server). Tests 10, 11 and 12 call the events handler and read the stream it returns: after a change they find the event with the new title, or nothing within 50 ms for another board and for a change that failed.

All twelve tests are there, with one part missing: **test 3 does not ask for the page signed out**, because `unauthorized()` refuses to run outside a Next.js build; the test checks the JSON, the change and the push connection, and the harness checks the page's `401` against the running server. What the component does in a browser (opening the `EventSource`, applying an event) is not tested here; the testing guide's answer for that is an end-to-end test in a browser.
