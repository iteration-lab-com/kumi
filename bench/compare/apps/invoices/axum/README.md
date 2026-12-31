# The comparison app in axum

The app of [../SPEC.md](../SPEC.md) as a Rust team would ship it today: axum on tokio, SQLite through rusqlite and a connection pool, compiled templates, serde.

```
Cargo.toml, Cargo.lock
src/main.rs        reads PORT and DB, serves until SIGTERM
src/lib.rs         the router
src/db.rs          the two pools and the SQLite settings
src/auth.rs        the caller, from the x-kumi-actor header
src/error.rs       the error type and the extractors that answer in its shape
src/invoices.rs    the three invoice handlers, their types and the money filter
templates/         base.html, invoice.html
tests/api.rs       the eleven tests of the SPEC
```

## Versions

Rust 1.98.1 (the toolchain pinned for this repository). Direct dependencies, exact versions in `Cargo.lock`: axum 0.8.9, tokio 1.54.1, rusqlite 0.43.0 (bundled SQLite), deadpool-sqlite 0.15.0, askama 0.16.1, serde 1.0.229. For the tests: tower 0.5, http-body-util 0.1, serde_json 1, tempfile 3.

## Choices, one line each

- **axum 0.8 and tokio's multi-threaded runtime** with its default of one worker per hardware thread: the most used Rust web stack, in its default production shape.
- **rusqlite** rather than sqlx: it is the most used SQLite library for Rust and the faster of the two for SQLite, and it is the library Kumi's runtime uses, in the same version with the same bundled SQLite, so the database engine is identical on both sides.
- **deadpool-sqlite** as the pool: the async pool made for rusqlite; each query closure runs on tokio's blocking threads (`interact`), which is how blocking database work is kept off the async workers.
- **Two pools, many readers and one writer.** SQLite allows one writer at a time. A pool of one for writes queues them in the application instead of letting connections collide on the file lock and wait on the busy timeout. This is the usual production advice for SQLite and it is an advantage this implementation takes that the Kumi runtime does not.
- **The reader pool keeps the library's default size** (four per hardware thread).
- **SQLite settings**, set on every new connection: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`. The same four as Kumi's runtime, nothing else.
- **`prepare_cached` for every statement**, so statements are compiled once per connection.
- **Reads are two plain statements, not a transaction.** The SPEC asks for two queries. (Kumi wraps every call in a transaction; here that would cost two more statements per request.)
- **`BEGIN IMMEDIATE` for the write**, three statements: find the invoice, insert, `UPDATE … RETURNING total`.
- **askama** for the page: templates compiled into the binary with template inheritance, the most used compiled template engine for Rust.
- **serde derive** for JSON in and out; `axum::Json`, `Query` and `Path` wrapped (`#[derive(FromRequest)]`, as axum's documentation shows) so that a rejected body or query is answered as `422 {"error":"invalid",…}`.
- **Validation by hand** in the handler: three range checks do not need a validation crate.
- **The system allocator.** Some teams link jemalloc or mimalloc; the default is what most ship.
- **Graceful shutdown on SIGTERM**, as a deployed server needs.

## Build profiles

```toml
[profile.release]
codegen-units = 1
lto = "fat"
strip = true
```

The usual settings for the fastest and smallest binary. They make the cold build several times longer than cargo's default release profile, so the harness also times a cold build with the default profile (`build_variants` in `bench.json`) and reports both. The server that is measured is the LTO build.

The dev profile, used by `check.sh` and `test.sh`, is cargo's default. `Cargo.toml` turns off the test harnesses that have no tests in them (the library's unit tests, the binary's, the doc tests), so `cargo test` builds and links one test binary instead of four.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `cargo build --release --locked` |
| `run.sh` | `target/release/compare-axum` (reads `PORT` and `DB`) |
| `test.sh` | `cargo test --locked` |
| `check.sh` | `cargo check --locked` |

## Tests

`tests/api.rs` drives the router in-process with `tower::ServiceExt::oneshot`, the way axum's documentation tests handlers. Each test creates a database file in a temporary folder from `../schema.sql` and its own rows. All eleven tests of the SPEC are there; test 11 adds a trigger that makes the update of the total fail and checks that the inserted line is gone.
