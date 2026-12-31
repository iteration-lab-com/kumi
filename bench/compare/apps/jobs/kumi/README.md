# The jobs app in Kumi

The app of [../SPEC.md](../SPEC.md), written the way [AGENTS.md](../../../../../AGENTS.md) says to write a Kumi app, with the `kumi` CLI of this repository.

```
kumi.toml                       name, schema, seed for the property tests, fixtures, three invariants
schema.sql                        a copy of ../schema.sql (the harness checks the database it produces)
seed.sql                          a few rows for `kumi serve` and the property tests
layouts/main.html                 the page shell of the one page
scripts/health/ping/              GET /ping
scripts/accounts/signup/          POST /signups                  queues accounts/welcome
scripts/accounts/welcome/         job: the welcome mail, then welcomed = 1
scripts/accounts/sweep/           job on `schedule = "every 5s"`: the sweep
scripts/reports/request/          POST /accounts/:id/reports     queues reports/compute
scripts/reports/compute/          job: the report's numbers
scripts/reports/show/             GET /reports/:id
```

Each script is a `spec.toml` (route, input rules, queries, examples) and a `body.rs` of four to thirteen lines. Everything else is generated.

## The job system

**Kumi's own**, the only one it has: a queue (`kumi_jobs`), an outbox for mail (`kumi_outbox`) and the schedules (`kumi_schedules`) are tables in the app's database, worked off by one worker thread inside the server's process ([docs/deploy.md](../../../../../docs/deploy.md), "Jobs and mail" and "Scheduled jobs"). There is no second process, nothing to install and nothing to configure, so there is no alternative to name: a Kumi app that needs more workers runs more server processes on a PostgreSQL database.

What the documentation promises, and `bench.json` repeats under `promises`:

- **A job's effects happen exactly once.** Its writes, the mail it queues and the mark that it is done are one transaction; a worker claims a job before running it. A server killed in the middle of a job leaves a claim that the server started again releases at its start (it holds the lock of the database file, so the claim's owner is known to be gone), and the job runs again from the start with nothing of the interrupted run committed.
- **Queueing is part of the request's transaction.** `cx.jobs.…` and `cx.mail.send` store rows in the transaction of the script that calls them.
- **Mail is at least once.** A message is sent after the transaction that queued it has committed, and marked sent afterwards. A server that stops between the two sends it again when its claim runs out, a minute later.
- **A schedule's missed times run once.** After downtime a scheduled job runs once at the start, however many of its times passed.
- **No polling.** The worker sleeps until a request stores work or a schedule is due, which is why a job starts within a millisecond of its request's commit.

## How it was set up

```
kumi init kumi
kumi new health/ping --kind page
kumi new accounts/signup --kind action
kumi new accounts/welcome --kind job
kumi new accounts/sweep --kind job
kumi new reports/request --kind action
kumi new reports/compute --kind job
kumi new reports/show --kind page
```

then the specs and bodies were filled in, with `kumi show <script>` to see what each body can use and `kumi test` to check.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `kumi build --release` → `.kumi/release/compare`, one binary |
| `run.sh` | that binary with `KUMI_DEV=1`, `KUMI_ADDR=127.0.0.1:$PORT`, `KUMI_DB=$DB`, and mail by SMTP: `KUMI_MAIL=smtp`, `KUMI_SMTP=$SMTP_HOST:$SMTP_PORT`, `KUMI_MAIL_FROM=welcome@example.com` |
| `test.sh` | `kumi test` |
| `check.sh` | `kumi check` |
| `quick.sh` | `kumi test --quick --json`: a quick answer after an edit that is not the verdict (the interpreter runs the examples and the property tests while the compiler type-checks). Timed beside `test.sh`, never compared |
| `seed.sh` | starts the binary once with `KUMI_SEED`, because a Kumi server creates its own database |

There is no `run-all-cores.sh`: the server already uses every core it is given for requests, and it has one worker whatever the machine.

`env.sh` points the scripts at the CLI (`target/release/kumi` of this repository, built by the `prepare` step in `bench.json`) and moves Kumi's cache from `~/.cache/kumi` into `.cache/` here, so the harness can delete it for the cold build without touching the cache of other projects on the machine.

`seed.sh` does one thing the invoice app's does not. A server that has run remembers when its schedule is next due, and a later start would count the time in between as missed and run the sweep at once. So that every measured start is a first start for the schedule too, as it is for the other implementations (whose queue tables are empty until their server runs), the script starts the server just after a 5-second mark, stops it before the next, and deletes the one row in `kumi_schedules`.

## Choices, and where they matter for the numbers

- **`KUMI_DEV=1`.** The SPEC's authentication is the header `x-kumi-actor: <account id>:user`. Kumi reads that header only in development mode; in production it reads a signed session cookie. So the server is the production build started with the development switch, as in the invoice app.
- **Nothing is tuned.** No setting beyond those in the table above.
- **SQLite settings** are the runtime's own: WAL, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`. It also sets `temp_store=MEMORY` and `cache_size=-500` (`-2000` on the one write connection). Server readers on databases over 8000 KiB start with a four-page cache and request `mmap_size=33554432` once busy (16 calls within a second, between transactions). It enables SQLite's query planner stability guarantee (`SQLITE_DBCONFIG_ENABLE_QPSG`), under which a statement keeps the plan it has before any value is bound. It is there because the statement cache clears a statement's bindings, and without the setting SQLite then plans a statement by key again on every call. What it costs: a `LIKE` or `GLOB` whose pattern is an argument does not use an index. Kumi compiles SQLite at `-Os` with `SQLITE_DEFAULT_MEMSTATUS=0` (no process-wide memory statistics) and `SQLITE_DEFAULT_PCACHE_INITSZ=0` (page-cache pages allocated on demand). How the runtime writes is its own too, in every app, and is not SQLite's default behaviour: one connection does every write transaction, with writers waiting in arrival order; checkpoints run on a thread of their own behind the writers (started every 1,000 log pages, SQLite's own interval), and the log is started over at most about once a second; once the log holds 2,000 pages that no checkpoint has seen, writers are slowed (100 to 500 microseconds a turn) so that they do not outrun the disk. After a power failure the last commits can be missing in either case, which is what `synchronous=NORMAL` means: up to 1,000 log pages of them with SQLite's own checkpoints, a few thousand pages with Kumi's (the database is whole either way, and a crash of the server alone loses nothing). `KUMI_SQLITE_CHECKPOINT=inline` gives SQLite's own checkpoints back; the benchmark does not set it. `docs/how-it-works.md` and `docs/deploy.md` describe all of it.
- **The email rule is three lines of the body.** `[input]` gives the length and the trimming; "exactly one `@` with text on both sides" has no input rule, so `body.rs` checks it and returns the built-in `invalid`. Lower case is `to_lowercase()` in the body.
- **Taken is looked up, not caught.** The script asks for the email first and returns `taken`; it does not read meaning into a failed insert. Two sign-ups with one address at the same moment cannot both pass on SQLite, where a script that writes holds the write lock from its first statement.
- **The welcome job stores the mail and sets `welcomed` in one transaction.** That is the only way a Kumi job can send mail: `cx.mail.send` puts the message in the outbox, and the worker sends it after the commit. So `welcomed = 1` means "the mail is on its way", a moment before it arrives, not after as the SPEC's wording has it. The harness waits for both.
- **The report job is three statements in the job's transaction**: the report's account, the count and sum in one query, the update with `runs = runs + 1`.
- **The sweep is `schedule = "every 5s"`**, counted from midnight UTC: at seconds 0, 5, 10, ... of every minute.
- **Three invariants** in `kumi.toml` are checked after every example and during each script's property test: a report is done exactly when it has its numbers; a report that never ran is queued; emails are stored trimmed and in lower case.

## Tests

`kumi test` runs 23 examples and 7 generated property tests (64 generated calls per script). The SPEC's fourteen tests map onto the examples like this:

| SPEC test | Example |
|---|---|
| 1 | `health/ping`: answers without a caller |
| 2 | `accounts/signup`: stores the account trimmed and in lower case, not yet welcomed, and queues one welcome job |
| 3 | `accounts/signup`: an email that is taken is refused, and nothing is stored or queued |
| 4 | `accounts/signup`: rejects a blank name; an email without an @; an email with nothing on one side; a name of 101 characters |
| 5 | `accounts/welcome`: sends one mail with the recipient, subject and text of the specification, and sets welcomed |
| 6 | `reports/request`: stores the report queued with runs = 0 and queues one report job |
| 7 | `reports/request`: a report of another account is not found and queues nothing; a signed-out caller gets 401 |
| 8 | `reports/compute`: sets the number of orders, their sum, done, done_ms and runs = 1 |
| 9 | `reports/compute`: run a second time for the same report it leaves the same numbers and runs = 2 |
| 10 | **not written**, see below |
| 11 | `reports/show`: shows a queued report; a done report with its numbers; another account's report is not found |
| 12 | `accounts/sweep`: marks exactly the accounts last seen before the cut-off and records one row with their number |
| 13 | `accounts/sweep`: a second sweep marks none and records a row with 0 |
| 14 | **not written**, see below |

## What Kumi could not express

- **A custom mail header.** `cx.mail.send` takes a recipient, a subject and a text. The welcome mail has no `X-Account` header, and the harness's sink tells Kumi's mails apart by their recipient (`"cannot": {"mail_header": …}` in `bench.json`). The sender is the server's setting (`KUMI_MAIL_FROM`), not the script's.
- **Tests 10 and 14** (a job, or a request, in which a statement fails after an earlier one succeeded). An example can expect a success, a declared error, `invalid` or `unauthorized`. It cannot make a statement fail and so cannot show the rollback, which is the runtime's behaviour for every script and is tested in the framework's own suite, not here.
- **A missing input in an example** (test 4's missing name). An example must give every required input, so the example uses a blank name; the harness sends the request without the field and checks the 422.
- **A mail test that sees the sender and the headers** (test 5). `mail_contains` looks at the recipient, the subject and the text of a queued message.
- **Workers are not configurable**, and jobs run one at a time. With jobs that wait on other services, one slow job holds up the queue; the SPEC's jobs are too small to show it.
- **A GET that only answers JSON.** A GET is a page and needs a `view.html` and, for a page with a title, a layout, even when every caller asks for JSON. `/ping` and `/reports/:id` have small views for that reason.
- **A seed file with its own transaction.** `KUMI_SEED` is loaded inside the transaction that creates the database, so `seed.sh` strips `BEGIN;` and `COMMIT;` from the shared seed.
