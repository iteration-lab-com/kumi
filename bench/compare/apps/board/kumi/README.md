# The live board in Kumi

The app of [../SPEC.md](../SPEC.md), written the way [AGENTS.md](../../../../../AGENTS.md) says to write a Kumi app, with the `kumi` CLI of this repository. The board is a live page: the framework's own way of pushing changes to an open page.

```
kumi.toml                       name, schema, seed for the property tests, two invariants
schema.sql                        a copy of ../schema.sql (the harness checks the database it produces)
seed.sql                          a few rows for `kumi serve` and the property tests
layouts/main.html                 the page shell, with the element that is replaced on a push
scripts/health/ping/              GET /ping
scripts/boards/show/              GET /boards/:id            JSON, HTML or the event stream, by the Accept header
scripts/boards/update_task/       POST /boards/:id/tasks/:task_id
```

Each script is a `spec.toml` (route, input rules, queries, examples), a `body.rs`, and for pages a `view.html`. Everything else is generated, the pushing included: no line of this app opens a stream, keeps a list of watchers or publishes a change.

## How updates are pushed

This is what [AGENTS.md, "Live pages"](../../../../../AGENTS.md#live-pages) and [docs/how-it-works.md, "The live-page protocol"](../../../../../docs/how-it-works.md#the-live-page-protocol) describe.

- **One line makes the page live**: `watch = ["boards.id = input.id", "tasks.board_id = input.id", "users"]` in `scripts/boards/show/spec.toml`. The page is rendered again and pushed when a committed write touches the board's own row, a task of this board, or any user (the assignee's name comes through a join, and a key must be a column of the watched table itself, so the whole `users` table is watched; nothing writes to it here). `live = true` would also work and would push to every open board when any task changes, which the SPEC forbids.
- **The writer declares nothing.** `update_task` updates a task and the board's version; the runtime sees which rows the committed transaction touched and wakes the pages that watch them.
- **The stream is the page's own address** with `Accept: text/event-stream`. A signed-out caller gets `401` instead of a stream, because the page itself refuses them.
- **The first update on a connection is the whole page**: `event: html` with the document as `data:` lines, about 8.8 KB for a board of 60 tasks. **Every later update is what changed**: `event: patch`, replacements against the page that connection was sent before, cut at tag boundaries. A new title is about 50 bytes: where it goes, and the title. The page's script (`/_kumi/live.js`, 948 bytes, the framework's own) keeps the page as text, applies the replacements, and replaces the content of `<main data-live>` when it differs.
- **One render serves every watcher of a board.** `scripts/boards/show/body.rs` never reads who is calling, so the generator marks the page as the same for every caller (`kumi show boards/show` says so), and a change of a board with N watchers is one render and one patch, written N times. Every watcher is still checked when their stream opens: the page runs for them once then. A page that used `cx.actor` would be rendered once per watcher.
- **The connection that writes pushes the board itself**, on its own thread, after its response and before its next request is read: a board here has ten watchers, and a page with at most 32 is pushed by whoever changed it, under a lock of the board's streams, so two writers on one board never send a watcher an older state after a newer one. That is also why the writes per second with watchers attached are far below what the same app answers without them: the time a push takes is paid by the connection that caused it.
- **Larger audiences are pushed in rounds by one thread and its helpers** (the 100, 1,000 and 10,000 watchers of one board in the fan-out measure). After a round the server pauses for as long as the round took, at most 5 ms; changes in that time are one push, and a watcher that falls behind gets the whole page as it is now. A connection that writes waits for that push before its next request is read, 20 ms at most.
- **No limit is raised.** `KUMI_MAX_LIVE` (100,000 open live pages) and `KUMI_MAX_LIVE_PER_CALLER` (64 per signed-in caller) are the defaults.

## How it was set up

```
kumi init kumi
kumi new health/ping --kind page
kumi new boards/show --kind page
kumi new boards/update_task --kind action
```

then the specs, bodies and the view were filled in, with `kumi show <script>` to see what each body can use and `kumi test` to check.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `kumi build --release` → `.kumi/release/compare`, one binary |
| `run.sh` | that binary with `KUMI_DEV=1`, `KUMI_ADDR=127.0.0.1:$PORT`, `KUMI_DB=$DB` |
| `test.sh` | `kumi test` |
| `check.sh` | `kumi check` |
| `quick.sh` | `kumi test --quick --json`: a quick answer after an edit that is not the verdict (the interpreter runs the examples and the property tests while the compiler type-checks). Timed beside `test.sh`, never compared |
| `seed.sh` | starts the binary once with `KUMI_SEED`, because a Kumi server creates its own database |

There is no `run-all-cores.sh`: Kumi has one process and uses the threads it is given. `env.sh` and `KUMI_DEV=1` are as in [the invoice app](../../invoices/kumi/README.md), which gives the reasons.

## Choices, and where they matter for the numbers

- **Nothing is tuned.** No environment variable beyond the three in `run.sh`.
- **Three statements for a change**, in the one transaction every call is: find the task by `id` and `board_id`, update it, `UPDATE boards SET version = version + 1 … RETURNING version`.
- **The three columns are one list.** `view.html` writes the three headings and then every task once, in order of id, with its status as a class; the stylesheet in the layout puts each class into its column (a CSS grid with dense flow). See below for why.
- **The title's rule is declared in `[input]`** (`min = 1, max = 200, trim = true, optional = true`), and the edit marker is on that line of `spec.toml`.
- **Two invariants** (`kumi.toml`): every task is in one of the three columns, and no task has a blank title. They are checked after every example and after each script's property test.

## Tests

`kumi test` runs 15 examples and 3 generated property tests (64 generated calls per script). The SPEC's twelve tests map onto the examples like this:

| SPEC test | Example |
|---|---|
| 1 | `health/ping`: answers without a caller |
| 2 | `boards/show`: has the board with its version and its tasks in order with the assignee |
| 3 | `boards/show` and `boards/update_task`: a signed-out caller gets 401 |
| 4 | `boards/show`: a board that does not exist is not found |
| 5 | `boards/show`: the page escapes a title and has the three column headings |
| 6 | `boards/update_task`: changing the status returns the task and version 1 |
| 7 | `boards/update_task`: changing the title stores it trimmed and leaves the status alone |
| 8 | `boards/update_task`: a task of another board is not found and nothing changes |
| 9 | `boards/update_task`: rejects an unknown status; a blank title; a blank title next to a good status; a change with neither field |
| 10, 11 | `boards/update_task`: a change is pushed to the open pages of that board and of no other (`pushes`: what the change wakes, by the database's own change tracking; no stream is read) |
| 12 | `boards/update_task`: a failure after the task is updated leaves the task and the version as they were and pushes nothing (a trigger in the example's seed makes the update of the version fail) |

## What Kumi could not express

- **Reading the update in a test.** Tests 10 and 11 state which open pages a change must push and which it must leave alone, and the generated test checks that against what the database reports as changed. No test of this app opens a stream and reads what arrives; the harness does, before it measures, and the framework's own tests do for the mechanism.
- **Three lists from one query in a template.** A template has no conditions on values, and everything a page puts into `[output]` is in its JSON, whose shape the SPEC fixes (`board`, `tasks`). So the page cannot have a list per column without changing the JSON; it writes one list and lets the stylesheet make the columns.
- **A first update that is small.** The first update on a connection, and an update to a watcher that fell behind, is the whole page.
- **A seed file with its own transaction**, as in the invoice app: `seed.sh` strips `BEGIN;` and `COMMIT;` from the shared seed.

**SQLite settings** are the runtime's own: WAL, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`. It also sets `temp_store=MEMORY` and `cache_size=-500` (`-2000` on the one write connection). Server readers request `mmap_size=33554432` only when the database exceeds 8000 KiB on connection setup. It enables SQLite's query planner stability guarantee (`SQLITE_DBCONFIG_ENABLE_QPSG`), under which a statement keeps the plan it has before any value is bound. It is there because the statement cache clears a statement's bindings, and without the setting SQLite then plans a statement by key again on every call. What it costs: a `LIKE` or `GLOB` whose pattern is an argument does not use an index. Kumi compiles SQLite at `-Os` with `SQLITE_DEFAULT_MEMSTATUS=0` (no process-wide memory statistics) and `SQLITE_DEFAULT_PCACHE_INITSZ=0` (page-cache pages allocated on demand). How the runtime writes is its own too, in every app, and is not SQLite's default behaviour: one connection does every write transaction, with writers waiting in arrival order; checkpoints run on a thread of their own behind the writers (started every 1,000 log pages, SQLite's own interval), and the log is started over at most about once a second; once the log holds 2,000 pages that no checkpoint has seen, writers are slowed (100 to 500 microseconds a turn) so that they do not outrun the disk. After a power failure the last commits can be missing in either case, which is what `synchronous=NORMAL` means: up to 1,000 log pages of them with SQLite's own checkpoints, a few thousand pages with Kumi's (the database is whole either way, and a crash of the server alone loses nothing). `KUMI_SQLITE_CHECKPOINT=inline` gives SQLite's own checkpoints back; the benchmark does not set it. `docs/how-it-works.md` and `docs/deploy.md` describe all of it.
