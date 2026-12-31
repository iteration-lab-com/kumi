# Comparing Kumi with other frameworks

A suite of small apps, each written once per framework from one specification (and one generated app at several sizes, for what small apps cannot show), and one harness (`run.py`) that measures every implementation the same way on the machine it runs on. Results, with charts, are in [results/](results/README.md); how they moved over the runs is in [results/TREND.md](results/TREND.md).

## The suite

| App | What it stresses | State |
|---|---|---|
| [`invoices`](apps/invoices/SPEC.md) | a JSON API with one HTML page: reads, a list, a write transaction | nine implementations (eight in the main results, plus Blood); measured |
| [`board`](apps/board/SPEC.md) | a live board: a write pushed to every open page, up to 10,000 watchers | eight implementations; measured |
| [`jobs`](apps/jobs/SPEC.md) | background jobs, mail and a schedule, and what survives a kill | eight implementations; measured |
| [`content`](apps/content/SPEC.md) | a read-heavy server-rendered site: pages per second, bytes per page, time to first byte | eight implementations; measured |
| [`scale`](apps/scale/SPEC.md) | the development loop by app size: one generated app at 20, 100, 300 and 1,000 endpoints, from an edit to a check and to passing tests | eight generators, each with a six-endpoint sample; measured |
| [`desk`](apps/desk/SPEC.md) | a small support desk combining role-scoped auth, SSR HTML and JSON, indexed prefix search, live SSE streams, and transactional replies with background notifications | four implementations (Kumi, axum, Express, Hono); measured |

The eight across the full suite are Kumi, axum, Express (Node), Hono (Bun), Laravel (PHP), Laravel for Rust, Next.js and Rails, in the folders `kumi`, `axum`, `express`, `hono`, `laravel`, `laravel-rust`, `nextjs` and `rails` of each app. The `invoices` app also has a ninth implementation in `blood/` ([Blood](https://blood-lang.org/), pre-alpha `0.0.25`, pure-Blood HTTP + `bsqlite`), checked against `SPEC.md` by `verify` and runnable with `run.py --app invoices blood`.

`python3 bench/compare/run.py --list` prints the apps and frameworks as a table, and which implementation is missing where.

```
bench/compare/
  run.py                 the harness: measures, writes one results file per run
  report.py              the pages, the trend and the README block, from results files
  charts.py              the SVG charts (standard library only)
  one.lua                one request of one endpoint, for the second memory figure
  apps/<app>/
    SPEC.md              what every implementation of the app must do, and what is measured
    schema.sql           its tables
    gen_seed.py          its rows, the same on every run
    load.lua             its requests, for wrk
    app.py               what the harness must know about the app: endpoints, checks
    <framework>/         one implementation: README.md, bench.json, build.sh, run.sh, test.sh, check.sh
  results/
    <date>-<machine>.json   one file per full run, every app in it
    README.md  <app>.md  TREND.md  charts/     generated from the JSON files
  tests/                 unit tests of report.py, charts.py, the quick answer's timing and the suite's layout
```

## Running it

You need Linux, Python 3.11 or later (standard library only), [`wrk`](https://github.com/wg/wrk), `curl`, and what each implementation needs (its README says): the Rust toolchain in `rust-toolchain.toml` and a C compiler for Kumi and axum (and `rustc` for the live board's load client, which the harness builds itself), Bun for Hono, Node with npm for Express and Next.js, Ruby 3.3 or later with Bundler and its headers for Rails, nothing for Laravel (its prepare step downloads a pinned FrankenPHP binary, which holds PHP, and Composer into `~/.cache/kumi-bench-tools`, checked against their SHA-256). Laravel for Rust needs a newer Rust than the repository's, which its prepare step downloads from `static.rust-lang.org` into the same folder, checked against its SHA-256. Blood (`invoices/blood`) downloads a pinned Blood `0.0.25` toolchain and its locked first-party packages into `$KUMI_BENCH_TOOLS` (default `~/.cache/kumi-bench-tools`), checked against their SHA-256 and BLAKE3 lockfile digests.

```
python3 bench/compare/run.py                    # every app that can be measured; writes results/<date>-<machine>.json and the pages
python3 bench/compare/run.py --app invoices     # only this app (repeat --app for several)
python3 bench/compare/run.py --quick            # short runs, no cold build: a few minutes, to try a change
python3 bench/compare/run.py axum               # only this implementation, in every chosen app
python3 bench/compare/run.py --only load,edit   # only these measures: build, start, load, edit, size, code
python3 bench/compare/run.py --app scale --only load   # the scale app's sweep over the sizes alone (SCALE_SIZES=20,100 chooses them; see its SPEC.md)
python3 bench/compare/run.py --add-to bench/compare/results/<file>.json laravel nextjs   # measure only these, with that run's settings, and put them into its file
python3 bench/compare/run.py --list             # apps, implementations, gaps; measures nothing
python3 bench/compare/run.py --render           # rewrite the pages, charts, trend and README block from the JSON files; measures nothing
python3 bench/compare/run.py --try-quick --app invoices   # only time ./quick.sh after an edit and print what a run would record; no lock or pinning, runs on any system
python3 bench/compare/run.py --note "…"         # a sentence for the top of these results
python3 bench/compare/run.py --help             # durations, run counts, ports, the quiet-moment rule
python3 -m unittest discover -s bench/compare/tests   # the tests of the report, the charts and the layout
```

A full run of the invoice app's five implementations takes about an hour and a half on a shared 12-thread machine. Only a full run (every measurable app, every implementation, every measure, no `--quick`) is written to `results/`; anything else goes to `.work/last.json` and is printed. A second full run on the same day gets `-2` in its name: no results file is ever overwritten.

What the harness does for each app, in order:

1. Runs each implementation's `prepare` commands (installing the framework's own tool, downloading dependencies; not timed).
2. **Build**: deletes the implementation's build output and times `./build.sh`.
3. **Edit loop**: times the first `./check.sh` and `./test.sh` after that build, then five times each: changes the marked constant to a value never used before and times the script. The file is put back afterwards, also when something fails. Where an implementation has a `./quick.sh` (a quick answer that is not its verdict, see below), the same edit is made as often again and that script is timed twice per run: until its first part is printed, and until it ends.
4. **Size** and **code**: adds up the files to deploy and counts the hand-written lines.
5. Creates the seeded database, starts each server, and **checks its answers against the app's SPEC.md** (the app's `verify`): for the invoice app every endpoint, the exact JSON bytes, the escaped HTML, each status for signed-out callers, other users' rows, and eleven invalid bodies. One difference stops the run.
6. **Start-up**: ten starts, each timed from `./run.sh` to the first good `GET /ping`; memory is read 2 s after the first, and a second time after one request to each endpoint of the app (`one.lua` sends the first request the app's `load.lua` would). Both are reported, because the first alone does not compare like with like: some servers open their database, compile their templates or load their routes at the first request that needs them, and others, Kumi among them, before they answer anything. Neither figure is the fairer one; together they show what a server costs before and after it has done that work.
7. **Load**: for each run, implementation, setup and endpoint of the app: a fresh copy of the database, a start, 5 s of warm-up, 20 s measured with `wrk -t4 -c64`. Around the measured 20 s the harness reads the CPU time (user and system) of every process of the server's process tree from `/proc/<pid>/stat`, and keeps it with the run as seconds and as cores; the report divides it by the requests answered (**CPU per request**). The setups are the default start (`run.sh`) and, where the implementation has one, `run-all-cores.sh`; the report has a table for each, and an implementation without the second script (its default already uses every core) appears in the all-cores table with its default runs. Memory of the process tree is sampled every 100 ms. Three runs, alternating which implementation goes first. A response that is not 2xx or a socket error stops the run; after a run the app's `check_load` compares the database with the requests that were answered.
8. The app's own measures, if its `app.py` has any (`measure`).

The results file records what was measured (commits of runs before the first public release are of the private history this repository was published from, and cannot be looked up here): the commit of the checkout (and whether the framework's sources differed from it, and the tree of `crates/`), and for every app each framework's version, taken from its `versions` commands. Four files whose rival figures were carried over from an earlier run had also carried over its label for Kumi (`0.0.1`, and Rust 1.98.1 for two of them); on 2026-12-31 the labels of 2026-12-11, 12-28, 12-29 and 12-30 were set to what the recorded commit says. No measured figure changed.

Run `--quick` to prove that an implementation passes, not to produce numbers, and do not run benchmarks back to back on a machine others use.

It uses ports 18550 to 18599 on 127.0.0.1. Every process it starts leads its own session, and the harness stops the whole session by PID when a measurement ends, when a command fails, and when it is interrupted.

### On a shared machine

These hold for the whole run, whatever the number of apps: the lock is taken once, and every app is measured under the same pinning and the same quiet-moment rule.

**One benchmark at a time.** `run.py` takes an exclusive lock on `/tmp/kumi-bench.lock` for the whole run and prints "waiting for another benchmark to finish" while another process holds it. Anything else that measures on the same machine (a `wrk` by hand, another load test) must take the same lock: `flock /tmp/kumi-bench.lock <command>`. Starting the harness itself under `flock` works too. `--render` and `--list` take no lock.

**The benchmark does not take the whole machine.** By default the servers under test are pinned (with `taskset`) to a third of the machine's hardware threads, and `wrk` to as many others as it has threads (4): whole physical cores, none shared between the two. On a 12-thread machine that is 4 for the server, 4 for `wrk`, and 4 left to everything else. Builds, checks and tests run on the 8. A framework that counts the cores to size its thread pool or its workers sees 4, so "all cores" in the results means the cores the server was given; the results say which. `--server-cpus N` changes the number, `--server-cpus 0` pins nothing.

**Quiet moments.** Other work on the machine changes every number here. The harness measures how much CPU other processes use on the hardware threads the measurements are pinned to (on the whole machine when nothing is pinned: what other work does on threads no measurement runs on takes no processor time from one, though it still shares the memory and the disk), waits (up to `--calm-wait` seconds) until that is at most `--calm` cores before each measurement, and repeats a measurement during which it was more (up to `--calm-retries` times; after that the measurement counts and is marked). The rule never looks at the result. The results file records how long it waited, what it repeated, and for every single run the CPU that others used. `--calm 0` switches it off.

### Adding implementations to a run

A full run takes hours, and a framework that joins the suite afterwards should not cost them again. `python3 run.py --add-to results/<file>.json <implementation> ... [--app <app>]` measures only the implementations named, in every app of that file that has them (or the apps given), and writes them into the file:

- **The same settings, the same machine, or nothing.** Runs, durations, connections, `wrk` threads, starts, edits, the quiet-moment limit and the pinning are taken from the file, not from the command line, and so are the measures and whether the run was a `--quick` one (a results file says both; for an older one they are read from the command it records). The command stops in its first second, before it asks for the lock, if this machine's processor, cores, threads, memory or architecture are not the file's, or if the servers and `wrk` would be pinned to other hardware threads (a process started with a narrower CPU affinity than the run had is such a case).
- **An app's own measures must come out as the file's.** They are taken for the new implementations alone, each by itself, as in a run. Two of them depend on something outside a run's settings, and the command checks it in the same first second: the scale app sweeps the sizes of `SCALE_SIZES` (and `SCALE_EDITS` edits), which must be the file's; the live board watches with as many pages as the limit on open files allows, which must allow the audiences the file has (`ulimit -n`, or `LimitNOFILE` of a service). The live board measures its load client's floor anew for what it adds; the page shows the floor of the run.
- **Nothing is measured twice.** An implementation the run itself measured is refused: a column of the tables is of one run. Kumi can be added only from the commit the file was measured at.
- **What is measured is kept after every app**, in the file itself (written whole or not at all). The same command again skips what an earlier `--add-to` already added and goes on with the apps that are left. An app that fails leaves the others added and the command ends with an error that names it. The file is read again once the lock is held, so two additions that waited for each other both end up in it.
- **The file says so.** `"extended"` lists each addition: when, the command, the commit of the checkout, the implementations per app. "This run" on the results page names them, and what the addition waited for and repeated is added to the run's account of the shared machine. The date of the run and its other frameworks' figures do not change.

The implementations' `prepare` steps run first, for every app, as in a run. At the end it renders, as `--render` does for the folder the file is in; if that folder cannot be rendered (it holds other JSON files, say), the command says so and what was measured stays in the file.

A full run takes hours. Every implementation's `prepare` steps run first, for every app, so a download that fails does so in the first minute. After each app the run writes what it has to `.work/partial.json`; `python3 run.py --resume .work/partial.json` (with the same options, on the same commit) takes the apps in that file as measured and goes on with the rest. The results file names the times the run was resumed. An app that fails (a server that dies, a load run refused three times) does not stop the others: they are measured and kept, the run ends with an error that names the app, and `--resume` measures it again.

A load run in which more than one response in a thousand fails (not 2xx, or a socket error) is refused, because a framework may not be fast by answering wrongly. Fewer than that are kept as a figure of the run (`failed_responses`): a server that gives up on a few requests under contention has done that. The report takes them off before it computes anything: requests per second and CPU per request are of the responses that were answered rightly (the figure with the failed ones in it stays in the JSON file), so failing fast makes no framework look faster. A figure of runs in which responses failed is marked † in the app's tables and in the headline table, with the count under the table ("3 of 412,000 responses failed, in 1 of 3 runs"), and "This run" gives the total.

## The report, the charts and the trend

Everything under `results/` except the JSON files is generated, by `--render` and at the end of every full run, and is never edited by hand: a test (`tests/test_report.py`) fails when a page or chart in the repository is not exactly what the generator writes from the JSON files.

- `results/README.md`: the latest run: what was measured, and for each app its overview chart, its headline table and its telling charts.
- `results/<app>.md`: every table and chart of that app.
- `results/TREND.md`: each headline number of every framework over the runs.
- `results/charts/*.svg`: the charts, each in a light and a dark version.
- The block in the project `README.md` between `<!-- compare:begin ... -->` and `<!-- compare:end -->`.

Both results formats are read: the first one (one app, `"implementations"` at the top level) and the current one (`"format": 2`, every app under `"apps"`).

**What is said beyond requests per second.** Every app's page has, next to requests per second and latency:

- **CPU per request**, per endpoint and for the default start and the all-cores start: the microseconds of CPU the server's process tree used per request it answered (its CPU time over the measured part of a run, from `/proc`, divided by the requests of that run; median of the runs), and the same figure the other way round, requests per second per core it kept busy. Lower CPU per request is better; it is compared, charted and, for the app's main endpoint, followed in the trend. The main endpoint is `MAIN_ENDPOINT` in the app's `app.py`, else its first endpoint that is not the ping. A measure of an app's own that is in cores (the live board's CPU with pages open and nothing changing) is a row of the headline table too.
- **Memory three times**: 2 s after the start, after one request to each endpoint, and at the peak under load, for the default start and the all-cores start each. A server of several processes is given as its number of processes and the memory with the pages they share counted once (the sum of their `Pss`); what their resident set sizes add up to, which counts a shared page once per process, stands next to it. That is the figure a stack of five workers is compared on, so that it is not charged five times for what its workers share.

**The headline table** of an app is what the project README and the results page lead with: a row per measure that matters for it (start-up, memory after the start, peak memory, size to deploy, CPU per request on the main endpoint, each endpoint's requests per second with its p50 and p99 latency, the app's own headline measures, the edit loop), a column per framework, the best of each row in bold, and a last column that says how Kumi stands against the best other framework on that row in words and one or two significant digits ("1.2× more requests", "2.9× less memory", "level", "1.4× slower"), by the rule of the summary below. Three things keep it honest: a row is in the table for what it measures, never for how it came out; the sentence under the table counts every compared measure and names the ones without a row that Kumi is behind on; and the last column is by the one rule of the summary below. A table of Kumi and four others fits the width of a README on GitHub (rendered and looked at with eight); with more, the columns are split over two tables with the same rows: Kumi with the four that come first among the others on those rows (the most rows won, then the closest to the winner on average), then Kumi with the rest, and the last column of each is "Kumi against the best of these", the frameworks in that table. Both tables are open everywhere, so that no framework of a run is behind a fold. A measure joins the table when `metric(...)` is given a `row` (its place) in `report.py`; an app's own `headline=True` measures join without being told.

**Kumi against each framework** stands above the figures and is what a reader who came for one framework looks at: the same rows, a column per other framework, and in each cell how Kumi stands against that framework alone. It is made to fit seven columns in a README: a row's head says once which way is good ("requests per second, more is better", "less is better"), a cell where Kumi is ahead is the bare ratio in bold ("35×"), a cell where it is behind is the ratio with "behind" under it (a mark that reads without colour and cannot be taken for a direction), "level" is level, and a dash is a figure one of the two does not have. Nothing is left out for being behind.

**The overview chart** draws Kumi against the best other framework of the run, on every row of the table: a bar to the right, in Kumi's colour, for how many times better Kumi is, or to the left, in grey, for how many times worse, on a log axis around 1× so that equal lengths are equal ratios, with the ratio in words at the end of the row. A row that is level has a ring on the line and no bar. **The chart under it** is the same against each framework: for the four rows that say most about a server (requests per second and CPU per request on the main endpoint, peak memory, start-up, then an app's own headline measures) a bar per framework under the name of the measure.

**Charts** are drawn by `charts.py` from the same numbers as the tables, with no library and no clock or random number in them: the same JSON gives the same bytes. Their rules, which the tests check:

- Bars start at zero on a linear axis. Every axis ends with its unit. Every bar has its number next to it.
- The lowest and the highest run are a thin line with end caps across the end of the bar, wherever the results have single runs.
- One colour per framework, the same in every chart and for good (`FIXED_SLOTS`; a framework without a fixed one gets its colour once per run, so it has the same in the charts of every app), and the same order of frameworks in every panel, the framework under test first. Text is never in a framework's colour. Each colour has a contrast of at least 3:1 against the light and against the dark background.
- **Where one value dwarfs the others** (two or more values of a panel under a fifth of the largest), a second panel directly below repeats the small ones on an axis of their own, again linear and from zero, and writes out the values that are beyond it. Nothing is clipped and no axis is broken.
- **Latency** is drawn on a log axis: dots, one axis shared by all endpoints, and "log scale" in the title. It spans three orders of magnitude between endpoints and frameworks, and a bar has no meaning on a log axis.
- **A number over the sizes of an app** (the scale app) is the one line chart: one line per framework, a point per size, both axes logarithmic and "log scale" in the title. Each line ends with its framework's name and its last value; every value is in the table under the chart.
- **A quick answer is drawn as a second mark of its framework, never as a framework**: in the edit chart a bar in a lighter shade of the framework's colour directly under the bar of its tests, with its label above it in the plot ("Kumi, quick: interpreter + type check, not the verdict"); in the scale app's line chart a dashed line with rings for points. The subtitle says which mark is the verdict. Results files without the measure give the charts they always gave.
- **The overview** is the one chart of ratios and the second on a log axis, with "log scale" in its title: its bars start at 1×, where Kumi and the best other framework are equal.
- **The charts in the project README are small ones**: the same bar charts drawn 404 wide instead of 540, so that two stand side by side in a README on a wide screen and one fills a phone, at a text size that is still read there. A small chart keeps every bar and its number and leaves the axis labels, the second panel for small values and the caption to the full chart on the app's page. They are the app's two headline charts, the CPU per request and the memory.
- Each full chart says in a caption which app, which day and which machine.

**Light and dark.** A page embeds a chart as a `<picture>` with a `prefers-color-scheme: dark` source and the light version as its image. GitHub's Markdown renderer keeps that element and wraps it in its own `<themed-picture>`, which follows the viewer's GitHub theme. Each chart also paints its own background, so that it stays readable where a renderer ignores `<picture>` and shows the light one on a dark page.

**The summary** (behind, level, ahead) compares Kumi with the best other implementation on each measure: more than 10% better is ahead, more than 10% worse is behind, anything between is level. One rule for both directions, losses listed first. A quick answer is never one of those measures: the row compared is the framework's real tests, and the quick figures stand on a line of their own under the summary, "Not counted above, because a quick answer is not a verdict".

**The trend** has one section per machine and setting (the processor, its cores, threads and memory, the number of hardware threads the servers were pinned to, the connections). Runs of different machines are never put on one line: `report.trend_points` raises an error if they are mixed. In its charts each framework is drawn against its own first run on that machine (= 100 %), because the frameworks differ by far more than any change between two runs; the values are in the table under each chart, with the Kumi commit and every framework's version per run. A chart appears with the second run on a machine.

## Fairness rules

These are what a reader should hold the benchmark to. Every app's SPEC.md adds its own.

1. **Same work.** Same schema, same rows, same requests, same SQLite settings (WAL, `synchronous=NORMAL`, foreign keys on, nothing else that changes speed). The harness verifies every implementation's answers before measuring and its database after the write run, so none can be fast by being wrong.
2. **Each framework as its own documentation says.** Production mode, mainstream libraries, the structure a team would ship. Each implementation's README gives a reason for every choice. Nothing is tuned beyond the documentation, and that includes Kumi.
3. **Every reasonable advantage to the others.** Where a real team would turn something on (link-time optimisation, a single SQLite writer, a pool sized by the library), it is on. Where a choice costs on one measure and pays on another, both are shown.
4. **Cold means cold.** A cold build starts with no build output and no framework cache, and with compiler caches shared between projects switched off. Downloaded dependencies stay.
5. **Structural advantages are measured as they are and explained next to the number.** Kumi caches test results by content, so "edit to tested" reruns only what changed; the report says so. A faster answer that is not a test result (Kumi's `kumi test --quick`) is measured and shown next to the framework's real tests, named as what it is, and is never the figure that is compared.
6. **Losses are reported like wins.** The generated report lists where Kumi is behind before it lists where it is ahead, by the same rule for both.
7. **Everything is in the results file**: the machine by its hardware, the commit and every version, every command, each single run, and how busy the machine was during it.
8. **What a framework cannot express is said, not worked around.** See the notes in each `bench.json` and the last section of each SPEC.md.
9. **The apps are not chosen to suit Kumi.** Each SPEC.md ends with what Kumi has no good answer for in that app.
10. **The charts follow the rules above**, and none of them singles out one framework.

If an implementation here is slower or longer than it should be for its framework, that is a bug in the benchmark: fix it and rerun.

## Adding an implementation of an app

Create `bench/compare/apps/<app>/<name>/` with the app exactly as its SPEC.md describes it, its tests, a `README.md`, and:

**Four scripts**, executable, each runnable from the folder:

| Script | Does | Gets |
|---|---|---|
| `build.sh` | the production build | |
| `run.sh` | `exec`s the server in its default production setup: variables are exported first and the server takes the shell's place directly, not through `env`, which is one more program to load and is counted in the start-up time (2.5 ms measured) | `PORT`, `DB` |
| `test.sh` | runs the tests, exits non-zero when one fails | |
| `check.sh` | the fastest check that an edit is right without running tests | |

Optional: `run-all-cores.sh` (same as `run.sh`, for a framework whose default does not use every core: the standard way its documentation gives, such as cluster or workers) and `seed.sh` (only for a framework that must create its own database: gets `DB`, `SEED` and `PORT`).

**`quick.sh`, optional: a quick answer that is not the verdict.** For a framework whose own tool can say something about an edit before its tests have run, and says of itself that this is not a test result. The script prints one JSON object per line on stdout: each part of the answer with `"engine"`, `"proves"` and `"is_verdict"` as it finishes, and a last line with `"event": "summary"`. The harness reads those lines, not text, and refuses a script whose first part or whose summary does not say `"is_verdict": false`: what is a verdict is measured by `test.sh`. It records, from the edit: the time until the first part was printed ("edit, then the first answer") and the time until the command ended ("edit, then quick and type check done"), each part with what it proves, and the summary. The edit, the number of edits, the pinning, the quiet-moment rule and the repeat rule are those of the check and the tests; one run before the samples is not counted, as for them. Kumi's implementations have it (`kumi test --quick --json`: its interpreter runs the examples and the property tests while the compiler type-checks; `kumi test` stays the judge). Where some scripts of an app are outside what the interpreter runs, that command also builds and runs the compiled tests of their shards; that is inside its total, and the report says so. In the report these are rows of their own ("Kumi only, quick: …, not the verdict"), with a sentence under the table that says what the other rows are; they are never compared and never in the trend.

**The edit marker.** In the source that the app's SPEC.md names (for the invoice app the add-a-line handler, or where the framework keeps the rules for a new line, such as a Rails model), one line holds an integer constant and the text `bench-edit` after it, for example

```rust
const MAX_UNIT_PRICE: i64 = 10000000; // bench-edit
```

The harness replaces the last integer before the marker with a larger value it has not used before, so the constant must be one the tests do not pin. The edit has to be a real one for the toolchain: something compiled or loaded, not a comment.

**`bench.json`**, which tells the harness what it cannot find out by itself:

```json
{
  "name": "axum",
  "summary": "one line: versions and the main choices",
  "prepare": ["commands that install the framework's own tool or download dependencies; run once, not timed"],
  "versions": { "rustc": "rustc --version", "axum": "a command that prints the framework's version" },
  "build_output": ["target"],
  "checkout_output": [".kumi"],
  "build_variants": [{ "label": "with cargo's default release profile", "env": { "CARGO_PROFILE_RELEASE_LTO": "off" } }],
  "deploy": ["target/release/compare-axum", { "which": "node" }, { "command": "a command that prints one path per line" }],
  "edit": { "file": "src/invoices.rs", "marker": "bench-edit" },
  "code": {
    "files": ["Cargo.toml", "src/*.rs", "templates/*.html", "tests/*.rs"],
    "test_files": ["tests/*.rs"],
    "tests_from": { "src/*.rs": "^#\\[cfg\\(test\\)\\]" }
  },
  "notes": { "edit_test": "anything a reader needs next to one number" }
}
```

- `prepare`: what must happen before a build can be timed without the network or another project's build in it: building the framework's own CLI, or downloading packages into a cache that a cold build keeps.
- `versions`: commands run in the folder after it is built (so they can ask the installed packages); their output is recorded. **The framework's own version** goes into the results and the trend: it is read from the command named like the folder (`"rails": "grep -m1 '^    rails (' Gemfile.lock"`), or else from the first output line of any command that starts with the folder's name (`axum v0.8.9` in the output of `cargo tree`).
- `build_output`: everything `build.sh`, `check.sh` and `test.sh` produce, inside the folder. Deleted before a cold build. `node_modules` and the like belong here: installing them is part of the build, downloading them is not (the package manager's download cache stays).
- `checkout_output` (optional): the part of `build_output` that a fresh checkout lacks on a machine that has built the project before. Only for frameworks with a cache of their own outside the checkout.
- `checkout_env` (optional): environment variables set only for the fresh-checkout build (for example `{"BLOOD_OBJ_CACHE": "1"}` when cold builds disable a machine-wide cache). When set, the harness primes that cache once before timing the fresh checkout and records each key/value in `build.fresh_checkout`.
- `fresh_checkout_note` (optional): what the pages say in the fresh-checkout row for a framework that has such a cache but was measured without it, instead of "same as cold".
- `build_variants` (optional): the cold build again with other environment variables, reported as extra rows. The last build is always the plain one, and that is what gets measured.
- `deploy`: everything that must be copied to a server that has only its operating system. Paths in the folder, `{"which": "node"}` for a runtime binary on the path, or `{"command": ...}` printing paths (for a Ruby installation and its gems, say).
- `code`: globs of the files a developer writes. Lines are counted as tests when the file matches `test_files`, or from the first line matching a `tests_from` pattern to the end of that file.
- `notes`: shown under the tables. Use it where a number has a structural reason, and for anything of the SPEC the framework cannot do.
- `own_tables` (optional): tables in the database that are the implementation's own and not the app's, as SQL `LIKE` patterns with `\` as the escape character (`"solid\\_queue\\_%"`): a job queue's tables, a migration history. The harness leaves them and their indexes out when it compares the database with `schema.sql`.
- An app's SPEC.md may ask for more keys (`live`, `promises`, `own_databases`, `cannot`; the scale app: `loop_output`, what checks and tests leave behind) and more scripts (the content site: `run-uncached.sh`, for a framework whose default start caches rendered fragments; the scale app: `setup.sh`, `check-one.sh`, `test-one.sh`, and a generator `gen.py` whose folder is its own sample; a `quick.sh` there is timed at every size too).

Use the folder name the framework has in the other apps (`kumi`, `axum`, `express`, `hono`, `laravel`, `laravel-rust`, `nextjs`, `rails`): the name is what gives it its place and its colour in every chart, and its line in the trend. A new framework gets the next free colour by itself; to give it one for good, add it to `FIXED_SLOTS` in `charts.py`.

Then run `python3 bench/compare/run.py --app <app> <name> --quick` until it passes, and a full run of everything for a results file.

## Adding an app

1. **Write `apps/<app>/SPEC.md`** to the standard of the existing ones: rules, data, every endpoint with its exact answers, the tests every implementation must have, what is measured and how, the rules that keep it fair, the judgement calls a specialist in each framework might dispute and how the spec settles them, and where Kumi has no good answer. An app must have `GET /ping` answering `{"ok":true}`: start-up is timed to it.
2. **`schema.sql` and `gen_seed.py`**: the tables, and a script that prints the same `INSERT` statements on every run.
3. **`app.py`**, which the harness and the report load:

   | Name | What |
   |---|---|
   | `TITLE`, `SUMMARY`, `ORDER` | the app's name and one sentence for the reports; its place in the suite |
   | `SEED_ROWS` | rows per table after seeding, every table named: the harness checks each seeded database against it |
   | `ENDPOINTS` | `(key, label)` of what is loaded with `wrk`; `load.lua` gets the key as its argument and prints the `RESULT` line the invoice app's script prints. May be empty. |
   | `verify(h, impl, work, ports)` | starts the implementation on a fresh database, checks every answer against the SPEC, returns the size of a correct response body per endpoint, raises `h.Fail` with every difference. Without it the app counts as specified, not measurable. |
   | `after_load(h, impl, endpoint, db, port, measured, warm, opts)` | optional: called after each `wrk` run while the server still runs (to wait for a queue to empty, say). What it returns is kept with that run under `"app"`. |
   | `check_load(h, impl, endpoint, db, measured, warm, opts)` | Optional check after the server stops. When `after_load` returns a result it is available in `measured["app"]`. Desk uses it to check the final notification count against all committed replies, including those still in flight when `wrk` stopped. |
   | `server_env(h, impl, work)` | optional: more environment variables for every server start (the address of a mail sink, say) |
   | `measure(h, app, impls, results, ctx)` | optional: the app's own measures, beyond what `wrk` can do. It adds keys to `results[impl.id]` and uses the harness's helpers (`h.fresh_db`, `h.start_server`, `h.spawn`, `h.stop`, `h.tree_memory`, `h.tree_cpu`, `h.MemorySampler`, `h.pinned`, `ctx["calm"].run`, `h.PIN`; `h.measure_load_once` and `h.summarize_load` for one more `wrk` run with another start script, as the content site does without its cache), so that the lock, the pinning and the quiet-moment rule hold for it too. |
   | `report(app_result, ids, metric, chart)` | optional: tables, comparisons and charts for those measures. `chart(key, title, subtitle, unit, kind)` declares a chart; `metric(label, values, higher, group, texts=..., chart_key=..., panel=..., low=..., high=..., headline=...)` registers one number per implementation, which puts it into the summary, into that chart and, with `headline=True`, into the trend and the headline table (`short=`, `words=("more jobs", "fewer jobs")` and `cells=` say how its row is named, how its ratio is said and what stands in its cells, where the defaults do not read well). Returns Markdown lines; `@@chart <key>@@` places a chart. |
   | `HOW_TO_READ`, `CAVEATS`, `HEADLINE_CHARTS`, `MAIN_ENDPOINT` | optional: sentences for the app's page; the two charts shown on the overall page and in the project README, before the CPU per request and the memory; the endpoint whose CPU per request is a row of the headline table (default: the first that is not the ping) |

   `h` is the harness module itself. `apps/invoices/app.py` is the example to copy; `apps/board/app.py` is the example of an app with measures and a load client of its own.
4. **The implementations**, one folder per framework, as above. `--list` shows which are still missing.
5. **Tests.** `tests/test_suite.py` checks every app's seed against its schema and `SEED_ROWS` without being told about the new app.

A full run then includes the app, its section appears in `results/README.md`, its page and charts are written, and its headline numbers join the trend.
