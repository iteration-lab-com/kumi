# Working in this project

The invoice app of [SPEC.md](SPEC.md), written with axum on tokio, SQLite through rusqlite and deadpool-sqlite, askama templates.

## Commands

| Command | What it does |
|---|---|
| `./build.sh` | the production build (`cargo build --release --locked`, with link-time optimisation: slow) |
| `./check.sh` | the fast check of an edit (`cargo check --locked`) |
| `./test.sh` | `cargo test --locked` |
| `./run.sh` | the built server on `127.0.0.1:$PORT` with the database file `$DB` |
| `./migrate.sh` | applies the migrations the database at `$DB` has not seen (uses the release build) |

One test: `cargo test --locked <part of its name>`.

## Layout

```
src/main.rs        reads PORT and DB, serves; `migrate` as its argument migrates and exits
src/lib.rs         the router
src/auth.rs        the caller, from the x-kumi-actor header
src/db.rs          the reader pool and the single writer, with the SQLite settings
src/error.rs       the error type and the extractors that answer in its shape
src/invoices.rs    the invoice handlers, their types and the money filter
src/migrate.rs     the list of migrations and the function that applies them once per database
templates/         base.html, invoice.html
migrations/        0001_init.sql is the schema the app started with
tests/api.rs       the tests; each builds a database with the migrations
```

## Adding an endpoint

1. Write the handler in `src/invoices.rs` (or a new module declared in `src/lib.rs`) and add its route in `src/lib.rs`.
2. Take input through `AppPath`, `AppQuery` and `AppJson`, and validate by hand, returning `AppError::Invalid`.
3. Add tests in `tests/api.rs` for the success and each refusal.
4. `./check.sh`, then `./test.sh`.

## Changing the schema

1. Add `migrations/NNNN_name.sql` with the next number: plain SQL that also carries existing rows over. It runs in one transaction; foreign keys are not enforced while it runs and are checked before it commits.
2. Add its line to `MIGRATIONS` in `src/migrate.rs`. Never edit a migration that has been applied; add a new one.
3. The tests build their database from the migrations, so `./test.sh` runs the new file. `./migrate.sh` applies it to a real database.

## Conventions

- The caller is the `Actor` extractor (from the header `x-kumi-actor: <user id>:<role>`). Every statement that touches a user's rows is scoped by owner; a row of another user is `AppError::NotFound`, never a 403.
- Errors are JSON `{"error": code, "message": text}` through `AppError`; an invalid input is `422 invalid`.
- Money is integer cents; totals are recomputed from the lines in SQL.
- Reads go through `db.read`, a write is one `BEGIN IMMEDIATE` transaction inside `db.write`.

## Done means

`./check.sh` and `./test.sh` pass, and what changed has tests.
