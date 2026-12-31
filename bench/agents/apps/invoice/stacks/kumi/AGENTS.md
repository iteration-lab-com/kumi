# Working in this project

The invoice app of [SPEC.md](SPEC.md) on [Kumi](https://getkumi.dev): one request, one script, one contract. Kumi's own guide follows below.

## Commands

- `kumi show all`: **start here**. The tables, every contract and the scripts in one answer: what it shows in full needs no second read.
- `kumi test`: checks, examples and property tests, in about a second. **The only command needed to verify a change**: no build and no running server. `kumi test <shard>/<name>` runs one script's.
- `kumi impact <table|column|script>`: what a change to something shared reaches. `kumi new <shard>/<name> --kind action|page|job`: a script from a template. `kumi migrate new <name>`: when `migrations/` exists, writes the migration for an edited schema (a new table: its own `schema/<feature>.sql`).

The scripts here are thin wrappers, nothing to read: `./test.sh` is `kumi test`, `./check.sh` `kumi check`, `./build.sh` `kumi build --release`; `./run.sh` serves the database `$DB` on `127.0.0.1:$PORT`, and `./seed.sh` makes one.

## Layout

```
kumi.toml                 name, schema, seed, app invariant (invoices.total == SUM(lines))
schema.sql                current tables; migrations/0001_init.sql.. brings existing DBs there
seed.sql                  property-test seed rows
layouts/main.html         HTML page shell
scripts/health/ping/      GET /ping
scripts/invoices/show/    GET /invoices/:id (JSON or HTML)
scripts/invoices/list/    GET /invoices
scripts/invoices/add_line/ POST /invoices/:id/lines
```

## Conventions

- The caller is `cx.actor` (`id`, `role`), from the header `x-kumi-actor: <user id>:<role>`. Every query that touches a user's rows is scoped by owner; a row of another user is `404 not_found`, never `403`.
- Errors are JSON `{"error": code, "message": text}`; an invalid input is `422 invalid`.
- Money is integer cents; `invoices.total` is always the sum of its lines, in every example's `seed` too.

## Done means

`./test.sh` passes, and what changed has examples.
