# The scale app

One generated application at several sizes, implemented once per framework, to measure one thing: **how the time from an edit to a check and to passing tests grows with the size of the app**. It is the fifth app of the [comparison suite](../../README.md). The four small apps have 4 to 7 endpoints each; on an app that small a stack with nothing to compile checks and tests an edit fastest, and nothing can be said about a large codebase. This app has 20, 100, 300 and 1,000 endpoints.

The app is not written by hand. Each framework has a **generator** (`<framework>/gen.py`) that writes the app for a given number of endpoints, laid out the way a team would lay out an app of that size in that framework. The generators are what is checked in, together with a small sample of each one's output (six endpoints in two domains: the folder the generator is in). If the spec is unclear or wrong, fix the spec in the same change and say so.

## The app

`N` endpoints, numbered `n` = 0 to N-1, in **domains** of 25: endpoint `n` is named `s<n, three digits>` and belongs to domain `g<n / 25, two digits>` (`s000` to `s024` in `g00`, `s025` to `s049` in `g01`, and so on). The shape is the one `bench/gen_scale.py` has always written for Kumi's own timings.

**Data.** Ten tables with the same columns (`invoices`, `contracts`, `customers`, `products`, `orders`, `payments`, `refunds`, `subscriptions`, `plans`, `credits`: `id`, `owner_id`, `amount`, `note`) and a `ledger` (`id`, `source`, `ref_id`, `amount`, `note`, indexed on `source, ref_id`): [`schema.sql`](schema.sql). Endpoint `n` works on table number `n mod 10` in that order. [`gen_seed.py`](gen_seed.py) gives every table 100 rows; row `id` belongs to user `1 + (id - 1) mod 10` and starts at amount `100 * id`. The ledger starts empty.

**Rules for every implementation** are those of the [invoice app](../invoices/SPEC.md#rules-for-every-implementation): idiomatic for its framework, SQLite in WAL mode with `synchronous=NORMAL` and foreign keys on, `PORT` and `DB`, the header `x-kumi-actor: <user id>:user` as the only authentication, JSON with exactly the fields and order shown, `build.sh`, `run.sh`, `test.sh`, `check.sh`.

**`GET /ping`** with `Accept: application/json` answers `200 {"ok":true}` to anyone.

**Endpoint `n`: `POST /<domain>/<name>/:id`** with a JSON body `{"amount": int, "note": text}`, for a signed-in caller (`401 {"error":"unauthorized"}` otherwise):

1. `amount` is an integer from `-(1000 + n)` to `100000 + n`, and `note` is text of at most 200 characters (it may be empty). A missing, mistyped or out-of-range field is `422` with an `error` field. These two limits are the endpoint's own constants: they differ from endpoint to endpoint, and the upper one is the constant the benchmark edits.
2. An `amount` of 0 is `422 {"error":"zero_amount"}`.
3. In one write transaction, four statements: read the row of the endpoint's table by `id` **and** `owner_id` (the caller); if there is none, `404 {"error":"not_found"}` and nothing is written; set its `amount` to the old amount plus `amount`; insert a ledger row (`source` = the table's name, `ref_id` = the row's id, the `amount` and the `note` of the request); count the ledger rows of that `source` and `ref_id`.
4. Answer `200 {"id":1,"total":150,"entries":1}`: the row's id, its new amount, the count.

An `id` that is not a positive integer is `404` or `422`.

**Every endpoint has its own code.** The handler, its validation, its four statements and its tests are written out for each endpoint, as they would be in an app whose endpoints differ. An implementation must not serve the endpoints from a table of names walked at run time, and its tests must not be generated at run time from a list: the point is the amount of code that the tools have to check, compile, load and test. What a team would share is shared (the database connection, the error type, the signed-in caller, small validation helpers, test helpers, the models of an ORM).

## Tests

For each endpoint, the three cases Kumi's examples cover, each on a fresh database with its own row (or, where the framework's test tools work that way, on fixture rows inside a transaction that is rolled back):

1. **adds and posts**: the caller's row with amount 100, `{"amount": 50, "note": "a"}` → `200 {"id":1,"total":150,"entries":1}`, and the stored amount is 150
2. **hides other owners**: a row of another user → `404 not_found`
3. **rejects a zero change**: `{"amount": 0, "note": "a"}` → `422 zero_amount`

and for the app, once: ping answers without a caller; a signed-out caller gets `401`. That is `3 N + 2` tests. Kumi's `kumi test` adds one generated property test per script, so Kumi runs `4 N + 1` (ping is an example).

## Layout, and how each stack runs only what an edit affects

Each generator's folder has a README with its choices and their alternatives. In short:

| | Layout | `./check.sh` | `./check-one.sh <domain> <endpoint>` | `./test.sh` | `./test-one.sh <domain> <endpoint>` |
|---|---|---|---|---|---|
| Kumi | a script (a folder: `spec.toml`, `body.rs`) per endpoint, a shard (a folder of scripts) per domain | `kumi check` | the same: it decides by itself | `kumi test` | the same: it decides by itself |
| axum | a cargo workspace: a crate per domain, a module with its tests per endpoint, `common`, `testkit`, `server` | `cargo check` | `cargo check -p <domain>` | `cargo test` | `cargo test -p <domain> <endpoint>::` |
| Laravel for Rust | one application crate: a folder of handlers, a route file and a test file per domain | `cargo check` | the same: cargo checks a crate, and the application is one | `cargo test` | `cargo test --test <domain> <endpoint>::` |
| Hono (Bun) | a router file and a test file per domain, TypeScript | `tsc --noEmit` | the same: TypeScript checks a project | `bun test` | `bun test test/<domain>.test.ts` |
| Express (Node) | a router file and a test file per domain, JavaScript | `eslint .` | `eslint src/routes/<domain>.js` | `node --test` | `node --test test/<domain>.test.js` |
| Next.js (Node) | a Route Handler file per endpoint (the folders of `app/` are the router), a test file per domain, TypeScript | `next typegen`, `tsc --noEmit`, `eslint` | `tsc --noEmit` (incremental; TypeScript checks a project) and `eslint app/<domain>/<endpoint>` | `vitest run` | `vitest run test/<domain>.test.ts` |
| Rails | a namespace and a routes file per domain, a controller and a test file per endpoint, a model per table | `bin/rubocop` | `bin/rubocop <the controller>` | `bin/rails test` | `bin/rails test <the endpoint's test file>` |
| Laravel | a namespace and a routes file per domain, a single-action controller and a test class per endpoint, a model per table | `vendor/bin/pint --test` | `pint --test <the controller>` | `vendor/bin/phpunit` | `vendor/bin/phpunit <the endpoint's test file>` |

Every generated app also has `./setup.sh`: what a developer runs once after a checkout, before the first check (`bun install`, `npm ci`, `bundle install`, `composer install`; nothing for Kumi, `cargo fetch` for axum). It is timed and reported, and is not part of any other figure.

## What the harness measures

The sample in each generator's folder is an implementation like any other of the suite: the harness builds it, checks its answers against this file (every kind of request above on three endpoints, the first, the middle and the last one), and measures its build, start-up, size and edit loop as it does for the small apps. Those figures are about a six-endpoint app and are not what this app is for.

**The sweep** (`measure` in [`app.py`](app.py)). For each size (20, 100, 300 and 1,000 endpoints; 20 and 100 with `--quick`; `SCALE_SIZES=20,300` chooses others) and each framework, the harness generates the app into its work folder and runs, in this order, every command pinned and timed like every other check and test of the suite, one at a time, under the machine-wide lock and the quiet-moment rule:

| Measure | How |
|---|---|
| Set-up after a checkout | `./setup.sh` in the new folder, with the machine's package caches warm |
| Cold check | then the first `./check.sh` (a run the quiet-moment rule repeats starts cold again: what checks and tests leave behind is deleted first) |
| Cold test | everything `check.sh` and `test.sh` leave behind is deleted (`loop_output` in `bench.json`: `target/`, the caches of RuboCop and bootsnap, the test database, Kumi's results for this app), then the first `./test.sh` |
| Nothing changed | after all four commands have run: `./check.sh` again and `./test.sh` again |
| Edit, then check | one endpoint's upper limit is set to a value never used before, then `./check.sh` (the whole project) and, separately, `./check-one.sh` (only what the edit affects). Median of 5 edits (2 with `--quick`) |
| Edit, then its tests pass | the same edit, then `./test-one.sh` |
| Quick answer, not the verdict (only where the generated app has `./quick.sh`: Kumi) | the same edit, then `./quick.sh` (`kumi test --quick --json`): from the edit until its first part is printed, and until the command ends. Median of 5 edits (2 with `--quick`), after one run that is not counted. A table of its own and a dashed line in the chart of "its tests pass"; never compared |
| Edit, then all tests pass | the same edit, then `./test.sh` |
| Edit, then everything checked and tested | the same edit, then `./check.sh` and `./test.sh` one after the other, timed together |
| Ten edits, then everything green | the upper limit of ten endpoints spread evenly over the app (ten different domains from 250 endpoints on), then `./check.sh` and `./test.sh`, timed together |

The edited endpoint is the middle one (`s<N/2>`). Before each group of edits the app is brought to the state "checked and tested" outside the measurement, by running each of the four commands once: no sample is then a command's first run. (That matters for cargo, which compiles some dependencies a second time the first time one crate is checked or tested alone, because the features that selects differ from the workspace's. A team avoids that with a crate that unifies the features, `cargo hakari`; here it is kept out of the samples instead.) The generated app is deleted when its size is done.

**Running it.** `python3 bench/compare/run.py --app scale --only load` runs the sweep alone (after building and verifying the samples); with `--quick` at 20 and 100 endpoints and two edits per measure. `SCALE_SIZES=20,300` chooses the sizes, `SCALE_EDITS=3` the edits per measure, `SCALE_KEEP=1` keeps the generated apps in the work folder. `--work <folder>` puts the generated apps (and their `node_modules` and `target/`, which are large at 1,000 endpoints) on another disk. A full run of the suite includes the sweep at all four sizes.

**What "a fresh checkout with warm package caches" means for each stack**, because it is not the same thing everywhere:

- **Hono, Express, Next.js**: `node_modules` is installed by `setup.sh` from the package manager's download cache.
- **Laravel**: `vendor/` is installed by `setup.sh` from Composer's download cache, into every checkout.
- **Rails**: the gems are installed once per machine and found by `setup.sh` (the harness points every size at the gems the sample's build installed).
- **axum**: the crates are downloaded; cargo compiles them into the checkout's own `target/` during the first check and again, in the test profile's variant where needed, during the first test. Cargo has no cache of compiled crates between checkouts, and the harness switches off the ones that can be added (`sccache`), as it does everywhere.
- **Laravel for Rust**: as axum. What the first check and the first test compile is the framework and what it is built on, about 400 crates.
- **Kumi**: the runtime and SQLite were compiled once into the machine's Kumi cache (by the sample's build) and are reused; nothing of the generated app is in the cache.

## Fairness, and the judgement calls

1. **Each framework's documented default for a project of this size.** Where a choice helps or hurts a stack, the generator takes what the framework's own documentation or generator sets up, the implementation's README says which, and lists the alternatives. Nothing is tuned beyond that, and that includes Kumi.
2. **Both the narrow and the whole run are reported for every stack**, named plainly. A reader who never runs the whole suite locally can read the narrow rows; one who does before every commit can read the whole rows.
3. **The narrow run is the stack's own tooling**, with the granularity its layout gives: a test file (a domain's 75 tests for Hono, Express and Next.js, an endpoint's 3 for Rails and Laravel), a crate with a name filter (axum), a domain's test file with a name filter (an endpoint's 3 for Laravel for Rust), or whatever `kumi test` decides (the edited shard: a domain's 100 tests). No stack gets a file watcher, a daemon or a preloaded process that its new-project generator does not set up.
4. **Workspace layout for Rust.** A crate per domain, not one crate: that is what the community recommends for build times, and it is what makes `cargo test -p` narrow. It costs axum on the cold figures (more crates to link) and pays on every edit; a single crate would do the opposite. Laravel for Rust is that single crate, because its application is one: its guides give every kind of code a module of the crate named `app`, and its packages guide (a crate with a service provider) is written for reusable packages. Its tests are a file per domain in `tests/`, each a binary of its own.
5. **TypeScript.** One `tsconfig.json`, no project references, no `incremental`: the default of `bun init` and `create-hono`. Project references are the documented way to make a large TypeScript project check incrementally; they are an alternative a team may choose and are listed in the README.
6. **Parallel tests** are on wherever the framework's default turns them on (cargo's test harness, `node --test` across files, Rails from 50 tests, `kumi test` across shards) and off where it does not (`bun test` runs files one after the other in one process; so does PHPUnit in a new Laravel app, whose `php artisan test --parallel` needs a package that is not installed).
7. **Rails without Spring.** A new Rails app has had no Spring since 7.0; bootsnap is on as `rails new` sets it. Every `bin/rails test` and `bin/rubocop` therefore pays the boot.
8. **Kumi's tests do more per endpoint** (a property test with generated inputs besides the three examples). They are not switched off.
9. **Losses are published like wins**: on the small sizes the stacks with nothing to compile are ahead of Kumi on several rows, and the report lists those first.
10. **A quick answer is not a test result and is not compared with one.** `kumi test --quick` runs the examples and the property tests in Kumi's interpreter while the compiler type-checks; the code that runs in production is not run, and the command says so itself. The other stacks' rows are their real tests, and so is Kumi's row in every comparison (`kumi test`). The quick figures are shown beside it, named "not the verdict", for the reader who wants to know how soon something comes back. No other stack has a row like it because none of the other seven has a tool that separates the two; a stack that gets one adds a `quick.sh` by the rule in the suite's README.

## Where Kumi has no good answer

- **A change that every shard depends on** (the schema, `kumi.toml`, the runtime) rechecks and retests everything; this app measures an edit to one script and to ten, not that.
- **The property tests cannot be left out of a narrow run**, so Kumi's narrow run does more than the others' even where less would do.
- **The first check on a machine that has never run Kumi** compiles SQLite and the runtime (about 40 s); the sweep starts after that, as it starts after `npm ci` for Node. The invoice app's cold build has that figure.

## Changes to this file

- Next.js added as a sixth generator. Its sweep never runs `next build`: checks and tests work from the sources, and the build that puts an edit into the production server is in no row of the sweep; its README says so.
- The quick answer (`quick.sh`) added to the sweep: a measure of Kumi's `kumi test --quick`, beside its verdict and never in the comparison.
- A seventh generator, Laravel's, with its row in the layout table and its line under what a fresh checkout means.
- An eighth generator, Laravel for Rust's: one application crate where axum has a workspace, with its row in the layout table, its line under what a fresh checkout means and a sentence in the fairness rule on the layout for Rust.
- First version, written with the five generators. The app's shape, its four statements and its three examples are those of `bench/gen_scale.py`; the limits of `amount` and `note`, the seed and `GET /ping` were added so that every framework implements the same thing and the harness can check it.
