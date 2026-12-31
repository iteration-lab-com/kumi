# The live board in Hono on Bun

The app of [../SPEC.md](../SPEC.md) as a team would ship it on Bun today: Hono with its streaming helper for server-sent events, Bun's built-in SQLite driver, TypeScript run by Bun.

```
package.json, bun.lock, tsconfig.json
src/index.ts       reads PORT and DB; the object Bun serves
src/app.ts         the app: ping, the board routes, the error answers
src/boards.ts      the page and the JSON, the event stream, the change of a task
src/hub.ts         the open event streams of every watched board
src/views.ts       the page, with Hono's html helper, and its script
src/auth.ts        the caller, from the x-kumi-actor header
src/db.ts          opens the database with the SQLite settings
test/app.test.ts   the twelve tests of the SPEC
```

`auth.ts`, `db.ts`, the setup and the tooling are those of [the invoice app](../../invoices/hono/README.md), whose README gives the reasons for them.

## Versions

Bun 1.4.4, Hono 4.13.23, TypeScript 7.0.2 (for the check only), `@types/bun` 1.4.4. Bun's SQLite is 3.53.4. Exact versions in `bun.lock`.

## How updates are pushed, and why this way

- **Server-sent events with `streamSSE`** from `hono/streaming`. Hono documents two helpers a server can push with: the [Streaming Helper](https://hono.dev/docs/helpers/streaming), with `streamSSE()` "to stream Server-Sent Events seamlessly", and the [WebSocket Helper](https://hono.dev/docs/helpers/websocket). It prefers neither. A board's updates go one way, so the SPEC's rule picks server-sent events; the browser's `EventSource` then reconnects by itself.
- **The stream's callback waits until the client is gone.** `streamSSE` closes the stream when its callback returns, and the documentation's example loops while `!stream.aborted`. Here nothing is sent on a timer, so the callback registers the stream with the hub and awaits `stream.onAbort`.
- **The stream begins with a comment line** (`: open`). Bun sends a streamed response's headers together with its first bytes, so without it the browser's `EventSource` would stay in "connecting" until the board's first change, and the page's catch-up on `open` would not run.
- **A hub of open streams** (`src/hub.ts`): a `Map` from board to the set of send functions of its streams. Bun runs one JavaScript thread, so a plain `Map` is all it takes. A change calls every send function of its board; each does `stream.writeSSE({ data })`.
- **The update is the changed task as JSON**, serialized once per change (`{"id":7,"status":"doing","title":"…","version":12}`).
- **`server.timeout(req, 0)` for the stream.** Bun closes a connection that has been silent for 10 seconds (`idleTimeout`). Its documentation says, under [idleTimeout](https://bun.com/docs/runtime/http/server#idletimeout): "For long-lived streams, disable the timeout for that request with `server.timeout(req, 0)`." Hono hands Bun's server to the handler as `c.env`. This is the one limit that is changed, and only for the stream's own request.
- **The page** (`src/views.ts`) is rendered with Hono's `html` helper with the three columns and carries its script inline (about 0.9 KB): it opens an `EventSource` on `/boards/:id/events`, moves the changed task's `<li>` into the column of its new status (kept in order of id) and replaces its title. Each time the stream opens, also after a reconnect, it fetches the board as JSON once and applies every task, because the page was rendered before the stream existed.

## The write

`db.transaction(...).immediate(...)` (`BEGIN IMMEDIATE`), three prepared statements: find the task by `id` and `board_id`, update it, `UPDATE boards SET version = version + 1 … RETURNING version`. After the commit the change is published to the hub and the response is returned; writing to the streams is queued by Bun and does not hold the response back.

## What a specialist might do differently

- **A keep-alive comment every 15 to 30 seconds**, for proxies that close silent connections. `streamSSE` sends none by itself, and nothing in Hono's documentation asks for one, so there is none; the idle figures are the lower for it.
- **Bun's own publish and subscribe** (`server.publish` on WebSocket topics), which fans out in native code. It needs WebSockets and Bun's `websocket` handler; Hono's WebSocket helper for Bun could carry it. It is the faster design for a large audience, and it is not what Hono's documentation shows for sending events to a page.
- **A bounded queue per stream.** A client that stops reading lets `writeSSE` queue without limit until the connection is dropped.
- **One executable** (`bun build --compile`), as in the invoice app.

## Why there is no all-cores start

The invoice app has a `run-all-cores.sh` that starts one Bun process per core on one port. Here a change made in one process must reach the watchers that the kernel handed to the others. Bun's guide for a cluster of servers says nothing about messages between them, and Hono has nothing for it either; the usual answer is Redis, which the SPEC rules out. So the app runs as one process, and that is what is measured.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `bun install --frozen-lockfile` |
| `run.sh` | `NODE_ENV=production bun run src/index.ts` (reads `PORT` and `DB`) |
| `test.sh` | `bun test` |
| `check.sh` | `tsc --noEmit`, run by Bun |

## Tests

`test/app.test.ts` calls the app in-process with `app.request()`, the way Hono's testing guide does, under `bun test`. Each test opens a new in-memory database, creates the tables from `../schema.sql` and inserts its own rows. All twelve tests of the SPEC are there. Tests 10 to 12 open the event stream with `app.request()` like any request and read the response body: test 10 reads the event of a change, test 11 sees that a watcher of another board gets nothing within 200 ms, and test 12 adds a trigger that makes the update of the version fail and checks that the task is unchanged and nothing was sent. (Under `app.request()` there is no Bun server, so the line that lifts the idle timeout is the one line the tests do not run; the harness's own check opens real streams.)
