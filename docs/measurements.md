# What was measured

Every number kumi publishes about itself outside the comparison with other frameworks (that one is generated into the [README](../README.md#how-fast) from `bench/compare/results`), with the machine and the method. A number here is what was measured there and then: on another machine, or the same one under other load, it will be another.

## The edit loop

Measured on a generated app of 300 scripts in 12 shards (1,200 tests), on a 6-core AMD Ryzen 5 3600 running other work at the time. `bench/gen_scale.py` generates the app.

| Step | Time |
|---|---|
| Check everything, nothing cached | 1.02 s |
| Run all 1,200 tests, nothing cached | 2.47 s |
| Build the server binary, nothing cached | 1.97 s |
| Edit one script, then check | 0.35 s |
| Edit one script, then run its shard's tests | 0.65 s |
| Edit one script, then rebuild the server | 0.64 s |
| Nothing changed: check or test | 0.20 s |
| The same code checked out at a new path: test | 0.18 s |
| Ten agents in ten checkouts, each editing a different shard and running the tests at once | 2.7 s for all ten |

The server for those 300 scripts is one 5.8 MB binary that idles at 6 MB of memory.

These numbers come from three decisions:

1. **Kumi drives `rustc` itself.** There is no cargo in the loop. A shard is one compiler call, shards never depend on each other, and they build in parallel.
2. **Every artifact is stored under a hash of exactly what went into it**, in one cache per machine. A new checkout of the same code compiles nothing, and a shard whose tests passed with the same inputs is not run again. The compiler is handed a copy of the very bytes that were hashed, so a file saved while a build runs cannot be remembered under the hash of what it used to hold.
3. **SQLite is compiled once per machine, and the runtime once per version of itself**, not once per project or per checkout.

## The quick loop

`kumi test --quick` answers two questions after an edit without building a test: how the scripts behave (kumi's interpreter runs the examples and the property tests straight from `spec.toml` and `body.rs`) and whether the code is valid (the compiler's check, as `kumi check`: everything short of linking). Neither answer is a test result, so these rows stand apart from the ones above; the compiled tests are the last column. [AGENTS.md](../AGENTS.md), "The loop", says what each command proves, and [docs/how-it-works.md](how-it-works.md#two-engines) how the interpreter is kept in step with the compiler.

Measured on the same machine while it ran other work (load average 13 to 26 on 12 threads), with a release build of the CLI pinned to 8 threads. Each figure is the median of five edits; the time is the whole command's, from start to exit.

| After an edit to one script | Behaviour known: the interpreter's line | `kumi test --quick` done: behaviour and validity | `kumi test` done: compiled tests passed |
|---|---|---|---|
| The benchmark app of `bench/compare` (4 scripts, 18 tests) | 11 ms | 85 ms | 232 ms |
| The invoicing example (19 scripts, 109 tests) | 25 ms | 124 ms | 344 ms |
| 300 scripts: the edited script's shard (25 scripts, 100 tests) | 55 ms | 265 ms | 552 ms |
| 300 scripts: the whole app | 83 ms | 261 ms | |

- What the interpreter found for a script is reused until something that script's tests read changes, so after an edit it runs the edited script only. On the 300-script app most of the 83 ms is reading and checking 300 specs and their SQL.
- With nothing to reuse (the first run, or after a change to `schema.sql` or the seed, which every script's tests read) it runs every test, on one thread: 18 tests in 18 ms, 109 in 0.17 s, 1,200 in 1.66 s. That is about what the compiled tests take to run once they are built: in either engine a test is mostly its in-memory database.
- `kumi test` prints the interpreter's line first, as preliminary (29, 43 and 87 ms after the start in the three rows), and is no slower for it: run turn about with the CLI from before this change it took 267 against 272 ms on the benchmark app, 447 against 453 ms on the invoicing example, 766 against 746 ms on the 300-script shard and 94 against 84 ms with nothing changed, all within the spread of the samples.
- Both SQLite and PostgreSQL apps support the `kumi test --quick` interpreter loop (PostgreSQL runs each test against private scratch schemas on the local server).

## What a change reaches

`kumi impact` and `kumi graph` load the app, check it as `kumi check --no-compile` does and build the graph from that, every time: nothing is kept on disk. `kumi test --affected` asks git as well.

Measured on an idle 6-core AMD Ryzen 5 3600 (2026-12-31, Kumi v0.1.37, release build of the CLI, `rustc 1.101.0`, isolated cache warmed before timing). Each figure in the first table is the median of 15 sequential runs of the whole command, from start to exit; the first row is what the others contain.

| Command | The invoicing example (25 scripts, 139 tests) | 300 scripts (1,200 tests) |
|---|---|---|
| `kumi check --no-compile` | 3.7 ms | 13.2 ms |
| `kumi impact table:invoices` | 5.1 ms | 16.2 ms |
| `kumi impact column:invoices.<column>` (`status` / `amount`) | 5.0 ms | 14.3 ms |
| `kumi graph --json` | 4.9 ms, 26 KB | 15.8 ms, 191 KB |
| `kumi check --affected --no-compile` (which scripts, and why) | 15.2 ms | 41.4 ms |

On the invoicing example (`examples/invoicing`, 25 scripts, 139 tests), `kumi graph --json` emits 49 nodes and 110 edges (100% verified, 0 unresolved). On the 300-script generated app (12 shards, 1,200 tests), it emits 312 nodes and 1,201 edges (100% verified, 0 unresolved).

What `--affected` saves depends on the change, because `kumi test` remembers what passed. Medians of five alternating edits (three for schema column additions), the four commands run turn about with a fresh edit per command:

| After | `kumi test` | `kumi test --affected` | `kumi test --quick` | `kumi test --quick --affected` |
|---|---|---|---|---|
| Invoicing: an edit to one body (`invoices/list`, 1 of 25 scripts) | 126 ms | 135 ms | 191 ms | 82 ms |
| Invoicing: a new column in `invoices` (17 of 25) | 721 ms | 690 ms | 618 ms | 199 ms |
| 300 scripts: an edit to one body (1 of 300) | 138 ms | 157 ms | 86 ms | 111 ms |
| 300 scripts: a new column in `invoices` (30 of 300) | 1.81 s | 548 ms | 129 ms | 127 ms |
| 300 scripts: an edit to one body, nothing remembered (`--fresh`, 1 of 300) | 1.86 s | 155 ms | 984 ms | 949 ms |

- After an edit to one script with a warm cache, compiled tests take about as long either way: the unchanged shards are remembered, and `--affected` adds git and graph lookup. In `examples/invoicing`, `kumi test --quick --affected` is 2.3× faster after editing `invoices/list` (82 ms vs 191 ms) and 3.1× faster after adding a column to `invoices` (199 ms vs 618 ms) because `invoices/attach` takes a `file` input that falls back to compiled tests; `--affected` skips or narrows that compiled fallback.
- `--affected` saves the most when many scripts are invalidated or nothing is remembered yet: adding a column to `invoices` in the 300-script app cuts compiled tests from 1.81 s to 548 ms (3.3× faster, compiling and running 30 scripts / 120 tests across the 12 shards instead of all 300 / 1,200), and `--fresh` after a one-body edit drops from 1.86 s to 155 ms (12.0× faster). Under `--quick --fresh`, `kumi check` still checks all 12 shards uncached, so `--affected` trims only the interpreter pass.

## On PostgreSQL

An app with `database = "postgres"` is checked and tested against a real server, which kumi creates and runs for itself from the local PostgreSQL installation. Measured on the same machine (a development build of the CLI, PostgreSQL 18.6, other work running), next to the same app on SQLite:

| Step | PostgreSQL | SQLite |
|---|---|---|
| The invoicing example (19 scripts, 109 tests): nothing changed, check or test | 0.08 s | 0.08 s |
| The invoicing example: run all 109 tests again (`--fresh`) | 0.74 s | 0.55 s |
| 300 scripts: edit one script, then run its shard's tests | 0.72 s | 0.77 s |
| 300 scripts: run all 1,200 tests again (`--fresh`) | 3.9 s | 2.5 s |
| 300 scripts: SQL checks with nothing remembered (first check, or `schema.sql` changed) | 0.40 s | 0.03 s |
| The first command on a machine, which creates the server | adds 0.7 s | |

One example takes about 3.5 ms on PostgreSQL and a property test (64 calls) about 48 ms, against 1.7 ms and 5 ms on SQLite's in-memory database: every statement is a round trip to the server. What keeps the loop as fast as it is: results of the SQL checks are remembered per query, so an unchanged query asks the server nothing; and tests reuse schemas that stay in the server, emptied between tests in one round trip, instead of creating one each (which took 15 to 40 ms). The 300-script app was converted by hand for this measurement; `bench/gen_scale.py` writes the SQLite one.

## The first run on a machine

The command compiles every app on the machine it runs on, and once per machine the runtime and SQLite: 17–23 s on an Apple M4 laptop under other load, most of it the C compiler on SQLite. With the prebuilt cache of a release (`tools/release.sh --prebuilt`), where the installed `rustc` is the one the release was made with, the first `kumi check` took 0.17–0.84 s instead.

## Landing

Landing one changed script into the 300-script app took 1.5 to 1.8 s, and 0.6 to 0.8 s when its author had already run the tests (a 10-core Apple M4 laptop running other work, debug build of the CLI, two rounds of three runs; the runs are listed in [docs/landing.md](landing.md)). Ten branches that each touch a different script land one after another without anyone rebasing. [docs/landing.md](landing.md) has the conflict codes, what it settles by itself, and how it sits beside a hosting service: the remote is where code is backed up and deploys start, not where merging has to happen.

## A server

**Measured on one machine only, and not built to stand on the internet alone.** On three cores of a Ryzen 5 3600 the example app served about 40,000 pages with four queries each per second (p99 2.6 ms at 64 connections, 34 ms at 1,024), and held 1,000 open live pages in 3 MB ([bench/load/RESULTS.md](../bench/load/RESULTS.md)). What that does not cover: SQLite has one writer at a time (p99 of a write was 30 ms with 64 clients writing at once); every ordinary connection has a thread (2,048 by default); there is no graceful shutdown; and nothing was measured over a real network or for longer than seconds.

Reads that arrive together share one snapshot of the database (2026-12-28; four hardware threads of a Ryzen 5 3600, `wrk` on four others with 64 connections, medians of 8 to 10 alternating rounds of 2 s, the build before the change against the one with it): the comparison's invoice as JSON 115,075 → 164,583 requests a second (p99 0.72 → 0.56 ms), its list 70,944 → 84,371, a ticket's page in the desk app 96,817 → 131,875, an article 68,969 → 85,477. All endpoints, and what was tried and left out, are in [docs/performance-invariants.md](performance-invariants.md).

The call log (`KUMI_CALL_LOG=1`), on the example app, same machine, `wrk` with 32 connections: a page that reads no data served 134,000 requests a second with the log off and 127,000 with it on; a page with four queries served 5,200 either way.

The dashboard is 1 to 8 KB a page on the example app, with one 4 KB stylesheet and a 440-byte script on the pages that refresh themselves; it adds 0.5 MB to a release binary whose `kumi.toml` asks for it, the call log and replay included, and nothing to any other. The live client is 948 bytes.
