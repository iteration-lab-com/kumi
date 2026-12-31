# The live board in Laravel for Rust

The board of [../SPEC.md](../SPEC.md) in [Laravel for Rust](https://laravel.com/rust) ("Laravel Rust"; the crate [`laravel-rust`](https://crates.io/crates/laravel-rust), MIT), Laravel's own framework for Rust. What the framework is, its versions, the Rust toolchain the scripts fetch, the release profile and the single writer are in [the invoice app's README](../../invoices/laravel-rust/README.md); this file says what differs.

```
Cargo.toml, Cargo.lock, build.rs
src/main.rs                    runs the application; the allocator, as in the skeleton
src/app.rs                     migrations, the hub as a service, the routes, the errors
src/hub.rs                     who watches which board: a broadcast channel per board
src/config/                    the connections (`writer` with a pool of one), which one writes
src/routes/boards.rs           the routes
src/http/guards.rs             the caller, from the x-kumi-actor header
src/http/errors.rs             the `error` code this API's JSON errors carry
src/http/handlers/boards.rs    the board as a page or as JSON, and the event stream
src/http/handlers/tasks.rs     the change, its rules and the edit marker, the push
resources/views/               layouts/app.html, boards/show.html with the page's script
database/migrations/, seeders/ the tables and the rows for the tests
tests/boards.rs                the twelve tests of the SPEC
```

## How a change reaches the open pages

**Server-sent events**, with the framework's `EventStream` response: the responses guide, "Event streams" ("When you want to push updates to a page as things happen on the server … return an `EventStream`").

The framework's first answer to "push to an open page" is **broadcasting**: an event is published to a Reverb server, which holds the WebSocket connections, and the page subscribes with Laravel Echo. Reverb is a server beside the application (managed, in production; `reverb:start` behind a cargo feature "for local development"), and broadcasts go through the queue, so a worker runs too. The suite runs no service besides the app, so this implementation uses the documented way that needs none. A production setup by the book would add the Reverb server and a queue worker, and the page would load Echo.

- **The hub** (`src/hub.rs`) is a service of the application's container (`app.instance(Hub::default())`, taken by handlers as `Inject<Hub>`): one `tokio::sync::broadcast` channel per board that has watchers. The framework has no channel of its own for this inside one process; its event-stream guide shows a loop that asks the database again every second, or a Redis subscription. Asking the database once a second per watcher would be 10,000 queries a second for the largest audience, and Redis is another service.
- **The stream** (`GET /boards/:id/events`) subscribes, checks that the board exists, and then sends every change of that board as an `update` event (the framework's default event name) whose data is the changed task as JSON (the event the harness checks is 64 bytes on the wire). A watcher that falls more than 64 changes behind is sent a `reload` event instead.
- **The change** is published after its transaction has committed, as the same JSON the request is answered with, serialized once. The response does not wait for the watchers.
- **The page's script** (in the view, 950 bytes, no library) opens an `EventSource`, as the guide shows for a page without the framework's React or Vue hook. On `update` it sets the task's title and moves its element to the list of its status, keeping the order by id; on `open` and on `reload` it fetches the board as JSON and applies every task, so that a page that connects late or reconnects catches up.
- **Every 15 seconds** the framework sends a comment line to an idle stream, its default.
- **One process on all cores**, so every watcher is in the process that handles the write and there is no `run-all-cores.sh`.

## The connection limit

`run.sh` sets `SERVER_MAX_CONNECTIONS=16384`. The framework accepts 8,192 connections at once by default, open event streams included, and the SPEC lets a limit be raised that the framework's own deployment documentation tells you to raise for many open connections. Its deployment guide, "Limiting connections": "The default works well for most applications … Lower the limit on memory-constrained servers, such as a 512 MB container, or raise it if your application holds thousands of long-lived connections open at once." With the default it would not hold the 10,000 watchers of the largest audience. 16,384 is twice the default; the guide gives no number to raise it to.

## Choices, one line each

- **Routes outside the `web` and `api` groups** and **a request guard for the caller**, as in the invoice app. The event stream's request passes the same guard, so a signed-out caller is refused with `401` before anything is subscribed.
- **Reads on the default connection** (two statements: the board, then its tasks joined with their assignee), **the write on `writer`**, a connection with a pool of one (three statements in one transaction: find the task, update it, `UPDATE boards … RETURNING version`).
- **Validation with the framework's rules**: `status` and `title` are `Sometimes<String>` fields, the type its validation guide gives for a field a request may leave out, each with `required` (which then means "not empty, if sent") and `one_of` or `max_length`. So a blank title next to a good status is refused. That neither field was sent is checked in the handler (`invalid!`). The edit marker is the title's largest length.
- **The page's three columns** are three lists, filled in the handler from the one query.
- **`SERVER_MAX_CONNECTIONS`** aside, `run.sh` sets what the invoice app's does.

## Tests

`tests/boards.rs`: the twelve tests of the SPEC on the framework's test client, each on an in-memory database of its own. **Tests 10, 11 and 12 observe a push with a subscriber to the hub** (`laravel::resolve::<Hub>()` in the test, then `subscribe`), which is what an open event stream holds; the SPEC names "an in-process subscriber to the app's event channel" as one of the ways. The framework's test client reads a response to its end and has no call for reading an open stream, so no test reads the stream's bytes; that a signed-out caller and a missing board are refused on the stream's address is tested, and the harness reads real streams before it measures.
