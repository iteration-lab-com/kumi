# The jobs app in axum

The app of [../SPEC.md](../SPEC.md) as a Rust team would ship it today: axum on tokio, sqlx on SQLite, apalis for the background work, lettre for mail, serde.

```
Cargo.toml, Cargo.lock
src/main.rs        reads PORT, DB, SMTP_HOST and SMTP_PORT; serves and runs the workers until SIGTERM
src/lib.rs         the router
src/db.rs          the two pools, the SQLite settings, the wake-up of the workers on an insert
src/auth.rs        the caller, from the x-kumi-actor header
src/error.rs       the error type and the extractors that answer in its shape
src/accounts.rs    POST /signups, its rules and the edit marker
src/reports.rs     POST /accounts/:id/reports and GET /reports/:id
src/jobs.rs        the three jobs, their workers, the schedule, queueing, the mail
tests/api.rs       the fourteen tests of the SPEC
```

## The job system: apalis

axum has no job system and says so little about background work that the ecosystem's guides decide. They point to **apalis**, the job crate with storage backends for SQLite, PostgreSQL and Redis; the SPEC names it. Here: apalis 1.3 with **apalis-sqlite 1.2** for the two queues and **apalis-cron 1.2** for the schedule, inside the server's process, which is how apalis's own axum example runs its worker (the worker and `axum::serve` as two futures of one program).

The setup follows the READMEs of apalis and apalis-sqlite:

- **A worker per kind of job** (`WorkerBuilder::new(..).backend(SqliteStorage::<Job>::new(&pool)).data(..).build(handler)`), all under one `Monitor`, with handlers that are plain async functions taking the job and `Data<..>`.
- **Worker names that carry the number of the restart, and a monitor that restarts** (`Monitor::new().should_restart(|worker, _| worker.restarts() < 5)` with `WorkerBuilder::new(format!("report-worker-run-{restarts}"))`, both from the monitor's documentation). This matters after a crash: apalis-sqlite does not let a worker register under a name that was seen in the last 30 s. A process that is started again right after it was killed finds its old names taken; with a fixed name its workers fail to register and the monitor leaves them stopped, while the server goes on answering requests and queueing jobs nobody runs. With these two settings the worker is started again and registers under its next name.
- **The storage's tables in the app's database.** `SqliteStorage::migrations()` creates `Jobs` and `Workers` (and sqlx's `_sqlx_migrations`) in the file `DB` names.
- **Event-driven workers**, the README's "Event-Driven Worker (Hooked)": SQLite's update hook wakes a worker when a job is inserted, with an interval of 500 ms behind it (`Strategy::new().stream(..).interval(Duration::from_millis(500))`, the README's values). A worker without a strategy does not poll at all: apalis workers "do nothing until polled or woken", and the only thing that then wakes one is its heartbeat, every 30 s. The README's helper for the hook, `SqliteStorage::connect_with_callback(url)`, takes only a URL, which cannot carry `synchronous=NORMAL`; so `src/db.rs` opens the pool with the SPEC's settings and sets the same hook itself (a dozen lines).
- **Queueing inside the request's transaction** with `apalis_sqlite::queries::push_tasks(&mut conn, queue, &tasks)`, the function the README's hooked example pushes with. The handlers call it on the connection of their own transaction, so the row and its job are committed together.
- **The schedule** is `CronScheduler::new(Schedule::from_str("*/5 * * * * *"))` as a worker's backend, apalis-cron's first example.
- **Everything else is the default**: up to 10 jobs per fetch (`batch_size`), run one after the other (no `concurrency` layer), a heartbeat every 30 s, a worker counted as dead after 2 missed heartbeats, 25 attempts for a job that fails.

What the documentation promises, and `bench.json` repeats under `promises`:

- **At least once.** "Durable execution — jobs are written to disk before processing begins, so a crash mid-flight won't silently drop work" and "Heartbeat & orphan recovery — workers emit periodic heartbeats; jobs held by a dead worker are automatically re-enqueued". A job's own transaction and the storage's mark that it is done are two commits, so a job whose worker dies between them runs again.
- **Recovery after a kill**: another worker's heartbeat re-enqueues the jobs a dead worker held once that worker has been silent for 60 s (2 missed heartbeats of 30 s), and heartbeats come every 30 s. `recovery_seconds` is 90.
- **The schedule keeps nothing**: the plain `CronScheduler` yields a tick when its time comes while the process runs. apalis-cron's README names piping the ticks into a storage as the way to "prevent task skipping in the case of a restart"; that is not its default and is not done here.

**The common alternatives**: a `tokio::spawn` per job with nothing stored (lost at a restart), a hand-written jobs table, `sqlxmq` or `graphile_worker` (PostgreSQL only), `fang` (PostgreSQL, MySQL and SQLite through diesel), and Redis-backed queues, which this suite does not run.

## Versions

Rust 1.98.1 (the toolchain pinned for this repository). Direct dependencies, exact versions in `Cargo.lock`: axum 0.8.9, tokio 1.54.1, sqlx 0.9.1 (with its bundled SQLite, libsqlite3-sys 0.40.0: the same SQLite as Kumi's runtime), apalis 1.3.0, apalis-sqlite 1.2.0, apalis-cron 1.2.0, cron 0.17, lettre 0.11.25, futures 0.3, serde 1. For the tests: tower 0.5, http-body-util 0.1, tempfile 3.

## Choices, one line each

- **sqlx for the app's own queries**, where the invoice app uses rusqlite. apalis-sqlite is built on sqlx and takes a sqlx pool; a job can only join a request's transaction if the request's transaction is a sqlx one. The SPEC allows either and asks for the reason.
- **Two pools, many connections and one writer.** The app's writes go through a pool of one connection in transactions that begin with `BEGIN IMMEDIATE`, so they queue in the application. apalis-sqlite's own writes (fetching, locking, acknowledging jobs) go through the other pool, as the library opens its transactions itself.
- **SQLite settings** on every connection: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`. apalis-sqlite's `setup()` would also switch `synchronous` off and enlarge the cache on the connection it runs on; the app runs the migrations alone, so the settings are the SPEC's and no other.
- **Jobs are serde structs** (`WelcomeJob`, `ReportJob`), stored as JSON, one queue per type (the type's name, apalis-sqlite's default).
- **The report job** is one transaction of three statements; **the sweep** one of two; **the welcome job** reads the account, sends, then sets `welcomed`.
- **lettre** for the mail, the most used mail crate for Rust: `AsyncSmtpTransport::builder_dangerous(host).port(port)`, which is its way to say "no TLS", with its defaults otherwise (it keeps a small pool of connections). `raw_header` adds `X-Account`.
- **Validation by hand** in the handler, and `AppJson`/`AppPath` so that a rejected body or path is answered as `422 {"error":"invalid",…}`.
- **The system allocator** and the release profile of the invoice app (fat LTO, one codegen unit).
- **Graceful shutdown on SIGTERM** for the server and, through `Monitor::run_with_signal`, for the workers.

## What a specialist might do differently, and why it was not done

- **A `concurrency` layer and `parallelize(tokio::spawn)`** on the workers, as apalis's README shows for a busy queue. Without them a worker runs its jobs one after the other, which is the default; the number of jobs per second in the results is bounded by it.
- **`poll_with_interval` alone**, without the update hook. Simpler, and every job then waits for the next tick.
- **`SqliteStorageFactory`**, apalis-sqlite's shared storage for several job types, which has the update hook built in. It opens its pool from a URL too, and its jobs would be pushed through the storage, outside the request's transaction.
- **`RetryPolicy`** as a layer. Not needed for retries here: apalis-sqlite fetches a failed job again until its 25 attempts are used up.
- **apalis-cron piped into the storage** (`pipe_to`), so that a tick missed during a restart is not skipped. See above.
- **rusqlite for the app's queries and sqlx only for the queue.** Then a request's row and its job could not share a transaction.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `cargo build --release --locked` |
| `run.sh` | `target/release/compare-axum` (reads `PORT`, `DB`, `SMTP_HOST`, `SMTP_PORT`) |
| `test.sh` | `cargo test --locked` |
| `check.sh` | `cargo check --locked` |
| `seed.sh` | creates the database from `../schema.sql` and the seed, then the queue's tables with `target/release/compare-axum migrate` |

There is no `run-all-cores.sh`: tokio already uses every core it is given.

`bench.json` lists the tables that are not the app's under `own_tables`: `Jobs`, `Workers`, `_sqlx_migrations`.

## Tests

`tests/api.rs` drives the router in-process with `tower::ServiceExt::oneshot`, each test on a database file in a temporary folder with `../schema.sql`, the queue's tables and its own rows. No worker runs in the tests:

- a queued job is a row in `Jobs`, so "queues exactly one job without running it" reads the table and the job's JSON (tests 2, 3, 4, 6, 7);
- a job is run by calling the function its worker calls (tests 5, 8, 9, 10, 12, 13). Test 5 gives it lettre's `AsyncStubTransport` and reads the envelope, the headers and the text of the message it kept;
- test 10 adds a trigger that makes the statement after the report's update fail and checks that the report is still queued with `runs = 0`; the worker would mark the job as failed and fetch it again;
- test 14 adds a trigger that makes the insert into `Jobs` fail, which is the last statement of both requests, and checks that neither the account, nor the report, nor a job remains.
