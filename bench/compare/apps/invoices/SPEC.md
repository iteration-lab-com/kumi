# The invoice app

One small application, implemented once per framework, so the frameworks can be measured on the same work. It is the first app of the [comparison suite](../../README.md). Every implementation lives in `bench/compare/apps/invoices/<name>/` and follows this file exactly. If the spec is unclear or wrong, fix the spec in the same change and say so.

## Rules for every implementation

- Idiomatic for its framework: the libraries and structure a competent team would ship, in production mode. No tricks that the framework's own documentation would not recommend.
- SQLite, one database file, WAL mode, `synchronous=NORMAL`, foreign keys on, through the framework's usual SQLite library. A busy timeout is allowed. No other setting that changes how fast SQLite is (cache size, memory mapping, locking mode, `synchronous=OFF`), with one exception: where the framework's own SQLite adapter sets more on every connection by default, its defaults stay, and the implementation's README and `bench.json` list them. (Active Record sets `mmap_size`, `journal_size_limit` and `cache_size`. Taking them away would measure a Rails nobody runs.)
- Reads the address from `PORT` (listen on `127.0.0.1:$PORT`) and the database path from `DB`.
- The database already exists when the server starts. The harness creates it from `schema.sql` and `python3 gen_seed.py` and hands every run its own copy. A framework that must create its database itself provides `./seed.sh` (see below) and keeps a copy of `schema.sql`; the harness checks that the tables and indexes it made are the same.
- Authentication is one header, the same for all: `x-kumi-actor: <user id>:user`. No header means nobody is signed in. (Kumi reads this header in its development mode; the others parse it by hand. Session handling is not what is being measured.)
- JSON responses use exactly the field names and order shown below, with no extra whitespace. HTML responses must contain the same data; markup may differ.
- Every implementation has a `README.md` (what it is, versions, how it was set up), a `bench.json` (see [README.md](../../README.md#adding-an-implementation-of-an-app)), and four scripts that the harness calls, each runnable from the implementation's folder:
  - `./build.sh`: a production build from the checked-in sources (dependencies may come from a warm download cache). Prints nothing the harness needs.
  - `./run.sh`: starts the server in the foreground in its default production setup, on `PORT` with `DB`. It should `exec` the server, so that no shell is counted in its memory.
  - `./test.sh`: runs the implementation's tests (see "Tests").
  - `./check.sh`: the fastest command a developer or agent runs to learn whether an edit is right without running tests (type check or compile check; for a language with none, the linter the framework ships with or the syntax check).
- Optional `./run-all-cores.sh` when the default setup uses one core and the framework has a standard way to use all of them (cluster, workers).
- Optional `./seed.sh` for a framework that creates its own database: it makes the database at `DB` from the SQL file `SEED`, may use `PORT` while it does, and leaves nothing running.
- The harness switches off compiler caches that are shared between projects (`sccache`, `ccache`). A cache that is part of the framework stays on, and is emptied for the cold build.

## Endpoints

| # | Request | Signed out | Success |
|---|---|---|---|
| 1 | `GET /ping` with `Accept: application/json` | allowed | `200 {"ok":true}` |
| 2 | `GET /invoices/:id` with `Accept: application/json` | `401` | the invoice as JSON |
| 3 | `GET /invoices/:id` with `Accept: text/html` | `401` | the invoice as an HTML page |
| 4 | `GET /invoices?limit=N` with `Accept: application/json` | `401` | the caller's newest invoices |
| 5 | `POST /invoices/:id/lines` with a JSON body and `Accept: application/json` | `401` | the new line and the new total |

An invoice that does not exist or belongs to another user is `404 {"error":"not_found"}` for 2, 3 and 5. Errors are JSON with at least an `error` field; additional fields are allowed. For endpoint 3 only the status of an error is fixed: its body may be an HTML error page.

**2. The invoice as JSON.** Two queries: the invoice joined with its customer (by `id` and `owner_id`), then its lines ordered by `id`, with `amount = quantity * unit_price` computed in SQL.

```json
{"invoice":{"id":1,"status":"sent","total":11000,"created_ms":1790000001000,"customer_name":"Customer 1","customer_email":"billing1@example.com"},"lines":[{"id":1,"description":"Item 1 of invoice 1","quantity":2,"unit_price":1100,"amount":2200}]}
```

**3. The invoice as HTML.** The same data rendered by the framework's template system: a heading with the invoice number and status, the customer's name and email, a table with one row per line (description, quantity, unit price and amount formatted as money, `1,234.50` from integer cents), and the total. All text HTML-escaped, with named or numeric entities.

**4. The list.** `limit` is an integer from 1 to 100, default 20; anything else is `422`. One query: the caller's invoices joined with the customer, newest first (`ORDER BY invoices.id DESC`).

```json
{"invoices":[{"id":100,"status":"sent","total":12300,"created_ms":1790000100000,"customer_name":"Customer 10"}]}
```

**5. Add a line.** Body `{"description": text, "quantity": int, "unit_price": int}`. `description` is 1 to 200 characters after trimming, and is stored trimmed; `quantity` 1 to 1000, `unit_price` 0 to 10,000,000; a missing, mistyped or out-of-range field is `422`. In one transaction: find the invoice (by `id` and `owner_id`), insert the line, set the invoice's `total` to the sum of its lines. The status is not checked. Response:

```json
{"id":1,"line_id":30001,"total":13200}
```

## Tests

Each implementation has the same eleven tests, written the way its framework tests such things, each on a fresh database with a small seed of its own (a new file or in-memory database per test, or, where the framework's test tools work that way, the same small seed with every test in a transaction that is rolled back):

1. ping answers without a caller
2. the invoice as JSON has the invoice, the customer and the lines with computed amounts
3. another user's invoice is not found
4. a signed-out caller gets 401
5. the invoice page contains the customer name escaped (a name with `<` in it) and the total as money
6. the list returns only the caller's invoices, newest first
7. the list respects `limit` and rejects `limit=0` and `limit=1000`
8. adding a line returns the new line id and updates the stored total
9. adding a line to another user's invoice is not found and changes nothing
10. a blank description, a zero quantity and a negative price are each rejected
11. a database failure after the insert leaves no new line and the old total: the transaction rolls back. (The test makes the update of the total fail, for example with a trigger. A failing insert would prove nothing, because nothing has been written before it.)

A framework whose tests cannot express one of these says so in its README and in the `notes` of its `bench.json`, and leaves it out instead of faking it.

## What the harness measures

All on the same machine, one implementation running at a time, a freshly seeded database per run. Before it measures an implementation, the harness sends it every kind of request above, valid and invalid, and compares the answers with this file, byte for byte where the bytes are given. The harness records the machine, every tool version, and the exact commands in its output.

| Measure | How |
|---|---|
| Requests per second and latency (p50, p99) | `wrk`, 4 threads, 64 connections, keep-alive, 5 s warm-up then 20 s, at least three runs with the median reported. Endpoints 1, 2, 3 and 4 as user 1 (invoice ids 1 to 100, `limit=20`); endpoint 5 posts a line to each of the 10,000 invoices in turn, as its owner. Default production setup; also all cores where `run-all-cores.sh` exists. Any response that is not 2xx, or any socket error, fails the run. After endpoint 5 the database must hold one line per answered request and every total must equal the sum of its lines. |
| Memory | resident set size of the server's whole process tree: 2 s after start, and the peak during the load runs |
| Start-up | time from `./run.sh` to the first successful `GET /ping`, median of 10 |
| Size to deploy | bytes of everything that must be copied to a server to run it, the language runtime included when it is not part of the operating system (the binary; or the bundle plus `node_modules` plus the Node or Bun runtime; or the app plus gems plus Ruby) |
| Cold build | `./build.sh` after deleting all build output, the framework's own caches included, dependencies already downloaded |
| Edit to check | change one integer constant in the add-a-line handler (or in the model that holds its rules) to a value never used before, run `./check.sh`; median of 5. Each implementation marks the line with `bench-edit`; the harness makes the edit and restores the file. |
| Edit to tested | the same edit, then `./test.sh`; median of 5. This is every framework's real test command, and the row that is compared |
| Quick answer, not the verdict (only where an implementation has `./quick.sh`: Kumi) | the same edit, then `./quick.sh` (`kumi test --quick --json`: the interpreter runs the examples and the property tests while the compiler type-checks; no test is built). Two figures, median of 5: from the edit until the first part is printed ("the first answer") and until the command ends ("quick and type check done"). Read from the command's JSON lines, which must say `"is_verdict": false`. Rows and a lighter bar of their own; never compared, never in the summary's counts |
| Hand-written code | lines in files a developer writes or edits, excluding blank lines, lock files, generated code and the scripts for this benchmark |

On a shared machine the harness waits for a quiet moment before a measurement and repeats one during which other processes used more CPU than a set limit. The rule looks only at the other processes, never at the result, and the results file says how often it applied. Only one benchmark runs on a machine at a time (a lock), and the servers and the load generator are pinned to separate physical cores that together leave part of the machine free; "all cores" then means the cores the server was given. [README.md](../../README.md#on-a-shared-machine) has the details.

Results go to `bench/compare/results/<date>-<machine>.json`, together with every other app of the run, and to generated pages and charts next to it ([results](../../results/README.md)). Numbers are only ever copied into the project README from a results file, by the harness.

## Changes to this file

- **Endpoint 1 asks for JSON.** A Kumi page answers HTML unless the client asks for JSON, so `GET /ping` carries `Accept: application/json` for everyone.
- **Endpoint 3's error body may be HTML.** A framework that serves pages answers a page request that fails with an error page; only the status is fixed.
- **Endpoint 5 is loaded across all 10,000 invoices, not 100.** With 100 invoices every invoice gains thousands of lines during a run, and the sum over them is recomputed on each request: the work per request would grow with the number of requests already served, so a faster server would do more work per request and the figure would depend on how long the run lasts.
- **Test 11 fails the statement after the insert**, for the reason given there.
- **The edit is an integer constant set to a new value each time**, not a comment. A compiler can treat a changed comment as no change at all, and a value that repeats can be answered from a cache keyed on file contents.
- **Who creates the database, `seed.sh`, `bench.json`, the compiler-cache rule, the full check of the responses before measuring, the check of the database after endpoint 5, and the quiet-moment rule** were added when the harness was written.
- The statement that the trimmed description is what is stored, and the ban on other SQLite performance settings, were made explicit.
- **An adapter's own SQLite defaults stay**, added with the Rails implementation: Active Record sets three more settings on every connection, and the benchmark measures Rails as it runs.
- **Tests may share a seed inside a rolled-back transaction**, added with the Rails implementation: that is how Rails' fixtures give each test the same fresh rows.
- **The edit may be in the model**, added with the Rails implementation, where the limits of a new line are validations on the model.
- **One benchmark at a time, on part of the machine.** The harness takes a machine-wide lock and pins the servers and `wrk` to separate cores (by default a third of the hardware threads each), so that it neither disturbs nor is disturbed by its own load generator, and leaves the rest to other work.
- **Requests per second are reported for the default start and for all cores**, and the report says that only the second compares the same hardware. This was in the table of measures from the start; the report now puts every implementation in the all-cores table.
- **The app moved to `bench/compare/apps/invoices/`** when the comparison became a suite of several apps. Nothing in the app or in what is measured changed. What the harness knows about this app (the endpoints, the check of the answers, the check of the database after endpoint 5) is in `app.py` next to this file.
