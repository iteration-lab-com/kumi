# Working in this app

A [Kumi](https://getkumi.dev) app: one request, one script, one contract.
- **Start with `kumi show all`** (prints `kumi.toml`, schema, `seed.sql`, contracts, and model scripts).
- **Verify ONLY with `./check.sh` and `./test.sh`** (`kumi test`, ~1s). **Do NOT run `./build.sh` or `./run.sh`** (the harness builds and runs the server; any binary in `.kumi/release/` is stale).
- **Zero-conflict slices**: one feature = `scripts/<feature>/`, `schema/<feature>.sql`, `static/<feature>.css` (linked via `head.html` beside `view.html`). Layout `layouts/main.html` provides `path`, `actor.id`, `actor.role`, `title`. Only run `kumi migrate new` when `migrations/` exists.
- **Auth / downloads / live**: `session = true`, `password = true` (`kumi docs sessions passwords`, `kumi password <text>`, `login = "/login"`, `layout = "bare"`); `kumi docs download` for CSV/files; `live = true` + `data-live` for SSE.

# Writing Kumi scripts: the short guide

Write from here (`kumi docs short`); `kumi test` catches mistakes. Deeper topics: `kumi docs <topic>` (multiple at once), error codes: `kumi docs E106`. Never read `.kumi/` or search for Kumi's source.

## The loop

1. `kumi show all` first (`kumi.toml`, tables, contracts, model scripts); don't re-read what it printed. Shared edits: `kumi impact <target>`.
2. Write `scripts/<shard>/<name>/{spec.toml,body.rs[,view.html[,head.html]]}` (`<name>` cannot be a Rust keyword like `move`/`type`/`match`); pure helpers: `helpers/<mod>.rs` (`helpers::<mod>::f()`).
3. `kumi test` (checks + examples + property tests; `--affected` or `<shard>/<name>`). **`kumi test: ok` = done — no `check`/`build`/`routes`/server.**

## spec.toml

```toml
kind = "action"                   # "action" (POST/PUT/PATCH/DELETE), "page" (GET+view.html), "job"
route = "POST /invoices/:id/send" # literal beats :param
actor = "user"                    # "public" | "user" | "role:admin" | ["role:a","role:b"]
form = "invoices/show"            # same-shard page re-rendered on 422 (required for form_error/form/invalid)
redirect = "/invoices/{id}"       # 303 for browsers ({id}: required scalar in [output] or [input])
doc = "Mark draft invoice sent."

[input]                           # path, query, JSON or form body
id = { type = "int", min = 1 }
note = { type = "text", max = 500, optional = true }
kind = { type = "text", one_of = ["a", "b"] }
urgent = "bool"

[output]
id = "int"
status = "text"

[errors]                          # 400..499, 502..504; each needs an example (E021)
not_found = 404                   # Err(Error::NotFound)
not_a_draft = { status = 409, message = "Only a draft can be sent." }

[effects]
read = ["customers"]
write = ["invoices"]

[query.invoice]                   # cx.db.invoice(id, owner_id)? -> Option<InvoiceRow>
sql = "SELECT id, status, total FROM invoices WHERE id = :id AND owner_id = :owner_id"
args = { id = "int", owner_id = "int" }
returns = "one?"                  # one|one?|many|exec|id (INSERT, w/ or w/o RETURNING id)|scalar:int

[examples]                        # defaults: seed (runs first), actor, anonymous, now
seed = "INSERT INTO users (id, email, name) VALUES (7, 'a@b.c', 'Ada')"
actor = { id = 7 }

[[example]]
name = "sends a draft"
seed = "INSERT INTO invoices ..."
input = { id = 1 }
ok = { status = "sent" }          # or err = "not_found"
```

Page (`kind = "page"` + `view.html` + optional `head.html`): `route = "GET /tasks"`, `title = "Tasks"`, `layout = "main"` (or `""`), `live = true` (SSE pushes `<el data-live>` updates when read tables change), `[output] tasks = "rows:list"`.

- **Types**: `int` (`i64`), `float`, `text` (`max` or `one_of`; non-blank: `min = 1, max = 200, trim = true`), `bool` (SQL `BOOLEAN` -> `true`/`false`), `date`, `datetime`, `uuid`, `json` (`Json::parse(&input.data).map_err(Error::Invalid)?`, `.text("a.b")`, `.int("n")`, `.items()`). Optional: `optional = true` or `"int?"`. Lists: `list:int|text|uuid|float|bool` (`min_items`/`max_items`), `list:int?` -> `Option<Vec<i64>>`; SQL `col IN (:ids)` with `&input.ids`. Output: plain, `list:*`, `row:<q>`, `row?:<q>`, `rows:<q>`.
- **Queries**: args follow `args` order (`text`=`&str`); share structs with `row_type = "Name"`. Computed cols need `cols = { n = "int" }` (`COALESCE(SUM(x), 0)`). Full scans fail (`E106`): add index or `allow_scan = true` (`ORDER BY id DESC LIMIT :limit` ok). Optional filter: `(:s IS NULL OR status = :s)`. `INSERT ... RETURNING id` works with `returns = "id"` (multi-col: `returns = "one"`).
- **Built-in errors need no entry under `[errors]`** (`E018`, `E025`): `Err(Error::Invalid("f: msg".into()))` (422), `Err(Error::Unauthorized)` (401), `Err(Error::Forbidden)` (403).
- **Flow**: auth (401/403) -> input (422) -> `body.rs` in 1 tx (`Err` rolls back). JSON `[output]` (`200` or `status = 201`), errors `{"error":"<code>","message":"..."}`; browsers get HTML/303. Forms expose `{{ form.<f> }}`, `{{ invalid.<f> }}`, `{{ form_error }}`.

## body.rs

```rust
pub fn run(cx: &mut Cx, input: Input) -> Result<Output, Error> {
    let Some(inv) = cx.db.invoice(input.id, cx.actor.id)? else { return Err(Error::NotFound) };
    if inv.status != "draft" { return Err(Error::NotADraft) }
    cx.db.mark_sent(inv.id)?;
    Ok(Output { id: inv.id, status: "sent".into() })
}
```

- **In scope**: `cx.db.<q>()`, `cx.actor` (`id: i64`, `role: String`; `Option` if `public`), `cx.now` (ms; day `86_400_000`), `cx.rng`, `Json`, `Date`, `DateTime`, `money`, `date`, `datetime`, `sha256_hex`, `hmac_sha256_hex`, std collections, `format!`, `vec!`, `matches!`, `Reverse`, `Ordering`, local `fn`/`const`/`struct`/`enum`, `use helpers::<m>::<f>;`.
- **Banned (`E010`)**: `unwrap`, `expect`, `panic!`, `assert!`, `loop`, `while`, recursion, glob imports, `std::`, `unsafe`, `async`, `let _ =` on queries (use `?;`).
- **Auth**: pass `cx.actor.id`; role branches use `actor = "user"`, separate queries per role, `match cx.actor.role.as_str()`, `Err(Error::Forbidden)`/`Err(Error::Unauthorized)` + an example per role.
- **`view.html`**: `{{ x }}` (escaped; `date`/`datetime` cols print directly; filters ONLY on `int`: `| money`, `| date`, `| datetime`), `{% for r in rows %}...{% end %}` (no `for..else`), `{% if a == b %}...{% else %}...{% end %}` (`!=`, `<`, `>`, `not`; no `and`/`or`/math). Live: `<div data-live>` (forms outside or `id`+`data-preserve`). No inline `<script>`: use `static/*.js`.

### Examples and invariants

- Cover happy path, declared errors, edges (empty DB + seed). Matchers: `ok`, `absent`, `db = [{ sql = "...", is = 1 }]`, `html_contains`/`html_lacks`, `json_contains`, `now`, `actor`, `anonymous = true`.
- `input` gives every required field a value of its type (`E013`); an example that expects `err = "invalid"` may leave a required input out or pass a wrong type.
- Auto property test: 64 calls (actors 1..=4 on `seed.sql`); bound computed ints, check FKs.
- `[[invariant]]` (`kumi.toml`/`spec.toml`) holds before & after every run. **A seed must itself satisfy every invariant**, else `the example's seed breaks an invariant before the script runs`.

## Reading diagnostics

Follow `fix:`. `E001`–`E031` specs/views (`E010` body, `E013` example), `E040`–`E047` capabilities, `E050`–`E058` components, `E060`–`E063` files, `E070`–`E075` nested, `E080`–`E082` replay, `E090`–`E093` downloads, `E095`–`E097` islands, `E101`–`E111`, `E120` SQL (`E104`/`E105` effects, `E106` scan, `E111` seed), `E201`–`E208` migrations, `E300`–`E321` landing/releases, `E901` Kumi bug. rustc output names `body.rs` lines; test output names the example.

## Changing the schema

1. New tables + indexes -> `schema/<feature>.sql` (loaded after `schema.sql` alphabetically, zero conflicts). New cols last; update `seed.sql` if `NOT NULL` without default.
2. Only if `migrations/` exists: `kumi migrate new <name>` -> `migrations/NNNN_<name>.sql` (equal numbers merge); finish `--: ` lines (no `BEGIN`/`COMMIT`). `kumi test` checks migrations vs `schema.sql` (`warning[E208]`).

## More, by topic

`kumi docs <topic> [<topic>...]` (Core expands this guide when stuck):

- Core: `loop`, `impact`, `input`, `answers`, `query`, `errors`, `body`, `examples`, `invariants`, `verify`, `schema`, `roles`
- Pages and types: `page`, `live`, `forms`, `partials`, `islands`, `lists`, `nested`, `dates`
- Capabilities: `job`, `mail`, `sessions`, `passwords`, `files`, `download`, `http`, `webhooks`, `limits`, `replay`, `crypto`
- Platform: `postgres`, `clients`, `components`, `landing`, `environments`, `releases`
