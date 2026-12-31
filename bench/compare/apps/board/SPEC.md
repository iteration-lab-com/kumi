# The live board

A shared task board that many clients have open at once. When someone changes a task, every open page of that board shows the change without being reloaded. Each framework pushes the change the way its own documentation recommends. Every implementation lives in `bench/compare/apps/board/<name>/` and follows this file exactly. If the spec is unclear or wrong, fix the spec in the same change and say so.

Status: **implemented in eight frameworks** (`kumi`, `axum`, `hono`, `express`, `laravel`, `laravel-rust`, `nextjs`, `rails`). The harness side is `app.py`, and the load client is `watch.rs`, both next to this file.

## Rules for every implementation

The rules of [the invoice app](../invoices/SPEC.md#rules-for-every-implementation) apply unchanged: idiomatic for its framework and in production mode; the app's data in one SQLite file with WAL, `synchronous=NORMAL`, foreign keys on and no other speed setting (an adapter's own defaults stay and are listed); `PORT` and `DB`; the database is created by the harness from `schema.sql` and `python3 gen_seed.py` (or by the implementation's `seed.sh`); the same `README.md`, `bench.json` and scripts (`build.sh`, `run.sh`, `test.sh`, `check.sh`, optional `run-all-cores.sh` and `seed.sh`); compiler caches shared between projects are off. In addition:

- **Pushing is done the way the framework's documentation says to push updates from the server to an open page**, with the client code that documentation gives. Expected: Kumi, a live page (server-sent events); Rails, Turbo Streams over Action Cable with the cable adapter `rails new` configures for production; Laravel, event broadcasting with the driver its guide documents for a hub inside the web server (Mercure on FrankenPHP's built-in hub: server-sent events) and Laravel Echo in the page; Hono, Express and axum, server-sent events or WebSockets, whichever the framework's own guide for this shows first. Next.js, whose documentation has no guide for pushing: server-sent events from a streaming Route Handler, the one transport its server can hold open. Laravel for Rust, whose broadcasting needs a Reverb server beside the application: its event streams (server-sent events), the documented way that needs none. The implementation's README names the page of the documentation it follows.
- **No service besides the app and its database.** No Redis, no message broker, no separate push server. If the documented way needs one, the implementation uses the documented alternative that does not, and its README says what a production setup would add. Processes the framework starts itself count as the app, and so do database files the framework's own push or job mechanism keeps for itself (Rails gives Solid Cable and Solid Queue a SQLite file each); `bench.json` lists them under `"own_databases"`, and the memory of every process is counted.
- **The page must work in a browser.** `GET /boards/:id` as HTML is a complete page that, opened in a current browser, shows the board and then follows every change, with no script but what the app itself serves. (The browser has to send the `x-kumi-actor` header on every request, the push connection's included: a reviewer adds it with an extension or a proxy.) The harness cannot run a browser; it checks the bytes on the push connection (below), and the README says in two sentences how the page applies them.
- **What is pushed is the framework's choice**: the task's new HTML, the whole re-rendered board, JSON that the page's script turns into HTML, or only what changed in the page since the last update on that connection. Together with what the connection was sent before, an update must be enough for the page to show the changed task with its new status and title without asking the server again, and a new title travels in it whole: that is what the load client looks for. (Until Kumi sent patches, this rule read "it must carry at least the changed task's id, status and title". A patch against a page the connection already holds says which task by where it applies, so the rule now asks for what that sentence was there to secure. Nothing changes for the other four.) Several changes may arrive as one update, and an update that is overtaken by a newer one for the same task may be dropped: what counts is that every open page ends up showing the latest state.
- **Connection limits stay at the framework's defaults**, except a limit that the framework's own deployment documentation tells you to raise for many open connections; the README quotes that sentence. The harness raises its own and the server's open-file limit (`RLIMIT_NOFILE`) to the hard limit before starting anything.
- Authentication is the header `x-kumi-actor: <user id>:user` on every request, the push connection's request (the `GET` of an event stream, or the WebSocket handshake) included. Any signed-in user may read and change any board. Without the header: `401`, and no update is ever delivered on that connection (it is refused, or closed, or never subscribed). A push connection that is refused with an HTTP status must be refused with `401`.
- **Every watcher is another user.** The load client signs each push connection in as a different user, as the open pages of a real board would be: user 1, user 2 and so on. A framework that renders or checks per user does that work for every watcher; nothing may be gained from all watchers being the same caller, and no limit per caller has to be lifted.

## Data

`schema.sql`: `users`, `boards (id, name, version)`, `tasks (id, board_id, assignee_id, status, title)`. `gen_seed.py`: 10,000 users (one for every watcher of the largest audience; the first 100 have tasks), 100 boards, 6,000 tasks, 60 per board, 20 in each of the three columns `todo`, `doing`, `done`; board `b` has tasks `(b - 1) * 60 + 1` to `b * 60`; every board starts at `version` 0. The app's database holds these three tables and nothing else of the framework's (Kumi's own `kumi_` tables excepted, as in the invoice app): what a push mechanism stores, it stores in files of its own.

## Endpoints

| # | Request | Signed out | Success |
|---|---|---|---|
| 0 | `GET /ping` with `Accept: application/json` | allowed | `200 {"ok":true}` |
| 1 | `GET /boards/:id` with `Accept: text/html` | `401` | the board as an HTML page that follows changes |
| 2 | `GET /boards/:id` with `Accept: application/json` | `401` | the board as JSON |
| 3 | `POST /boards/:id/tasks/:task_id` with a JSON body and `Accept: application/json` | `401` | the task after the change, and the board's new version |
| 4 | the push connection, declared in `bench.json` | `401` or no updates | updates of one board |

A board that does not exist is `404 {"error":"not_found"}` for 1, 2 and 3 (for 1 only the status is fixed). In 3, a task that does not exist or is on another board is the same `404`. Errors are JSON with at least an `error` field.

**1. The page.** A heading with the board's name, and three columns headed `todo`, `doing`, `done`, each with its tasks in order of `id`: the title and the assignee's name. All text HTML-escaped. How the columns are made is the implementation's choice (a list per column, or one list that a stylesheet lays out in columns): the harness checks that the name, the three headings and every task's title and assignee are on the page, escaped, and that no task of another board is. The page loads whatever the framework's way of pushing needs (a script, a custom element), served by the app itself. No other JavaScript.

**2. The board as JSON.** Two queries: the board, then its tasks joined with their assignee, ordered by `tasks.id`.

```json
{"board":{"id":1,"name":"Board 1","version":0},"tasks":[{"id":1,"status":"todo","title":"Task 1 of board 1","assignee_name":"User 1"},{"id":2,"status":"doing","title":"Task 2 of board 1","assignee_name":"User 2"}]}
```

**3. Change a task.** Body `{"status": text, "title": text}`; either field may be left out, not both. `status` is one of `todo`, `doing`, `done`. `title` is 1 to 200 characters after trimming and is stored trimmed. A missing body, a mistyped or out-of-range field, or neither field is `422`; a field that is given must be valid whatever the other one is, so a blank title next to a good status is `422` too and changes nothing. In one transaction, three statements: find the task by `id` and `board_id`, update it, add 1 to the board's `version` and read it back (`UPDATE … RETURNING version`). (An object-relational mapper may need a fourth, as in the invoice app.) After the transaction commits, every open page of that board is sent the change; pages of other boards are sent nothing. The response does not wait for the pages:

```json
{"id":7,"status":"doing","title":"Task 7 of board 1","version":1}
```

A request that fails changes nothing and pushes nothing.

**4. The push connection.** What the page's own script opens. `bench.json` describes it so that the harness can open the same connection without a browser:

```json
"live": {
  "transport": "websocket",
  "path": "/cable",
  "headers": { "Origin": "https://127.0.0.1:{port}" },
  "extract": { "stream": "signed-stream-name=\"([^\"]+)\"" },
  "send": ["{\"command\":\"subscribe\",\"identifier\":\"{\\\"channel\\\":\\\"Turbo::StreamsChannel\\\",\\\"signed_stream_name\\\":\\\"{stream}\\\"}\"}"],
  "script_bytes": ["/static/live.js"]
}
```

- `transport`: `sse` (an HTTP `GET` whose response is `text/event-stream` and stays open) or `websocket` (RFC 6455 on the same port).
- `path` and `headers`: the request, with `{board}` replaced by the board's id and `{port}` by the server's port. The harness adds `Host`, `x-kumi-actor` and, for a WebSocket, the handshake headers. It offers no WebSocket extension, so frames are not compressed.
- `extract` (optional): names with a regular expression each; the harness applies them to the HTML of endpoint 1 for that board and may use `{name}` in `path`, `headers` and `send`. For a framework whose page carries a signed name of the stream to subscribe to.
- `send` (WebSocket only, optional): text frames the client sends after the handshake, as the page's script would.
- `script_bytes`: where the scripts are that the page loads for live updates: a list of paths, `"inline"` (the `<script>` elements of the page itself), or `{"page": "<regular expression>"}` for paths that carry a digest (every match of its group on the page of endpoint 1 is a path). The harness adds up their sizes for the report.

The example shows all keys at once; an implementation has only those that apply.

## Tests

Each implementation has these twelve tests, written the way its framework tests such things, each on a fresh database with a small seed of its own (or the framework's fixtures inside a rolled-back transaction):

1. ping answers without a caller
2. the board as JSON has the board with its version and its tasks in order of id with the assignee's name
3. a signed-out caller gets 401 for the page, the JSON and the change
4. a board that does not exist is not found
5. the page contains a task's title escaped (a title with `<` in it) and the three column headings
6. changing the status returns the task and version 1, and the stored row and version agree
7. changing the title stores it trimmed and leaves the status alone
8. a task of another board is not found and nothing changes
9. an unknown status, a blank title and a body with neither field are each rejected, and the version stays. (The longest title is the constant the harness edits, so no test may pin it; the harness itself checks that 200 characters are accepted and 201 are not.)
10. a change is delivered to a subscriber of that board: the delivered update contains the new title
11. a change is not delivered to a subscriber of another board
12. a database failure after the task is updated leaves the task and the version as they were and delivers nothing (make the update of the version fail, for example with a trigger)

10, 11 and 12's "delivers nothing" use the framework's own tools for testing pushes (Action Cable's test adapter and Turbo's `assert_turbo_stream_broadcasts`, an in-process subscriber to the app's event channel, a test client reading the stream). A framework whose tests cannot observe a push says so in its README and in the `notes` of its `bench.json`, and leaves those out instead of faking them.

## What the harness measures

The measures every app has (cold build, edit to check and edit to tested with the `bench-edit` constant on the largest allowed title length, start-up to the first `GET /ping`, memory after start, size to deploy, hand-written lines) are taken as for the invoice app. Before anything is measured the harness checks every endpoint against this file, as it does there (`verify` in `app.py`), and three push connections: user 2 on board 1, user 3 on board 2, and one without a caller on board 1. A change on board 1 must reach the first and neither of the others; a rejected change, a change to a task of another board and a change by a signed-out caller must reach nobody.

**The baseline, with `wrk`** (4 threads, 64 connections, 5 s warm-up then 20 s, three runs, as for the invoice app), nobody watching: endpoint 1 and endpoint 2 on boards 1 to 100 in turn, and endpoint 3 setting task `(b - 1) * 60 + 1 + k` of board `b` to the status after the one it has, board after board and then the next `k` (`load.lua`). After the write run the versions of all boards must add up to the number of answered requests, give or take the requests in flight when `wrk` stopped.

**The watcher measures, with the load client** (below). All of them in the default start (`run.sh`) and, where the implementation has one, again with `run-all-cores.sh`. Every measure starts a server on a fresh copy of the database.

| Measure | How |
|---|---|
| Time from a write to all N watchers | N watchers on board 1, for N = 100, 1,000 and 10,000. Thirty changes of one task's title, one at a time, each sent 0.1 to 1.1 s after the previous one has reached every watcher. The pauses are a fixed pseudo-random sequence, the same for every implementation and run: with equal pauses every change would be sent just after a framework's poll and wait a whole polling interval, and a framework that polls would be measured at its worst instead of its usual. For each change: the time from just before the request is written to the socket until the last watcher has received it, and until half of them have. Reported: the median and the highest of the thirty, for "all" and for "half", and the bytes a watcher received per change. |
| Idle cost of N watchers | The same N watchers, before the changes: nothing changes for 20 s. CPU of the server's process tree in cores, and its resident memory at the end. This includes whatever pings the framework sends by default. Reported per N, and as memory per watcher: (memory with the largest N held, minus memory with the smallest) ÷ the difference in N. |
| Writes per second with watchers attached | 1,000 watchers, 10 on each of the 100 boards. Eight writer connections change titles as fast as they are answered for 20 s (after 5 s that are not counted), each write taking the next board in turn and, once round all boards, the next of the 60 tasks. Reported: answered writes per second; the time from a write to each watcher that received it, p50 and p99 over all deliveries; the share of the changes that arrived at their watchers at all (the rest were overtaken by a newer state first); how long updates kept arriving after the last write; bytes sent to watchers per write; CPU of the server and of the busiest thread of the client. |
| Nothing missed | In every measure above, when the writes have stopped and no update has arrived for 2 s (waiting 30 s at most; 120 s after the sustained writes, so that a framework that queues its pushes can send them, and the time it took is reported): every watcher has received the last title written to every task of its board that was changed, and no watcher has received a title written to another board. A watcher that lost its connection counts as having missed. One miss fails the measure for that implementation: it gets no number, and the report says how many watchers missed what. |
| The script | Bytes of JavaScript the page loads for live updates (`script_bytes`), and bytes of the HTML page. Reported, not compared: a library that does more than live updates is not charged for it in the summary. |

A framework "holds" N watchers when all N push connections are open within 60 s and the probe change (below) reaches all of them within 10 s. For an N it does not hold, the report says so and what happened (refused connections, a limit, a timeout); the other N are still reported. The run then goes on.

`--quick` shortens this to eight changes, 3 s of idle and 3 s of writing: enough to see that everything works, not a result.

### The load client

`watch.rs`, next to this file: one source file in Rust with no dependency beyond the standard library (it declares `epoll` and the clock itself), which the harness builds with `rustc -C opt-level=3` and runs pinned to the load generator's hardware threads. The harness (`app.py`) writes it a plan, the bytes of each push connection's request among it, and drives it over a pipe: one command in, one JSON object out. It was first specified as a Python program; at ten thousand connections Python's own cost per read would have been the largest figure in the results.

- **Tokens.** Every change the client makes sets a title of the form `Move tok-<scenario>-<sequence>`, with `<scenario>` two lower-case hex digits and `<sequence>` eight decimal digits counted up from 1, for example `Move tok-0a-00000042`. The token (`tok-0a-00000042`) consists of characters that neither HTML nor JSON escapes, so it appears as the same 15 bytes in an event stream, in a WebSocket text frame and inside JSON inside JSON. A watcher **has the update** when those bytes have arrived on its push connection. It does not parse HTML, JSON or event framing.
- **A watcher** is one connection, signed in as its own user: watcher `i` of a measure is user `i`. To attach, the harness first requests endpoint 1 for the watcher's board when `extract` needs it (once per board, not per watcher); the client then opens the push connection as `live` describes: for `sse` it sends the `GET` and expects status 200 with content type `text/event-stream`; for `websocket` it performs the handshake (`Sec-WebSocket-Version: 13`, no extensions, a subprotocol only when `headers` names one) and expects `101`, sends the `send` frames masked as the RFC requires, and afterwards answers a ping frame with a pong and ignores every other frame's meaning. Each reader thread opens at most 500 connections per second. Watchers of one board are spread over all reader threads. A watcher never opens its connection again: one that is closed counts as lost. (No measure lasts as long as any framework's own lifetime of a stream.)
- **Reading.** One reader thread per hardware thread the client is given, each with one `epoll` loop over its non-blocking sockets. On every read it takes the monotonic clock once (`CLOCK_MONOTONIC`, the same clock in every thread), looks for tokens in the bytes together with the last 14 bytes of that watcher's previous read (so a token split over two reads is found), and records `(sequence, time)` the first time a watcher sees a sequence number that is newer than the last it saw for that task. A WebSocket's payload from the server is not masked, so the same search works on the raw bytes. Tokens of a change to another board are counted as an error, and so are tokens of another scenario.
- **The probe.** When all push connections are open, the client changes one task on every watched board and waits until every watcher of that board has the update. Only then does a measure start. This is what "attached" means, for every transport: a connection that is open but not yet subscribed is not counted on.
- **Writing.** The client sends endpoint 3 over keep-alive connections with `x-kumi-actor: 1:user` (one connection for the fan-out measure, eight threads with one each for the sustained one), records the monotonic clock immediately before the request's bytes are handed to the socket, and requires `200` and the echoed title. A connection that has not been used for a second is opened again first, outside what is timed, because servers close idle keep-alive connections after a few seconds. The time to a watcher is the watcher's recorded time minus that.
- **Its own limits, measured.** Two things keep a slow client from being read as a slow server.
  1. *The reference server.* The same binary contains a fan-out server with nothing in it: no framework, no database, no HTML, one small event written per watcher from as many threads as the servers under test are given (`board-watch serve`). Before the implementations, the harness measures it with the same client, on the same cores, for every N. Its row in the report ("reference") is what this client, the kernel and the loopback device can do on this machine. A framework's figure close to it is not the framework's: the report says so and marks every figure within one and a half times the reference.
  2. *The busiest thread.* Every reader and writer thread reports its CPU time. A measure in which one of them used more than 80% of a hardware thread is marked "limited by the client" in the results and left out of the comparison.
- **Output.** One JSON object per measure with every single change (its sequence, when it was answered, the time to half and to all, the bytes all watchers received for it), the deliveries' percentiles, what was missed, connections lost, and the CPU of every thread. All of it goes into the results file.

The quiet-moment rule, the machine-wide lock and the pinning of the invoice app's harness apply: the server on its hardware threads, the load client on the load generator's. The harness raises its own open-file limit to the hard limit first; the servers and the client inherit it.

## Rules that keep it fair

1. **Same change, same audience.** Every framework gets the same writes on the same boards with the same watchers, each watcher another user, and is judged by the same 15 bytes arriving.
2. **The default start is what is compared.** A Node or Bun server is one process, and a push must reach watchers in every process. The summary of ahead, level and behind therefore uses the default start, and every figure is printed next to the CPU the server used. `run-all-cores.sh` exists only where the framework or its runtime documents a way to reach watchers in all its processes without another service (Rails' database-backed cable adapter, Node's cluster messages relayed by the primary); the README names that documentation. Its figures are a second table.
3. **Defaults for everything that has one**: heartbeat intervals, polling intervals, buffer sizes, the number of threads. Where a default costs latency (a cable adapter or a job queue that polls its database, say), the number stays and the notes say what the default is.
4. **A framework is not charged for the size of its updates beyond what it costs it.** One sends 80 bytes for a changed task, another re-renders the board. Both are allowed, both are measured as they are, and the report gives the bytes per update next to the latency.
5. **No number without "nothing missed".**
6. **No number that is the client's.** See "Its own limits, measured".

## Judgement calls a specialist might dispute

- **Rails: which cable adapter.** Solid Cable, because `rails new` configures it for production and it needs no other service. It polls its database (every 100 ms by default), which bounds the latency from below. A Rails specialist would say production sites use Redis; the suite runs no other service, the README says so, and the notes give the polling interval next to the figure. The `async` adapter is not used: Rails documents it for development and test only.
- **Rails: broadcasting from a job.** Turbo's documentation asks for the `later` forms of a broadcast, which run in a job, and `rails new` gives jobs to Solid Queue, whose worker looks for new jobs once a second by default. That second is most of the time a Rails push takes here. A specialist would shorten the interval or broadcast in the request; both are named in the implementation's README, and rule 3 keeps the default.
- **Laravel: Mercure on FrankenPHP's built-in hub, not Reverb.** Laravel's broadcasting guide names Reverb first: its own WebSocket server, a process and a port of its own behind a reverse proxy. The suite runs no separate push server, and the same guide documents Mercure with the hub that is inside FrankenPHP for an app served by it, so that is used: server-sent events on the app's port, held by Go code in the web server and not by PHP. A Laravel specialist would say most new apps run Reverb; the README says what that would need here.
- **Laravel: the header is checked in the web server's configuration.** A Laravel page gets a signed token from `/broadcasting/auth` for its session and the hub checks the token. The harness's push connections carry only the `x-kumi-actor` header, so the board's channel is public, the hub lets subscribers in without a token, and the Caddyfile refuses a push connection without the header. The page's own script still asks for its token and the hub accepts it. The implementation's README has the details.
- **Rails: Turbo's script is large.** It does much more than live updates. The script's size is reported and not compared.
- **Hono, Express, axum: SSE or WebSockets.** Whichever the framework's own guide for server-pushed updates shows first; where it has both and prefers neither, or has none (Express), server-sent events, because the updates go one way. The README links the page.
- **Laravel for Rust: server-sent events, not its broadcasting.** The framework's guide for pushing to a page is broadcasting: events published to a Reverb WebSocket server beside the application (managed in production, `reverb:start` for development), delivered through the queue. The suite runs no other service, so the implementation uses the framework's event streams (`EventStream`) with a broadcast channel per board inside the process, and raises `SERVER_MAX_CONNECTIONS` from 8,192 to 16,384, as its deployment guide says to for thousands of long-lived connections. A Laravel specialist would say a real site runs Reverb; the README says what that adds.
- **Node and Bun on all cores.** See rule 2. A specialist may say nobody runs push servers in cluster mode without Redis; that is why the default start is the one compared. Express has an all-cores start, with the relay Node's cluster documentation makes possible; Hono on Bun has none, because nothing in Bun's or Hono's documentation carries a message from one process to the others.
- **Every watcher another user.** Real boards are watched by different people, so that is what is measured. It costs a framework that renders per user one render per watcher, and costs the others nothing. Kumi used to be such a framework for every live page; it now renders a page once for all its watchers when the page's script never reads who is calling, which is the case for this board, and still checks every watcher when their connection opens. Measuring with one user for all watchers would have described a board nobody has.
- **The first update on a connection.** Kumi sends the whole page (about 8.8 KB here) as the first update on each connection and what changed (some 50 bytes for a title) from then on. The times and the bytes per update are measured after the probe change, which is that first update for every watcher, so they show the steady state; a board whose every watcher has just connected pays the larger first update once. No other implementation's first update differs from its later ones.
- **Is dropping intermediate states cheating?** No. A page that shows the latest state has done its job, and a framework that coalesces does less work honestly. The sustained measure reports the share of changes that arrived and the bytes sent per write so that a reader sees who sends what.
- **Is counting bytes on the wire enough to say a page updated?** It proves the server delivered the change, not that the page's script applied it. Running five browsers with 10,000 tabs is not practical; the page must work in a browser by rule, and a reviewer can open it.
- **10,000 connections on one machine over loopback** says nothing about a real network (TLS, slow clients, proxies that buffer). It does show memory and CPU per connection and the cost of fan-out. It also means the client and the server share one machine's kernel: the reference server's row is how much of a figure that is.
- **Authentication by a header on the push connection.** Browsers cannot set headers on an `EventSource` or a WebSocket; a real app uses its session cookie there. The header keeps session handling out of the measurement, as in the invoice app, and every framework reads it at the same point: when the push connection is opened.
- **One layout for the columns is not required.** Kumi and Rails render one list and let a stylesheet make the columns (Kumi because its templates cannot filter a list, Rails because one element per task makes a single Turbo Stream action enough); the others render a list per column. The data on the page is the same.

## Where Kumi has no good answer

- **No WebSockets.** Kumi pushes over server-sent events only. A board that also needed messages from the page to the server on the same connection (typing indicators, cursors) could not be built on it; this app does not ask for that, and that is a limit of this app as a test, not a point for Kumi.
- **The first update on a connection is the whole page**, and so is an update to a watcher that fell behind. Only later updates are what changed. See above.
- **A page that reads the caller is still rendered once per watcher.** One render serves everyone only when the page's script never reads who is calling. A board that showed "your tasks" first would be rendered per watcher again, on up to four threads, and would also keep one rendered page per watcher in memory for its patches.
- **A large audience under sustained writes is a round behind.** A page with more than 32 watchers is pushed in rounds by one thread and its helpers, and a write that lands while a round is under way waits for that round and the next. A page with fewer is pushed by the connection that changed it and has no such wait; that is the case in the sustained measure, with ten watchers a board.
- **A push is tested by what it wakes, not by what arrives.** An example states which open pages a change must push and which it must leave alone (`pushes`), and the generated test checks that against the database's own change tracking. It does not open a stream and read the update, as tests 10 and 11 of the other implementations do; the harness does that from outside.
- **One process.** Kumi has no multi-process mode, so its default start is also its all-cores start; it uses the threads it is given.
- **Its limit of open live pages** was 10,000 by default, exactly the largest N here, when this app was first measured. The default is 100,000 now, set from what an open stream costs and not from this benchmark.
