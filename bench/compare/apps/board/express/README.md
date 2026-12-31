# The live board in Express on Node

The app of [../SPEC.md](../SPEC.md) as a Node team would ship it today: Express 5 on Node, server-sent events written straight to the response, better-sqlite3, EJS templates, plain JavaScript.

```
package.json, package-lock.json, eslint.config.js
src/server.js      reads PORT and DB, listens, closes on SIGTERM
src/cluster.js     one worker per hardware thread, and the relay of changes between them
src/app.js         the app: ping, the static script, the board routes, the error answers
src/boards.js      the page and the JSON, the event stream, the change of a task
src/hub.js         the open event streams of every watched board
src/auth.js        the caller, from the x-kumi-actor header
src/db.js          opens the database with the SQLite settings
views/             board.ejs, header.ejs, footer.ejs
public/board.js    the page's script
test/app.test.js   the twelve tests of the SPEC
```

`auth.js`, `db.js`, the setup and the tooling are those of [the invoice app](../../invoices/express/README.md), whose README gives the reasons for them.

## Versions

Node 26.13.1, Express 5.3.0, better-sqlite3 13.2.0 (it brings SQLite 3.54.1), EJS 7.0.2. For the check and the tests: ESLint 10.16 with `@eslint/js`, supertest 7.3. Exact versions in `package-lock.json`.

## How updates are pushed, and why this way

- **Express documents no way to push.** Its guide has no page on server-sent events or WebSockets; an Express handler gets Node's own response object, and Node's `http` documentation is what describes a response that stays open ([`response.write`](https://nodejs.org/api/http.html#responsewritechunk-encoding-callback), [`response.flushHeaders`](https://nodejs.org/api/http.html#responseflushheaders)). With no preference stated by the framework, the SPEC's rule picks server-sent events, and they need no library: the handler answers `200` with `Content-Type: text/event-stream`, flushes the headers, and keeps the response.
- **A hub of open streams** (`src/hub.js`): a `Map` from board to the set of send functions of its streams. Node runs one JavaScript thread, so a plain `Map` is all it takes. A change calls every send function of its board; each does `res.write("data: …\n\n")`. A stream leaves the hub on the response's `close` event.
- **The update is the changed task as JSON**, serialized once per change (`{"id":7,"status":"doing","title":"…","version":12}`).
- **No limit is raised.** Node's HTTP server has no limit on open connections by default (`server.maxConnections` is unset), and its timeouts are for requests that are slow to arrive, not for responses that stay open.
- **The page** (`views/board.ejs`) is rendered by EJS with the three columns and loads `public/board.js` (1.0 KB, served by `express.static`): it opens an `EventSource` on `/boards/:id/events`, moves the changed task's `<li>` into the column of its new status (kept in order of id) and replaces its title. Each time the stream opens, also after a reconnect, it fetches the board as JSON once and applies every task, because the page was rendered before the stream existed.
- **On SIGTERM the open connections are closed** (`server.closeAllConnections()`), because an event stream never ends by itself and `server.close()` alone would wait for the open pages for ever.

## The write

`db.transaction(...).immediate(...)` (`BEGIN IMMEDIATE`), three prepared statements: find the task by `id` and `board_id`, update it, `UPDATE boards SET version = version + 1 … RETURNING version`. After the commit the change is published to the hub and the response is sent; Node queues the writes to the streams and does not hold the response back.

## All cores: the cluster module with a relay

`run-all-cores.sh` starts `src/cluster.js`: one worker per hardware thread behind one port. The kernel hands each push connection to some worker, so a change made in one worker must reach the pages the others hold. Node's cluster documentation gives the means, messages between the primary and its workers ([`worker.send`](https://nodejs.org/api/cluster.html#workersendmessage-sendhandle-options-callback) and the [`'message'` event](https://nodejs.org/api/cluster.html#event-message_1)): the worker that commits a change delivers it to its own streams and sends it to the primary, the primary passes it to every other worker, and each delivers it to its streams. No other service is involved. A team that needs more than one machine uses Redis for this instead; on one machine the relay is the whole of it.

The default start is one process and is what the summary compares. In the all-cores start every worker has its own SQLite connection, so writers wait for each other on the file lock, as in the invoice app.

## What a specialist might do differently

- **A library**: `better-sse` for the stream, or `ws` or Socket.IO for WebSockets. Each adds a dependency for what is a dozen lines here; Socket.IO also adds its own protocol and a client script of about 40 KB.
- **A keep-alive comment every 15 to 30 seconds**, for proxies that close silent connections. Nothing in Express's or Node's documentation asks for one, so there is none; the idle figures are the lower for it.
- **`res.write` and back-pressure.** A client that stops reading lets Node buffer its events without limit until the connection is dropped. A careful app watches the return value of `res.write` and drops a watcher whose buffer grows.
- **`app.disable("etag")`** and the other points of the invoice app's README.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `npm ci` |
| `run.sh` | `NODE_ENV=production node src/server.js` (reads `PORT` and `DB`) |
| `run-all-cores.sh` | `NODE_ENV=production node src/cluster.js`: one worker per hardware thread, with the relay |
| `test.sh` | `node --test` |
| `check.sh` | `eslint .` |

## Tests

`test/app.test.js` sends requests to the app with supertest under `node --test`. Each test opens a new in-memory database, creates the tables from `../schema.sql` and inserts its own rows. All twelve tests of the SPEC are there. supertest waits for a response to end, so tests 10 to 12 listen on a port of their own and open the event stream with Node's `fetch`, reading the body as it arrives: test 10 reads the event of a change, test 11 sees that a watcher of another board gets nothing within 200 ms, and test 12 adds a trigger that makes the update of the version fail and checks that the task is unchanged and nothing was sent. The relay between cluster workers is not covered by a test; the harness checks the all-cores start from outside when it measures it.
