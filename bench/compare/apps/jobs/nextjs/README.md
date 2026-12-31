# Jobs and mail in Next.js on Node

The app of [../SPEC.md](../SPEC.md) on Next.js 16 with the App Router, hosted as the standalone Node server that `next build` writes: three Route Handlers, and a job queue that Next.js does not have and this implementation therefore brings.

```
package.json, package-lock.json, tsconfig.json, eslint.config.mjs   as create-next-app generates them, plus the queue, Knex, the SQLite driver, Nodemailer and Vitest
next.config.ts                        standalone output; the queue, Knex and Nodemailer loaded from node_modules
instrumentation.ts                    starts the queue when the server starts
cluster.mjs                           one web process per hardware thread, one of them with the worker
migrate.mjs, seed.sh                  create the queue's two tables
app/ping/route.ts                     GET /ping
app/signups/route.ts                  POST /signups, with the largest email
app/accounts/[id]/reports/route.ts    POST /accounts/:id/reports
app/reports/[id]/route.ts             GET /reports/:id
app/layout.tsx                        the root layout Next.js asks for; the app has no page
jobs/                                 welcome-job.ts, report-job.ts, sweep-job.ts
lib/queue.ts                          the queue's configuration, the job classes by name, the start of worker and schedule
lib/db.ts, mail.ts                    the Knex connection with the SQLite settings and the write transaction; the SMTP transport
lib/auth.ts, answers.ts               the caller from the header; the JSON error answers
test/app.test.ts                      the fourteen tests of the SPEC
```

## What Next.js provides for background work, and what this uses instead

**Next.js has no job system: no queue, no worker, no scheduler, no mailer.** Its guide "Background jobs" (16.5) names two things:

- **`after()`**: work that runs in the request's process after the response is sent. The guide calls it best-effort: it is not stored anywhere, so whatever was running or waiting is gone when the process is killed, and it has no schedule. Used here it would make both jobs "at most once" and leave the sweep without an answer.
- **The Workflow SDK**, a separate open-source library for durable jobs. Run on a Node.js server, the guide says to use its Postgres backend, with a worker started from `instrumentation.ts`. The SPEC allows one SQLite file and no other service, so it cannot be used here.

So this implementation takes **the queue library of the Express implementation, @boringnode/queue 0.10.0 with its Knex adapter** (chosen there, on 2026-12-03, as the most downloaded maintained queue on npm that keeps its jobs in SQLite; [its README](../express/README.md) has the table), and starts it the way Next.js's guide starts a worker: from `instrumentation.ts`. What is measured in this app is therefore mostly that library, under Next.js's request handling. It is not what most Next.js teams run: that is a hosted queue or workflow service, or BullMQ on Redis.

The setup follows @boringnode/queue's README, sections "Quick Start", "Knex (PostgreSQL, MySQL, SQLite)", "SQLite with several processes", "Scheduled Jobs" and "Worker Configuration".

## How it runs

- **`instrumentation.ts`** exports `register()`, which Next.js calls once when the server starts and waits for before it answers anything. It opens the database and starts the queue's `Worker` in this process (`lib/queue.ts`): the worker initialises the queue's manager, defines the schedule, and then runs jobs until the process is told to stop. Requests dispatch through the same manager, as the library's README says for a process that has a worker.
- **One process does everything** in the default start: requests, jobs, the schedule. The Express implementation runs the worker as a process of its own, as the library's README shows; a Next.js project has no build for a second entry point, and its documentation names `instrumentation.ts`. Jobs and requests therefore share one JavaScript thread.
- **One connection per process**, a Knex instance with a pool of one, shared by the Route Handlers, the jobs and the queue, as the library's README asks for SQLite. It is kept on `globalThis`, because `instrumentation.ts` and the Route Handlers are separate entries of the build.
- **A job is queued in the request's transaction**: `WelcomeJob.dispatch(...).with(inTransaction(trx))` gives the queue an adapter on that transaction. The row and its job are committed together or not at all.
- **`writeTransaction`** makes a write that changes nothing before a transaction reads, as in the Express implementation and for the same reason: Knex begins a SQLite transaction deferred, and one that reads first fails at once when another process wrote in between.
- **The job classes are registered by name** (`Locator.register`), where the Express implementation gives the library a file pattern: a built Next.js app has no job files to find. The library's README describes both.
- **The queue, Knex and Nodemailer are `serverExternalPackages`**: loaded by Node from `node_modules` instead of being bundled. The queue keeps its manager in a module, which must be the same one for `instrumentation.ts` and the Route Handlers, and Knex loads its SQLite dialect by name at run time.
- **The schedule** is `SweepJob.schedule({}).id("sweep").cron("*/5 * * * * *")`, defined at every start; one that exists keeps its next run.
- **Mail** is Nodemailer's SMTP transport with its defaults, to `SMTP_HOST` and `SMTP_PORT`, no TLS and no sign-in. The welcome mail has the `X-Account` header.
- **The queue's tables** (`queue_jobs`, `queue_schedules`) are created by `migrate.mjs` with the library's schema service, once per database, from `seed.sh`. `build.sh` copies the script into `.next/standalone`, so it runs with the packages the deployed server carries.

## The values that matter, all the library's defaults

| Setting | Value | What it bounds |
|---|---|---|
| `concurrency` | 1 | jobs per second: one job at a time |
| `idleDelay` | 2 s | the time from a request to its job done when the queue was empty; how late a sweep can be |
| `stalledThreshold`, `stalledInterval` | 30 s, 30 s | a job of a killed worker is taken again at most 60 s after the kill |
| `maxStalledCount` | 1 | a job is taken again once; stalled a second time, it fails |
| retries | none | a job that throws fails |

## What it promises

The same as the Express implementation, because it is the same library with the same settings (`promises` in `bench.json`, each with the sentence of the library's README): a report and a mail **at least once** (a job whose process was killed goes back to the queue, so a mail that had gone out can go out again and a report can be computed twice); queueing **atomic**; a schedule's missed times made up **once**; recovery within **60 s**.

## All cores

`run-all-cores.sh` starts `cluster.mjs`: one web process per hardware thread on one port, each the standalone server. The first also runs the worker and the schedule; the others get `QUEUE_WORKER=0` and only initialise the queue's manager, to dispatch. One worker for the whole app is what the Express implementation has, and what the library's README advises on SQLite ("For several workers or a high dispatch rate, use PostgreSQL or MySQL"). If the process with the worker dies, the primary starts its replacement with the worker again.

## Versions

Node 26.13.1, Next.js 16.5.0 (pinned exactly), @boringnode/queue 0.10.0, Knex 3.3.0, better-sqlite3 13.2.0 (SQLite 3.54.1), Nodemailer 10.6.3, TypeScript 5.9; ESLint 10 with `eslint-config-next`, Vitest 5.1. Exact versions in `package-lock.json`.

## Other choices

`create-next-app`'s defaults, `output: "standalone"` with `node server.js`, Cache Components off, telemetry off, `outputFileTracingRoot` and `turbopack.root` set to this folder: as in the [invoice app](../../invoices/nextjs/README.md). SQLite settings on every connection: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`, nothing else. Knex instead of better-sqlite3 alone, because the queue's adapter needs it and a job can only join a request's transaction on a shared connection.

## What a specialist might do differently

- **A hosted queue or workflow service**: the Workflow SDK on Postgres, which Next.js's guide names, or a service such as Inngest, Trigger.dev or QStash. Each is another service.
- **The worker as a process of its own**, a small Node script beside the Next.js server, so that jobs do not share the server's thread. It needs a second build for the script; the documentation's place is `instrumentation.ts`.
- **A worker in every web process** under the cluster. More jobs at once, and more waiting on SQLite's one writer; the library advises against it on SQLite.
- **`after()` for the welcome mail**, where losing one at a crash is acceptable. Faster, with nothing stored, and "at most once".

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `npm ci`, `next build`, copy `.next/static` and `migrate.mjs` into `.next/standalone` |
| `seed.sh` | the app's tables and rows as the harness makes them, then `node .next/standalone/migrate.mjs` |
| `run.sh` | `NODE_ENV=production HOSTNAME=127.0.0.1 node .next/standalone/server.js` (web, worker and schedule in one process) |
| `run-all-cores.sh` | `node cluster.mjs` |
| `test.sh` | `vitest run` |
| `check.sh` | `next typegen`, `tsc --noEmit`, `eslint` |

An edit costs what it costs in the invoice app: the check and the tests work from the sources; the production server has the edit after `next build`.

## Tests

`test/app.test.ts`, under Vitest, each test on a new in-memory database with the queue's tables. Route Handlers are called with a `NextRequest`. No worker runs in a test: that a job was queued is read from the queue's table (its name and payload), and a job is run the way the worker runs it, by creating it, handing it its payload and calling `execute()`. Mail goes to Nodemailer's stream transport, which keeps the message as it would go over the wire.

All fourteen tests are there. Two say less than their sentence in the SPEC, as in the Express implementation:

- **Test 10** shows that a failing report job leaves the report queued with `runs = 0`. It does not show the job system running it again, because with the library's defaults it does not: a job that throws is failed, not retried (`maxRetries` is 0). A job whose *process* dies is run again; that is the kill test's subject, not a unit test's.
- **Tests 10 and 14** see a failure as the handler or the job rejecting, where the server would answer `500` and the worker would fail the job.
