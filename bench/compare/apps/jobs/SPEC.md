# Jobs and mail

An app whose requests queue work for later: a sign-up that sends a welcome mail, a report that a job computes, and a sweep that runs on a schedule. Each framework uses its mainstream job system, kept in the app's own database. Every implementation lives in `bench/compare/apps/jobs/<name>/` and follows this file exactly. If the spec is unclear or wrong, fix the spec in the same change and say so.

Status: **implemented in eight frameworks** (`kumi`, `axum`, `express`, `hono`, `laravel`, `laravel-rust`, `nextjs`, `rails`), checked by `verify` in `app.py` and measured by its `measure`.

## Rules for every implementation

The rules of [the invoice app](../invoices/SPEC.md#rules-for-every-implementation) apply unchanged: idiomatic and in production mode; SQLite in one file with WAL, `synchronous=NORMAL`, foreign keys on and no other speed setting (an adapter's own defaults stay and are listed); `PORT` and `DB`; the database is created by the harness from `schema.sql` and `python3 gen_seed.py` (or by the implementation's `seed.sh`); the same `README.md`, `bench.json` and scripts; compiler caches shared between projects are off. In addition:

- **The job system is the framework's mainstream one that keeps its jobs in the app's database.** Rails: Solid Queue, in its documented single-database setup. Kumi: its built-in queue. axum: apalis with its SQLite storage. Express: @boringnode/queue on Knex. Hono on Bun: bunqueue in its embedded mode. Next.js: @boringnode/queue on Knex, as Express. Laravel (PHP): its own queue on its database driver. Laravel for Rust: its own queue with its `database` driver. For Express, Hono and Next.js see "Judgement calls", which also has what the two Laravels had to decide. The README names the library, its version, and the page of its documentation the setup follows.
- **One database file, no other service.** The queue's tables live in the file `DB` names, next to the app's. `bench.json` lists them under `"own_tables"` as SQL `LIKE` patterns with `\` as the escape character (`"solid\\_queue\\_%"` in JSON), and the harness leaves them and their indexes out when it compares the schema. `verify` fails for a table that neither `schema.sql` nor `own_tables` names. No Redis and no broker.
- **`./run.sh` starts everything**: the web server, the workers and the scheduler, in the foreground, in the way the job system's documentation starts them on one server (inside the web process where that is the documented single-server setup, such as Solid Queue's Puma plugin; otherwise as processes of their own under one parent that stops them all when it is stopped). Killing the process tree kills them all.
- **Defaults for everything that has one**: the number of workers and threads, the polling interval, retries and their delays, how a dead worker's jobs are found again. Where the library has no default and demands a number, the number of the first example in its documentation. The README lists the values that matter here.
- **Queueing a job belongs to the request's transaction where the job system offers that.** Where it does not, the implementation queues the way the documentation says to (after the commit, say), and declares what can then be lost in `promises` (below).
- **Mail goes to the harness's sink by SMTP.** The sink's address is in `SMTP_HOST` and `SMTP_PORT`: no TLS, no authentication, one message per connection or many, as the framework's mailer does by default. The framework's own mail layer is used (Action Mailer, Nodemailer, lettre) with its defaults.
- Authentication is the header `x-kumi-actor: <account id>:user`, as in the invoice app. Signing up needs no caller.
- **`bench.json` declares what the job system promises**, in the words of its documentation:

```json
"promises": {
  "report": { "delivery": "exactly once", "source": "the sentence of the documentation, and where it is" },
  "mail": { "delivery": "at least once", "source": "..." },
  "queueing": { "atomic": true, "source": "..." },
  "schedule": { "missed": "once", "source": "..." },
  "recovery_seconds": 300
}
```

  `delivery` is `exactly once`, `at least once` or `at most once` for what the job does to the outside (the report's row; the mail arriving). `queueing.atomic` says whether a request that failed can leave a row without its job, or a job without its row. `schedule.missed` says what happens to the times of a schedule that pass while the server is down: `once` (one run at the next start, however many times passed), `each` (one run per missed time) or `none`. `recovery_seconds` is the longest the documentation says it takes until a job of a killed worker runs again with the default settings, or, where such a job is never run again, until it is marked as failed; at most 840, because the harness waits no longer than 15 minutes.

- **What a framework cannot do is declared, not worked around**: `"cannot": { "mail_header": "why" }` in `bench.json` for a mail layer that cannot add a header (the sink then goes by the recipient), and a sentence per test of this file that its tests cannot express (`"test_10"`, `"test_14"`).

## Data

`schema.sql`: `accounts`, `orders`, `reports`, `sweeps`. `gen_seed.py`: 1,000 accounts with 20 orders each, all welcomed, none dormant; accounts 1 to 100 were last seen 90 days before `T0 = 1790000000000`, the others after it. No reports and no sweeps.

## Endpoints

| # | Request | Signed out | Success |
|---|---|---|---|
| 0 | `GET /ping` with `Accept: application/json` | allowed | `200 {"ok":true}` |
| 1 | `POST /signups` with a JSON body | allowed | the new account, and a welcome mail queued |
| 2 | `POST /accounts/:id/reports`, no body | `401` | a new report, queued |
| 3 | `GET /reports/:id` | `401` | the report |

All with `Accept: application/json`. Errors are JSON with at least an `error` field. An account that does not exist or is not the caller's, or a report of another account, is `404 {"error":"not_found"}`.

**1. Sign up.** Body `{"email": text, "name": text}`. `email` is 3 to 200 characters after trimming, contains exactly one `@` with at least one character on each side, and is stored trimmed and in lower case; `name` is 1 to 100 characters after trimming, stored trimmed. Anything else is `422`. An email that already has an account is `409 {"error":"taken"}`. Otherwise, in one transaction: insert the account with `created_ms` and `last_seen_ms` set to the server's clock (Unix milliseconds), `welcomed = 0`, `dormant = 0`; queue the welcome job for it.

```json
{"id":1001}
```

**The welcome job** sends one mail and then sets `welcomed = 1`:

```
From: welcome@example.com
To: <the account's email>
Subject: Welcome, <name>
X-Account: <id>

Hello <name>, your account <id> is ready.
```

The body is that one line of plain text. `X-Account` is how the sink tells the messages apart; a mail layer that cannot add a header says so, and the sink then goes by the recipient.

Where the framework's mail goes through an outbox (stored with the job's transaction and delivered after its commit, as in Kumi), `welcomed = 1` is set in that transaction, a moment before the mail arrives. The harness waits for both in every case.

The harness only signs up addresses that every mail library here accepts as a recipient: a local part of at most 64 characters and domain labels of at most 62 (63 is the limit of the standard, but the address validator of PHP's Symfony Mailer, egulias/email-validator 4.0, counts the dot in front into every label after the first and refuses a second label of 63). The 200-character limit is checked with such an address.

**2. Ask for a report.** In one transaction: find the account (`id` must be the caller's), insert a report with `status = 'queued'`, `queued_ms` = the server's clock, `runs = 0`, the other columns null; queue the report job for it.

```json
{"id":1}
```

**The report job**, in one transaction: read the number of the account's orders and the sum of their `amount` (one query); set the report's `orders` and `total` to them, `status` to `'done'`, `done_ms` to the server's clock, and `runs` to `runs + 1`. `runs` is how a job that ran twice shows: its result is the same both times, its count is not.

**3. The report.** `{"id":1,"status":"queued","orders":null,"total":null}`, then `{"id":1,"status":"done","orders":20,"total":15250}`.

**The sweep** is not an endpoint. A job scheduled every 5 seconds (at seconds 0, 5, 10, ... of the minute, or every 5 s from the start of the server where the scheduler counts that way) does, in one transaction: `UPDATE accounts SET dormant = 1 WHERE dormant = 0 AND last_seen_ms < 1787408000000` (30 days before `T0`), then inserts a row into `sweeps` with `ran_ms` = the server's clock and `marked` = the number of accounts it changed. On the seeded data the first sweep marks 100 accounts and every later one marks none.

## Tests

Each implementation has these fourteen tests, written the way its framework tests such things (with its test mailer and its way of running queued jobs in a test), each on a fresh database with a small seed of its own:

1. ping answers without a caller
2. a sign-up stores the account trimmed and in lower case, not yet welcomed, and queues exactly one welcome job without running it
3. a sign-up with an email that is taken is 409, stores nothing and queues nothing
4. a missing name, an email without `@` and a name of 101 characters are each rejected, and nothing is queued
5. the welcome job sends one mail with exactly the sender, recipient, subject, `X-Account` header and text above, and sets `welcomed`
6. asking for a report stores it queued with `runs = 0` and queues exactly one report job
7. asking for a report of another account is not found and queues nothing; a signed-out caller gets 401
8. the report job sets the number of orders, their sum, `done`, `done_ms` and `runs = 1`
9. the report job run a second time for the same report leaves the same numbers and `runs = 2`
10. a report job that fails after its update (make the statement fail, for example with a trigger) leaves the report queued with `runs = 0`, and the job system will run it again
11. `GET /reports/:id` shows a queued report with nulls and a done one with its numbers; another account's is not found
12. the sweep marks exactly the accounts last seen before the cut-off and records one row with their number
13. a second sweep marks none and records a row with 0
14. a request that fails after it queued its job (make the request's last statement fail) leaves neither the row nor the job. Where the job system cannot promise that (`queueing.atomic` is false), the test shows what is left, and the README says so.

A framework whose tests cannot express one of these says so in its README and in the `notes` of its `bench.json`, and leaves it out instead of faking it.

## What the harness measures

The measures every app has (cold build, edit to check and edit to tested with the `bench-edit` constant on the largest allowed email length (not the name's, which test 4 pins), start-up to the first `GET /ping`, memory after start, size to deploy, hand-written lines) are taken as for the invoice app; memory here is the whole process tree, workers and scheduler included. Before anything is measured the harness checks every endpoint against this file (the exact bytes of every answer, each status for signed-out callers and other accounts, eleven invalid sign-up bodies, the stored rows), waits up to 30 s for two reports, three welcome mails with exactly the specified content, and `welcomed`, and up to 12 s for the first sweep, which must mark accounts 1 to 100.

**The mail sink** is part of the harness (`apps/jobs/sink.py`, Python 3 standard library): a small SMTP server on `127.0.0.1` that accepts every message, answers at once, and records for each one the time it arrived (Unix milliseconds, the clock the servers use), the envelope, the `Subject` and `X-Account` headers and the body. It takes no mail the app did not send and it sends nothing on. It runs pinned to the load generator's hardware threads.

**Done** is read from the database by the harness through a read-only connection: a report is done when its `status` is `'done'`; a welcome is done when the sink has the message.

| Measure | How |
|---|---|
| Requests that queue a job, per second | `wrk`, 4 threads, 64 connections, 5 s warm-up then 20 s, three runs: endpoint 2 for accounts 1 to 1,000 in turn, each as its owner. As for the invoice app, any response that is not 2xx fails the run. |
| Jobs per second, end to end | The same runs: (reports done) ÷ (time from the first report queued in the warm-up until the last report is done, both by the server's clock: `MAX(done_ms) − MIN(queued_ms)`). The harness waits for the queue to drain, 10 minutes at most. Also reported: how many reports were still queued when `wrk` stopped, and how long the drain took. A report with `runs > 1` fails the run: nothing was stopped, so nothing may run twice. |
| Time from request to job done, at a fixed rate | With the server in its all-cores start (`run-all-cores.sh` where it has one), like the requests per second it is read next to: 200 requests per second for 20 s (4,000 reports), sent by the harness's own client on a fixed timetable: request `n` is due at `n × 5 ms` and is sent then whether or not earlier ones were answered, over as many connections as that takes (64 at most). Per report: `done_ms − queued_ms`. Reported: p50, p99 and the highest; and "did not keep up" in their place if more than 1% of the reports were not done within 10 s of being queued, or if the server answered so slowly that a request waited more than 1 s for one of the 64 connections (the server's clock does not see that wait, so its latencies would flatter it). With `--quick` both fixed-rate runs last 5 s. A request that gets no 2xx answer at the fixed rate also counts as not keeping up, and the page says how many; more than one in twenty unanswered stops the run as a broken implementation. |
| Time from sign-up to mail delivered | In the same start: 100 sign-ups per second for 20 s on the same kind of timetable (2,000 new addresses `load<n>@example.com`). Per account: the sink's arrival time minus `created_ms`. Reported: p50, p99, the highest. Afterwards every account must have exactly one message with exactly the specified content, and `welcomed = 1`. |
| Killed in the middle | Below. |
| The schedule | The server is started 0.5 s after a 5-second mark of the clock and runs for 62 s with no requests: `sweeps` must have 12 or 13 rows, the first with `marked = 100`, the others 0. Reported: the largest gap between two sweeps minus 5 s. Then the kill test's question for schedules: the server is killed 3.0 s after a 5-second mark (so that a sweep that was due before the kill has run, also with a worker that polls every 2 s) and started again 10 s later, so that exactly two sweep times pass while it is down. Counted are the sweeps in the 21.5 s after that start. Exactly four are due in that time, whether a scheduler counts from the clock, from its new start, or goes on from its first start (which is why the two starts are 2.5 s apart in the period), and a late sweep is still counted. Every sweep beyond four is a missed time made up (0, 1 or 2), reported next to what the documentation says (`schedule.missed`). With `--quick` the idle window is 22 s. |
| Memory | Resident memory of the process tree 2 s after start, and its peak during the two fixed-rate runs. |

**Killed in the middle.** Five rounds, each on a fresh database. The harness sends 500 requests per second on a fixed timetable for 5 s: four reports, then one sign-up, and so on. At 1.0 s into the round (then 1.5, 2.0, 2.5 and 3.0 s in the later rounds) it kills the server's whole process tree with `SIGKILL` and stops sending. It notes which requests had been answered with a 2xx before the kill: those are the **acknowledged** ones. After one second it starts the server again with `./run.sh` on the same database and waits for `recovery_seconds` plus 10 s, also when everything acknowledged is done sooner: a job that the killed process had taken must have had its chance to be found and run again, or else a second run would never be seen. If a report is still not done or an account still without its mail then, it waits up to 60 s more. Then it counts, from the database and the sink alone:

| | Lost | Twice | Orphaned |
|---|---|---|---|
| Reports | acknowledged, and still `queued` | `runs > 1` | a report row of a request that was not acknowledged that stays `queued` (a row without its job) |
| Welcome mails | acknowledged sign-up, no message at the sink | more than one message for an account | an account of a request that was not acknowledged that never gets its mail |

An acknowledged request is one whose whole 2xx answer arrived before the kill; its id is read from the answer. Whose mail a message is, is decided by its `X-Account` header, or by its recipient where the framework cannot add one. A message for nobody is counted too and would fail `verify`.

The report gives, per framework: what its documentation promises (from `promises`), what was seen over the five rounds (the three counts for each job), and the time from the restart until the last acknowledged job was done (jobs that never ran again are not in that time; they are the lost ones). With `--quick` there is one round, killed at 1.0 s. **A count that contradicts the promise fails the implementation's run**: lost jobs under "at least once" or "exactly once", doubles under "exactly once" or "at most once", orphans under `queueing.atomic` (except where the delivery promised is "at most once": there a job that was running at the kill is lost by design, whether or not its request had been answered, and from outside that cannot be told from a row that never had a job). A count that the promise allows is reported as what it is; "exactly once" is never claimed for a framework because nothing was seen in five rounds, only because its documentation promises it and nothing contradicted it.

## Rules that keep it fair

1. **Same work.** The same requests on the same timetable, the same two jobs, the same statement in the sweep. The report job is deliberately small: the measure is the job system, not the work.
2. **Fixed timetables for latency.** A client that waits for answers before sending more lets a slow server set its own pace and then report a short queue. Time from request to done is therefore measured at a fixed rate, and a framework that cannot keep the rate is reported as not keeping up instead of with a latency.
3. **Each job system with its defaults**, a polling interval included. The notes give the default next to the latency it bounds.
4. **What a framework promises is quoted, and tested against.** The table of promises is part of the results.
5. **The clock is the server's.** `queued_ms`, `done_ms`, `created_ms` and `ran_ms` come from the server's clock and the sink's from the same machine's, so no client timing is in those figures.

## Judgement calls a specialist might dispute

- **Rails: Solid Queue in the app's database, not in its own.** `rails new` gives the queue a database file of its own. Solid Queue's README documents the single-database setup, and only that makes "queued in the request's transaction" possible, so it is used here. With the generated two-file setup a request can commit without its job; a Rails specialist may prefer that setup for its separation, and the README says what changes.
- **Rails: workers inside Puma or beside it.** Inside, with Solid Queue's Puma plugin, as the generated deployment configuration does for one server.
- **Laravel: one `queue:work` with its defaults, and the scheduler started by `run.sh`.** Laravel's documentation runs its workers under Supervisor and its scheduler from cron, and a benchmark that installs nothing has neither; `run.sh` starts the same commands itself. With the worker's defaults a job is tried once, so one that was running when its worker was killed is stored as failed 90 s later and not run again ("at most once"), and an idle worker looks for work every 3 s. Cron calls the scheduler at the start of a minute, so a server started in the middle of one would run no five-second task until the next; `run.sh` also calls `schedule:run` once at the start, which is the one thing here that Laravel's documentation does not say, and it shows after the restart of the schedule test as one sweep more. The all-cores start uses the queue guide's Supervisor example as written (eight workers, three tries).
- **Express and Hono: there is no dominant SQLite-backed queue for Node or Bun.** What most Node teams use is BullMQ, which needs Redis, and this suite runs no other service. The implementation uses the most downloaded maintained queue library on the registry that stores its jobs in SQLite and whose own documentation says it runs on that runtime, and its README gives the name, version, weekly downloads and last release on the day it was chosen. On 2026-12-03 that was @boringnode/queue for Node (through Knex and better-sqlite3) and bunqueue for Bun. (@boringnode/queue has more downloads and can be made to run on Bun, which loads better-sqlite3; it declares Node only, and an app on Bun that reaches SQLite through a Node driver is not what a Bun team would ship.)
- **Next.js has no job system, and what its documentation points to cannot be used here.** Its guide for background work names `after()`, which runs after the response in the request's process, is stored nowhere and is lost when the process is killed (best-effort, in the guide's own word), and the Workflow SDK for durable jobs, whose backend on a self-hosted Node server is PostgreSQL. This suite runs one SQLite file and no other service, which excludes the second, and the kill test and the schedule cannot be answered with the first. The implementation therefore uses the queue library of the Express implementation, picked by the rule above for Node, and starts its worker where Next.js's documentation says to start one: from `instrumentation.ts`, inside the server process (Express runs it as a process of its own). Its figures say what that library does under Next.js's request handling, not what Next.js provides; its README says so first.
- **Hono: bunqueue cannot queue inside the request's transaction, and its jobs are added with `durable: true`.** Its embedded queue writes through a connection of its own, so the app commits its row and then adds the job; `queueing.atomic` is false and the kill test may show rows without their job. By default bunqueue buffers a new job for about 10 ms before writing it, and its production guide says to add jobs that cannot be made again with `durable: true`. The implementation does, because otherwise an acknowledged request could lose its job at a kill, which no documentation would call a promise kept. A specialist who prefers the default gets faster requests and that loss.
- **Rails: the generated `config/queue.yml` is left as generated.** It sets a polling interval of 1 s for the worker, where Solid Queue's own default without the file is 0.1 s. Every new Rails app starts with that file, so it is the default a team meets; the notes say that the second bounds the time from a request to its job done.
- **axum: how an apalis worker is woken, and how it is named.** An apalis worker does not poll by itself. The implementation uses the event-driven setup of apalis-sqlite's README (SQLite's update hook, with an interval of 500 ms behind it) and worker names that carry the number of their restart, as the monitor's documentation shows; with a fixed name, the workers of a process restarted within 30 s of its kill do not register again and no job runs. Both are choices in axum's favour that its documentation backs.
- **Express: a worker process of its own.** @boringnode/queue's README runs the worker as a process, so `run.sh` starts a parent with two children. Solid Queue's Puma plugin forks its processes too; Kumi, axum and Hono do everything in one. If none has had a release in the last twelve months, it uses a table of jobs polled by a worker in the same process, written the way the runtime's own SQLite documentation shows, and the README says that this is hand-written. Either way the results carry the note "not what most Node teams run: that is BullMQ on Redis".
- **axum: apalis.** It is the job crate with SQLite storage that the ecosystem's guides point to. It brings sqlx for its storage; the app may use sqlx throughout or keep rusqlite for its own queries, whichever the implementer can justify from the documentation, and the README says which. (The implementation uses sqlx throughout: only then can a job be pushed on the connection of the request's transaction.)
- **Laravel for Rust: an SMTP transport written for the app, a scheduler started by a script, and transactions that begin by writing.** The job system is the framework's own queue with its `database` driver. Its mail layer bundles no SMTP transport and names a transport of the application's own as the way to add one, so the implementation has about a hundred lines of SMTP that no other implementation had to write; the mailable, the sender and the header are the framework's. Its scheduler is started by cron every minute; `run.sh` uses the framework's `schedule:work` in cron's place, after one `schedule:run` for the minute that has begun, and the sweep that run makes at every start is what the schedule measure counts as one missed time made up. Its queue pushes a job after the request's commit (`queueing.atomic` is false) and tries a job once, so a job that was killed while it ran is not run again ("at most once", as with Solid Queue). And because it begins a transaction with a plain `BEGIN` and three processes write to the file, the report request finds the account and inserts the report in one statement, and the report job counts its run before it reads the orders (three statements where the others have two). A specialist may prefer `tries` above one, or PostgreSQL, which is the framework's default database; the README says what each changes.
- **A job that only updates a row.** Real jobs call other services and take seconds. Then the job system's overhead does not matter and only its guarantees do, which is why the kill test is half of this app.
- **`SIGKILL`, not `SIGTERM`.** Every job system shuts down cleanly when asked. The promise that matters is the one that holds when it is not asked.
- **Waiting up to 15 minutes for recovery.** Some job systems find a dead worker's jobs only after a heartbeat has been missing for minutes, by default. That is the framework as shipped, so the harness waits and reports the time.
- **"At most once" is a promise too.** Solid Queue's documentation says that a job whose process was killed while it ran is marked as failed and not run again until someone retries it. The kill test counts such jobs as lost and does not fail the run for them, because that is what is promised; the table shows the count next to the promise.
- **SMTP.** Many sites send mail through a provider's HTTP API. SMTP is the one protocol every framework's mail layer speaks out of the box, and the sink costs the same for all.
- **The sweep every 5 seconds.** Short for a real schedule; long enough for every scheduler here, and a 62 s window then has enough runs to see one that is late or doubled.

## Where Kumi has no good answer

- **No header on a mail.** A script gives a recipient, a subject and a text. The welcome mail of the Kumi implementation has no `X-Account` header, and the sink tells its messages apart by their recipient.
- **Mail is at least once.** Kumi's documentation says a message can go out twice after a crash between sending and recording it. Its `promises` say so, and the kill test may show it. A message that was being sent when the server was killed waits a minute before it is sent again.
- **A schedule's missed times are not made up.** After downtime a scheduled job runs once, whatever number of times passed. The schedule row of the report shows it next to the others.
- **No test for a failing job (test 10) or a failing request after queueing (test 14).** A Kumi example can only expect a declared error; a database failure injected by a trigger is not one. An example also cannot leave a required input out or see a mail's sender.
- **Workers are not configurable.** Kumi has one worker in the server's process, which runs jobs one after the other and sends mail one message after the other; there is nothing to set and no all-cores variant for jobs. Jobs per second and the time from a sign-up to its mail under load are bounded by that.
- **SMTP without TLS or sign-in only.** Kumi can hand mail to an SMTP server (`KUMI_MAIL=smtp`, added for this app) in plain text, which is what the sink speaks; it cannot talk to a provider's submission port directly.
