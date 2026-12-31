# The built-in dashboard

Kumi has a small dashboard under `/_kumi/`: its data, its scripts and how they have been doing, the job queue, schedules, the mail outbox, the runtime's log lines and the migrations the database has had. It is part of the app's own binary and reads the app's own database, so there is nothing else to run. Development builds always have it; a release has it when `kumi.toml` says so.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="media/dashboard-overview-dark.png">
    <img alt="Kumi built-in /_kumi/ dashboard overview" src="media/dashboard-overview-light.png" width="720">
  </picture>
</p>

<p align="center">
  <img alt="Inline cell editing in /_kumi/data pushing live SSE updates to an open page in realtime" src="media/dashboard-realtime-demo.gif" width="720">
</p>

It is off until you turn it on.

## Turning it on

A release carries the dashboard only when `kumi.toml` asks for it, so an app without one is smaller by all of it:

```toml
[ops]
dashboard = true
```

That brings the call log and replay with it, which its pages show. Then one environment variable, read once per process:

| `KUMI_DASHBOARD` | Who gets in |
|---|---|
| not set | Nobody. Under `KUMI_DEV=1` on a loopback address (which is what `kumi serve` runs): everyone on this machine. |
| `role:admin` | Signed-in actors whose role is `admin`. Several roles: `role:admin,support`. |
| `off` | Nobody, also under `kumi serve`. |

Anything else is not guessed at: the dashboard stays off, and the first request under `/_kumi/` writes a log line saying what to write instead.

The role is the one your own sign-in script gives a session (`cx.session.sign_in(user.id, &user.role)`). The dashboard has no login of its own: sign in to the app, then open `/_kumi/`.

**Everyone else gets a plain 404**, the same response as for any path the app does not have, for every address under `/_kumi/` and every method. Nothing tells a visitor, or a signed-in user without the role, that the dashboard is there. When it is off, none of its code runs: a request to any other path never reaches it either way. A release built without it answers the same 404, and a server started with `KUMI_DASHBOARD` then says at `warn` that the key is missing.

In development mode with no setting, the dashboard answers only requests whose `Host` is `localhost`, `127.0.0.1` or `[::1]`. The `x-kumi-actor` header follows the same rule (a loopback listen address and a loopback `Host`), so a web page that points a name of its own at `127.0.0.1` gets neither the dashboard nor an actor of its choice. Under such a host name development mode still lets any request name its own actor, so do not put a development server on the internet, with or without the dashboard.

## What it shows

| Page | What is on it |
|---|---|
| **Overview** | The app's name and database, how many scripts, jobs and schedules it has, calls and errors in the last hour (when the call log is on), jobs waiting and failed, mail waiting and failed, and the latest log lines at warning level or above. |
| **Data** | The app's tables, then the runtime's own `kumi_` tables. A table shows its columns with their types and fifty rows a page; click a column to sort by it, filter on one column (`=`, `≠`, contains, starts with, `>`, `<`, is NULL, is not NULL). |
| **Scripts** | Every route and job: method and path, who may call it (`public`, `user`, `role:<name>`), or the schedule. A script's page adds its `doc` sentence. With the call log on: calls, errors, median and 95th-percentile time over the last hour and the last 24 hours. A script's page lists its recent calls with status, error code, caller and duration, all of them or only the errors. |
| **Jobs** | The queue: failed (with the error and the number of attempts), waiting, recently done. Every schedule with its text, next run, last run and how that run went (`not known` when the queue row of that run was deleted). |
| **Mail** | The outbox: failed with the error, waiting, recently sent. A message can be read in full. |
| **Logs** | The last 500 lines the runtime wrote since the process started, filtered by level and source, refreshed every three seconds unless paused. |
| **Migrations** | What has been applied to this database, when, and how (`run`, `created`, `baseline`). |
| **Sessions** | The users whose sessions were ended in the last 30 days, and a button that ends one user's sessions by their id: every cookie given out for them before then stops counting and the live pages opened as them end. In an app that does not check for ended sessions (no script calls `cx.session.end_all` and `KUMI_SESSION_ENDS` is not set) the page says so and has no button. |
| **Audit** | Every change made through the dashboard. |

Script statistics need the call log: start the server with `KUMI_CALL_LOG=1` ([deploy.md](deploy.md#the-call-log)). Without it the pages say so.

All times are UTC.

## What it can change

Everything else is read-only. These are the only changes, and each is a form post:

- **Add, change or delete a row** in one of the app's tables. Changing and deleting need a primary key; a table without one can only be added to. A changed row is written with only the columns that differ. In the table view, double-clicking any non-key, non-generated cell edits that value inline (`POST /_kumi/data/cell`), writes the audit trail, and immediately pushes updates to open live pages without leaving the table.
- **Run a failed job again** (it gets its five attempts back, starting now) or **delete it**.
- **Run a schedule now**, without moving its next due time. As at its due time, nothing is queued while its last run is still waiting.
- **Send a failed message again.**

A job or a message that is set going again starts over: its count of attempts and the error of those attempts are cleared together, and the audit trail keeps the error.

These buttons act on what the worker gave up on, and a button that changes nothing never answers like one that did. A change answers `303` back to the page, with a line that says what was done. A request for an id the queue or the outbox does not have answers `404`. A request for a job that has finished or is still waiting, a message that was sent or is still waiting, or a schedule whose last run still waits (the page was stale, or the button was pressed twice) answers `409` with what state it is in and "Nothing was changed". Neither writes to the audit trail. A row form saved with nothing altered goes back to the row with a note that nothing was changed, and is not audited either.

The runtime's own tables (every table whose name starts with `kumi_`) are shown and never changed through the data forms: the buttons above are the only way the dashboard touches them.

A change to a table wakes the live pages that watch it, exactly as a script's write does.

A row edited here is written **as typed, past your scripts**: no input rules, no role check beyond the dashboard's own, no invariants from `kumi.toml`. The database's own constraints (`NOT NULL`, `CHECK`, foreign keys, types) still apply, and what they refuse is shown on the form with what you typed. Treat it as the tool for fixing a row by hand, not as an admin interface for your users: that is a script with a contract.

### How values are read

- An **integer** column takes a whole number. On SQLite, which would store anything, other text is refused; PostgreSQL judges it itself.
- A **boolean** (PostgreSQL) takes `true` or `false`.
- **Other types** (decimals, dates, timestamps, JSON, UUIDs) are written as the database writes them, such as `2026-02-03 04:05:06+00`, and the database converts them.
- An **empty box** means: the default, when adding a row to a column that has one or that the database numbers; otherwise NULL, when the column allows it. A text column that allows NULL has a "NULL when empty" tick, because there an empty text is a value too.
- A generated column is shown and never written.

## The audit trail

Every change is recorded in the table `kumi_audit`, in the same transaction as the change itself, so there is no change without its record and no record of a change that was rolled back.

| Column | |
|---|---|
| `id`, `at_ms` | A running number and the time. |
| `actor_id`, `actor_role` | Who, from the session. Empty for changes made in development mode without a signed-in actor. |
| `action` | `insert`, `update`, `delete`, `job.retry`, `job.delete`, `schedule.run`, `mail.retry`. |
| `tbl`, `row_key` | The table, and the row's primary key as JSON: `{"id":42}`. |
| `before_json`, `after_json` | The whole row before and after, as JSON. A delete has no after, an insert no before. |

The table is created the first time something is changed, by the same statement on SQLite and PostgreSQL. It is never trimmed: it grows by one row per change, each holding up to two copies of the row. The Audit page lists it newest first and summarises each change as the columns that differ.

## Requests from other sites

A dashboard that can edit any row is the most valuable thing in the app to forge a request to, so it does not rest on one defence:

- **Nothing changes on a GET.** Addresses that change something answer `405` to anything but a POST.
- **Every form carries a token** bound to the session: an HMAC, keyed with `KUMI_SECRET`, over the session cookie. Another site cannot read the dashboard's pages, so it cannot learn the token, and without the secret it cannot compute one. A post without the right token is refused with `403` before anything is read from the database. The server's own rule (a non-GET request with the session cookie and an `Origin` header for another host is refused) still runs first, and the session cookie is `SameSite=Lax`; the token covers what those leave open: a browser or proxy that sends no `Origin`, and development mode, where there may be no cookie at all.
- **In development mode** the token also depends on a value made up when the process started, because the secret may be the built-in default. Forms opened before a restart have to be reloaded.
- **Table and column names never come from the request.** A name in a request is compared with the names the database's catalog returns; what goes into SQL is the catalog's own spelling, quoted. A name the catalog does not have is refused before any statement mentions it. Values are always bound parameters.
- Pages are sent with `Cache-Control: no-store`, and with the same `Content-Security-Policy` as the rest of the app, so the dashboard's one script is a file, not inline.

## Weight

The pages are server-rendered HTML with plain links and forms, and work without JavaScript. One stylesheet (4.1 KB) is fetched once and kept; one script of 440 bytes is loaded only by the pages that refresh themselves (Overview, Jobs, Mail, Logs). Nothing is compressed. On the example app:

| Page | HTML, bytes |
|---|---|
| Overview | 1,871 |
| Data: the list of tables | 2,909 |
| Data: `invoices` (9 columns, 3 rows) | 3,905 |
| Data: one row's form | 3,366 |
| Scripts (19 scripts, call log on) | 7,634 |
| One script with 5 recent calls | 4,426 |
| Jobs | 2,361 |
| Mail | 1,580 |
| Logs | 1,535 |
| Migrations | 1,128 |
| Audit (one change) | 1,837 |

A table page grows with its rows: a full page of fifty rows of a five-column table is 14.6 KB.

The dashboard adds about 0.5 MB to a release binary (the call log and replay it brings along included), and only to one whose `kumi.toml` asks for it.

## Limits

- **Not a query console.** One table at a time, one filter, one sort. There is no way to run SQL.
- **Paging stops 100,000 rows in**, and row counts stop at 10,000 ("10,000+"). Use a filter to reach a row further down. Filters on a column without an index read the table.
- **`contains` and `starts with` ignore case** and compare the value as text, so they also match numbers and dates by how they are written.
- **Views are not listed**, only tables. On PostgreSQL, tables are the ones the app's connection sees through its `search_path`.
- **Binary columns** are shown as a note of their size on SQLite and in PostgreSQL's `\x` form; they are not meant to be edited here.
- **Line breaks** typed into a form are stored as a single line feed, including in a value that used to hold carriage returns.
- **The log page holds what is in memory:** the last 500 lines of this process. Older lines and other processes' lines are wherever stderr goes.
- **A role is read from the session cookie,** which lasts thirty days. Taking the role away from a user in your own table does not sign them out of the dashboard; changing `KUMI_SECRET` signs everyone out.
- **With several server processes** on one PostgreSQL database, each process shows its own log lines, and the call log's last second of calls may still be in another process's memory.
- **No roles within the dashboard.** Whoever gets in can read every table, including whatever your app stores about its users, and change any row.
