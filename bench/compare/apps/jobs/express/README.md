# The jobs app in Express on Node

The app of [../SPEC.md](../SPEC.md) as a Node team would write it without a framework above Express: Express 5, Knex on better-sqlite3, a queue library that keeps its jobs in the same database, Nodemailer, plain JavaScript modules.

```
package.json, package-lock.json
src/start.js           the parent of the two processes below (run.sh starts this)
src/server.js          the web process: reads PORT and DB, serves, dispatches jobs
src/worker.js          the worker process: runs queued jobs and the schedule
src/cluster.js         one web process per hardware thread (run-all-cores.sh)
src/app.js             the routes
src/accounts.js        POST /signups, its rules and the edit marker
src/reports.js         POST /accounts/:id/reports and GET /reports/:id
src/auth.js            the caller, from the x-kumi-actor header
src/db.js              the Knex connection, the SQLite settings, a transaction that locks first
src/queue.js           the queue's configuration, the SMTP transport, the queue's tables
src/jobs/              WelcomeJob, ReportJob, SweepJob
src/migrate.js         creates the queue's tables (seed.sh runs it)
test/app.test.js       the fourteen tests of the SPEC
```

## The job system: @boringnode/queue

Express says nothing about background jobs, and Node has no default. What most teams run is **BullMQ**, which needs Redis, and this suite runs no service besides the app. The SPEC settles it: the most downloaded maintained queue library on npm that keeps its jobs in SQLite and runs on Node.

On the day it was chosen (2026-12-03, weekly downloads from npm's API, last release from the registry):

| Library | Weekly downloads | Last release | Stores jobs in |
|---|---|---|---|
| bullmq | 13,474,124 | 2026-12 | Redis |
| pg-boss | 5,168,520 | 2026-12 | PostgreSQL |
| graphile-worker | 1,268,090 | 2026-12 | PostgreSQL |
| agenda | 220,412 | 2026-11 | MongoDB |
| better-queue, with better-queue-sqlite | 139,891 and 3,420 | 2022-09 and 2022-10 | memory, or SQLite through the second package |
| **@boringnode/queue** | **23,680** | **2026-11-12 (0.10.0)** | Redis, or a SQL database through Knex or Kysely: PostgreSQL, MySQL, **SQLite** |
| bunqueue | 5,680 | 2026-12 | SQLite, on Bun only |
| liteque | 3,105 | 2026-10 | SQLite |
| sidequest, with @sidequest/sqlite-backend | 2,516 and 708 | 2026-10 | SQLite through the second package |
| plainjob | 388 | 2024-10 | SQLite |

better-queue has more downloads but its SQLite store has had no release for four years, so it is not maintained by the SPEC's twelve-month rule. **@boringnode/queue 0.10.0** is the next: the queue of the AdonisJS ecosystem, usable on its own, with an adapter for Knex that documents SQLite ("SQLite with several processes" in its README). Its README recommends its Redis adapter for production; the results carry the note that this is not what most Node teams run.

The setup follows its README:

- **Jobs are classes** (`src/jobs/*.js`) found through `locations`, each given the database and the mail transport by `jobFactory` ("Dependency Injection").
- **The Knex adapter on the app's own connection** (`knex(db)`), and the tables created with `KnexQueueSchemaService` ("Database setup").
- **A worker process of its own** (`src/worker.js`): "Run one Worker per process", and a worker holds its process until it stops. So `run.sh` starts a parent with two children, the web process and the worker, and the parent stops both when it is stopped. With SQLite that means two processes on one file, which the README's "SQLite with several processes" covers: WAL, one connection per process, and transactions that take the write lock first.
- **Queueing inside the request's transaction**: "An adapter created on a transaction of your application inserts [the jobs] in that transaction." The handlers dispatch with `.with(knex(trx))`.
- **The schedule** is `SweepJob.schedule({}).id("sweep").cron("*/5 * * * * *")`, defined at every start of the worker ("Defining a Schedule that already exists updates it without resetting it, so you can define your Schedules at every boot"). The README's `.every('5s')` counts each interval from the moment the worker claimed the run before, so it drifts by the polling delay; the SPEC asks for a sweep every 5 seconds, which the cron form gives.
- **Everything else is the default**: one job at a time (`concurrency: 1`), a look at an empty queue every 2 s (`idleDelay`), no retries of a job that throws (`maxRetries` is 0 unless a job sets it), a finished job removed from the table, a job of a dead worker taken again after 30 s without renewal at a check every 30 s (`stalledThreshold`, `stalledInterval`), once (`maxStalledCount: 1`).

What the documentation promises, and `bench.json` repeats under `promises`: a job is run **at least once** (a stalled job goes back to the queue, and "keep handlers idempotent"); a job dispatched on the app's transaction is committed with it; a schedule keeps its next run over a restart, so one missed time runs at the start.

## Versions

Node 26, Express 5.3.0, @boringnode/queue 0.10.0, Knex 3.3.0, better-sqlite3 13.2.0 (it brings SQLite 3.54.1), Nodemailer 10.6.3. For the check and the tests: ESLint 10, supertest 7, Node's own test runner. Exact versions in `package-lock.json`.

## Choices, one line each

- **Knex for the app's queries too**, where the invoice app uses better-sqlite3 directly. The queue needs a Knex connection, its README says to open one connection per process, and only a shared connection lets a job join the request's transaction.
- **ES modules** (`"type": "module"`): the queue library is published as ES modules only.
- **`writeTransaction`** in `src/db.js` puts a write that changes nothing first in a transaction that reads before it writes. Knex begins SQLite transactions deferred, and such a transaction fails at once when the other process wrote in between; this is what the queue's own adapter does, for the reason its README gives.
- **SQLite settings** on the connection: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`. Nothing else.
- **Validation by hand** in `src/accounts.js`: three checks do not need a validation library.
- **The sign-up** looks for the email, inserts the account and dispatches the welcome job in one transaction; **the report request** finds the account, inserts the report and dispatches the report job in one.
- **`ReportJob`** is one transaction of three statements; **`SweepJob`** one of two; **`WelcomeJob`** reads the account, sends, then sets `welcomed`.
- **Nodemailer with its defaults** for a plain SMTP server: one connection per message (no pool), `STARTTLS` only if the server offers it, no sign-in. `headers` adds `X-Account`.
- **`res.json`** for every answer; an error handler that answers an unreadable body with 422 and anything else with 500, as JSON.
- **Graceful shutdown on SIGTERM** in every process.

## What a specialist might do differently, and why it was not done

- **BullMQ on Redis.** The usual choice, and outside what this suite runs.
- **`concurrency` above 1 and a shorter `idleDelay`.** Both are one line in `src/queue.js`. The defaults are what the library ships, and the report says which number they bound.
- **The worker inside the web process.** The library allows dispatching from the worker's process, so one process could do both. Its README describes the worker as a process of its own, and a job that blocks the event loop would then block requests.
- **`node:sqlite`** or better-sqlite3 without Knex, and a hand-written jobs table. Faster on the request path, and no longer a job system anyone else maintains.
- **TypeScript.** The library is written for it. The invoice app's Express implementation is plain JavaScript, and so is this one.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `npm ci` |
| `run.sh` | `NODE_ENV=production node src/start.js`: the web process and the worker process |
| `run-all-cores.sh` | `NODE_ENV=production node src/start.js --cluster`: one web process per hardware thread, and the worker process |
| `test.sh` | `node --test` |
| `check.sh` | `eslint .` |
| `seed.sh` | creates the database from `../schema.sql` and the seed, then the queue's two tables with `node src/migrate.js` |

`bench.json` lists the queue's tables under `own_tables`: `queue_jobs` and `queue_schedules`.

## Tests

`node --test` with supertest, each test on a new in-memory database. No worker runs in the tests:

- a queued job is a row in `queue_jobs`, so "queues exactly one job without running it" reads the table (tests 2, 3, 4, 6, 7);
- a job is run the way the worker runs it: created with what it needs, given its payload with `$hydrate`, then `execute()` (tests 5, 8, 9, 10, 12, 13). Test 5 gives the job a Nodemailer transport that keeps the message instead of sending it and reads the envelope, the headers and the text from it;
- test 10 adds a trigger that makes the statement after the report's update fail and checks that the report is still queued with `runs = 0`. The worker would then mark the job as failed: by default the library does not retry a job that throws (`maxRetries` is 0);
- test 14 adds a trigger that makes the insert into `queue_jobs` fail, which is the last statement of both requests, and checks that neither the account, nor the report, nor a job remains.
