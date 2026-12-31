# Jobs and mail in Laravel for Rust

The app of [../SPEC.md](../SPEC.md) in [Laravel for Rust](https://laravel.com/rust) ("Laravel Rust"; the crate [`laravel-rust`](https://crates.io/crates/laravel-rust), MIT), Laravel's own framework for Rust: its queue with the `database` driver, its scheduler and its mail layer. What the framework is, its versions, the Rust toolchain the scripts fetch and the release profile are in [the invoice app's README](../../invoices/laravel-rust/README.md); this file says what differs.

```
Cargo.toml, Cargo.lock, build.rs
src/main.rs, src/lib.rs, src/app.rs   the application; the `smtp` mailer is registered in app.rs
src/config/                           the connections, which one writes, where the mail server is
src/routes/accounts.rs                the routes
src/http/handlers/signups.rs          POST /signups, its rules and the edit marker
src/http/handlers/reports.rs          POST /accounts/:id/reports and GET /reports/:id
src/http/guards.rs, errors.rs         the caller; the error codes, `taken` among them
src/jobs/send_welcome.rs              the welcome job
src/jobs/compute_report.rs            the report job
src/sweep.rs, src/console/mod.rs      the sweep, and the schedule that runs it every five seconds
src/mail/mod.rs                       the welcome mail
src/mail/smtp.rs                      an SMTP transport, written for this app (below)
database/migrations/                  the app's tables (for the tests) and the queue's tables
database/seeders/mod.rs               the rows the tests start from
tests/jobs.rs                         the fourteen tests of the SPEC
env-production.sh                     the production environment, for run.sh, run-all-cores.sh and seed.sh
```

## The job system

**The framework's own queue with its `database` driver**, the default of a new application (`QUEUE_CONNECTION=database`; the queue guide, "Configuration"): jobs are rows of a `jobs` table on the application's default database connection, which here is the app's SQLite file. A job is a struct that derives `Queueable` with a `#[job]` impl; a handler dispatches it; a worker is the same binary run as `queue:work`.

- **The tables** are the framework's: `jobs`, `failed_jobs`, `job_batches` and `job_batch_jobs` from its `queue::tables!()` migration, and `migrations`, its own history. `bench.json` lists them under `own_tables`. `seed.sh` creates the app's tables from `../schema.sql` with the seed's rows and then runs `migrate --force`: the first migration finds the app's tables there (`CREATE TABLE IF NOT EXISTS`) and the second adds the queue's.
- **Queueing is not in the request's transaction.** A job dispatched inside a database transaction "waits until the transaction commits" and is then pushed, and a rollback discards it (the queue guide, "Database transactions"). So a request that fails leaves neither the row nor the job, and a server that dies between the commit and the push leaves the row without its job. `promises.queueing.atomic` is `false`. In a small check here (the process tree killed with `SIGKILL` 0.4 s into 8 connections asking for reports), 566 answered requests all had their job and were all done half a second after the restart, and one request that had not been answered left a report without a job.
- **Defaults**: one `queue:work` process that runs one job at a time (`--concurrency=1`) and, when it finds no job, looks again after 3 seconds (`--sleep=3`). On an idle queue a job therefore waits up to 3 s before it starts; while there are jobs the worker takes one after the other without waiting. A job is tried once (`tries = 1`), its attempt may take 60 seconds, and a reservation lasts a minute.
- **What a kill does**, from the queue guide: "If a worker is killed abruptly or its server crashes, another worker reclaims its in-flight jobs roughly a minute later. The interrupted run counts as one attempt." With one try, the job that was running at the kill has used its attempt: when it is reclaimed it is recorded in `failed_jobs` and not run again until someone runs `queue:retry`. So both jobs are promised **at most once**, and `recovery_seconds` is 60. Jobs that were waiting are untouched and run after the restart. A team that wants the interrupted job run again gives the job `tries = 2` or more and makes it safe to run twice; that is not the default, so it is not done here.

## `run.sh`: four processes under one script

The deployment guide lists what runs on a server: the binary with no arguments (the server), `queue:work` "under your process manager, next to the server", and one cron entry that runs `schedule:run` every minute. The framework has no supervisor of its own for production, and the harness has neither systemd nor cron, so `run.sh` is the parent: it starts the server, `queue:work`, and the scheduler, and stops them all when it is stopped.

**The scheduler** is the framework's `schedule:work`, which "invoke[s] `schedule:run` at the start of every minute" and which its guide gives for running the scheduler without cron on a developer's machine: it is the one piece here that the documentation does not name for production, and it does what the cron line does. Before it, `run.sh` starts one `schedule:run` for the minute that has already begun: `schedule:work` waits for the next minute, and without that first run a server started at second 10 would not sweep for 50 seconds. That first run sweeps as soon as it starts and then every 5 seconds from there; from the next minute on the sweeps are at seconds 0, 5, 10 and so on. Each minute's sweeps are a process of their own, which ends with its minute. Measured here over two minute boundaries: 17 sweeps, the largest gap 5.08 s.

**Missed times.** "The scheduler does not backfill missed minutes after downtime" (the scheduling guide). The sweep that `run.sh`'s first `schedule:run` makes at every start is not a missed time made up, but the harness counts it as one, which is why `promises.schedule.missed` says `once`: one sweep at a start, however many passed.

`run-all-cores.sh` is the same with `queue:work --concurrency=4`, the value in the production example of the queue guide (a systemd unit). The server uses every core either way.

## Mail: the framework's layer, an SMTP transport of the app's own

The framework's mail layer has the transports `resend`, `ses`, `log` and `failover`, and its guide says: "Laravel does not bundle an SMTP transport out of the box, though applications and packages may add one by writing a custom transport." The SPEC sends mail to the harness's sink by SMTP, so this app adds one the way that guide shows ("Writing a transport"): `src/mail/smtp.rs` implements the framework's `Transport` trait, `src/app.rs` registers it as the mailer `smtp` (`with_config`, `with_services`), and `MAIL_MAILER=smtp` selects it.

**It is hand-written**: 97 lines over tokio's `TcpStream`, one connection per message, `EHLO`, `MAIL FROM`, `RCPT TO`, `DATA`, `QUIT`, plain text only, no TLS, no sign-in, no pooling. No other implementation of the suite had to write its SMTP client, and this one is not a library anyone else has tested; a real application would use a provider the framework has a transport for, or a package. Community SMTP packages for the framework may exist by now; none is named by its documentation, so none is used.

Everything else is the framework's: the welcome mail is a `Mailable` that builds a `Message` with its subject, its text and the `X-Account` header; the sender is `MAIL_FROM_ADDRESS`; the job sends with `mail::to(..).send(..)`, which the mail guide gives for a job that sends mail itself; and the tests use `mail::fake()`.

## One SQLite file, three processes that write

The server, the worker and the scheduler's processes all write to the file. The framework begins a transaction with a plain `BEGIN`, and SQLite refuses to let a transaction that has read write once another connection has written (the invoice app's README has the experiment). Within the server, request transactions run on a connection with a pool of one, as there. Across processes that does not help, so **every transaction here begins with a statement that writes**, which takes SQLite's write lock at once and then waits its turn (`busy_timeout=5000`):

- **Asking for a report** finds the account and inserts the report in one statement (`INSERT … SELECT … FROM accounts WHERE id = ? RETURNING id`), where the SPEC describes two.
- **The report job** counts its run first (`UPDATE reports SET runs = runs + 1 … RETURNING account_id`), then reads the orders (one query), then stores the result: three statements in one transaction.
- **The sign-up** inserts the account; **the sweep** is the SPEC's update and then its insert; **the welcome job** sends the mail and then sets `welcomed` in one statement.

The queue's own statements (push, claim, delete) are single statements. (The framework's default database is PostgreSQL, where a transaction that reads first is not refused this way and none of this would be needed; the suite is SQLite for every stack.) A small check here, 16 connections asking for 25 reports each while the worker ran: 400 answered, 400 done, each run once, nothing in `failed_jobs`.

## Choices, one line each

- **Routes outside the `web` and `api` groups**, **a request guard for the caller**, **raw SQL through `db::query!`**, **validation rules on input structs**, **the `error` code added to JSON errors**: as in the invoice app. The email is trimmed by the framework's middleware, lowered with `#[transform(lowercase)]`, and checked with `min_length`, a `regex` rule for "exactly one `@` with something on each side", and `max_length`, whose limit is the edit marker. A taken email is the database's unique index answering (`db::is_unique_violation`), turned into `409 taken`.
- **The server's clock** is `laravel::now()`, as milliseconds.
- **`CACHE_STORE`** is left at the framework's default (`memory`): nothing here needs a cache that processes share (`queue:restart` and the scheduler's locks would).

## Tests

`tests/jobs.rs`: the fourteen tests on the framework's test client, with `queue::fake()` to see what was queued without running it, `app.job(..)` to run one attempt of a job, and `mail::fake()` to see the mail. Each test has an in-memory database of its own.

- **Test 10** shows that a report job which fails after its update leaves the report queued with `runs = 0`. It cannot show that "the job system will run it again", because with its defaults it will not: the job is tried once and then recorded in `failed_jobs`.
- **Test 14** runs what the request does in its transaction (`reports::queue`), fails before the commit, and shows that neither the row nor the job is left. What the framework does not promise, a row without its job when the server dies between the commit and the push, cannot be made to happen in a test.
- **The mail's sender and header** are asserted on the message as the framework renders it (`mail::render`), the recipient, subject and text on what the fake recorded.
