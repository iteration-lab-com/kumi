# The scale app in Next.js on Node

`gen.py` writes the Next.js implementation of [the scale app](../SPEC.md) for any number of endpoints; this folder is its output for six endpoints in two domains (`python3 gen.py . 6 3`), checked in so that it can be read.

```
python3 gen.py <out dir> [endpoints=300] [per_domain=25]
```

Next.js 16.5.0 with the App Router, Node 26, better-sqlite3, TypeScript 5.9, ESLint 10 with `eslint-config-next`, Vitest 5.1. The shared files (`lib/auth.ts`, `tsconfig.json`, `eslint.config.mjs`, `vitest.config.mts`, `cluster.mjs`, the lock file, the start scripts) are the [invoice app's](../../invoices/nextjs/README.md), and so are the choices made there: the standalone server, Cache Components off, nothing cached, telemetry off.

## Layout

```
app/
  layout.tsx  ping/route.ts
  g00/s000/[id]/route.ts      an endpoint: POST /g00/s000/:id
  g00/s001/[id]/route.ts ...  25 of them in a domain's folder
  g01/...
lib/
  db.ts  auth.ts  answers.ts  validate.ts
test/
  helpers.ts                  a new in-memory database, and a request to a handler
  ping.test.ts
  g00.test.ts                 the 75 tests of a domain
```

**A file per endpoint is not a choice here: in the App Router the folders of `app/` are the router**, and a Route Handler is the file `route.ts` in the folder of its address. An app of 1,000 endpoints is 1,000 such files in 1,000 folders (2,000 with the `[id]` level), and that is how a Next.js project of that size looks. Each file is written out: its two limits, its four prepared statements and its transaction (made once per database through `prepared` in `lib/db.ts`), its validation and its handler, about 35 lines. What a team would share is in `lib/`.

The tests of a domain are one file, which imports the domain's 25 handlers and calls them as functions.

## What runs after an edit, and what "only what the edit affects" means here

- **`./check.sh`**: `next typegen`, `tsc --noEmit`, `eslint`, over the project, as in the other Next.js apps of the suite. `next typegen` writes the types of the routes (`RouteContext<"/g00/s000/[id]">`), which the handlers use.
- **`./check-one.sh <domain> <endpoint>`**: `tsc --noEmit` over the project and `eslint app/<domain>/<endpoint>`.
  - **There is no narrower type check.** TypeScript checks a project; a file named on its command line is checked without `tsconfig.json`. What makes it cheaper after an edit is `"incremental": true`, which is in the `tsconfig.json` that `create-next-app` writes: `tsc` keeps what it learned in `tsconfig.tsbuildinfo` and checks again only what the edit can have changed. The whole check has the same benefit; the narrow one saves the linting of the other files and the writing of the route types, which an edit to a handler does not change (it writes them only where no check has yet).
  - **ESLint is narrow by nature**: it takes a path and lints one file without the others.
- **`./test.sh`**: `vitest run`, every test file, in parallel worker processes (Vitest's default).
- **`./test-one.sh <domain> <endpoint>`**: `vitest run test/<domain>.test.ts`, the 75 tests of the edited endpoint's domain. **Vitest by file is as narrow as it goes** without naming tests by pattern. Vitest builds nothing: it transforms the test file and what it imports, here the domain's 25 handlers and `lib/`.
- **Neither builds.** `next build` is needed to see an edit in the production server, and no row of the sweep contains it: the sweep measures the development loop, and a Next.js developer's loop is the type check, the linter and the tests. The sample's cold build (six endpoints) is the only build the harness times.

`./setup.sh` is `npm ci`, from npm's download cache.

## Choices, and the alternatives

- **`RouteContext` and `next typegen`**: the typed way the documentation gives for a handler's `params`. Typing the context by hand would make `tsc` independent of generated files; the documented way is used.
- **The tsconfig of `create-next-app`, unchanged**: `incremental` on, no project references. Project references with `tsc --build` are TypeScript's way to check a large project in parts; they do not fit a Next.js project, whose one `tsconfig.json` Next.js itself manages.
- **A test file per domain, not per endpoint**, as in the Hono and Express implementations. A test file next to every `route.ts` is as common in Next.js projects and would make the narrow run three tests instead of 75; the whole run would then start 1,000 files, each loading its imports anew, instead of 40.
- **Vitest**, the unit-test setup of the Next.js testing guide, with the `node` environment. Jest is the guide's other one.
- **Prepared statements per handler, made at the handler's first request**, not when the server starts: a Route Handler's module is loaded when its route is first asked for.
- **Each test opens a new in-memory SQLite database** through `test/helpers.ts`.
- **Turbopack's file-system cache for `next build`** and a persistent `next dev` server are what make a Next.js developer's own loop feel fast; neither is a check or a test, and the SPEC gives no stack a daemon its generator does not set up.
