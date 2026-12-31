# Kumi diagnostics, one by one

`kumi docs E106` prints one of these: what the code means, the usual cause, and the fix as a before and an after. The diagnostic itself names the file and has a `fix:` line for the case at hand; this is the general form.

## E001
Spec: `spec.toml` or `kumi.toml` cannot be read, or is not TOML.
Cause: an unclosed quote or bracket, a key written twice. The message has the line.
Before: `note = { type = "text", max = 200`
After: `note = { type = "text", max = 200 }`

## E002
Spec: a key the file's format does not have.
Cause: a misspelling, a key in the wrong table or a duplicate query. Keep each name once across `use_queries` and local queries.
Before: `[effects]` with `writes = ["invoices"]`
After: `write = ["invoices"]` (the message suggests the nearest key)

## E003
Spec: something required is missing or is not one of its forms: `kind`, `route`, `actor`, a query's `sql`.
For a missing `use_queries` name, define `[query.<name>]` in `scripts/<shard>/queries.toml`.
Before: no `actor` line in an action
After: `actor = "user"` (or `"public"`, `"key"` with `[api_keys]`, `"role:admin"`, a list of roles). A job has no route and no actor.
More: `kumi docs roles`

## E004
Spec: a value has the wrong kind or an unknown type.
Before: `id = "integer"`, `mail = "yes"`
After: `id = "int"`, `mail = true`. Types are `int`, `float`, `text`, `bool`, `date`, `datetime`, `uuid`, `json`, `list:int`, `list:text`, `list:uuid`.
More: `kumi docs input`

## E005
Spec: a text input with no maximum length.
Before: `note = "text"`
After: `note = { type = "text", max = 500 }` (or `one_of = [...]`)
More: `kumi docs input`

## E006
Spec: a route parameter is not a required `int` or `text` input.
Before: `route = "POST /invoices/:id/send"` and no `id` under `[input]`
After: `id = { type = "int", min = 1 }` under `[input]`

## E007
Spec: two scripts have the same method and path.
Cause: a copied script kept its route.
After: give one of them another `route`. `kumi routes` lists them all.

## E008
Spec: a name that cannot be used: a shard or script folder, a field, a query, an error.
Cause: capitals, a hyphen, a leading digit, or a Rust keyword.
Before: `scripts/Invoices/add-line/`, `type = "int"` as a field name
After: `scripts/invoices/add_line/`, lower-case words with underscores

## E009
Spec: `body.rs` is missing, or has no `pub fn run`.
After: `pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> { ... }` in `body.rs` next to `spec.toml`

## E010
Body: `body.rs` holds something a body may not contain. The message has the line and what to write instead.
Before: `let row = cx.db.invoice(id)?.unwrap();`
After: `let Some(row) = cx.db.invoice(id)? else { return Err(Error::NotFound) };`
More: `kumi docs body`

## E011
Spec: a page without `view.html`, or a `view.html` next to an action or a job.
After: create `view.html` for a page; delete it elsewhere (an action answers JSON or redirects).
More: `kumi docs page`

## E012
Spec: a script with no example.
After: add one `[[example]]` with `name`, `input`, and `ok = {}` or `err = "..."`.
More: `kumi docs examples`

## E013
Example: an example does not fit the spec: an input or output field that does not exist, a required input missing, a value of the wrong type, both or neither of `ok` and `err`, an error the spec does not declare.
Before: `input = { customer = 1 }` when the field is `customer_id`, or `ok = { due_date = "" }` to test `None`
After: `input = { customer_id = 1 }`; to assert an optional output is `None`, use `absent = ["due_date"]` on the example. Only an example with `err = "invalid"` may leave a required input out or mistype it.
More: `kumi docs examples`

## E014
Spec: `effects.jobs` names a script that is not a job, does not exist, or has a broken spec.
Before: `jobs = ["billing/deliver"]`
After: `jobs = ["billing/deliver_invoice"]`, the job's `<shard>/<name>`
More: `kumi docs job`

## E015
Spec: the kind does not allow it: a page that is not GET or declares `write`, `mail`, `session` or `jobs`; an action that uses GET; a job with `session`.
After: a page only reads: move the change into an action and post to it.
More: `kumi docs page`

## E016
Spec: an invalid `redirect` (on a job, unknown status outside 301/302/303/307/308, `view.html` or `live` on a redirecting page, or a `{field}` that is not a required scalar of `[output]`).
Before: `redirect = "/invoices/{invoice_id}"` with no `invoice_id` under `[output]`
After: add `invoice_id = "int"` to `[output]` and set it in the body, or use `redirect = { to = "{url}", status = 302 }` on an action or page without `view.html`

## E017
Spec: a live page that cannot work: a `watch` that cannot be read, a watch by `actor.id` on a public page, `live` on an action, or no `data-live` element and no layout.
Before: `watch = ["invoices.id == input.id"]`
After: `watch = ["invoices.id = input.id"]`; forms are a table, `table.column = actor.id`, `table.column = input.<field>`
More: `kumi docs live`

## E018
Spec: an error entry that cannot be: a reserved name (`invalid`, `unauthorized`, `internal`), or a status outside 400 to 499.
Before: `unauthorized = 401` under `[errors]`
After: delete it; the body returns the built-in one with `Err(Error::Unauthorized)`
More: `kumi docs errors`

## E019
Spec: an output field refers to a query that does not exist or returns no rows.
Before: `lines = "rows:line"` when the query is `[query.lines]`
After: `lines = "rows:lines"`; the query's `returns` is `one`, `one?` or `many`

## E020
Template: `view.html`, a title, a partial or a layout uses a name it does not have, or its tags do not parse. The message lists the names it can use.
In an error page, include an existing partial without arguments or cycles.
Before: `{{ invoice.customer }}`
After: `{{ invoice.customer_name }}`, or add the column to the query, or compute the value in `body.rs` and add it to `[output]`
Also: text as an attribute's value without quotes: `class={{ kind }}` is `class="{{ kind }}"`.
More: `kumi docs page`

## E021
Example: a declared error has no example that produces it.
After: add an `[[example]]` with `err = "not_a_draft"` whose seed and input lead there, or remove the error.
More: `kumi docs errors`

## E022
Spec: a `schedule` that cannot be read or never comes due, on a script that is not a job, or on a job with a required input.
Before: `schedule = "every day at 8"`
After: `schedule = "daily 08:00"`, `"every 15m"`, or five cron fields; make the job's inputs optional
More: `kumi docs job`

## E023
App: the app is written in a newer format than this `kumi` reads.
After: install a newer `kumi` (`kumi version` prints the format an installed one reads).

## E024
App: the app is written in an older format than this `kumi` reads.
After: run `kumi upgrade` (it rewrites `kumi.toml` and the specs and prints what it changed; `--check` writes nothing).

## E025
Spec: a declared error with status 401, or with status 403 under another name than `forbidden`.
Cause: a second name for "sign in first" or "not allowed".
Before: `wrong_role = 403`
After: delete it and return `Err(Error::Forbidden)`; for 401 `Err(Error::Unauthorized)`. An example expects `err = "forbidden"`.
More: `kumi docs errors`

## E026
App: the project pins a specific `kumi` CLI version (via `kumi = "..."` in `kumi.toml` or `.kumi-version`), and this binary does not satisfy it.
After: run `kumi self-update --to <version>` to switch the binary, or update the version pin in `kumi.toml` / `.kumi-version`.

## E030
Spec: missing list bounds or unsupported item type. HTTP scalar lists allow `int`, `text`, `uuid`, `float` and `bool`. A trailing `?` makes the whole list optional.
Before: `ids = "list:int?"`
After: `ids = { type = "list:int?", max_items = 100 }` (omitted gives `None` and `[]` gives `Some(vec![])`)
More: `kumi docs lists`

## E031
Spec: an action's `form` does not name a page of its own shard that can be shown from the action's input.
Cause: the page is in another shard, requires an input the action lacks, or has an output field called `form`, `invalid` or `form_error`.
After: `form = "invoices/show"`, and give the action every input the page requires, with the same type
More: `kumi docs forms`

## E040
Capability: `password` or `http` declared on a page, or `request_meta` declared on a job.
After: move `password`/`http` into an action or job; remove `request_meta` from a job and pass any needed values via `[input]`.
More: `kumi docs passwords`, `kumi docs http`

## E041
Capability: an `http` entry that cannot be read: not a host name, a bad `secret`/`header`/`headers`, or `timeout_secs` (1..=300) / `max_bytes` (1024..=50000000) out of range.
For a public host list use `http = ["env:WEBHOOK_HOSTS"]` with an uppercase name outside `KUMI_`.
Before: `http = ["https://api.example.com/v1"]`
After: `http = ["api.example.com"]` or `{ host = "api.example.com", secret = "EXAMPLE_KEY", timeout_secs = 60, max_bytes = 20000000 }`
More: `kumi docs http`

## E042
Capability: an address written out in `body.rs` names a host the script does not declare, or is not `https`.
Before: `cx.http.get("https://api.other.com/x")` with `http = ["api.example.com"]`
After: add `"api.other.com"` to `http` under `[effects]`
More: `kumi docs http`

## E043
Capability: a `limit` that cannot be read, `per actor` on a public script, or a limit on a job.
Before: `limit = "10 per minute"`
After: `limit = "10/minute per actor"`; a public script counts `per address`
More: `kumi docs limits`

## E044
Capability: a `[webhook]` that cannot be read (no `secret` or `scheme`, an unknown scheme, `hmac-sha256` without `header`, `tolerance` without a signed time), or one on a script that is not an action with `actor = "public"`.
Before: `[webhook]` with `scheme = "sha256"`
After: `scheme = "stripe"`, `scheme = "hmac-kv"` with `header = "x-signature"`, `scheme = "tiktok"`, `scheme = "svix"`, `scheme = "hmac-sha256"` with `header = "x-signature"`, `scheme = "token"` with `header = "x-webhook-token"`, or `scheme = "none"`
More: `kumi docs webhooks`

## E045
Capability: `flags` under `[effects]` names a table that is not a flags table (it needs the columns `name`, `scope`, `subject_id`, `enabled`), or two scripts name different tables.
Before: `flags = "settings"`
After: `flags = "feature_flags"`; `kumi add feature-flags` brings the table.

## E046
App: `[api_keys]` in `kumi.toml` cannot be read: no `query`, a query that is not a SELECT taking `:key_hash`, or (on SQLite) one that does not prepare against `schema.sql`.
After: `query = "SELECT user_id FROM api_keys WHERE key_hash = :key_hash AND revoked_ms IS NULL"`; `kumi add api-keys` brings the table.

## E047
Spec: `[headers]` is declared on a job, is not a table of text values, contains an invalid or reserved HTTP header name (`content-length`, `set-cookie`, `content-type`, `location`, etc.), or has a control character in a value. Or a page with `sandbox = true` says something that would undo it (`allow-same-origin`, a policy without `sandbox`, `live = true`). Or an action's `form` names a sandboxed page.
Before: `[headers]\n"Content-Type" = "text/plain"`
After: `[headers]\n"Referrer-Policy" = "no-referrer"` (framing, cookies, content-type and redirects are owned by the server)

## E050
Components: the component cannot be read: no such component, a repository that cannot be fetched, a manifest that is not valid, a file or a link a component may not bring, a control character in a text it shows, a statement that names one of kumi's own tables, defines nothing (`schema.sql`) or is no row of its own tables (`seed.sql`), a parameter value that is no plain word, a secret its manifest does not describe.
After: `kumi components` lists the ones this kumi carries; `--from` takes one from a folder or a git address.
More: `kumi docs components`

## E051
Components: the component is already in the app (`components.lock` names it).
After: nothing to add. Its files are the app's: change them like any script.

## E052
Components: the component has no files for the app's database. SQL is never translated.
After: take its folder (`--from`), write its queries and schema for your database, add that.

## E053
Components: something the component brings is already in the app: a script folder, a table or index, a partial, a static file, a route, a job name. `kumi add` never overwrites.
After: rename the app's, then add again.

## E054
Components: the app lacks what the component expects: a table or column under `[expects]`, or the layout its pages name.
After: add the table or column first; for a layout, `kumi add <name> --layout <one of yours>`.

## E055
Components: with the component in it, the app does not pass `kumi check` or a test. The check's diagnostic or the failed test follows. The app was not touched.
After: fix what it names (in the app, or in a copy of the component added with `--from`), then add again.

## E056
Components: `kumi component update` found a file, or a statement of the schema or seed file, changed both in the app and upstream. Nothing was merged by guess; the three versions are under `.kumi/component-update/<name>/` as `.base`, `.yours`, `.upstream`.
After: bring upstream's change into the app's file, `kumi test`, then `kumi component update <name> --keep <path>`.
More: `kumi docs components`

## E057
Components: the lock and the app do not agree: no such component in `components.lock`, a reference copy (`components/<name>/`) that is gone or was edited, `--keep` for a file that is not the component's, an older version; or the app changed while the copy was verified.
After: take `components/<name>/` back from git; otherwise run the command again.

## E058
Components: a parameter the component must be told is missing, is not one it has, or does not fit: a value that is no lower-case word (a table, a column, a word) or no plain line of text, a table that is not in `schema.sql` or has no integer primary key `id`, a column that is not a text column of it.
Before: `kumi add admin`
After: `kumi add admin --set table=customers --set search=name`
More: `kumi docs components`

## E060
Files: a `file` input without a usable `max_bytes`, or with a rule that is not a file's (`min`, `max`, `one_of`, `trim`); or `max_bytes` / `accept` on an input that is no file.
Before: `avatar = { type = "file" }`
After: `avatar = { type = "file", max_bytes = 2000000, accept = ["image/png", "image/jpeg"] }`
More: `kumi docs files`

## E061
Files: an entry of `accept` that is not a content type.
Before: `accept = ["image/*", "PDF"]`
After: `accept = ["image/png", "image/jpeg", "application/pdf"]`; leave `accept` out to take any file
More: `kumi docs files`

## E062
Files: a file where none is taken: an input of a page or a job, or `files = true` on a page.
After: give the file to an action, which keeps it (`cx.files.keep`) and stores the id in a row; a page shows it with `file_url(id)` in body.rs or `{{ id | file_url }}` in view.html.
More: `kumi docs files`

## E063
Files: an example gives a file that cannot be used: a path that is not there or not inside the app folder, or a table without exactly one of `file`, `text`, `base64`.
Before: `input = { avatar = { file = "/tmp/a.png" } }`
After: `input = { avatar = { file = "fixtures/a.png" } }` or `{ name = "a.txt", text = "hello" }`
More: `kumi docs files`

## E070
Nested values: `[types]` holds something that is no type: a name that does not begin with a capital letter or is taken (`Input`, `Output`, `Error`, `...Row`), a type that is no table, or one with no fields.
Before: `[types.line]`
After: `[types.Line]` with its fields below it
More: `kumi docs nested`

## E071
Nested values: a field names a type the spec does not declare, or puts rules on a value of a declared type.
Before: `lines = { type = "list:Line", max_items = 9 }` with no `[types.Line]`; `ship_to = { type = "Address", max = 5 }`
After: declare `[types.Line]`; write the rules on the type's own fields
More: `kumi docs nested`

## E072
Nested values: a field of a type is unbounded: text without `max`, or a list without `max_items`.
Before: `note = "text"`
After: `note = { type = "text", max = 200 }`
More: `kumi docs nested`

## E073
Nested values: a type holds itself (directly or through another), or objects lie more than three deep.
Cause: a tree written as one type, or a type per level of a deep document.
After: flatten the innermost type into its parent, or send the inner values in a call of their own.
More: `kumi docs nested`

## E074
Nested values: a nested value where none is taken: as the input of a page or a job, or a file inside a type.
Before: a page with `filter = "Filter"` under `[input]`
After: plain input fields on the page; the nested value under `[output]`, or as the input of an action
More: `kumi docs nested`

## E075
Nested values: an example gives or expects a field its type does not have. A server passes over a key it does not know, so the example would show something else than it says.
Before: `input = { lines = [{ sku = "P-1", quantitty = 2 }] }`
After: `input = { lines = [{ sku = "P-1", quantity = 2 }] }`
More: `kumi docs nested`

## E080
Recording: `secret = true` on something that cannot be left out of a record as a whole: a field that is not a plain text (a number, a list, a file), a field inside a type, or a job's input.
Before: `pin = { type = "int", secret = true }`
After: `pin = { type = "text", max = 12, secret = true }`
More: `kumi docs replay`

## E081
Recording: `record` is not true or false.
Before: `record = "never"`
After: `record = false` (never recorded), or `record = true` on a script with `[webhook]` (its request's body may be recorded)
More: `kumi docs replay`

## E082
Recording: an input the body gives to `cx.password.hash`, `.verify` or `.verify_absent` as the password is not marked `secret = true`. Unmarked, it would be written down with a recorded call and given back to a form shown again.
Before: `password = { type = "text", max = 200 }`
After: `password = { type = "text", max = 200, secret = true }`. In a script that came from a component: `kumi component update <name>` (the fix line names it).
More: `kumi docs replay`

## E090
A file as the answer: `[output] file` is not `{ types = [..], max_bytes = n }`, the field has another name, or `[output]` has other fields beside it. `max_bytes` is 1 to 100000000.
Before: `file = "text/csv"` or `report = { types = ["text/csv"] }`
After: `file = { types = ["text/csv"], max_bytes = 5000000 }` as the only line under `[output]`
More: `kumi docs download`

## E091
A file as the answer: an entry of `types` that is no content type (`type/subtype`, lower case, no parameters), or one no script answers because a browser runs it as part of the app: HTML, SVG, XML, JavaScript, CSS.
Before: `types = ["CSV", "text/html"]`
After: `types = ["text/csv"]`; hand out an HTML file by keeping it and linking with `{{ id | file_url }}`
More: `kumi docs download`

## E092
A file as the answer where there is none: a job, a page with `view.html`, `title`, `layout` or `watch`, an action with `redirect` or `form`. Or an example that does not fit: `file_...` keys on a script that answers no file, `ok` with fields or `html_contains` on one that does, a `file_type` outside `types`.
After: `ok = {}` with `file_name = "a.csv"`, `file_type = "text/csv"`, `file_text_contains = ["id,"]`
More: `kumi docs download`

## E093
A file as the answer: the body writes down a content type that `types` under `[output] file` does not list (`FileAnswer::csv` needs `text/csv`). Every call would fail.
Before: `FileAnswer::text("a.tsv", "text/tab-separated-values", text)` with `types = ["text/csv"]`
After: add the type to `types`, or answer one it has
More: `kumi docs download`

## E095
UI: a `data-action` attribute in `view.html`, a layout, or a partial names a route or HTTP method that no script in the app declares.
Before: `<button data-action="POST /items/archive">Archive</button>` when no `POST /items/archive` route exists
After: match a declared route (`data-action="POST /items/{{ item.id }}/archive"`), or add the script

## E096
UI: a `data-state` attribute in `view.html`, a layout, or a partial does not hold a valid JSON object.
Before: `<div data-state="{tab: 'open'}">`
After: `<div data-state='{"tab":"open","modal":false}'>`

## E097
Island: a page's `island.ts` or `island.tsx` could not be bundled (neither `bun` nor `esbuild` was found on PATH, or the bundler reported an error), or an island file was placed on a non-page script or duplicated.
Before: `scripts/items/show/island.ts` without `bun` or `esbuild` on PATH, or with a TypeScript syntax error
After: install `bun` or `esbuild`, fix any syntax error in `island.ts`/`island.tsx`, and keep at most one island file per HTML page

## E101
SQL: a query does not prepare against `schema.sql`: a syntax error, a table or a column that does not exist.
Cause: often a column renamed in `schema.sql`.
Before: `SELECT name FROM customer WHERE id = :id`
After: `SELECT name FROM customers WHERE id = :id`
More: `kumi docs query`

## E102
SQL: `args` and the SQL do not agree: a `:name` that is not declared, an argument that is never used, or on PostgreSQL a declared type that is not the parameter's.
Before: `args = { id = "int", owner_id = "int" }` with no `:owner_id` in the SQL
After: use it (`AND owner_id = :owner_id`) or remove it; on PostgreSQL cast where the type cannot be told (`:limit::bigint`)

## E103
SQL: an unknown computed type, unsupported database type or incompatible `row_type`. Queries sharing a name such as `NamedRow` need identical column names, order, types and nullability.
Before: `SELECT COUNT(*) AS n FROM lines ...` with no `cols`
After: `cols = { n = "int" }`; on PostgreSQL cast first (`COALESCE(SUM(amount), 0)::bigint`)
More: `kumi docs query`

## E104
SQL: a query reads or writes a table `[effects]` does not declare.
Before: an `INSERT INTO invoices` with `write = ["lines"]`
After: `write = ["lines", "invoices"]` (a table under `write` may also be read)
More: `kumi docs query`

## E105
SQL: `[effects]` declares a table no query touches that way (foreign-key `ON DELETE CASCADE` children are handled by the database, so list only tables your SQL directly mutates).
Before: `write = ["invoices"]` in a script whose queries only read it
After: move it to `read`, or remove it

## E106
SQL: a query reads a whole table.
Cause: no index serves its `WHERE` or join. (The newest rows, `ORDER BY id DESC LIMIT :n` without a `WHERE`, are no scan.)
Before: `SELECT id FROM invoices WHERE status = :status` with no index on `status`
After: `CREATE INDEX invoices_status ON invoices (status);` in `schema.sql` (then `kumi migrate new`), `LIMIT 1` / `SELECT EXISTS(...)` for existence checks, or `allow_scan = true` on the query when the scan is meant
More: `kumi docs query`, `kumi docs schema`

## E107
SQL: `returns` does not fit the statement: `exec` or `id` for a SELECT, `one` or `many` for a statement that returns no rows, `scalar:` for several columns (write `one?`), or on PostgreSQL `id` without `RETURNING id`.
Before: `INSERT INTO notes (body) VALUES (:body)` with `returns = "id"` on PostgreSQL
After: `INSERT INTO notes (body) VALUES (:body) RETURNING id`

## E108
App: `schema.sql` does not load.
Cause: a syntax error, or a table that refers to one defined later.
After: fix the statement the message names; every `CREATE` must run on an empty database.
More: `kumi docs schema`

## E109
SQL: a result column has no plain name.
Before: `SELECT COUNT(*) FROM lines`
After: `SELECT COUNT(*) AS n FROM lines` with `cols = { n = "int" }`

## E110
Invariant: an `[[invariant]]` does not prepare, or does not return one number.
Before: `sql = "SELECT * FROM invoices WHERE total < 0"`
After: `sql = "SELECT COUNT(*) FROM invoices WHERE total < 0"` with `is = 0`
More: `kumi docs invariants`

## E111
App: the seed file does not load into `schema.sql`. The message has the statement, the column and what to write.
Cause: a column added, renamed or made NOT NULL in `schema.sql`.
After: bring the seed's `INSERT` in line with the table; no `BEGIN` or `COMMIT` in a seed.
More: `kumi docs schema`

## E120
SQL: a list argument needs a list predicate. PostgreSQL also accepts `WHERE id = ANY(:ids)`.
Before: `WHERE id = :ids`
After: `WHERE id IN (:ids)` (or `NOT IN (:ids)`) with `args = { ids = "list:int" }`
More: `kumi docs lists`

## E201
Migration: a file in `migrations/` is not named `NNNN_name.sql` or the folder is empty. Distinct files can share a number.
Before: `migrations/2_add-tags.sql`
After: `migrations/0002_add_tags.sql`; `kumi migrate new <name>` names the next one

## E202
Migration: a migration does not run on the database the earlier ones build, or holds `BEGIN`, `COMMIT`, a `PRAGMA`, or a change to an `kumi_` table.
After: fix the statement the message names; a migration runs inside one transaction the server opens.
More: `kumi docs schema`

## E203
Migration: a table is in `schema.sql` and not what the migrations build, or the other way round.
After: `kumi migrate new <name>` writes the `CREATE TABLE`; a dropped table is listed in that file as a comment to finish.
More: `kumi docs schema`

## E204
Migration: a column differs between `schema.sql` and what the migrations build: missing, another type, NOT NULL, default or position.
Before: `due_ms INTEGER` added to `schema.sql` only
After: `kumi migrate new add_due` writes `ALTER TABLE invoices ADD COLUMN due_ms INTEGER;` (a new column goes last in its table)
More: `kumi docs schema`

## E205
Migration: an index or a UNIQUE constraint differs between `schema.sql` and the migrations.
After: `kumi migrate new <name>` writes the `CREATE INDEX` or `DROP INDEX`.

## E206
Migration: a foreign key, a CHECK, a view or a trigger differs between `schema.sql` and the migrations.
After: `kumi migrate new <name>`; on SQLite a changed constraint is a table rebuild, drafted in the file as comments to finish.

## E207
Migration: an `-- kumi:baseline` mark is malformed or not in the comments at the top of the file.
After: let `kumi migrate baseline <file>` write it; do not edit the mark by hand.

## E208
Migration (a warning; the check still passes): a statement that fails when the table holds rows it does not allow.
Before: `ALTER TABLE invoices ADD COLUMN due_ms INTEGER NOT NULL;`
After: add it nullable or with a default, `UPDATE` the rows in the same file, then tighten it
More: `kumi docs schema`

## E300
Landing: files of the app are not committed, so they are not part of the branch.
After: commit them or put them aside, then `kumi land` again.
More: `kumi docs landing`

## E301
Landing: the same script was changed on both sides and the results differ.
After: `git merge <target>`, settle that script's folder, `kumi test <script>`, commit, land again.

## E302
Landing: both sides changed the definition of the same table, index, view or trigger, or one statement of `schema.sql` or the seed file in two ways.
After: `git merge <target>`, settle that statement, add the migration, `kumi test`, commit, land again.

## E303
Landing: a table a script uses was changed on the other side, and the script no longer passes. The check's own diagnostic follows.
After: `git merge <target>`, fix the script against the new table, `kumi test`, commit, land again.

## E304
Landing: a migration that existed when the branch began was changed or removed on both sides.
After: take the target's version of the file and put the change in a new migration.

## E305
Landing: a route or a job's name is claimed by two scripts once both sides are together.
After: give one of them another route or name.

## E306
Landing: another file (`kumi.toml`, a layout) was changed on both sides and git could not combine them.
After: `git merge <target>`, settle the file, commit, land again.

## E307
Landing: the target could not be moved: it moved meanwhile, it is checked out with uncommitted changes to the same files, or the verified files changed during the landing.
After: run `kumi land` again.

## E310
Landing: the merged app does not pass `kumi check`. The diagnostics follow.
After: `git merge <target>`, `kumi test`, fix, commit, land again.

## E311
Landing: the merged app passes the checks and fails a test. The failure follows.
After: `git merge <target>`, `kumi test`, fix, commit, land again.

## E320
Release: `kumi release rollback` was refused: the script as it was in the older release no longer passes in this one.
Cause: the schema or a job it queues changed since.
After: fix forward in a new release instead of going back.
More: `kumi docs releases`

## E321
Release: the sources of the older release cannot be recovered from git, or it has no such script.
After: fetch the commits the manifest records, and name the script as `<shard>/<name>`.

## E901
Kumi itself: the interpreter (`kumi test --quick`) and the compiled test gave different results for one test.
Cause: a fault in kumi, not in the script. The compiled result stands.
After: nothing to fix in the script; report it with what `kumi engines <shard>/<script>` prints.
