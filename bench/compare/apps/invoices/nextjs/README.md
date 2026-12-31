# The comparison app in Next.js on Node

The app of [../SPEC.md](../SPEC.md) as a team would ship it on Next.js today and host it themselves: Next.js 16 with the App Router, TypeScript, Route Handlers for the JSON endpoints, a Server Component for the page, SQLite through better-sqlite3, run as the standalone Node server that `next build` writes.

```
package.json, package-lock.json, tsconfig.json, eslint.config.mjs   as create-next-app generates them, plus the SQLite driver and Vitest
next.config.ts                     standalone output, the rewrite that chooses JSON or the page, authInterrupts
cluster.mjs                        one worker per hardware thread, for run-all-cores.sh
app/layout.tsx                     the root layout: <html>, <body>, <main>, the title
app/ping/route.ts                  GET /ping
app/invoices/route.ts              GET /invoices?limit=N
app/invoices/[id]/page.tsx         GET /invoices/:id as a page (Server Component)
app/api/invoices/[id]/route.ts     GET /invoices/:id as JSON (reached through the rewrite)
app/invoices/[id]/lines/route.ts   POST /invoices/:id/lines, with the limits of a new line
lib/db.ts                          opens the database with the SQLite settings
lib/invoices.ts                    the statements, prepared once, and the write transaction
lib/auth.ts, answers.ts, money.ts  the caller from the header, the JSON error answers, cents as money
test/app.test.tsx                  the eleven tests of the SPEC
```

## Versions

Node 26.13.1, Next.js 16.5.0 (the current stable release, pinned exactly, as `create-next-app` pins it), React 19.3.1, better-sqlite3 13.2.0 (it brings SQLite 3.54.1), TypeScript 5.9. For the check and the tests: ESLint 10 with `eslint-config-next` 16.5.0, Vitest 5.1. Exact versions in `package-lock.json`.

## Choices, one line each

- **`create-next-app` with its defaults** (TypeScript, ESLint, App Router, Turbopack, the `@/*` import alias), without Tailwind: `tsconfig.json` and `eslint.config.mjs` are its files unchanged. Its sample page, fonts, stylesheet and images are removed; the app has no `public` folder.
- **`output: "standalone"` and `node .next/standalone/server.js`**, as the self-hosting guide shows for a Node server, with `.next/static` copied next to it in `build.sh`. `HOSTNAME=127.0.0.1` makes it listen on loopback; it reads `PORT` itself.
- **`cacheComponents` is off**, where `create-next-app` 16.5 turns it on. With Cache Components a page's response starts with the prerendered shell and a `200` before the page has read the request, and the documentation says a check at request time can then no longer set the status. The SPEC fixes `401` and `404` for the page, so this app uses the model the guide "Caching without Cache Components" describes, in which a page that reads the request's headers is rendered at request time and `notFound()` or `unauthorized()` before the first byte set the status.
- **Nothing is cached.** Every route reads the request, so every answer is computed per request: no prerendered page, no Full Route Cache entry, no Data Cache (the app never calls `fetch`). `next build` reports all five routes as dynamic.
- **Route Handlers for JSON** (`route.ts` with `Response.json`): the documented way to write an API in the App Router. Field order comes from the SQL statements.
- **A Server Component for the page** (`page.tsx`, JSX escaped by React), in a root layout. The page carries what Next.js adds to every page: the script tags of its client runtime and the page's content a second time as the payload React reads in the browser. Nothing is added or removed.
- **One address, two representations, by a rewrite on the `Accept` header** in `next.config.ts`, which is the documented way ("Content negotiation" in the Backend for Frontend guide): a `page.tsx` and a `route.ts` cannot share a path, so a caller that asks for `application/json` is rewritten to the Route Handler under `/api/invoices/:id`, and any other gets the page.
- **`unauthorized()` for the signed-out page**, with `experimental.authInterrupts`: Next.js's function for answering `401` from a page. It is marked experimental in 16.5; without it the status would have to come from a Proxy file in front of the page. `notFound()` answers `404`. Both show Next.js's built-in error pages.
- **better-sqlite3**, as in the Express implementation, so the two Node stacks differ by framework and not by driver. Next.js keeps it out of the bundle by default (it is on the list of `serverExternalPackages`) and the standalone output carries it.
- **One connection, statements prepared once**, opened at the first request that needs the database and kept in a module (`lib/invoices.ts`).
- **SQLite settings**: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`. Nothing else.
- **The write is `db.transaction(...).immediate(...)`** (`BEGIN IMMEDIATE`), three statements: find the invoice, insert, `UPDATE … RETURNING total`.
- **Validation by hand** in the handler: three range checks do not need a schema library.
- **Errors** from Route Handlers are JSON `{"error": …, "message": …}`; the page's errors are HTML pages. An error a handler throws is Next.js's own `500`.
- **`outputFileTracingRoot` and `turbopack.root` are this folder**, so that the build does not depend on what lies above it in a checkout (Next.js otherwise looks for a lock file in the parent folders).
- **Telemetry off** (`NEXT_TELEMETRY_DISABLED=1` in every script).
- **Every other setting is the default**: gzip compression for clients that offer it, ETags for pages, the `X-Powered-By` header.

## What a specialist might do differently

- **Cache Components with a Proxy file.** The model `create-next-app` now generates. The checks that decide a status (signed in, the invoice exists and is the caller's) would move into `proxy.ts`, which costs a third query per page; the page would then stream into a prerendered shell.
- **A custom `unauthorized.tsx` and `not-found.tsx`.** Only the status is fixed; the built-in pages are used.
- **A reverse proxy in front**, which the self-hosting guide recommends. None of the implementations has one here.
- **Several containers behind a load balancer instead of the cluster module.** Next.js's documentation speaks of instances, not of a multi-process mode. The cluster module is what the Express implementation uses, and needs nothing installed.
- **One writer for all workers.** With one worker per core each has its own connection, and writers wait on SQLite's file lock (`busy_timeout`).
- **Playwright against the built server instead of calling the page as a function.** The testing guide recommends end-to-end tests for async Server Components. They would need `next build` before every run.
- **Zod for the body.** Common in Next.js projects; three range checks do not need it.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `npm ci`, `next build`, copy `.next/static` into `.next/standalone` |
| `run.sh` | `NODE_ENV=production HOSTNAME=127.0.0.1 node .next/standalone/server.js` (reads `PORT`; the app reads `DB`) |
| `run-all-cores.sh` | `node cluster.mjs`: one worker per hardware thread, each that server |
| `test.sh` | `vitest run` |
| `check.sh` | `next typegen`, `tsc --noEmit`, `eslint` |

What is deployed, and counted as the size: the Node binary, `.next/standalone` (the server, the compiled app and the packages it needs at run time) and `cluster.mjs`.

**What an edit costs.** The check and the tests work from the sources: `check.sh` regenerates the route types, type-checks incrementally and lints (about 8 s on the machine this was written on, of which ESLint and `tsc` are half each); `test.sh` is Vitest (about 1 s). Neither builds. The production server only has the edit after `next build` (about 15 s for this app), which is what the cold-build row measures together with `npm ci`.

## Tests

`test/app.test.tsx` runs under Vitest, which is the unit-test setup the Next.js testing guide describes (its `vitest.config.mts`, with the `node` environment instead of jsdom because nothing here runs in a browser, and Vite's own reading of the `@/*` alias instead of the plugin the guide names, which looks through every folder above the project). Each test opens a new in-memory database, creates the tables from `../schema.sql`, inserts its own rows and points the app at it. Route Handlers are imported and called with a `NextRequest`. The page is an async Server Component: the test mocks `next/headers`, calls the component and renders what it returns with `react-dom/server`.

All eleven tests of the SPEC are there, with one part missing: **test 4 does not ask for the page signed out.** `unauthorized()` refuses to run outside a Next.js build (it reads a flag the build sets), so the test checks the two JSON routes, and the page's `401` is checked by the harness against the running server. The rewrite that sends a JSON caller to the Route Handler is configuration, and is likewise checked by the harness and not by a unit test. Test 11 adds a trigger that makes the update of the total fail and checks that the inserted line is gone; the handler, called as a function, rejects, where the server answers `500`.
