# Working in this project

The helpdesk app of [SPEC.md](SPEC.md) on [Kumi](https://getkumi.dev): one request, one script, one contract. Kumi's own guide follows below.

## Commands

- `kumi show all`: **start here**. The tables, every contract and the scripts in one answer: what it shows in full needs no second read.
- `kumi test`: checks, examples and property tests, in about a second. **The only command needed to verify a change**: no build and no running server. `kumi test <shard>/<name>` runs one script's.
- `kumi impact <table|column|script>`: what a change to something shared reaches. `kumi new <shard>/<name> --kind action|page|job`: a script from a template. `kumi migrate new <name>`: when `migrations/` exists, writes the migration for an edited schema (a new table: its own `schema/<feature>.sql`).

The scripts here are thin wrappers, nothing to read: `./test.sh` is `kumi test`, `./check.sh` `kumi check`, `./build.sh` `kumi build --release`; `./run.sh` serves the database `$DB` on `127.0.0.1:$PORT`, and `./seed.sh` makes one.

## Layout

```
kumi.toml                 name, schema, seed, two invariants, the fixture `desk` for examples
schema.sql                current tables; migrations/0001_init.sql.. brings existing databases there
queries.toml              queries several scripts use: org_ticket (agents, admins), own_ticket (customers)
seed.sql                  the property tests' rows
layouts/main.html         the HTML page shell
scripts/health/ping/      GET /ping
scripts/tickets/list/     GET /tickets
scripts/tickets/show/     GET /tickets/:id (JSON or HTML)
scripts/tickets/create/   POST /tickets
scripts/tickets/reply/    POST /tickets/:id/replies
```

## Adding an endpoint

1. A new folder `scripts/<shard>/<name>/` with `spec.toml`, `body.rs` and, for a page, `view.html`.
2. Name the roles in `actor`; take a shared query with `use = "org_ticket"`.
3. Give it examples (`fixtures = ["desk"]`) for the success and each refusal.
4. `./test.sh`.

## Changing the schema

Edit `schema.sql`, then `kumi migrate new <name>` and finish the file it writes. Never edit a migration that has been applied.

## Conventions

- The caller is `cx.actor` (`id`, `role`), from the header `x-kumi-actor: <user id>:<role>`. A customer sees their own tickets, an agent or admin those of their organization; any other row is `404 not_found`, never `403`.
- Errors are JSON `{"error": code, "message": text}`; an invalid input is `422 invalid`, a state that does not allow the action `409` with its own code.
- Times are Unix milliseconds (`cx.now`). What changes a ticket sets its `updated_at`.
- An internal reply is never shown to a customer.

## Done means

`./test.sh` passes, and what changed has examples.
