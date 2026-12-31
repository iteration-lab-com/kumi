# Kumi topics

One task each, small: the rule, a minimal example, the diagnostics that usually follow, and the topics next to it. `kumi docs <topic>` prints one; `kumi docs` lists them. The complete guide ([AGENTS.md](../AGENTS.md), `kumi docs guide`) has every rule in full.

## loop: check and test while you write
<!-- also: the loop, test, check, quick, commands, routes, show -->

```
kumi new invoices/void --kind action   # a folder from a template: action, page or job
kumi show invoices/void                # what body.rs can use: Input, Output, Error, Cx, queries
kumi check                             # spec, SQL and compile checks, no tests (`--no-compile` skips rustc)
kumi test --quick invoices/void        # while writing: behaviour and validity, no test build; not a verdict
kumi test invoices/void                # the verdict for one script (a shard: kumi test invoices)
kumi test --affected                   # only what the changes in git can reach, with the reason for each
kumi test                              # everything
```

- A problem in one script stops its own shard and no other; the run still exits non-zero. A problem in `kumi.toml`, `schema.sql`, the seed, a migration or a layout stops everything.
- Results are remembered: a shard whose inputs did not change is not compiled or run again. `--fresh` forgets.
- A failure is printed once, by whichever engine met it first; the run ends with `in short`: each failed test in one line. `kumi docs E106` explains one code.
- `kumi test --quick` runs both SQLite and PostgreSQL apps (including `helpers::*`, `Json`, dates/timezones, `crypto`, views, forms and layouts), and steps aside (naming the script) for one that takes or keeps a file.
- `kumi test` runs every check, example and property test against fresh databases; you do not need to build or start the server by hand to verify changes.
- `kumi serve` runs the app on `.kumi/dev.db` (pass `--watch` to rebuild and restart on changes; `--port <p>` or `--addr <h:p>` for another address; `/static/*` is served live from disk with no rebuild). A changed `schema.sql`, seed or migration makes its database again from the seed. If you start a built binary by hand (`KUMI_DB=/path/to/new.db`), point it at a new file path — the server creates and migrates the database itself; never load `schema.sql` with `sqlite3`.

Related: `kumi docs examples`, `kumi docs body`, `kumi docs impact`.

## impact: what a change reaches, and testing only that
<!-- also: graph, affected, blast radius, dependencies, who uses, refactor, rename a column -->

Ask before you change something others use. The answer is under 2 KB, so there is no need to search the app or read files to find out:

```
kumi impact invoices                   # a bare name, when only one thing is called that
kumi impact column:invoices.status     # also table:, helper:, partial:, layout:, type:, role:, job:, script:
kumi impact helpers/money.rs           # a file
```

```
column:invoices.status · text not null
  read by (2): billing/remind [overdue], invoices/show [invoice]
  set by (1): invoices/send [mark_sent]
  live pages (1): invoices/show
  invariants (1): a sent invoice has a sent time
  files: kumi.toml, schema.sql, scripts/ of billing/remind, invoices/{send, show}
  verify (3 of 25 scripts): kumi test billing/remind invoices/send invoices/show
```

The name in brackets is the query, or what the page watches. `verify` is the command that covers the change: run it after the edit.

After the edit, let git say what changed:

```
kumi test --affected                   # changed since the last commit, new files included
kumi test --affected main              # changed on this branch since it left main
kumi test --quick --affected           # the same with the quick loop
kumi check --affected --no-compile     # only say what would run, and why
```

`affected: 2 of 25 scripts (helper:money -> invoices/{create, show})` comes first: how many scripts, and for each change the scripts it reaches. The way goes through helpers of helpers, partials, layouts, shared types, tables (views, triggers and foreign keys too), fixtures and invariants.

- Nothing is left out on a guess: a change that cannot be followed (most keys of `kumi.toml`, the error page, new ids in the seed, no git) selects every script and says so.
- It saves time after a change to something shared (a table, the seed, a fixture) and where nothing is remembered yet. After an edit to one script `kumi test` is as fast: it remembers the rest.
- It is the loop, not the last word: run `kumi test` before the work is done.
- `kumi graph` is the whole app in a page: tables with their readers and writers, jobs with who queues them, live pages with what they watch. `kumi graph --json` has every node and edge.

Related: `kumi docs loop`, `kumi docs schema`, `kumi docs landing`.

## input: add or change an input
<!-- also: inputs, add an input, validation, spec.toml -->

Path parameters, the query string and a JSON or form body all land in `[input]`.

```toml
[input]
id = { type = "int", min = 1 }                              # i64
note = { type = "text", max = 500, optional = true }        # Option<String>
title = { type = "text", min = 1, max = 200, trim = true }  # required and not blank
kind = { type = "text", one_of = ["a", "b"] }
urgent = "bool"                                             # short form; a missing bool is false
```

- Types: `int`, `float`, `text`, `bool`, `date`, `datetime`, `uuid`, `json`, `list:int`, `list:text`, `list:uuid`. `?` or `optional = true` makes one optional.
- Every text needs `max` or `one_of` (`E005`). Give an `int` a `min` and `max` whenever you add or multiply it (arithmetic on unbounded input can overflow); plain IDs or lookup keys only need `min = 1` if positive.
- HTTP bodies over the app-wide byte limit get `413` before input validation. The default is the largest HTTP text `max` plus 256 KiB, clamped to 1–64 MiB. Set `KUMI_MAX_BODY` in bytes for multiple large fields or multibyte text.
- External wire names with dots or hyphens (such as Meta's `hub.mode`): add `param = "hub.mode"` on the input field (`hub_mode = { type = "text", param = "hub.mode", max = 64 }`). The Rust field and `[[example]]` stay `hub_mode`, while query/form/JSON reads `hub.mode`.
- Tri-state PATCH fields: add `nullable = true` on any optional (`?`) non-list route input (`filters = { type = "json?", nullable = true }`). `Input` holds `Option<Option<T>>`: `None` (omitted), `Some(None)` (explicit JSON `null`), `Some(Some(v))` (value) — update with `input.filters.unwrap_or(row.filters)`. Test explicit nulls with `nulls = ["filters"]` in `[[example]]`.
- A value that breaks a rule, is missing or has the wrong type is the built-in error `invalid` (422). The body never sees it, and nothing is declared for it.
- A route parameter (`route = "POST /invoices/:id/send"`) must be a required `int` or `text` input of that name (`E006`). Literal path segments always beat `:param` segments regardless of script order (`kumi routes` prints the table).
- In a form, an empty field (and whitespace-only text on optional `trim = true` or nested fields) counts as absent (`None` for optional, `"is required"` for required); a required `list:` input with nothing ticked arrives as an empty `Vec`. In JSON, `""` is a value (checked against `min`).
- An example gives every required input (`E013`), except one that expects `err = "invalid"`.

Related: `kumi docs lists`, `kumi docs dates`, `kumi docs examples`.

## query: add a query
<!-- also: queries, add a query, sql, returns, effects -->

```toml
[effects]
read = ["customers"]        # tables only read
write = ["invoices"]        # tables written; reading one of them needs no second entry

[query.invoice]             # cx.db.invoice(id, owner_id)? -> Option<InvoiceRow>
sql = "SELECT id, status, total FROM invoices WHERE id = :id AND owner_id = :owner_id"
args = { id = "int", owner_id = "int" }
returns = "one?"
```

- `returns`: `"one"` (must exist), `"one?"`, `"many"`, `"exec"` (`i64` rows affected), `"id"` (`i64` new row id; on PostgreSQL the INSERT ends with `RETURNING id`), `"scalar:int"` (also `float`, `text`, `bool`, `date`, `datetime`, `uuid`, `json`, `?`).
- Two queries in the same script with the exact same columns share one row type (`SecondRow` is a type alias for `FirstRow`), so an `if`/`match` can return either without converting.
- Arguments are passed in the order of `args`. `"text"` is `&str`, `"int?"` is `Option<i64>`.
- To share SQL within a shard, move a complete `[query.invoice]` to `scripts/billing/queries.toml`. In each importing script put `use_queries = ["invoice"]` before the first table and declare its effects. Run `kumi impact scripts/billing/queries.toml` to see consumers.
- Set `row_type = "NamedRow"` on each query to name one common struct. Columns must match in name, order, type and nullability (`E103`).
- PostgreSQL uses `args = { term = "text?" }` for `WHERE (:term IS NULL OR label = :term)`.
- `COALESCE(active, false) AS active` and `COALESCE(label, '') AS label` infer matching bool and text columns. For other expressions declare the type with `cols = { n = "int" }`. `SUM` over no rows is NULL: write `COALESCE(SUM(x), 0)`.
- Use the result: `cx.db.mark_sent(id, cx.now)?;`. Dropping it or `let _ =` is refused (`E010`).
- Scope by the caller yourself: `WHERE owner_id = :owner_id` with `cx.actor.id`.
- Pipeline independent read queries in one PostgreSQL round trip: `let mut p = cx.db.pipeline(); let a = p.q1(id); let b = p.q2(id); let r = p.run()?; let v1 = r.q1(a)?; let v2 = r.q2(b)?;` (falls back sequentially on SQLite).

Usual diagnostics: `E101` does not prepare; `E104` writes a table `effects.write` lacks; `E105` an effect no query uses; `E106` reads a whole table (add an index to `schema.sql`, or `allow_scan = true`; `ORDER BY <primary key> DESC LIMIT :n` without a `WHERE` is no scan); `E103` a computed column without `cols`.

Related: `kumi docs lists`, `kumi docs schema`, `kumi docs postgres`.

## answers: what a script answers
<!-- also: answer, action, output, response, status, json, redirect -->

Who gets JSON: everyone but a browser. A browser is a request with `text/html` in `Accept` and no JSON body.

| | JSON | A browser |
|---|---|---|
| an action that returned `Ok` | `200` and `[output]`: `{"id":1,"status":"sent"}` | `303` to `redirect`, or back to where it came from |
| a page | `200` and `[output]`, for `Accept: application/json` | `200` and `view.html` |
| an error | its status and `{"error":"not_found","message":"Not found"}` | the page of the error, or the form again (`form`) |

```toml
kind = "action"
route = "POST /invoices/:id/send"
status = 201                      # instead of 200 (201, 202, or 204 with an empty [output])
redirect = "/invoices/{id}"       # browsers only: JSON callers get [output] all the same
```

- The keys come in the order of `[output]`, all of them, `null` for `None` (`omit_none = true` leaves those out; the columns of a query's row stay). Nothing is wrapped around them.
- Every error has `error` and `message`; `invalid` also has `detail`, a line `name: what is wrong` for each field, and with more than one the same by name in `fields`.
- What is asked first: who calls (`401`, `403`), then the input (`422`), then the body. An `Err` undoes everything the call wrote.
- An example checks `[output]` (`ok = { status = "sent" }`), the JSON as text (`json_contains`), or an error by its name (`err = "not_found"`).

Related: `kumi docs errors`, `kumi docs forms`, `kumi docs download`.

## errors: declare an error and return it
<!-- also: error, declared errors, built-in errors, unauthorized, invalid -->

```toml
[errors]
not_found = 404
not_a_draft = { status = 409, message = "Only a draft can be sent." }

[[example]]                      # every declared error needs an example that produces it (E021)
name = "cannot send twice"
seed = "INSERT INTO invoices (id, owner_id, status) VALUES (1, 7, 'sent')"
actor = { id = 7 }
input = { id = 1 }
err = "not_a_draft"
```

```rust
let Some(invoice) = cx.db.invoice(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
if invoice.status != "draft" { return Err(Error::NotADraft); }
```

- A declared error has a status in `400..=499` or `500`/`502`/`503`/`504` (`internal` stays reserved) and becomes `Error::CamelCase`. Optional table keys: `message = "..."` (static text), `detail = true` (`Error::Foo(String)` dynamic error message), `json = true` (`Error::Foo(String)` raw JSON object body for non-HTML callers), `retry_after = 30` (sets `Retry-After` seconds; `503` defaults to `1`; override per answer from `body.rs` with `cx.retry_after(secs)` in `1..=86400`), and `keep_jobs = true` (requires `[effects] jobs`: after rolling back all table writes, mails, and sessions, commits ONLY queued `kumi_jobs` in a separate short transaction so e.g. a `503` cache miss can kick off a background refresh job; errors without `keep_jobs = true` drop queued jobs and `kumi check` refuses `jobs > 0` / `jobs_queued` on their `err` examples).
- Wire JSON on error: `{"error":"<code>","message":"<sentence>"}` (plus `"detail":"..."` and multi-line `"fields":{...}` on `invalid`), or `{"error":"<message>"}` when `[messages] envelope = "message-as-error"` is set in `kumi.toml` (single-line `detail` wins over static `[messages]` text). Without a custom `message`, the default humanizes the code (`not_a_draft` → `"Not a draft"`).
- Built in, never declared: `invalid` (422), `unauthorized` (401), `forbidden` (403). `Err(Error::Invalid("field: why".to_string()))` (or newline-separated `"a: why\nb: why"` for multi-field form errors) humanizes `message` (`_` → space, capitalizes first letter; raw text stays in `detail`) — for verbatim custom sentences, use a declared error with `detail = true`. Also `Err(Error::Unauthorized)`, `Err(Error::Forbidden)`.
- Declaring `invalid` (or `unauthorized` with a non-401 status, or dynamic `unauthorized` on non-public scripts) is `E018`. A declared error with status 401 under another name than `unauthorized`, or 403 under another name than `forbidden`, is `E025`: use the built-in name (`unauthorized` / `forbidden` may be declared with `message`, `detail = true`, or `json = true`).
- `?` on a query turns a database failure into an internal error (500).

Related: `kumi docs roles`, `kumi docs examples`.

## body: what body.rs may contain
<!-- also: body.rs, rules, sandbox, scope, cx, helpers -->

```rust
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let rows = cx.db.open_invoices(cx.actor.id)?;
    let total: i64 = rows.iter().map(|r| r.total).sum();
    Ok(Output { total, count: rows.len() as i64 })
}
```

Already in scope

- `Input`, `Output`, `Error`, row structs, `cx.db.<query>`, `cx.actor`, `cx.auth_refused` / `cx.auth_refused_kind` (public routes with API keys or JWT), `cx.retry_after(secs)` (HTTP), `cx.now`, `cx.rng`.
- `Json` (`Json::parse`, `.text`/`.int`/`.float`/`.flag`/`.path`/`.items`/`.walk`), `Html` (`.parse`, `.title`, `.text`, `.select`, `.select_one`), `Regex` (`.new`, `.is_match`, `.find`, `.find_all`, `.captures`, `.replace_all`), `Url` (`Url::parse`, `.origin`/`.resolve`/`.query_param`).
- `url_encode`, `url_decode`, `base64_encode`, `base64_decode`, `json_text`, `file_url`, `public_file_url`, `pg_vector`, `money`, `date`, `datetime`, `tz_offset_mins`, `Date`, `DateTime` (`.to_iso_ms()`), `LocalDateTime`.
- `Crypto`, `sha256_hex`, `hmac_sha256_hex`, `sha256_base64url`, `totp`, `totp_secret`, `jwt_claims_unverified`, `verify_jwt`, `verify_jwt_with_leeway`, `verify_rs256_jwt`, `verify_rs256_jwt_with_leeway`.
- `String`, `Vec`, `Option`, `Result`, `Ordering`, `Reverse`, `HashMap`, `HashSet`, `BTreeMap`, `BTreeSet`, `PI`/`TAU`/`FRAC_PI_2`/`FRAC_PI_4`/`E`/`SQRT_2`/`LN_2`/`LN_10`, `format!`, `vec!`, `matches!`, `drop`.
- `Mail`, `PresignedUpload`, `EventStream` and declared capabilities (`cx.mail`, `cx.jobs`, `cx.session`, `cx.cookies`, `cx.password`, `cx.http`, `cx.meta`, `cx.secrets`, `cx.env`, `cx.crypto`, `cx.api_key`). Run `kumi show <shard>/<name>` for your script.

At the top of `body.rs`, import named helpers with `use helpers::prices::{total, money as label};`. Use an alias or the full path to avoid hiding a prelude name. No glob imports. For sorting, `rows.sort_by(|a, b| a.id.cmp(&b.id))` takes a pure comparator returning `Ordering` (`Less`, `Equal`, `Greater`).

Refused by `kumi check` (`E010`, with the line):

- `unwrap`, `expect`, `panic!`, `assert!`, `todo!`, `unreachable!`: return an error. `unwrap_or` and its relatives are fine.
- `loop`, `while`, recursion: iterate with `for` over a collection or `0..n`.
- Imports other than named helper items, `mod`, `trait`, `dyn`, `fn(..)` pointers, `unsafe`, `async`, `std::`/`core::`/`env::` paths, other macros (`println!`, `env!`), a dropped query result.
- Allowed: helper functions, `const`, your own `struct`, `enum` and `impl` in the same file, and shared pure helper files under `helpers/<name>.rs` (acyclic, may `use helpers::<other>::...;`). Put standalone unit tests in `helpers/<name>_test.rs` (`#[test] fn ...()`, run by `kumi test`, omitted from `kumi build`, up to 4 MB per file).

A name that is not in scope is a compiler error (`cannot find ... in this scope`).

Related: `kumi docs errors`, `kumi docs query`.

## examples: write an example and what it can assert
<!-- also: example, tests, assert, seed, fixtures -->

Every `[[example]]` runs as a test on an empty database.

```toml
[[example]]
name = "refuses someone else's invoice"
fixtures = ["ada"]                          # named seed SQL from [fixtures] in kumi.toml
seed = "INSERT INTO invoices (id, owner_id, status) VALUES (1, 8, 'draft')"
actor = { id = 7 }                          # default: id 1 with the role the script requires
input = { id = 1 }
err = "not_found"                           # exactly one of ok / err
db = [{ sql = "SELECT status FROM invoices WHERE id = 1", is = "draft" }]
```

- `ok = { status = "sent" }` compares output fields (`row:`/`row?:` accept column tables, `rows:` accepts a count or list of tables; all mismatches report together); `ok = {}` accepts any success.
- Reusable fixtures live under `[fixtures]` in `kumi.toml` or `fixtures/<name>.sql` (supporting `-- requires: a, b`, `:now`, and `:today` in seeds and `kumi serve --fixtures a,b`), referenced with `fixtures = ["name"]` before `seed`.
- Also: `nulls = ["field"]` (explicit JSON `null` inputs for `nullable = true` PATCH fields), `err_detail = "substring"` (asserts error detail text alongside `err`, including on jobs), `mails = 1`, `mail_contains`/`mail_lacks`, `mail = [{ to, subject, contains, lacks }]`, `jobs = 1`, `jobs_queued = [{ script, input = { ... }, contains, lacks, key }]`, `json_contains`/`json_lacks`, `session`, `html_contains`/`html_lacks`, `cache_hit`, `absent`, `db = [{ sql, is | rows | opens }]`, `pushes`, `now` (Unix ms or ISO-8601 `"2026-12-14T12:00:00Z"` / `"2026-12-14"`), `signed`, `signed_at`, `meta`, `secrets`/`env` (also in `[examples]`; stage `optional = true` HTTP host secrets with `secrets = { NAME = "test" }`), `headers_contain`, `anonymous`.
- `actor = { id = 7, role = "admin" }`: a field left out keeps its default.
- An example that expects `err = "invalid"` may leave a required input out or give it any other value (`ids = "x"`, `n = 1.5`).
- `html_contains` looks for the page's exact HTML, capitals and `&amp;` included; a failed run lists every text that is missing and what the page has in its place.
- The seed must satisfy every invariant before the call, those of `kumi.toml` too: seed lines that add up to the total you seed.

Usual diagnostics: `E013` the example does not fit the spec; `E021` a declared error with no example; `E012` no example at all.

Related: `kumi docs invariants`, `kumi docs errors`.

## invariants: invariants and the property test
<!-- also: invariant, property test, property -->

```toml
[[invariant]]                    # in spec.toml (this script), or kumi.toml or invariants/*.toml (every script)
name = "no negative totals"
sql = "SELECT COUNT(*) FROM invoices WHERE total < 0"
is = 0
```

- `invariants/<feature>.toml` holds `[[invariant]]` entries, or one invariant as plain `name`, `sql`, `is`. All files are read in filename order; a name used twice is `E002`.
- Every invariant is checked after every example and before it, on the example's own seed.
- Each script also gets an automatic property test (no custom generator code to write): 64 calls with inputs generated from `[input]` types and bounds (`min`/`max`/`one_of`) in 24 sequences, each starting from the seed file's rows, with caller ids 1 to 4 and every role `actor` names (`actor = "user"`: role `user` only, so give another role an example).
- It fails when the script panics, hits a database error or leaves an invariant broken, and prints the calls of that sequence. The same calls come again on the next run.
- Fix the script or tighten `[input]` (a `min` and `max`); do not weaken the invariant.
- Check that a row exists before inserting one that points at it, the caller's own row included: a foreign-key failure is a database error.
- Seed the states that matter in the seed file: the test reaches what the seed lets it reach.

Usual diagnostics: `E110` an invariant that does not prepare or is not one number.

Related: `kumi docs examples`, `kumi docs input`.

## verify: find bugs across scripts
<!-- also: stateful, model checker -->

```sh
kumi verify --dir examples/invoicing --runs 32 --steps 12 --seed 1
```

These are the defaults. Each run starts with the app seed in a fresh in-memory SQLite database
or an isolated PostgreSQL test schema. The interpreter mixes scripts, drawing allowed actors and typed
inputs. It reuses IDs from seed tables and values from earlier outputs, so a call
can modify a row another script just created. Test HTTP replies stay local.

Kumi checks every invariant of `kumi.toml` and `invariants/*.toml` before the first call and after
each step. A broken invariant, panic or server error stops the search. Kumi
removes calls until no single remaining call can be deleted while reproducing
the same failure. Replay with the printed command on the same app. Turn the
short sequence into a regression example, then fix the script. Use `--json`
or the `verify` MCP tool for a machine-readable report.

This is sampled coverage. Scripts the interpreter cannot prepare appear in `skipped` with a reason. At least one script must be runnable. Check the skipped scripts and successful call count.
Keep running `kumi test` for compiled behavior and script-local invariants.

Related: `kumi docs invariants`, `kumi docs examples`.

## schema: change the schema
<!-- also: migration, migrations, add a column, changing the schema, schema.sql -->

`schema.sql` loads first. Put independent changes in `schema/*.sql` files such as `schema/10_users.sql`. Both databases load these in filename order, ignoring dotfiles and subdirectories. The combined schema is the target for migrations. `seed/*.sql` works the same way for rows, after the `seed` file of `kumi.toml` if there is one.

```
# 1. edit schema.sql (a new column goes last in its table) and the seed's INSERTs
kumi migrate new add_due_dates   # 2. writes migrations/NNNN_add_due_dates.sql and prints it
# 3. finish in that file what it lists as not written
kumi test                        # 4. fails until the migrations give the combined schema
```

- It writes: a new table, a new column that is nullable or has a default, index changes.
- It does not write what can lose data or what SQLite cannot do in place (a dropped or renamed column, a dropped table, a NOT NULL column without a default, a changed type): those are comments in the file with the SQL to finish. A renamed table with the same columns is written as a rename.
- A migration may change rows (`UPDATE invoices SET due_ms = created_ms + 2592000000;`). No `BEGIN` or `COMMIT`.
- Migrations run by number then filename. Use distinct names for independent features. Existing databases apply missing files even if they sort earlier. Never edit an applied file.
- An app without `migrations/` is checked against the combined schema; run `kumi migrate new init` before the first deploy.
- Every query is checked against the new schema: a renamed column shows as `E101` in each script that uses it.

Usual diagnostics: `E203` to `E206` the migrations and the combined schema differ (a table, a column, an index, a constraint); `E202` a migration does not run; `E208` (warning) it may fail on existing rows; `E111` the seed no longer loads.

Related: `kumi docs query`, `kumi docs postgres`.

## roles: who may call a script
<!-- also: role, add a role, actor, authorization, forbidden, jwt, oauth, bearer, jwks, api_keys -->

```toml
actor = "public"                          # anyone; cx.actor is Option<Actor>
actor = "user"                            # anyone signed in; cx.actor is Actor { id, role }
actor = "key"                             # an API key ([api_keys]), no session; cx.actor.key_id says which
actor = "role:admin"                      # that role only: others get 403 forbidden
actor = ["role:agent", "role:admin"]      # either; cx.actor.role says which
```

- Not signed in: `401 unauthorized` (a browser is sent to `login` from `kumi.toml`). Wrong or unknown role on a `role:` script: `403 forbidden`. Both are built in; do not declare them.
- A rule that depends on data, or a script that must return `401` for unknown roles: keep `actor = "user"`, match on `cx.actor.role.as_str()`, and return `Err(Error::Forbidden)` or `Err(Error::Unauthorized)`. An example shows it: `actor = { id = 2, role = "accountant" }`, `err = "forbidden"`.
- The framework checks roles, not ownership: scope every query by `cx.actor.id`. A role that sees every user's rows (an admin, an accountant) gets a query of its own, chosen in `body.rs`, not a switch in the owner's query: the newest rows (`ORDER BY id DESC LIMIT :limit`, no `WHERE`) need nothing more; a query that reads them all needs `allow_scan = true` (`E106`).
- The role travels in the session cookie for 30 days. Where a changed role must count at once, read it from your table by `cx.actor.id`.
- In an example, `actor = { id = 7 }` keeps the role the script requires; on a `role:` script write the role to test another one.

Usual diagnostics: `E003` an actor that is none of these forms; `E025` a declared 401 or 403.

Related: `kumi docs sessions`, `kumi docs errors`.

## page: a page that shows data
<!-- also: pages, view, view.html, template, pages and view.html, title, ui, css, tailwind, csp, security, cors, cache -->

```toml
kind = "page"
route = "GET /invoices/:id"
actor = "user"
title = "Invoice {{ invoice.id }}"
layout = "main"                  # layouts/main.html

[input]
id = { type = "int", min = 1 }

[output]
invoice = "row:invoice"          # one row of query `invoice`; "row?:q" optional; "rows:q" a list
paid = "int"
```

```html
<h1>Invoice #{{ invoice.id }}</h1>
{% if invoice.note %}<p>{{ invoice.note }}</p>{% end %}
{% for line in lines %}<tr><td>{{ line.description }}</td><td>{{ line.amount | money }}</td></tr>{% end %}
{% if not lines %}<p>No lines yet.</p>{% end %}
```

- `{{ x }}` is escaped; `{# ... #}` comments stripped. Filters: `money`, `number`, `date`, `datetime`, `year`, `iso`, `url`, `markdown` (XSS-safe HTML). Empty pages omit `[output]` and return `Ok(Output {})`.
- Conditions: `==`, `!=`, `<`, `<=`, `>`, `>=` (`text`/`uuid` compare `==`/`!=`). Loops: `loop.index`, `loop.first`, `loop.last`. No arithmetic or `and`/`or`: compute in `body.rs`.
- Pages read only; `Err(Error::Redirect("/target".into()))` returns `303` (`err = "redirect"`). Redirecting GETs (`redirect = { to = "{url}", status = 302 }`) may declare `effects.jobs`. Non-live, non-cached `format = "json"` or `[output] file` GETs may declare `effects.jobs` or `INSERT`-only `effects.write` (`UPDATE`/`DELETE` refused, `E015`); file answers support `.header("x-...", value)`.
- `default_layout = "main"` in `kumi.toml` (`layout = ""` opts out). Layouts read `title`, `head`, `content`, `path`, `query.<name>`, `page.<field>`, `actor`. Optional `head.html` injects into `<head>` (`| json_ld`).
- CSP & words: `[security]`, `[security.dev]`, `[vendors.<name>]`, per-page `[security]`/`vendors`; `[words]` embeds `#kumi-words`; iframes: `frame_ancestors = "*"`; HTML you do not vouch for: `sandbox = true`.
- UI & soft nav (`[ui] tailwind = true`, `preflight = false`, `lang`, `nav = true`): `@layer base` preflight; scans views, layouts, partials, islands & `helpers/*.rs`; arbitrary values, breakpoints, composable `ring-*`/`shadow-*`, gradients, `!important`, `group-hover:`. `nav = true` (`data-nav`, `data-nav="keep"` for in-place links/GET forms keeping scroll, focus & `replaceState`, `data-no-nav`) adds prefetch + body morphing (`kumi:nav`, `data-loading`). Plain `data-state="open"` tokens stay untouched; Kumi state activates only on JSON `data-state='{...}'`.
- Response cache (`KUMI_RESPONSE_CACHE_MB`): public `cache = true` or `{ until = "second"|"10s"|"minute"|"hour"|"day"|"midnight", tz = "..." }`. Signed-in (incl. `live = true`): `{ shared = true }` (no `actor`) or `{ per = "actor" }`, `private, no-cache`, invalidated on table writes. `watch = false` (non-live, needs `until`) is TTL-only with zero DB triggers (`migrations = "external"` never installs triggers). Check HTML with `html_contains`.

Usual diagnostics: `E020` bad view name; `E011` no `view.html`; `E019` output field without query; `E015` non-GET page or forbidden write.

Related: `kumi docs live`, `kumi docs partials`, `kumi docs forms`.

## live: a page that updates by itself
<!-- also: live page, live pages, watch, pushes, realtime, sse, websocket, ws, stream, streaming -->

```toml
kind = "page"
route = "GET /invoices/:id"
live = true                                   # again when any table the page reads changes
# or narrower:
watch = ["invoices.id = input.id", "lines.invoice_id = input.id", "customers.owner_id = actor.id", "settings"]
```

- The server renders the page again when a committed write touches a watched table, or a row whose watched column has the watched value. Writers declare nothing.
- A key is a column of the watched table itself; through a join, watch the whole table.
- The part replaced is the element with `data-live` (`<main data-live>`). With a layout and no mark it is the whole view; without a layout mark one. Give forms and client-drawn containers (such as chart SVGs) inside `data-live` or `data-nav` a stable `id`/`data-key` and `data-preserve` (or `data-live-keep`) so morphs skip their children; `data-island` elements are preserved automatically; refused `form` posts hold the initial catch-up fetch (`data-live-hold`) and stay live on the form page's URL.
- **Rehydrating client styles/widgets & islands after morphs**: when `EventSource` opens, `live.js` does one catch-up GET and morphs `[data-live]` if anything differs, then dispatches `kumi:live` (with `detail: { target, props }`, where `props` is the refreshed `#kumi-island-props` JSON on island pages, bubbling from `document` to `window`) after every morph or island-props change. Run client init on both `DOMContentLoaded` and `kumi:live`:
  `const init = () => { ... }; document.addEventListener("DOMContentLoaded", init); document.addEventListener("kumi:live", init);`
- Soft navigation (`[ui] nav = true` or `data-nav`) automatically rebinds SSE without a redundant catch-up fetch via `window.__kumi_live(url, true)` (or `window.__kumi_live(null)` on non-live pages).
- The page runs again for every push, with the same checks: keep it cheap.
- An action's example can say which open pages it pushes:

```toml
[[example]]
name = "a new line reaches the open invoice"
input = { id = 1, description = "Build" }
ok = {}
pushes = [
  { page = "invoices/show", input = { id = 1 } },
  { page = "invoices/show", input = { id = 2 }, not = true },
]
```

Usual diagnostics: `E017` a watch that cannot be read, a watch by `actor.id` on a public page, or no `data-live` without a layout.

Related: `kumi docs page`, `kumi docs examples`.

## forms: a form that shows again when refused
<!-- also: form, forms that re-render, re-render, form errors -->

An action names the page that holds its form; a refused browser post then shows that page again with what was typed.

```toml
# scripts/invoices/add_line/spec.toml (the action)
form = "invoices/show"           # a page of the same shard
form_anchor = "add-line"         # optional: scroll #add-line into view on error re-render only
```

```html
{% if form_action == "invoices/add_line" %}{% if form_general_error %}<p class="error">{{ form_general_error }}</p>{% end %}{% end %}
<form method="post" action="/invoices/{{ invoice.id }}/lines">
  <input name="description" value="{{ form.description }}">
  {% if invalid.description %}<small>{{ invalid.description }}</small>{% end %}
</form>
```

- `form.<field>`: what was typed. `invalid.<field>`: why that field was refused (filled automatically by input rules and by `Err(Error::Invalid("field: reason".into()))` in `body.rs`). `form_error`: sentence for the failure; `form_general_error`: empty when a field error exists; `form_action`: failing action's script id (`"invoices/add_line"`) to disambiguate multiple forms on one page.
- `form_anchor = "id"` scrolls `#id` into view on error re-render via `/_kumi/ui.js` without carrying `#id` across a `303` redirect.
- POST content negotiation: browser submits (`Accept: text/html`) get `303` to `redirect`; `fetch` (`Accept: */*` or `application/json`) gets `200` JSON; failures return `422`/`409` either way (progressive enhancement works out of the box).
- The answer has the error's status (422, 409, ...). Everything the action did is rolled back first.
- The page gets its input from the action's request, so every input the page requires is an input of the action with the same type.
- Without `form`, a refused post shows the error page (`layouts/error.html`).

Usual diagnostics: `E031` the `form` is not a page of the shard that can be shown from the action's input; `E020` a `form.` or `invalid.` field the actions do not have.

Related: `kumi docs page`, `kumi docs input`.

## partials: partials and layouts
<!-- also: partial, layout, layouts, include -->

```html
<!-- view.html -->
{% for c in cards %}{% include "card.html" with c %}{% end %}

<!-- partials/card.html: sees its one value under the file's name -->
<h2>{{ card.title }}</h2>

<!-- layouts/main.html -->
<title>{{ title }}</title>
{% if actor %}Signed in as {{ actor.id }} ({{ actor.role }}){% else %}<a href="/login">Sign in</a>{% end %}
{{ content }}
```

- A partial takes nothing (`{% include "footer.html" %}`), one positional value under its file stem (`{% include "card.html" with c %}` -> `card.*`), or named `key=value` arguments including literals (`{% include "pager.html" with range=page_range, prev=prev_url, tone="warn" %}` -> `range`, `prev`, `tone`). It sees nothing else from the caller.
- It is compiled into each place that includes it and checked there: the value must have the columns it uses.
- A layout sees `{{ title }}`, `{{ head }}`, `{{ content }}`, `{{ path }}`, `{{ query.<name> }}` (percent-decoded query parameter, empty when absent), `{{ page.<field> }}` (optional scalar field from the page's `[output]`, falsy/empty on pages that omit it — e.g. `{% if page.lean_shell %}` or `{{ page.pending_count }}`), and `actor` (absent when nobody is signed in, so use it inside `{% if actor %}`).
- A page may place an optional `head.html` beside `view.html` (same `[output]` scope as `view.html`) for per-page `<meta>`, `<link rel="canonical">`, Open Graph, or `<script type="application/ld+json">{{ schema | json_ld }}</script>` (`| json_ld` keeps JSON quotes unescaped while breaking `</` and `<!--`). Rendered at `{{ head }}` in the layout, or auto-injected before `</head>` if the layout omits `{{ head }}`.
- In `layouts/error.html`, `{% include "partials/footer.html" %}` shares the error variables. Omit `with`. The expanded page must contain `{{ message }}`.
- A page picks its layout with `layout = "main"`; `layouts/error.html` is the error page (`{{ message }}`, `{{ code }}`, `{{ status }}`, `{{ back }}`, and `{% if back %}` / `{% if status == 404 %}` / `{% if code == "not_found" %}` blocks; override default error text per code under `[messages]` in `kumi.toml`).
- A layout that shows the actor makes a live page one render per caller.

Usual diagnostics: `E020` a name the partial or the layout does not have, or a layout that does not exist.

Related: `kumi docs page`, `kumi docs live`.

## lists: lists as input, output and query argument
<!-- also: list, list input, in query, checkboxes -->

```toml
[input]
ids = { type = "list:int", max_items = 100, min = 1 }        # Vec<i64>
tags = { type = "list:text", max_items = 10, max = 40, trim = true }

[output]
tags = "list:text"

[query.by_ids]
sql = "SELECT id, title FROM articles WHERE id IN (:ids) ORDER BY id"
args = { ids = "list:int" }      # cx.db.by_ids(&ids)
returns = "many"
```

- Lists hold `int`, `text` or `uuid`. HTTP inputs also accept `float` and `bool`. Set `max_items` and any item rules (`min`, `max`, `one_of`, `trim`).
- By default a missing list is empty. With `ids = { type = "list:int?", max_items = 100 }` omission gives `None` and `[]` gives `Some(vec![])`. Use JSON for PATCH requests that distinguish them.
- It arrives as a JSON array or as a field given once per item (`ids=1&ids=2`: checkboxes, `<select multiple>`).
- In SQL a list argument is written `column IN (:ids)` or `NOT IN (:ids)`. PostgreSQL also accepts `column = ANY(:ids)` and `column <> ALL(:ids)` and binds one typed array (`bigint[]`, `text[]` or `uuid[]`). SQLite uses `IN` with JSON.
- A second list for a listing: collect the ids of the first and ask `WHERE article_id IN (:ids)`.
- A view walks an output list: `{% for tag in tags %}{{ tag }}{% end %}`.
- In an example: `input = { ids = [1, 2] }`, `ok = { tags = ["a", "b"] }` or `ok = { tags = 2 }`.

Usual diagnostics: `E030` an optional list, a list of another type, no `max_items`; `E120` a list argument outside a supported list predicate.

Related: `kumi docs input`, `kumi docs query`.

## dates: dates and times
<!-- also: date, datetime, dates and times, time -->

```toml
[input]
due = "date"                     # Date
starts = "datetime?"             # Option<DateTime>

[query.overdue]
sql = "SELECT id, due FROM invoices WHERE due < :today ORDER BY due"
args = { today = "date" }        # cx.db.overdue(Date::from_ms(cx.now))
returns = "many"
```

- `date` is a calendar day (`2026-12-31`), `datetime` an instant in UTC (`2026-12-31T09:30:00.000Z`). Input also takes `2026-12-31T09:30` and an offset.
- In `schema.sql`: `DATE` and `DATETIME` on SQLite, `DATE` and `TIMESTAMPTZ` on PostgreSQL.
- In a body: `Date::from_ms(cx.now)`, `Date::new(2026, 12, 31)` and `Date::parse(..)` (both return `Option<Date>`), `d.plus_days(n)`, `d.days_since(earlier)`, `d.year()`, `d.weekday()` (`1` = Monday .. `7` = Sunday), `t.ms()`, `t.plus_ms(n)`, `t.date()`, `t.year()`/`month()`/`day()`/`weekday()`/`hour()`/`minute()`/`second()`. For local time and DST: `t.in_tz("Europe/Copenhagen")` returns `Option<LocalDateTime>`, `t.in_offset(60)` returns `LocalDateTime` (`.year()`, `.month()`, `.day()`, `.hour()`, `.minute()`, `.format_date()`, `.format_hm()`, `.format_ymd_hm()`, `.offset_mins()`), `tz_offset_mins("Europe/Copenhagen", cx.now)`, and `DateTime::from_tz_local(y, m, d, h, min, s, tz)`. They compare with `<` and cannot panic. "Now" is always `cx.now`.
- In a view: `{{ due }}` prints the day; filters `date`, `datetime`, `year` and `iso`.
- In an example: `input = { due = "2026-12-31" }`, `ok = { due = "2026-12-31" }`, and `now = 1800000000000` fixes the clock.
- Worked epoch-ms UTC dates: `1700000000000` = `2023-11-14` (`22:13:20Z`), `1735689600000` = `2025-01-01` (`00:00:00Z`), `1767225600000` = `2026-01-01` (`00:00:00Z`), `1800000000000` = `2027-01-15` (`08:00:00Z`). One day = `86_400_000` ms.
- Times kept as `int` Unix milliseconds still work: `cx.now`, the filters `date`, `datetime` and `year`.
- Money is `int` in cents, printed with `money` (use `float` only for real decimal measurements, never money).

Related: `kumi docs input`, `kumi docs query`.

## job: a background job and schedules
<!-- also: jobs, schedule, schedules, queue, cron, steps, retry, timeout, concurrency -->

```toml
# scripts/billing/deliver_invoice/spec.toml
kind = "job"                     # no route, no actor
schedule = "daily 08:00"         # optional: "every 15m", "daily 08:30", or 5-field cron (+ optional IANA zone)
retry = { max = 8, backoff = "2s", max_backoff = "15m" }   # optional total attempts including first run (1..=100; 1 try + 3 retries = `retry = 4`)
timeout = "5m"                   # optional (1s..=1h; default 120s)
concurrency = { key = "input.invoice_id", limit = 1 }      # optional global or per-key cap
steps = ["fetch", "deliver"]     # optional durable steps (`cx.steps.current()` / `.advance(ms)` / `.goto(step, ms)`)

[input]
invoice_id = "int"               # a scheduled job has no required input
```

```toml
# queueing script
[effects]
jobs = ["billing/deliver_invoice"]
```

```rust
cx.jobs.billing_deliver_invoice(0, invoice.id);   // delay_ms, then job inputs
cx.jobs.billing_deliver_invoice_once(0, &format!("inv:{}", invoice.id), invoice.id); // dedupe by (job, key)
cx.jobs.billing_deliver_invoice_at(run_at_ms, invoice.id); // absolute epoch ms
cx.jobs.billing_deliver_invoice_once_at(run_at_ms, &format!("inv:{}", invoice.id), invoice.id);
cx.jobs.cancel_billing_deliver_invoice(&format!("inv:{}", invoice.id)); // cancel pending keyed job (reschedule atomically if followed by _once/_once_at)
```

- Queued jobs run after the queueing script commits; errors drop them unless the error sets `keep_jobs = true`. `<job>_once(delay_ms, key, ...)` stores at most one row per `(job, key)` in `kumi_jobs` (finished rows hold the key until `KUMI_RETAIN_DAYS` sweeps them; permanently failed rows hold it until deleted — put a version/window in the key to re-queue on purpose).
- Writes, non-empty JSON `Output` (`kumi_jobs.output`), runtime (`kumi_jobs.duration_ms`, shown by `kumi jobs --json`), and completion share one transaction. Inside a job: `cx.job.attempt()`, `.max_attempts()`, `.is_last_attempt()`, and `.elapsed_ms()` (monotonic ms in worker; `0` in tests). Stage `attempt = 5` in `[[example]]`.
- `concurrency` caps active claims across replicas; `steps` chains durable steps (test with `step` / `next_step` in `[[example]]`).
- Schedules accept a trailing IANA zone with DST (`"daily 05:00 Europe/Copenhagen"`). Filter per server via `KUMI_SCHEDULES=off` or a comma list, set `[jobs] schedules_default = "off"` in `kumi.toml`, or pause/resume individual schedules at runtime in `/_kumi/jobs` (`kumi_schedules.paused`). After downtime a schedule runs once — query by data, not run count.
- **Background page data:** HTML GET pages do not queue jobs; compute into a snapshot table from a scheduled job, add `POST /.../refresh` queueing `<job>_once` + redirect back, and set `live = true` + `watch = ["snapshots"]` on the page.
- Test queueing with `jobs = 1` / `jobs_queued`; job examples omit `actor`.

Diagnostics: `E014` non-job in `effects.jobs`; `E022` invalid schedule or required input; `E047` invalid `retry`, `timeout`, `concurrency`, or `steps`.

Related: `kumi docs mail`, `kumi docs examples`.

## mail: send mail
<!-- also: email, send mail, outbox -->

```toml
[effects]
mail = true                      # adds cx.mail
```

```rust
cx.mail.send(&customer.email, "Your invoice", &format!("Total: {}", money(invoice.total)));
// Or multipart HTML, Reply-To, and List-Unsubscribe via the Mail builder:
cx.mail.send_mail(
    Mail::new(&customer.email, "Your invoice", "Plain fallback")
        .html("<p>HTML body</p>")
        .from("Billing <billing@example.com>") // same @domain as KUMI_MAIL_FROM
        .reply_to("billing@example.com")
        .list_unsubscribe("<https://example.com/unsub?t=abc>")
        .tag("category", "invoice")
        .idempotency_key(&format!("inv-{}", invoice.id)),
);
```

```toml
[[example]]
name = "sends the invoice"
input = { id = 1 }
ok = {}
mails = 1
mail_contains = ["n@example.com", "300.00"]
```

- `mail_contains` in `[[example]]` checks `to`, `subject`, plain text, HTML body, `reply_to`, and `list_unsubscribe`.
- The message is stored in the script's transaction and delivered after the commit. A script that returns an error sends nothing.
- A script gives the recipient, the subject and the text. The sender and the way of delivery are the server's (`KUMI_MAIL`: printed, SMTP, HTTPS webhook, or Resend; any returned message `id` is saved in `kumi_outbox.provider_id`).
- A failed delivery is tried again after 1, 4, 16 and 64 minutes.
- Under `kumi serve` mail is printed to the server's output as JSON lines.
- Not on a page: a page only reads (`E015`).

Related: `kumi docs job`, `kumi docs examples`.

## sessions: sign-in and sessions
<!-- also: session, sign-in, sign in, login, logout, cookie -->

```toml
actor = "public"

[effects]
read = ["users"]
session = true                   # adds cx.session
```

```rust
cx.session.sign_in(user.id, &user.role);   // a signed cookie with the id and the role, good for 30 days
cx.session.sign_out();                     // ends the caller's own session
cx.session.end_all(user.id);               // ends every session of that user, on every device (a changed password, a demotion)
```

```toml
[[example]]
name = "signs in"
input = { email = "ada@example.com", password = "invoicing-demo" }
ok = { user_id = 7 }
session = "signed_in"            # or "signed_out", "unchanged"
```

- `[sessions]` in `kumi.toml` configures `max_age` (absolute cookie TTL in seconds, `60..=31536000`, default 30 days) and optional `idle_timeout` (sliding idle expiry in seconds; auto-refreshes once 25% of the idle window elapses without extending `max_age`).
- For UUID/text user IDs: `cx.session.sign_in_sub(sub, role)` / `cx.session.end_all_sub(sub)` expose `cx.actor.sub`, `{{ actor.sub }}`, `watch = ["t.col = actor.sub"]`, `x-kumi-actor: <uuid>:<role>`, and `actor = { sub = "..." }` in examples.
- `login = "/login"` in `kumi.toml` is where a signed-out browser is sent; an API client gets 401.
- The role in the cookie is the role at sign-in. To end every session, change `KUMI_SECRET`.
- A session can outlive its user row: look the user up and return `Err(Error::Unauthorized)`.
- `[jwt]` (or `[[jwt]]` for multiple identity providers) in `kumi.toml` verifies RS256 and ES256 (P-256) `Authorization: Bearer <jwt>` tokens against cached JWKS endpoints (`jwks_url`/`jwks_url_env`, `issuer`/`issuer_env`, optional `audience`/`audience_env`, `role`, `role_claim`, `query` taking `:sub`, `resource_metadata` for RFC 9728 `WWW-Authenticate` on `401`, and `optional = true`). Multi-provider `[[jwt]]` routes each token by `iss` before verifying signature and claims. Set `jwt_skip_query = true` on a script's `spec.toml` to verify the JWT and populate `cx.actor.sub` without running `[jwt].query` (e.g. lockout or account-status routes).
- A job has no session (`E015`).

Related: `kumi docs passwords`, `kumi docs roles`, `kumi docs limits`.

## passwords: store and check a password
<!-- also: password, hash, sign-up, signup, scrypt -->

```toml
[effects]
write = ["users"]
session = true
password = true                  # adds cx.password
```

```rust
let hash = cx.password.hash(&input.password);            // first: no transaction is open yet
if cx.db.user_by_email(&input.email)?.is_some() { return Err(Error::EmailTaken); }
let id = cx.db.insert_user(&input.email, &hash)?;
```

```rust
// sign-in: one answer for "no such account" and "wrong password"
let Some(user) = cx.db.user_by_email(&input.email)? else {
    let _ = cx.password.verify_absent(&input.password);  // costs what a verify costs
    return Err(Error::WrongLogin);
};
if !cx.password.verify(&input.password, &user.password_hash) { return Err(Error::WrongLogin); }
```

- `hash` returns the string to store; `verify(password, stored)` is false for anything that is not such a string.
- One hash or verify takes about 55 ms on a server: hash before the first query, and put a `limit` on the script.
- The declared error is not 401 or 403 (`E025`); the example app uses 422.
- A seed or an example gets a hash from `kumi password <text>`.
- Give the input a `max`. Not on a page (`E040`).

Related: `kumi docs sessions`, `kumi docs limits`.

## http: call another server
<!-- also: outbound, requests, api, call another server, curl, requests to other servers -->

```toml
[effects]
write = ["orders"]
http = ["hooks.example.org", { host = "api.stripe.com", secret = "STRIPE_KEY" }]
```

```rust
let answer = cx.http.post_form("https://api.stripe.com/v1/payment_intents", &[("amount", &order.total.to_string())]);
if answer.status == 0 { return Err(Error::PaymentsDown); }          // no answer came
let Some(intent) = answer.text("id").filter(|_| answer.ok()) else { return Err(Error::Declined) };
cx.db.set_intent(&intent, order.id)?;                                // writes come after the request
cx.http.post_json_later("https://hooks.example.org/orders", &format!("{{\"intent\":{}}}", json_text(&intent)));
```

- `get`, `post_json`, `post_text`, `post_form`, `put_json`, `put_text`, `patch_json`, `delete`, `delete_json` wait before the first write (reads may come first); `stream_post_json` / `stream_post_json_sse(url, body, |ev, data| ...)` stream chunked LLM/SSE responses incrementally (pair with `format = "sse"` actions and `cx.stream.event`/`.json`/`.data`/`.comment`, ending with `event: done`). Chain `.retries(n)` (`0..=5`) for 408/409/429/5xx/network backoff; set route `timeout = "90s"` to override `KUMI_RUN_TIMEOUT`. `post_json_later` commits and retries after commit.
- `http = ["env:WEBHOOK_HOSTS"]` reads comma-separated exact public hostnames. Empty or unset allows none. HTTPS only, pinned DNS, no redirects. Stage `env = { WEBHOOK_HOSTS = "hooks.example.org" }` in an example.
- Only declared hosts (`host`, `host_env = "VAR"` taking a host, `host:port`, or `http(s)://` URL, or `{ host = "*" }` blocking private IPs), over `https` (`http://` on loopback or `allow_private = true` — the sanctioned pattern for calling a local PDF/media/CRDT sidecar). Outbound HTTPS trusts Mozilla's WebPKI roots plus any PEM bundle in `KUMI_TLS_CA` (e.g. private or Cloudflare Origin CAs). Non-live, non-cached `format = "json"` GET pages may declare `http` for waited calls. Host options: `secret` (`optional = true`), `basic = true`, `url_secret = true` (`{secret}` in URL), `json_secrets = { "a.b" = "ENV" }`, `field`, `bearer = true` (`cx.http.bearer`), `headers`, `timeout_secs`, `max_bytes`, `user_agent`, `follow_redirects`.
- `answer.final_url`, `answer.ms`, `answer.error` (`private_address`|`invalid_url`|`timeout`|`dns`|`tls`|`connect`|`redirect`|`too_large`|`network`; stage `{ status = 0, error = "timeout" }`), `.header(name)`, `.json()`, `.items(path)`, `.text(path)`/`.int`/`.flag`. Sign with `hmac_sha256_hex` / `sha256_hex`; build JSON with `Json::object`/`array`/etc. Waited POSTs send `Idempotency-Key` (`cx.http.key(&k)`).
- Examples: `http = [{ status = 200, body = '{"id":"1"}' }]` answers waited calls in order; assert with `http_sent`, `http_contains` (`<ENV_NAME>` placeholders), and `http_lacks`.

Usual diagnostics: `E041` an entry that is not a host; `E042` an address in the body to a host that is not declared; `E040` on a page.

Related: `kumi docs job`, `kumi docs limits`.

## nested: an object or a list of objects as input or output
<!-- also: types, types.toml, shared types -->

Declare the object in the script (`[types.Line]`) or share it across every script and `helpers/*.rs` in a root `types.toml` (`[Line]` at top level, next to `queries.toml`), then use it by name as an input or output field's type. Shared `types.toml` structs implement `Default` and are in scope directly inside `helpers/*.rs` and `helpers/*_test.rs` (unqualified or via `types::Line` / `use types::Line;`).

```toml
[types.Line]
sku = { type = "text", min = 1, max = 20 }
quantity = { type = "int", min = 1, max = 1000 }
note = { type = "text?", max = 80 }

[types.Address]
street = { type = "text", max = 80 }
zip = { type = "text", min = 4, max = 10 }

[input]
lines = { type = "list:Line", min_items = 1, max_items = 50 }
ship_to = "Address"
bill_to = "Address?"

[output]
lines = "list:Line"
```

```rust
for line in &input.lines {
    cx.db.add_line(id, &line.sku, line.quantity)?;
}
Ok(Output { lines: input.lines.clone() })
```

- A type's fields are written as input fields are; a field may have another type (`gift = "Gift?"`, `list:Part` with `max_items`), three objects deep at most. Text needs `max`, a list `max_items`.
- Input: an action only. Output: an action or a page. In the body they are plain structs deriving `Default` and `Vec`s (`MyType { required: 1, ..Default::default() }` works when adding optional fields; `kumi show <script>` prints them).
- Wire: JSON, URL-encoded forms, and `multipart/form-data` text fields (`new FormData(form)` works on any action, even without `[files]`). A form names each place: `<input name="lines[0].sku">`, `<input name="ship_to.zip">`; a form shown again fills it with `{{ form.lines[0].sku }}` and says why with `{{ invalid.lines[0].sku }}`.
- A broken rule is `invalid` with its place: `lines[2].quantity: must be at least 1`.
- A view loops over a list of objects and reads plain fields: `{% for line in lines %}{{ line.sku }}{% end %}`, `{{ ship_to.zip }}`.
- Examples: `input = { lines = [{ sku = "P-1", quantity = 2 }], ship_to = { street = "Main St 1", zip = "8000" } }`; `ok = { lines = [{ sku = "P-1" }] }` compares the fields it names, `lines = 1` counts. Counts work inside objects too, e.g. `ok = { directory = { users = 2 } }`.
- A provider's webhook body is not yours to type: read it with `cx.payload` (`kumi docs webhooks`).

Diagnostics: `E070` a type's name or form, `E071` an undeclared type, `E072` an unbounded field in a type, `E073` a type inside itself or too deep, `E074` nested input on a page or a job, `E075` an example with a field its type lacks.

Related: `kumi docs input`, `kumi docs lists`, `kumi docs webhooks`.

## replay: record a call's input and run the call again

Start the server with `KUMI_RECORD=errors` (calls that ended in an internal error or a panic) or `KUMI_RECORD=all`; `kumi serve` sets `errors` by itself. A recorded call has an id: in development the failed call's own answer names it with the command (`"replay": "kumi replay 17"`), and the dashboard lists a script's calls and links the recorded ones.

```
KUMI_RECORD=errors ./app                  # a release needs [ops] call_log = true; or: KUMI_RECORD=all kumi serve
kumi replay 1234                          # on a snapshot of the environment's database
kumi replay 1234 --db ./copy-of-prod.db   # on a snapshot of that SQLite file
kumi replay 1234 --db postgres://...      # in a PostgreSQL database that is a copy; rolled back
kumi replay 1234 --quick                  # in kumi's interpreter: nothing is built
kumi replay 1234 --json                   # one JSON object: outcome, statements, rows changed, what was left out
```

```toml
[input]
email = { type = "text", max = 200 }
password = { type = "text", max = 200, secret = true }   # never written down
```

- The call runs again with its recorded input, caller, seed and time, in a transaction that is rolled back. Printed: the answer, each statement with its values, the rows changed, and whether it ended as recorded.
- It runs on the data as it is now: "another outcome" means the rows it reads have changed since, or the code has.
- Never stored: an input with `secret = true`, a file's bytes, cookies and headers, a `[webhook]` body (unless the spec says `record = true`). `record = false` at the top of a spec keeps a script out altogether.
- A call whose record lacks something is refused with the names; nothing is guessed. A job's run is recorded and run again the same way, by its id: its payload is in the record.
- Bounds: `KUMI_RECORD_BYTES` per call (64 kB), `KUMI_RECORD_DAYS` (7), the call log's row cap.
- A replay sends no mail, queues no job and makes no request to another server.

Diagnostics: `E080` `secret` on something that is not a plain text input, `E081` a `record` that is not true or false, `E082` an input given to `cx.password` that is not marked secret.

Related: `kumi docs webhooks`, `kumi docs files`, `kumi docs forms`.

## files: take an uploaded file, keep it, show it
<!-- also: file, upload, uploads, attachment, attachments, avatar, multipart, file_url -->

```toml
kind = "action"                  # only an action takes a file
route = "POST /invoices/:id/attachment"
actor = "user"

[input]
id = { type = "int", min = 1 }
doc = { type = "file", max_bytes = 5000000, accept = ["application/pdf", "image/png"] }
# photos = { type = "list:file", max_items = 5, max_bytes = 2000000, accept = ["image/jpeg"] }

[effects]
write = ["invoices"]
files = true                     # adds cx.files
```

```rust
let file = cx.files.keep(&input.doc)?;                 // an id (int) to store in a row
cx.db.set_attachment(invoice.id, file, &input.doc.name)?;
// input.doc.name, .size, .content_type, .sha256, .raw (true for raw HTTP bodies); .text(100_000) -> Option<String>
```

```html
<a href="{{ invoice.attachment | file_url }}">{{ invoice.attachment_name }}</a>
```

- Forms post `multipart/form-data`; JSON callers send `{"name","type","base64"}`; API callers posting a raw body (e.g. `text/csv`) to an action with one `file`/`file?` input bind it (`file.raw == true`, `file.name == "upload"`).
- `max_bytes` is required (`413` if larger; wrong type is `invalid`; pre-read `401`/`403`/`503`/`507`, bad form `400`).
- `content_type` is sniffed for PNG/JPEG/GIF/WebP/AVIF/PDF (served inline); `image/svg+xml` validates a UTF-8 `<svg>` root and downloads as `attachment` + `sandbox` (`<img>` renders safely); `name` is cleaned and never a path; HTML downloads as `application/octet-stream`.
- `keep` returns a `BIGINT` id; `forget(id)` drops it; `| file_url`, `file_url(id)` / `public_file_url(id)` (usable in JSON pages without `[effects] files`), and `cx.files.url(id)` sign a 1–2h URL (`public_url(id)` for CDN).
- **Direct uploads (R2/S3):** `cx.files.presign_upload(content_type, max_bytes, ttl_secs)?` returns `PresignedUpload { key, url, ... }` (SigV4 `PUT` on S3/R2; signed `PUT /_kumi/upload/<tok>` in dev). Constrain user `content_type` via `one_of` or an allowlist returning `Error::Invalid` first (bad MIME strings return `DbError`). After `PUT`, `cx.files.confirm_upload(&key, &name, &content_type, max_bytes)?` verifies via `HEAD` and returns a kept id.
- With `[effects] files = true`, Postgres needs `KUMI_FILES=<dir>` or `KUMI_FILES=s3` (`KUMI_S3_BUCKET`, `KUMI_S3_ACCESS_KEY_ID`, `KUMI_S3_SECRET_ACCESS_KEY`, optional `KUMI_S3_ENDPOINT`/`KUMI_S3_REGION`/`KUMI_FILES_PUBLIC_URL`/`KUMI_FILES_PROXY`). On `s3`, cross-origin `fetch()` (`Origin`, no `Range`, ≤ 16 MiB) streams directly with Kumi `[cors]` headers (avoids `302` → `Origin: null`; for larger/`Range` redirects, allow `"*"` on bucket `GET`/`HEAD`). SQLite uses `<db>.files`; upload-only apps need no `KUMI_FILES`.

```toml
[[example]]
name = "attaches a receipt"
input = { id = 1, doc = { file = "fixtures/receipt.pdf" } }   # or { name = "a.txt", text = "..." }
ok = { attached = true }
db = [{ sql = "SELECT COUNT(*) FROM kumi_files WHERE name = 'receipt.pdf'", is = 1 }]
```

Usual diagnostics: `E060` no `max_bytes`; `E061` an `accept` entry that is no content type; `E062` a file on a page or a job; `E063` an example's file that cannot be read.

Related: `kumi docs input`, `kumi docs examples`, `kumi docs forms`.
## download: answer a file (an export, a download)
<!-- also: export, csv, file answer, attachment download, FileAnswer, Csv, pdf, ics, calendar -->

```toml
kind = "page"                    # a GET a link points at; an action (POST) can answer a file too
route = "GET /invoices/:id/lines.csv"
actor = "user"

[input]
id = { type = "int", min = 1 }

[output]
file = { types = ["text/csv"], max_bytes = 5000000 }   # the only line: the answer is the file

[[example]]
name = "the lines as CSV"
seed = "..."
input = { id = 1 }
ok = {}
file_name = "invoice-1.csv"
file_type = "text/csv"
file_text_contains = ["description,quantity\r\n", "Design,10\r\n"]
```

```rust
let mut csv = Csv::new();
csv.row(&["description", "quantity"]);
for line in cx.db.lines(invoice.id)? {
    csv.row(&[&line.description, &line.quantity.to_string()]);
}
Ok(Output { file: FileAnswer::csv(&format!("invoice-{}.csv", invoice.id), csv) })
// FileAnswer::text(name, "text/plain", text), FileAnswer::bytes(name, "application/pdf", bytes)
// FileAnswer::kept(id): a kept file, sent from the store, never held in memory
```

- No `view.html`, `title`, `layout`, `watch`, `redirect` or `form`. Caller rules, input, queries and errors as in any script.
- `Csv` quotes as RFC 4180 says and lets no cell be a formula (`=`, `+`, `-`, `@` at the start get an apostrophe). Never build CSV with `format!`.
- The type must be one of `types`, a built file at most `max_bytes`, and the bytes what the type says: otherwise the call is `500` and the log says why. Tests hold every example and the property test to it.
- Sent as a download (`attachment`); pictures, PDF, plain text, ICS, and XML (`application/xml`, `text/xml`, `application/rss+xml`, `application/atom+xml`) can be served `inline` (XML is always sandboxed with `CSP: default-src 'none'; sandbox` + `nosniff`). Never HTML, SVG, JavaScript or CSS.
- Large or slow: a job builds it and keeps it (`files = true`, `cx.files.keep_text(name, type, text)?`), a row holds the id, and a page answers `FileAnswer::kept(id)`. Nothing is streamed while it is made.
- Examples: `file_name`, `file_type`, `file_text_contains`, `file_text_lacks`, `file_bytes`; for a kept file `file_kept = <id>` alone.
- `kumi test --quick` does not run such a script; `kumi test` does.

Usual diagnostics: `E090` the line under `[output]`; `E091` a type that is never answered; `E092` a file answer where there is none; `E093` a type in the body that `types` lacks.

Related: `kumi docs files`, `kumi docs page`, `kumi docs job`.

## webhooks: take a signed webhook
<!-- also: webhook, signature, signed, hmac, hmac-kv, stripe-signature, tiktok, tiktok-signature, incoming webhook, payload -->

```toml
kind = "action"
route = "POST /hooks/stripe"
actor = "public"

[webhook]
secret = "STRIPE_WEBHOOK_SECRET"     # an environment variable, read at start
scheme = "stripe"                    # or "hmac-kv" (with header, optional prefix), "tiktok", "svix", "hmac-sha256" (with header), "token" (header token), or "none" (unsigned, no secret)

[input]
id = { type = "text", max = 100 }    # top-level fields of the body, as usual

[[example]]
name = "a paid invoice is recorded"
payload = '{"id": "evt_1", "type": "invoice.paid", "data": {"object": {"customer": "cus_1"}}}'
ok = {}

[[example]]
name = "a forged request is refused"
payload = '{"id": "evt_2", "type": "invoice.paid"}'
signed = false
err = "unauthorized"
```

```rust
if cx.db.seen(&input.id)?.is_some() { return Ok(Output {}); }       // senders deliver twice
let Some(customer) = cx.payload.text("data.object.customer") else { return Ok(Output {}) };
```

- The server checks the signature over the raw body before the script runs, and answers `401` otherwise. Nothing to write for it. Set `optional = true` under `[webhook]` so the server can start when that secret is unset (unsigned/unconfigured requests still answer `401`).
- `cx.payload.text(path)`, `.int(path)`, `.flag(path)` / `.bool(path)`, and `.json(path)` (`Option<Json>`, `""` for root) read the sender's nested JSON; `cx.payload.raw()` returns the raw UTF-8 body and `cx.payload.sha256()` returns the hex SHA-256 of the raw signed body.
- `tiktok` reads `TikTok-Signature: t=<seconds>,s=<hex>` (HMAC-SHA-256 of `<t>.<body>`; `secret` names the app's client secret); one matching `s` of several is enough; `tolerance = 300` by default, `header = "..."` if a proxy renames it.
- `hmac-sha256` also takes `encoding = "base64"`, `prefix = "sha256="`, `timestamp = "x-timestamp"` (a header of Unix **seconds**; then `<timestamp>.<body>` is signed) and `tolerance = 300` (seconds).
- `token` checks a static shared-token header (`header = "x-webhook-token"`, optional `prefix = "Bearer "`) in constant time against `secret`.
- An example's `payload` is signed by the test and goes through the same check (you can combine `payload` with `input = { ... }` for route/query params without altering the signed raw body); `signed = false` is a forged one. The property test calls with an empty payload.
- Answer success for events you do not handle, and for one you have seen.

Usual diagnostics: `E044` a `[webhook]` that cannot be read, or on a script that is not a public action; `E013` `signed = false` with anything but `err = "unauthorized"`.

Related: `kumi docs http`, `kumi docs limits`.

## limits: a rate limit on a script
<!-- also: limit, rate limit, rate limits, 429 -->

```toml
kind = "action"
route = "POST /login"
actor = "public"
limit = "60/minute per address"      # public scripts count by address
# limit = "10/minute per actor"      # signed-in callers, by id
```

- Form: `"<calls>/<second|minute|hour|day> per actor|address|key|input.<field>"`. Optional `limit_unless_role = "legacy"` (or `["legacy", "internal"]`) skips the limit for matching roles.
- Over the limit the caller gets `429` with the error `rate_limited` and `Retry-After`, before the script runs. Nothing is declared under `[errors]`, and there is no example to write for it.
- Every call counts, also one that fails an input rule.
- Examples and the property test call the script directly and are not limited.
- Counted in the memory of one server process.
- Put one on scripts that take a password, on public scripts that write or send mail, and on scripts that wait for another server.

Usual diagnostics: `E043` a limit that cannot be read, `per actor` on a public script, or a limit on a job.

Related: `kumi docs passwords`, `kumi docs http`.

## postgres: write for PostgreSQL
<!-- also: postgresql, pg, writing for postgresql -->

`database = "postgres"` in `kumi.toml`. SQL is never translated: an app is written for one database.

```sql
CREATE TABLE invoices (
  id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,   -- not INTEGER PRIMARY KEY
  total BIGINT NOT NULL,                                     -- INTEGER holds 32 bits here
  paid BOOLEAN NOT NULL DEFAULT false
);
```

```toml
[query.insert]
sql = "INSERT INTO invoices (total) VALUES (:total) RETURNING id"   # returns = "id" needs RETURNING id
args = { total = "int" }
returns = "id"
```

- `COALESCE(SUM(amount), 0)::bigint`: `SUM` over `BIGINT` is `NUMERIC`, which a script cannot read uncast. Plain `TIMESTAMP` and `TIMESTAMPTZ` both read as `datetime`; convert array columns with `to_json(col) AS col` (`cols = { col = "json" }`).
- Multi-service shared PostgreSQL: set `[db] runtime_schema = "kumi_<service>"` (works with both default Kumi-managed migrations and `migrations = "external"`). Kumi keeps each service's `kumi_*` tables and scoped `FOR EACH STATEMENT` live triggers inside its own `runtime_schema` so sibling services sharing one DB never collide; `migrations = "external"` skips live triggers by default unless `live_triggers = true` is set, and `KUMI_MIGRATE=off` starts read-only apps with zero DDL.
- Booleans are `true` and `false`. `INSERT ... ON CONFLICT DO NOTHING` instead of `INSERT OR IGNORE`. `ILIKE` ignores case.
- Where the type of a parameter cannot be told, cast it: `:limit::bigint`.
- A script that writes runs in a `SERIALIZABLE` transaction and retries automatically on serialization conflicts (`?`). High-contention scripts that prefer row-level locking can set `isolation = "read committed"` in `spec.toml`.
- `kumi test --quick`, compiled `kumi test`, `kumi engines`, and `kumi render` all run against the local PostgreSQL server kumi manages (PostgreSQL 16+), in private scratch schemas. (To test a failing probe query in an `[[example]]`, `seed = "DROP TABLE ..."` works in the isolated test DB.)
- `REFRESH MATERIALIZED VIEW [CONCURRENTLY] <name>` is allowed in action/job queries (`returns = "exec"`) for any `MATERIALIZED VIEW` declared in `schema.sql` and listed in `[effects] write`.
- Extensions (`unaccent`, `pg_trgm`, `vector`, `citext`, `btree_gin`, `btree_gist`, `pgcrypto`, `uuid-ossp`) declared with `CREATE EXTENSION IF NOT EXISTS` in `schema.sql` work automatically in `kumi check`/`kumi test`. Format `pgvector` embeddings with `pg_vector(&floats)` and bind as `text` (`ORDER BY embedding <=> :v::vector LIMIT 10` on HNSW/IVFFlat, or `tsvector` GIN + `pg_trgm` GiST `<->` KNN with `LIMIT`).

Usual diagnostics: `E107` `returns = "id"` without `RETURNING id`; `E102` an argument's type is not the one PostgreSQL works out; `E103` a column of a type a script cannot read (cast it and declare it in `cols`); `E106` a scan.

Related: `kumi docs query`, `kumi docs schema`.

## clients: typed clients, mobile and desktop apps
<!-- also: client, typescript, swift, kotlin, mobile, ios, android, desktop, macos, linux, windows, clients and native apps -->

```
kumi client ts|swift|kotlin [--out <dir>]   # one file: clients/ts/client.ts, ...
kumi mobile ios|android [--out <dir>]       # a native mobile project around the pages
kumi desktop macos|linux|windows|build|dev [--release] [--out <dir>]  # native desktop project & bundle
```

- One function per script with a route: `invoices/add_line` is `invoicesAddLine`, with `InvoicesAddLineInput`, `InvoicesAddLineOutput`, `InvoicesAddLineError`.
- A failed call is a value of the script's error type: its declared errors, then `invalid`, `unauthorized`, `forbidden`, `bad_request`, `rate_limited` when the script has a `limit`, then `unexpected`.
- A live page gets `watchInvoicesShow(...)` and `queryInvoicesShow(...)` (`LiveQuery`), multiplexed over a single WebSocket (`/_kumi/ws`, direct JSON push, automatic SSE fallback). Pass `getToken` to `new KumiClient({ baseUrl, getToken })` for short-lived JWTs (automatic 401 retry + WS `{ op: "auth", token }` re-auth on refresh). Bind React once via `createKumiHooks(React)` for `useKumiQuery` (accepting `null | undefined` to skip), `useKumiPaginatedQuery`, and `useKumiMutation` (with `withOptimisticUpdate` + rollback). `format = "sse"` actions also generate `stream<Action>(input, { onEvent })`.
- Run the command again after changing a spec and commit the result: a renamed field or a removed error is then a compile error in the caller.
- Two scripts whose shard and name join to the same word are refused.
- Mobile apps take `[mobile]` (`name`, `id`, `url`, `tabs`, `scheme`, `domains`, `accent`, `appearance`, `push`, `biometrics`, `offline`); desktop apps take `[desktop]` (`name`, `id`, `mode = "local"|"remote"`, `url`, `start`, `width`, `height`, `titlebar`, `tray`, `scheme`, `shortcuts`). Both inject `window.kumiNative` and support declarative `data-native-haptic`/`copy`/`share-url`/`open`.

Related: `kumi docs page`, `kumi docs live`.

## components: add a ready-made module
<!-- also: component, add, kumi add, module, api keys, audit log, billing -->

```
kumi components               # the ones this kumi carries, a line each
kumi add api-keys --dry-run   # what it would add and what it can reach; writes nothing
kumi add api-keys             # copy it into the app
kumi init shop --with accounts,teams   # a new app that starts with components
kumi add tags --from ../shared   # a component from a folder, or a git address (https://…#<ref>)
kumi component status         # what the app changed since the copy; is a newer version there
kumi component update api-keys   # a newer version, by a three-way merge
kumi component remove api-keys   # remove its files, reference copy and lock entry
```

- A component is ordinary scripts, tables and views. `kumi add` copies them in, and from then on they are the app's own: no dependency, nothing fetched, change them like any script.
- It says first what it adds and what the component can reach (other servers and the secret each is sent, your tables, mail, jobs), read from its scripts' `[effects]`.
- It never overwrites. A script, table, partial, static file, route or job name the app already has is refused with both sides named.
- It checks and tests the whole app with the component in a copy, and writes only when that passes. Nothing is committed.
- Afterwards: scripts under `scripts/`, tables at the end of `schema.sql`, a migration when the app has migrations, `components/<name>/` (the component as added, with its `README.md`: read it, leave the folder as it is) and `components.lock` (commit both).
- Its last lines are what is left for you: secrets to set, a link to add.
- An update keeps every file upstream did not change as the app has it, takes upstream's where the app did not change the file, and refuses a file both changed: the three versions are written to `.kumi/component-update/<name>/` (`.base`, `.yours`, `.upstream`); merge by hand, `kumi test`, then update again with `--keep <path>`. A changed schema becomes the next migration.

Usual diagnostics: `E050` no such component, or one that cannot be read; `E051` already added; `E053` something it brings is already there; `E054` the app lacks a table, column or layout it expects (`--layout <name>` names yours); `E055` the app with it fails a check or a test, and was not touched; `E056` an update met a file changed on both sides.

Related: `kumi docs schema`, `kumi docs landing`.

## landing: bring a branch onto the main branch
<!-- also: land, kumi land, merge -->

```
git commit -am "void an invoice"     # the work, committed on its branch
kumi land                          # onto the repository's main branch; kumi land <branch> for another
kumi land --check                  # decide and verify, move nothing
```

- It merges by script and by table, not by line: two branches collide only when both changed the same script, or the same table of `schema.sql`.
- The merged app is checked and tested (only shards whose inputs changed do any work), and the branch is moved only if that passes. Nothing is pushed.
- A refusal names what collided. The way out is always: `git merge <target>`, settle that one thing, `kumi test`, commit, land again.
- New migrations of the branch are renumbered after the target's.

Usual diagnostics: `E300` uncommitted files; `E301` the same script changed on both sides; `E302` the same table defined two ways; `E303` a table changed under a script that no longer passes; `E310` and `E311` the merged app fails the checks or a test.

Related: `kumi docs environments`, `kumi docs schema`.

## environments: run the app in a named environment
<!-- also: environment, env, serve, preview -->

```
kumi serve                         # the default: .kumi/dev.db, http://127.0.0.1:8080
kumi serve --env staging           # a database and a port of its own, settings from .env.staging
kumi env                           # this checkout's environments: address, database, running or not
kumi env copy default staging      # give staging a snapshot of default's data
kumi env remove staging
```

- An environment is the checkout's code with its own database (`.kumi/env/<name>/`), its own port (it follows from the name unless `KUMI_ADDR` is set) and its own settings file.
- The development database keeps its rows between starts. It is rebuilt from the seed when `schema.sql` or a migration changed, or with `--fresh`; `serve` says which happened.
- Under `serve` the dashboard is open at `/_kumi/`, the call log is on, and mail is printed.
- Pass `--port 3000`, `--addr 0.0.0.0:3000`, or `KUMI_ADDR=127.0.0.1:3000 kumi serve` for another address; pass `--watch` to rebuild and restart automatically when app files change (`/static/*` is served live from disk without rebuilding).
- A preview of a branch is a checkout of it and `kumi serve --env <name>`.

Related: `kumi docs landing`, `kumi docs releases`.

## releases: build a release and take one script back
<!-- also: release, build, deploy, rollback, manifest, ops, dashboard -->

```
kumi build --release               # .kumi/release/<app> and <app>.manifest.toml
kumi release diff old.manifest.toml new.manifest.toml
kumi release rollback new.manifest.toml --script invoices/send --to old.manifest.toml
```

- The result is one binary: the server, the scripts, SQLite, the schema, the migrations and the static files.
- The dashboard, the call log, error reporting and replay are in a release only when `kumi.toml` says so: `[ops]` with `dashboard = true`, `call_log = true`, `errors = true`, `replay = true`. `kumi serve` always has them.
- The manifest holds the hash of every script, the schema and each migration, and what built them. `diff` says which scripts a deploy changes and whether the database changes.
- `rollback` builds the release again with one script as it was in the older one, from git; it is refused when that script no longer passes in this release.
- The server needs `KUMI_SECRET`; settings are environment variables (`docs/deploy.md`). Pending migrations are applied at start.

Usual diagnostics: `E320` the older script no longer passes here; `E321` the older release's sources cannot be recovered from git.

Related: `kumi docs environments`, `kumi docs schema`.

## islands: client islands, static assets and headers
<!-- also: island, islands, island.ts, three, static, headers, inline_text, immutable -->

Drop `island.ts` (or `island.tsx`) inside a page folder `scripts/<shard>/<page>/` to add rich browser interactivity (Canvas, WebGL/Three.js, editors, charts) without a SPA. Plain pages pay zero bytes.

```ts
// scripts/site/home/island.ts
import type { Props } from "../../../.kumi/islands/site_home.props";

const props: Props = JSON.parse(document.getElementById("kumi-island-props")!.textContent!);
// Dynamic imports code-split automatically into lazy chunks under /_kumi/islands/
const { mount } = await import("./scene");
mount(props);
```

- `kumi check` generates `.kumi/islands/<shard>_<page>.props.d.ts` from `[output]`, bundles with `bun build --splitting` (or `esbuild`), injects `#kumi-island-props` + `<script type="module" src="/_kumi/islands/...">`, and serves every entry + chunk `immutable`. Exporting `export function mount(root, props, assets)` auto-invokes it (do not also self-boot). Sibling `*.worklet.ts`/`*.worker.ts` (or `.js`) files bundle as standalone modules typed in `IslandAssets` and passed via `#kumi-island-assets` / `assets`. On `live = true` pages, `[data-island]` is preserved across morphs and `kumi:live` carries `detail.props`.
- `ui.js` forms: `<fieldset data-show="mode == 'a'">` disables hidden fieldsets so hidden inputs do not submit; `<input type="radio" data-bind="mode">` syncs with `data-state`.
- Per-page `frame_ancestors = "*"` (or host list) sets CSP `frame-ancestors` and omits `X-Frame-Options: DENY`.
- Static files in `static/` serve at `/static/<path>` (`no-cache` + `ETag`); quoted `"/static/<path>"` in HTML and `url(/static/<path>)` in CSS auto-stamp `?v=<hash>` and serve `immutable`. Well-known root files (`favicon.ico`, `robots.txt`, `sitemap.xml`, `llms.txt`, `og.png`, `site.webmanifest`) plus `[static] root = [...]` serve at `/<name>`.
- For local `URL.createObjectURL(file)` previews, add `"blob:"` to `[security] img_src = ["'self'", "data:", "blob:"]` in `kumi.toml`. Per-script `[headers]` override response headers without duplicates (`"WWW-Authenticate"` is emitted only on `401` answers).
- For dynamic plain-text endpoints such as `/llms.txt`, return `FileAnswer::inline_text("llms.txt", "text/plain", text)` under `[output] file = { types = ["text/plain"], max_bytes = 65536 }`.

Usual diagnostics: `E097` island bundling failed or bundler missing; `E047` reserved header in `[headers]`.

Related: `kumi docs page`, `kumi docs download`, `kumi docs releases`.

## crypto: encrypt secrets at rest and read config env
<!-- also: encryption, seal, open, try_open, enc, config -->

```toml
[effects]
write = ["accounts"]
crypto = true                       # adds cx.crypto (authenticated encryption at rest)
env = ["OAUTH_CLIENT_ID"]           # adds cx.env.get("OAUTH_CLIENT_ID") (non-secret config only)
```

```rust
let sealed = cx.crypto.seal(&input.access_token);       // "enc:v1:<base64url>"
let plain = cx.crypto.open(&row.token_enc);             // Option<String>
let why = cx.crypto.try_open(&row.token_enc);           // Err("empty" | "unsealed" | "malformed" | "invalid_key_or_tampered")
let client_id = cx.env.get("OAUTH_CLIENT_ID").unwrap_or("");
// Share crypto logic in helpers/*.rs by passing `&cx.crypto`:
// pub fn open_token(crypto: &Crypto, raw: &str) -> Option<String> { crypto.open(raw) }
```

- **Format & cipher:** `enc:v1:<base64url(nonce[12] || chacha20_ciphertext || hmac_sha256_tag[32])>` (RFC 8439 ChaCha20 + HMAC-SHA256 Encrypt-then-MAC).
- **Keys & rotation:** set `KUMI_ENCRYPTION_KEY` (16+ chars, 32+ random bytes recommended) in production. To rotate with zero downtime, move the previous value into `KUMI_ENCRYPTION_KEY_OLD` and put the new key in `KUMI_ENCRYPTION_KEY`; `open`/`try_open` try the current key first and fall back to the old key while new `seal` calls use the current key.
- **Seeds & examples:** run `kumi seal <text>` to produce a deterministic `enc:v1:...` token under the dev/test key (shared by `kumi test` and `kumi serve` when `KUMI_ENCRYPTION_KEY` is unset; use `--key-env <NAME>` or `--release` for production keys). Assert stored ciphertext in `[[example]]` with `db = [{ sql = "SELECT token_enc FROM accounts WHERE id = 1", opens = "tok_1" }]` (expects the exact `enc:v1:...` token with no custom prefix).
- **Non-secret config (`[effects] env`):** exposes `cx.env.get("NAME") -> Option<&str>` for public identifiers like OAuth client IDs or site URLs; refuses `KUMI_*` and any name declared as a secret (`E003`). Stage in `[[example]]` with `env = { OAUTH_CLIENT_ID = "dev-id" }`.

Related: `kumi docs http`, `kumi docs webhooks`, `kumi docs passwords`.
