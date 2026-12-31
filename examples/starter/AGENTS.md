# Working in this app

A [Kumi](https://getkumi.dev) app: one request, one script, one contract. Kumi's own guide follows below; what is particular to this app goes in between.

## Commands

- `kumi show all`: **start here**. The tables, every contract and the scripts in one answer: what it shows in full needs no second read.
- `kumi test`: checks, examples and property tests, in about a second. **The only command needed to verify a change**: no build and no running server. `kumi test <shard>/<name>` runs one script's.
- `kumi impact <table|column|script>`: what a change to something shared reaches. `kumi new <shard>/<name> --kind action|page|job`: a script from a template. `kumi migrate new <name>`: when `migrations/` exists, writes the migration for an edited schema (a new table: its own `schema/<feature>.sql`).

Done means: `kumi test` passes, and every script you changed has an example of what changed.

# Writing Kumi scripts: the short guide

Write from here (`kumi docs short`); `kumi test` catches the rest. What is not here: the topics below; a code: `kumi docs E106`; generated types: `kumi show <shard>/<name>` (never `.kumi/` or Kumi's source).

## The loop

1. `kumi show all` first; don't re-read what it printed. Shared edits: `kumi impact <target>`.
2. Write everything, examples too, before the first run: `scripts/<shard>/<name>/{spec.toml,body.rs[,view.html[,head.html]]}` (`<name>`: no Rust keyword); pure helpers: `helpers/<mod>.rs` (`helpers::<mod>::f()`).
3. `kumi test` (or `--affected`, `<shard>/<name>`). **`kumi test: ok` = done**: checks, routes, scans and migrations included. Run nothing after it: no `check`/`build`/`routes`/`verify`/server.

## spec.toml

```toml
kind = "action"                   # or "page" (GET + view.html), "job"
route = "POST /invoices/:id/send" # literal beats :param
actor = "user"                    # "public" | "user" | "role:admin" | ["role:a","role:b"]
form = "invoices/show"            # same-shard page shown again on 422
redirect = "/invoices/{id}"       # 303 for browsers ({id} from [output] or [input])
doc = "Send a draft invoice."

[input]                           # path, query, JSON or form body
id = { type = "int", min = 1 }
note = { type = "text", max = 500, optional = true }
kind = { type = "text", one_of = ["a", "b"] }

[output]
id = "int"
status = "text"

[errors]                          # 400..499, 502..504; each needs an example (E021)
not_found = 404                   # Err(Error::NotFound)
not_a_draft = { status = 409, message = "Only a draft can be sent." }

[effects]
write = ["invoices"]              # only read: read = ["customers"]

[query.invoice]                   # cx.db.invoice(id, owner_id)? -> Option<InvoiceRow>
sql = "SELECT id, status, total FROM invoices WHERE id = :id AND owner_id = :owner_id"
args = { id = "int", owner_id = "int" }
returns = "one?"                  # one|one?|many|exec|id (INSERT)|scalar:int

[examples]                        # defaults: seed (runs first), actor, anonymous, now
seed = "INSERT INTO users (id, email, name) VALUES (7, 'a@b.c', 'Ada')"
actor = { id = 7 }

[[example]]
name = "sends a draft"
seed = "INSERT INTO invoices ..."
input = { id = 1 }
ok = { status = "sent" }          # or err = "not_found"
```

Page (`kind = "page"` + `view.html`): `route = "GET /tasks"`, `title = "Tasks"`, `layout = "main"`, `live = true` (updates `<el data-live>` when read tables change), `[output] tasks = "rows:list"`.

- **Types**: `int` (`i64`), `float`, `text` (`max` or `one_of`; non-blank: `min = 1, trim = true`), `bool` (SQL `BOOLEAN`), `date`, `datetime`, `uuid`, `json` (`Json::parse(&input.data).map_err(Error::Invalid)?`, `.text("a.b")`, `.int("n")`, `.items()`). Optional: `optional = true` or `"int?"`. Lists: `list:int|text|uuid|float|bool` (`min_items`/`max_items`), `list:int?` -> `Option<Vec<i64>>`; SQL `col IN (:ids)` with `&input.ids`. Output: plain, `list:*`, `row:<q>`, `row?:<q>`, `rows:<q>`.
- **Queries**: args follow `args` order (`text`=`&str`); share structs with `row_type = "Name"`. Computed cols need `cols = { n = "int" }` (`COALESCE(SUM(x), 0)`). Full scans fail (`E106`): add an index or `allow_scan = true` (`ORDER BY id DESC LIMIT :limit` ok). Optional filter: `(:s IS NULL OR status = :s)`, arg `"text?"`, `input.s.as_deref()`. `exec` gives the rows matched (`i64`). `INSERT ... RETURNING a, b`: `returns = "one"`.
- **Built-in errors need no entry under `[errors]`** (`E018`, `E025`): `Err(Error::Invalid("f: msg".into()))` (422), `Err(Error::Unauthorized)` (401), `Err(Error::Forbidden)` (403).
- **Flow**: auth (401/403) -> input (422) -> `body.rs` in 1 tx (`Err` rolls back). JSON: `[output]` in its order, `None` as `null`, `200` (or `status = 201`); every error `{"error":"<code>","message":"..."}`, `message` always there. Browsers get HTML/303. `form` pages get `{{ form.<f> }}`, `{{ invalid.<f> }}`, `{{ form_error }}`.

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
- **Banned (`E010`)**: `unwrap`, `expect`, `panic!`, `assert!`, `loop`, `while`, recursion, `std::`, `unsafe`, `async`, `let _ =` on queries (use `?;`).
- **Auth**: pass `cx.actor.id`; role branches use `actor = "user"`, separate queries per role, `match cx.actor.role.as_str()`, `Err(Error::Forbidden)` for the rest.
- **`view.html`**: `{{ x }}` (escaped; `date`/`datetime` cols print directly; filters ONLY on `int`: `| money`, `| date`, `| datetime`), `{% for r in rows %}...{% end %}` (no `for..else`), `{% if a == b %}...{% else %}...{% end %}` (`!=`, `<`, `>`, `not`; no `and`/`or`/math). Live: `<div data-live>` (forms outside or `id`+`data-preserve`). No inline `<script>`: use `static/*.js`.

### Examples and invariants

- One example that works, one per declared error, the edges the task names (each: empty DB + seed); what `[input]` refuses needs none. `ok` (`rows:` a count or `[{ id = 1 }]`), `absent = ["f"]` (`None`), `db = [{ sql = "...", is = 1 }]` (one number, text or bool), `html_contains`/`html_lacks` (exact HTML: `&lt;`, `&#39;`), `json_contains`, `now`, `actor`, `anonymous = true`.
- `input` gives every required field a value of its type (`E013`); an example that expects `err = "invalid"` may leave a required input out or pass a wrong type.
- Property test: 64 calls from `[input]` as actors 1..=4 on `seed.sql`. Any `Err` is fine; only a panic, a database error (missing FK row) or a broken invariant fails. An `int` you add or multiply needs `max` or `checked_add`; ids and compared ints need none.
- `[[invariant]]` (`kumi.toml`/`spec.toml`) holds before & after every run. **A seed must itself satisfy every invariant**, else `the example's seed breaks an invariant before the script runs`.

## Reading diagnostics

Follow `fix:`. `E001`–`E097` specs, views (`E010` body, `E013` example), `E101`–`E120` SQL (`E106` scan, `E111` seed), `E201`–`E208` migrations, `E300`–`E321` releases, `E901` Kumi bug. rustc output names `body.rs` lines, test output the example.

## Changing the schema

1. New tables + indexes -> `schema/<feature>.sql` (loaded after `schema.sql`). New cols last; fix `seed.sql` if `NOT NULL` without default.
2. If `migrations/` exists: `kumi migrate new <name>` -> `migrations/NNNN_<name>.sql`; finish `--: ` lines (no `BEGIN`/`COMMIT`). `kumi test` runs them and compares with the schema (`warning[E208]`: old rows may stop one). A new table or optional column needs no trial by hand.

## More, by topic

`kumi docs <topic> [<topic>...]` (Core repeats this guide at length: when stuck, not before):

- Core: `loop`, `impact`, `input`, `answers`, `query`, `errors`, `body`, `examples`, `invariants`, `verify`, `schema`, `roles`
- Pages and types: `page`, `live`, `forms`, `partials`, `islands`, `lists`, `nested`, `dates`
- Capabilities: `job`, `mail`, `sessions`, `passwords`, `files`, `download`, `http`, `webhooks`, `limits`, `replay`, `crypto`
- Platform: `postgres`, `clients`, `components`, `landing`, `environments`, `releases`
