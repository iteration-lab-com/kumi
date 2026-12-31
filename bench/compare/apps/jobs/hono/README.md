# The jobs app in Hono on Bun

The app of [../SPEC.md](../SPEC.md) as a team on Bun would write it: Hono, `bun:sqlite`, a queue library that runs inside the server's process and keeps its jobs in the same database file, Nodemailer, TypeScript.

```
package.json, bun.lock, tsconfig.json
src/index.ts        reads PORT and DB, starts the workers and the schedule, serves
src/app.ts          the routes and the error answers
src/accounts.ts     POST /signups, its rules and the edit marker
src/reports.ts      POST /accounts/:id/reports and GET /reports/:id
src/auth.ts         the caller, from the x-kumi-actor header
src/db.ts           the connection and the SQLite settings
src/jobs.ts         the queues, the three jobs, the workers, the schedule, the SMTP transport
src/migrate.ts      creates the queue's tables (seed.sh runs it)
test/app.test.ts    the fourteen tests of the SPEC
```

## The job system: bunqueue

Hono says nothing about background jobs, and Bun has no built-in queue. What most teams on Node or Bun run is **BullMQ**, which needs Redis, and this suite runs no service besides the app. The SPEC settles it: the most downloaded maintained queue library on npm that keeps its jobs in SQLite and whose documentation says it runs on this runtime.

On the day it was chosen (2026-12-03, weekly downloads from npm's API, last release from the registry), among the libraries that store jobs in SQLite:

| Library | Weekly downloads | Last release | For Bun? |
|---|---|---|---|
| @boringnode/queue | 23,680 | 2026-11 | written for Node (`engines: node >= 24`, no mention of Bun); SQLite through Knex or Kysely with a Node driver. The Express implementation of this app uses it |
| **bunqueue** | **5,680** | **2026-12-03 (2.9.25)** | yes: made for Bun (`engines: bun >= 1.4.0`), on `bun:sqlite` |
| liteque | 3,105 | 2026-10 | written for Node, on better-sqlite3 |
| sidequest with @sidequest/sqlite-backend | 2,516 and 708 | 2026-10 | written for Node, on Knex |
| plainjob | 388 | 2024-10 | supports `bun:sqlite`, but no release for more than a year |

**bunqueue 2.9.25** is the most downloaded one made for Bun. (Bun does load better-sqlite3 and Knex, so @boringnode/queue could be made to run here; an app on Bun that reaches SQLite through a Node driver and a queue that does not name Bun is not what a Bun team would ship.) Its documentation has [a guide for Hono](https://bunqueue.dev/guide/hono/), which this implementation follows: a `Queue` and a `Worker` per kind of job, all with `{ embedded: true, dataPath }`, inside the process that serves. The results carry the note that this is not what most teams run.

- **Embedded mode with `dataPath` set to the app's database file.** "Every embedded Queue and Worker in a process shares one SQLite file"; here that file is the one `DB` names, as the SPEC asks. bunqueue opens it with a connection of its own and creates its tables in it.
- **`durable: true` on both jobs.** By default bunqueue buffers new jobs for about 10 ms before writing them: "Pending buffered admissions may be lost [...] unless pushed with `durable: true`", and its go-live checklist says "`durable: true` on non-reproducible SQLite jobs". A welcome mail and a report someone asked for are such jobs, so they are added durably: committed to SQLite before `add()` resolves, and so before the request is answered. The default would be faster on the request path and lose what was in the buffer at a kill.
- **Queueing is not part of the request's transaction**, and cannot be: the queue writes through its own connection. The handlers commit the row and then add the job. A process killed between the two leaves an account without its welcome mail, or a report that stays queued; `bench.json` declares that (`queueing.atomic: false`), and test 14 shows it.
- **The schedule** is `upsertJobScheduler("sweep", { every: 5000 }, …)`, at every start. The guide says to use `every` and not a six-field cron pattern for intervals under a minute.
- **Everything else is the default**: one job at a time per worker (`concurrency: 1`), up to 10 jobs per pull, a lock of 30 s renewed every 10 s, a stall check every 30 s, three attempts for a job that throws, and for the schedule `skipMissedOnRestart: true`.

What the documentation promises, and `bench.json` repeats under `promises`: "Delivery is at-least-once once durably admitted"; a job that was running when the process died is run again once its lock has run out; times of a schedule that pass while the process is down are not made up.

**The common alternatives**: BullMQ on Redis; bunqueue's own server mode (a broker process that the web processes reach over TCP, which is how it serves more than one process); a hand-written jobs table polled by a worker, which the SPEC allows only where no maintained library exists.

## Versions

Bun 1.4.4, Hono 4.13.23, bunqueue 2.9.25, Nodemailer 10.6.3, TypeScript 7.0.2 for the check. Exact versions in `bun.lock`.

## Choices, one line each

- **`bun:sqlite` with prepared statements** for the app's queries, as in the invoice app, and `db.transaction(...).immediate()` for the writes.
- **SQLite settings** on the app's connection: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`. bunqueue's own connection has its own settings, listed in `bench.json` and left as they are.
- **Hono's `validator`** for the sign-up body, with the three rules written by hand.
- **The sign-up** looks for the email and inserts the account in one transaction, then adds the welcome job; **the report request** does the same with its report.
- **The report job** is one transaction of three statements; **the sweep** one of two; **the welcome job** reads the account, sends, then sets `welcomed`.
- **Nodemailer with its defaults** for a plain SMTP server: one connection per message, no sign-in. `headers` adds `X-Account`. Bun runs Nodemailer through its Node compatibility layer.
- **Graceful shutdown on SIGTERM**: the workers finish their job, then `shutdownManager()` flushes and closes the queue, as the guide shows.

## What a specialist might do differently, and why it was not done

- **The default, buffered `add()`.** See above: faster, and not what the library's production guide says for these jobs.
- **`concurrency: 3`**, as in the guide's example. The default is 1; the SPEC takes defaults where there is one.
- **A separate database file for the queue**, which is what bunqueue's examples show (`./data/bunq.db`). The SPEC asks for one file. Nothing else would change: the queue has its own connection either way.
- **bunqueue's server mode with a cluster of web processes**, for an all-cores start. That is a broker, a second service, and the embedded mode is what the Hono guide sets up.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `bun install --frozen-lockfile` |
| `run.sh` | `NODE_ENV=production bun run src/index.ts`: one process |
| `test.sh` | `bun test` |
| `check.sh` | `tsc --noEmit` |
| `seed.sh` | creates the database from `../schema.sql` and the seed, then the queue's tables with `bun run src/migrate.ts` |

There is no `run-all-cores.sh`: the embedded queue works inside one process only.

`bench.json` lists the queue's tables under `own_tables`. Their names are bunqueue's and not prefixed (`jobs`, `job_results`, `dlq`, `cron_jobs`, `queue_state`, …), which is the price of sharing the app's file.

## Tests

`bun test`, each test on a new in-memory database and a fresh in-memory queue (`shutdownManager()` empties the engine between tests). No worker runs in the tests:

- a queued job is read back from its queue with `getWaitingAsync()` (tests 2, 3, 4, 6, 7);
- a job is run by calling the function its worker calls (tests 5, 8, 9, 10, 12, 13). Test 5 gives it a Nodemailer transport that keeps the message and reads the envelope, the headers and the text from it;
- test 10 adds a trigger that makes the statement after the report's update fail and checks that the report is still queued with `runs = 0`; the queue would run the job again, three attempts by default;
- **test 14 shows what is left**, as the SPEC asks of a job system that cannot queue inside the request's transaction: queueing is made to fail, the request answers 500, and the account and the report are in the database without their jobs.
