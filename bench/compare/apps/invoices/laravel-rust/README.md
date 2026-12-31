# The comparison app in Laravel for Rust

The app of [../SPEC.md](../SPEC.md) in [Laravel for Rust](https://laravel.com/rust) ("Laravel Rust"; the crate [`laravel-rust`](https://crates.io/crates/laravel-rust), repository [laravel/rust-framework](https://github.com/laravel/rust-framework), MIT): Laravel's own framework for Rust, first published on 2026-11-29 and in beta. It is built on axum, tokio, SQLx and MiniJinja and brings its own router, validation, database layer, views, test client and command line. The app is laid out as the framework's application skeleton ([laravel/rust](https://github.com/laravel/rust)) lays one out, written from its guides.

```
Cargo.toml, Cargo.lock, build.rs
src/main.rs                      runs the application; the allocator, as in the skeleton
src/app.rs                       what the application is made of: migrations, routes, errors, the view filter
src/config/database.rs           the connections: the default one, and `writer` with a pool of one
src/config/writes.rs             which connection write transactions use (DB_WRITE_CONNECTION)
src/routes/invoices.rs           the five routes
src/http/guards.rs               the caller, from the x-kumi-actor header (a request guard)
src/http/errors.rs               the `error` code this API's JSON errors carry
src/http/views.rs                the money filter
src/http/handlers/invoices.rs    GET /invoices and GET /invoices/:id (JSON or the page)
src/http/handlers/lines.rs       POST /invoices/:id/lines, its rules and the edit marker
src/testing.rs                   the application the tests get
resources/views/                 layouts/app.html, invoices/show.html
database/migrations/             the tables, for development and the tests
database/seeders/mod.rs          the rows the tests start from
tests/invoices.rs                the eleven tests of the SPEC
env.sh, prepare.sh               the Rust toolchain the framework needs (below)
```

## Versions

Laravel for Rust 0.2.0, the current release (published 2026-12-04; 0.1.6 was the day before, and the upgrade guide between them lists one moved macro and nothing about speed). Underneath, as the framework pins them: axum 0.8.9, tokio 1.54.1, hyper 1.13.0, SQLx 0.9.1 with its bundled SQLite (libsqlite3-sys 0.40.0), MiniJinja 2.24.0. Next to it: mimalloc 0.1.52, serde 1.0.229, serde_json 1.0.154. 403 crates in `Cargo.lock`.

**Rust 1.99.1.** The framework needs Rust 1.99 or later and this repository is on 1.98, so the scripts put a toolchain of their own first on the path: `prepare.sh` downloads `rust-1.99.1-x86_64-unknown-linux-gnu.tar.xz` from `static.rust-lang.org`, checks its SHA-256 (`231fcae4…6cfe7`, in the script), and installs `rustc`, `cargo` and the standard library into `~/.cache/kumi-bench-tools/rust-1.99.1` (`KUMI_BENCH_TOOLS` moves the folder). Nothing is installed system-wide, and `rustup` is not involved. 1.99.1 is the oldest release the framework accepts and so the closest to what the other Rust implementations here are built with; its guide says "latest stable".

## How it was set up

The framework's own start is `laravel new <name>` (choose Rust), which copies the skeleton: PostgreSQL, Redis and SQS features, a `User` model with sessions and a login guard, Inertia with React, TypeScript, Tailwind and Vite, and a Node toolchain to build them. This app has one HTML page and no script, so it was written by hand in the skeleton's layout instead, and what the skeleton has that this app does not use was left out, each by the means the framework documents:

- **Cargo features**: `default-features = false, features = ["minijinja", "database-sqlite"]`. Left out: `inertia` (and with it React, Vite and Node), `database-postgres`, `redis`, `sqs`. The database guide says to swap `database-postgres` for `database-sqlite`; views without Inertia are the views guide.
- **No `users` table, sessions, cache or queue tables**: the SPEC's schema has none, and nothing here signs in through a session.
- **Kept from the skeleton**: the directory layout, `src/main.rs` with **mimalloc as the global allocator**, `build.rs`, the `[profile.dev]` settings.
- **Not kept: the skeleton's `.cargo/config.toml`**, which moves cargo's build output to a folder shared by every Laravel application of the user. Here it stays in `target/`, so that a cold build is cold.

## Build profile

```
cargo build --release
```

with **cargo's default release profile**: optimisation level 3, no link-time optimisation, 16 codegen units, symbols kept. That is what the deployment guide says and what the skeleton's `Cargo.toml` leaves: it sets no `[profile.release]`. The axum implementation next to this one is built with fat LTO, one codegen unit and `strip`, "the usual choice for the fastest binary"; a team that ships this framework from its documentation does not have those, so this one does not either. The binary is 40.7 MB as built and would be 29.5 MB stripped.

## Choices, one line each

- **The routes are registered with `routing.routes(...)`**, the group the routing guide gives for callers that are programs: no session, no encrypted cookies, no CSRF check and no `/api` prefix. The `api` group would put every address under `/api`; the `web` group would start a session for a caller that is a header.
- **The caller is a request guard** (`RequestGuard`, the framework's way to authenticate without a session): it reads `x-kumi-actor` and returns an `Actor` with the id, and `Authenticate::via::<ActorHeader>()` protects the three invoice routes. No user row is read, as in the other implementations. An application without a login page answers a guest with `401`.
- **Raw SQL through `db::query!`**, mapped to structs with `db::FromRow`: the SPEC fixes the queries (a join with the customer, `quantity * unit_price` in SQL), and the database guide gives `db::query!` for "a query clearest in SQL itself". The framework's models and query builder would express the same joins; they are not used here.
- **Reads are two plain statements on the default connection**, whose pool keeps the framework's default size of 10.
- **The write runs on a second connection with a pool of one.** The framework begins a transaction with a plain `BEGIN`. On SQLite that makes a transaction which reads first and writes after it a reader that must become the writer, and SQLite refuses that as soon as another connection has written in between. The framework's own answer is in its error message ("Retry the transaction, such as with `transaction_with_attempts`") and in its guide. Tried here on the default pool, with 16 connections sending 25 requests each: **375 of the 400 were answered `500`** ("the SQLite database is locked by another connection's write"). So `src/config/database.rs` defines a connection `writer` to the same file with `max_connections(1)`, and `DB_WRITE_CONNECTION=writer` (set in `run.sh`) sends the write transaction there: writes queue in the application and never meet on the file's lock. The same check then answered 400 of 400 with every total right. This is the single-writer arrangement the axum implementation has (its two pools), built from what the framework documents: named connections and their pool size.
- **The transaction** is three statements, as in the axum implementation: find the invoice, insert the line (`RETURNING id`), `UPDATE … RETURNING total`. `connection.transaction` commits when the closure returns `Ok` and rolls back on an error.
- **SQLite settings**, through the framework's database URL: `journal_mode=wal`, `synchronous=normal`, `busy_timeout=5000`. SQLx's SQLite driver sets `foreign_keys=ON` on every connection by default and keeps a cache of 100 prepared statements per connection. Nothing else is set.
- **Validation with the framework's rules**: `#[laravel::input]` with `#[validate(required, max_length(200))]` and `min_value`/`max_value`, taken as `Valid<NewLine>`. The framework's default middleware trims every string before the rules see it, which is the trimmed description the SPEC stores. The edit marker is the upper limit of `unit_price` in that attribute.
- **`limit` is read as text and checked in the handler.** A `#[laravel::query]` field with a fallback drops a value it cannot read and uses the fallback ("filters that ignore bad values"), and a required one answers `400`; the SPEC wants `422`, which the handler answers with the framework's `invalid!`.
- **Errors**: the framework answers JSON callers with `{"message": …}`. The SPEC's clients read an `error` code, so `src/http/errors.rs` adds one to every JSON error (`with_errors` and `respond`, the documented hook) and keeps the validation errors under `errors`. A page request that fails gets the framework's HTML error page.
- **One handler for both forms of `GET /invoices/:id`**: `request.wants_json()` chooses between `Json` and the view, as the requests guide shows.
- **MiniJinja views** in `resources/views`, with a layout and a custom `money` filter registered in `with_views`. The framework reads views from disk at run time (compiled at first use, kept until the server stops), so the folder is part of what is deployed.
- **All cores by default** (tokio's runtime, one worker per hardware thread), so there is no `run-all-cores.sh`.

## What `run.sh` sets

The production environment of the deployment guide, as variables, then the binary with no arguments:

| Variable | Value | Why |
|---|---|---|
| `APP_ENV`, `APP_DEBUG` | `production`, `false` | the guide's production settings |
| `APP_KEY` | a key of thirty-two zeros | the guide's minimum; nothing in this app sets a cookie for it to encrypt |
| `APP_URL` | `http://127.0.0.1:$PORT` | in production the framework answers only requests for this host (`400` otherwise) |
| `SERVER_HOST`, `SERVER_PORT` | `127.0.0.1`, `$PORT` | where it listens |
| `DB_CONNECTION`, `DATABASE_URL` | `sqlite`, `sqlite://$DB?journal_mode=wal&synchronous=normal&busy_timeout=5000` | the database and its settings |
| `DB_WRITE_CONNECTION` | `writer` | the single writer, above |

The server logs to standard error at level `info` (the default), which is one line at start and nothing per request.

## The scripts the harness calls

| Script | Command |
|---|---|
| `prepare.sh` (not timed) | the toolchain above if it is missing, then `cargo fetch --locked` |
| `build.sh` | `cargo build --release --locked` |
| `run.sh` | the variables above, then `target/release/compare-laravel-rust` |
| `test.sh` | `cargo test --locked` |
| `check.sh` | `cargo check --locked` |

These are the commands of the framework's guides (`cargo build --release` to deploy, `cargo test` for the tests). Its `laravel` command line, which creates applications and runs their console commands, is not needed for any of them and is not installed.

## Tests

`tests/invoices.rs` uses the framework's test client: `#[laravel::test]` gives each test an application of its own, and `app.get(...)` sends a request through the whole stack without a port. Each test runs on **an in-memory SQLite database of its own**, built from the migration and seeded with `seeders::two_users` (`sqlite::memory:` in `src/testing.rs`; the framework's other way, numbered copies of a database file with every test in a transaction, is what its skeleton does for PostgreSQL). All eleven tests of the SPEC are there. Test 11 creates a trigger that makes the update of the total fail and checks that the inserted line is gone and the total unchanged.

`Cargo.toml` turns off the test harnesses that have no tests in them (the library's unit tests, the binary's, the doc tests), as the axum implementation does, so `cargo test` builds and links one test binary.

## What the framework has that this app does not show

Models with relationships and factories, the query builder, sessions and login, queues, mail, broadcasting, the scheduler, Inertia pages. The other apps of the suite use some of them.
