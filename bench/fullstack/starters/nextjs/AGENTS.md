# Working in this project

A Next.js 16 app: App Router, React 19, TypeScript, SQLite through better-sqlite3, one self-hosted Node process. The documentation of exactly this version is in `node_modules/next/dist/docs/` (`app/getting-started/`, `app/guides/`, `app/api-reference/`): look there when something differs from what you remember.

## Commands

| Command | What it does |
|---|---|
| `./setup.sh` | installs the locked dependencies; needed once per checkout |
| `./check.sh` | the fast check of an edit: `next typegen`, `tsc --noEmit`, ESLint |
| `./test.sh` | Vitest. One file: `node_modules/.bin/vitest run test/health.test.ts` |
| `./build.sh` | `next build` to `.next/standalone` |
| `./run.sh` | the built server: `PORT=4100 DB=/tmp/x.db ./run.sh`, on `127.0.0.1` |

## Layout

```
app/layout.tsx          the root layout: <html>, <body>, the global stylesheet
app/globals.css         the global stylesheet
app/health/route.ts     GET /health
lib/db.ts               db(): the one SQLite connection; applies migrations when it opens
migrations/             SQL files, applied once per database in name order
test/                   Vitest tests, each on a new in-memory database (useDb(open(":memory:")))
```

`@/` is this folder: `import { db } from "@/lib/db"`.

## Routing

- A page is `app/<path>/page.tsx`, an endpoint `app/<path>/route.ts`. **One folder cannot hold both**: put a page's endpoints under `app/api/<feature>/`, or in a folder below (`app/settings/export.csv/route.ts`).
- Pages that share a shell go in a route group with its own layout: `app/(shell)/layout.tsx`, `app/(shell)/board/page.tsx` is `/board`. Pages outside the group do not get it.
- `params`, `searchParams`, `cookies()` and `headers()` are promises: `await` them. `PageProps<"/board">` and `RouteContext<"/api/board/[id]">` are generated types.
- The current path, for an active link: `usePathname()` in a small Client Component.

## Data

- Pages are Server Components and read the database directly: `db().prepare("SELECT ... WHERE status = ?").all(status)`. better-sqlite3 is synchronous. Always bind values. Several statements that belong together: `db().transaction(() => { ... }).immediate()`.
- A page that uses `cookies()` or `searchParams` renders per request. One that only reads the database would be rendered at build time: add `export const dynamic = "force-dynamic"`.
- **Schema:** add `migrations/NNNN_<feature>.sql`. The files run in name order, so two branches may use the same number with different names. Never edit one that has been applied.
- Rows every database starts with can be inserted by a migration. A value that has to be computed (a password hash) is inserted by code after `open()`, when the table is empty.

## Forms and mutations

- **Server Action** (`"use server"` in `app/.../actions.ts`, `<form action={create}>`): for what succeeds or shows a message with `useActionState`. Finish with `revalidatePath("/board")`. Check the session in the action itself: it can be called without the page.
- **Route Handler**, for what has to answer with a particular status, which a Server Action cannot set: `return Response.json({ error: "Give it a title." }, { status: 422 })`. A Client Component sends the form with `fetch(url, { method: "POST", body: new FormData(form) })`, shows the error, or resets the form and calls `router.refresh()`.
- Passwords: `scrypt` and `timingSafeEqual` of `node:crypto`. Sessions: a random token in a table and in an `httpOnly`, `sameSite: "lax"` cookie, without `secure` (the app is served over plain HTTP on this machine). `redirect("/login")` for a signed-out visitor.

## Realtime

Server-sent events from a Route Handler. Next.js runs as one process here, so a set of open streams in memory is enough:

```ts
// lib/<feature>-hub.ts: on globalThis, because pages, actions and handlers may each get a copy of a module
const store = globalThis as typeof globalThis & { exampleHub?: Set<() => void> };
const watchers = (store.exampleHub ??= new Set());
export function join(send: () => void) { watchers.add(send); return () => void watchers.delete(send); }
export function publish() { for (const send of watchers) send(); }

// app/api/<feature>/events/route.ts
export async function GET(request: Request) {
  const encoder = new TextEncoder();
  let leave = () => {};
  const stream = new ReadableStream({
    start(controller) {
      controller.enqueue(encoder.encode(": open\n\n")); // the headers are sent with the first bytes
      leave = join(() => controller.enqueue(encoder.encode("data: changed\n\n")));
      request.signal.addEventListener("abort", () => leave()); // the page went away
    },
    cancel: () => leave(),
  });
  return new Response(stream, { headers: { "Content-Type": "text/event-stream", "Cache-Control": "no-cache, no-transform" } });
}
```

In the browser a Client Component opens `new EventSource("/api/<feature>/events")` in an effect, calls `router.refresh()` on each message and once when it opens, and closes it in the cleanup. `router.refresh()` keeps what is typed in a form. Every write calls `publish()` after it is committed.

## Several people at once

One feature, one set of files: `app/(shell)/<feature>/`, `app/api/<feature>/`, `lib/<feature>.ts`, `migrations/NNNN_<feature>.sql`, `test/<feature>.test.ts`. Styles that the global stylesheet lacks go in a CSS module next to the page (`board.module.css`).

## Tests

Call Route Handlers with a `Request`; test what reads and writes the database as functions in `lib/`. `next/headers` and `next/navigation` work only inside a request: mock them with `vi.mock` where a test needs them.

## Done means

`./check.sh`, `./test.sh` and `./build.sh` pass, and what changed has tests.
