# The scale app in Hono on Bun

`gen.py` writes the Hono implementation of [the scale app](../SPEC.md) for any number of endpoints; this folder is its output for six endpoints in two domains (`python3 gen.py . 6 3`), checked in so that it can be read.

```
python3 gen.py <out dir> [endpoints=300] [per_domain=25]
```

Hono 4.13, Bun 1.4, `bun:sqlite`, TypeScript 7. The shared files (`src/db.ts`, `src/auth.ts`, `src/index.ts`, `tsconfig.json`, the lock file) are the invoice app's.

## Layout

```
src/
  index.ts  app.ts        the server; the app, which mounts one router per domain
  auth.ts  db.ts  validate.ts
  routes/g00.ts           a domain: one router with its 25 endpoints
  routes/g01.ts ...
test/
  helpers.ts              the app on a new in-memory database
  ping.test.ts
  g00.test.ts             the 75 tests of a domain
```

A router file per domain mounted with `app.route("/g00", g00(db))` is how Hono's guide on larger applications splits an app. In a router each endpoint is written out: its two limits, its four prepared statements, its transaction, its validator and its handler, about 35 lines. A test file per router follows from that.

## What runs after an edit

- `./check.sh`: `tsc --noEmit` over the project. `./check-one.sh` is the same command: TypeScript checks a project, and a file named on its command line is checked without `tsconfig.json`.
- `./test.sh`: `bun test`, every test file, one after the other in one process. Nothing is compiled first.
- `./test-one.sh <domain> <endpoint>`: `bun test test/<domain>.test.ts`, the edited endpoint's domain.

## Choices, and the alternatives

- **One `tsconfig.json`, no `incremental`, no project references**: what `bun init` and `create-hono` set up. Project references with `tsc --build` are TypeScript's documented way to check a large project in parts and reuse results; a team with a slow type check would turn to them, at the price of a `tsconfig.json` per part and declared dependencies between parts.
- **TypeScript 7** (the native compiler), as locked in the invoice app.
- **A test file per domain**, not per endpoint: it mirrors the routers. A file per endpoint would make the narrow run three tests instead of 75; with nothing to compile the difference is a few milliseconds.
- **`bun test` runs files in one process, in sequence**: Bun's default. `--concurrent` exists and is not on.
- **Each test opens a new in-memory SQLite database** through `test/helpers.ts`.
