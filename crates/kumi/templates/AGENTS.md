# Working in this app

A [Kumi](https://getkumi.dev) app: one request, one script, one contract. Kumi's own guide follows below; what is particular to this app goes in between.

## Commands

- `kumi show all`: **start here**. The tables, every contract and the scripts in one answer: what it shows in full needs no second read.
- `kumi test`: checks, examples and property tests, in about a second. **The only command needed to verify a change**: no build and no running server. `kumi test <shard>/<name>` runs one script's.
- `kumi impact <table|column|script>`: what a change to something shared reaches. `kumi new <shard>/<name> --kind action|page|job`: a script from a template. `kumi migrate new <name>`: when `migrations/` exists, writes the migration for an edited schema (a new table: its own `schema/<feature>.sql`).

Done means: `kumi test` passes, and every script you changed has an example of what changed.
