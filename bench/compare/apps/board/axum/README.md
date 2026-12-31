# The live board in axum

The app of [../SPEC.md](../SPEC.md) as a Rust team would ship it today: axum on tokio, server-sent events from a broadcast channel, SQLite through rusqlite and a connection pool, compiled templates, serde.

```
Cargo.toml, Cargo.lock
src/main.rs        reads PORT and DB, serves until SIGTERM
src/lib.rs         the router and the state every handler gets (the pools, the hub)
src/hub.rs         one tokio broadcast channel per watched board
src/board.rs       the page and the JSON, the event stream, the change of a task
src/db.rs          the two pools and the SQLite settings
src/auth.rs        the caller, from the x-kumi-actor header
src/error.rs       the error type and the extractors that answer in its shape
templates/         base.html, board.html (the page with its script)
tests/api.rs       the twelve tests of the SPEC
```

`db.rs`, `auth.rs`, `error.rs` and `main.rs` are the files of [the invoice app](../../invoices/axum/README.md), unchanged; its README gives the reasons for the pools, the SQLite settings, the build profile and the rest.

## Versions

Rust 1.98.1 (the toolchain pinned for this repository). Direct dependencies, exact versions in `Cargo.lock`: axum 0.8.9, tokio 1.54.1, tokio-stream 0.1.19, rusqlite 0.43.0 (bundled SQLite), deadpool-sqlite 0.15.0, askama 0.16.1, serde 1.0.229, serde_json 1. For the tests: tower 0.5, http-body-util 0.1, tempfile 3.

## How updates are pushed, and why this way

- **Server-sent events, with `axum::response::sse`.** axum's documentation has a module for exactly this ([`axum::response::sse`](https://docs.rs/axum/0.8/axum/response/sse/index.html), with the `Sse` responder and `KeepAlive`), and its repository an example for it (`examples/sse`) next to the WebSocket ones. Neither is called the preferred one. The updates of a board go one way, from the server to the page, so the SPEC's rule picks server-sent events: no upgrade, no framing of our own, and the browser's `EventSource` reconnects by itself.
- **One `tokio::sync::broadcast` channel per watched board** (`src/hub.rs`), the fan-out primitive tokio documents for "many receivers see every value" and the one axum's own chat example uses. A change is sent once; every open stream of that board is a task holding a receiver. The stream is `tokio_stream::wrappers::BroadcastStream` mapped to `Event`s, which is how the module's documentation builds a stream.
- **The update is the changed task as JSON**, the same bytes as the answer to the `POST`, serialized once (`{"id":7,"status":"doing","title":"…","version":12}`).
- **A watcher that falls behind is told to load the board again.** The channel holds 64 changes per board. A receiver further behind than that gets tokio's `Lagged` error, which becomes a `reload` event; the page then fetches the board as JSON. So a slow client ends up with the latest state without the server keeping an unbounded queue for it.
- **`KeepAlive::default()`**: a comment line every 15 seconds on a silent stream, so that proxies keep it open. axum's default, used as its documentation shows.
- **The stream is subscribed before the board is looked up**, so a change committed after the `200` cannot be missed.
- **The page** (`templates/board.html`) is rendered by askama with the three columns, and carries its script inline (about 0.9 KB): it opens an `EventSource` on `/boards/:id/events`, moves the changed task's `<li>` into the column of its new status (kept in order of id) and replaces its title. Each time the stream opens, also after a reconnect, it fetches the board as JSON once and applies every task, because the page was rendered before the stream existed.
- **No limit is raised.** tokio and hyper have no limit on open connections of their own; the process's open-file limit is the only one, and the harness raises that for every implementation.

## The write

`BEGIN IMMEDIATE` on the one writing connection, three statements: find the task by `id` and `board_id`, update it, `UPDATE boards SET version = version + 1 … RETURNING version`. The change is published to the hub after the commit, from the handler, and the response does not wait for the watchers: `broadcast::Sender::send` only stores the value and wakes the receivers.

## What a specialist might do differently

- **WebSockets**, if the page also had to send (cursors, typing). Not needed here.
- **`tokio::sync::watch` per board with a full snapshot**, so that a slow reader always gets the latest board instead of every change. It sends far more bytes per change; the broadcast channel with the `reload` fallback gives the same guarantee for less.
- **A larger or smaller channel.** 64 is a guess at "more changes than a healthy client is ever behind"; the examples use 16 to 100.
- **Rendering the task's HTML on the server** instead of JSON plus a script. Both are common; JSON is the smaller update.
- **`Event::json_data`** on the receiving side. It would serialize once per watcher; the change is serialized once for all instead.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `cargo build --release --locked` |
| `run.sh` | `target/release/compare-axum` (reads `PORT` and `DB`) |
| `test.sh` | `cargo test --locked` |
| `check.sh` | `cargo check --locked` |

There is no `run-all-cores.sh`: tokio's runtime uses every core it is given in the default start.

## Tests

`tests/api.rs` drives the router in-process with `tower::ServiceExt::oneshot`, the way axum's documentation tests handlers. Each test creates a database file in a temporary folder from `../schema.sql` and its own rows. All twelve tests of the SPEC are there. Tests 10 to 12 open the event stream through the router like any request and read the response body frame by frame: test 10 reads the event of a change, test 11 sees that a watcher of another board gets nothing within 200 ms, and test 12 adds a trigger that makes the update of the version fail and checks that the task is unchanged and nothing was sent.
