# The content site in Next.js on Node

The site of [../SPEC.md](../SPEC.md) as a team would write it on Next.js today and host it themselves: Next.js 16 with the App Router, every page a Server Component rendered on the server for each request, TypeScript, SQLite through better-sqlite3, run as the standalone Node server that `next build` writes.

```
package.json, package-lock.json, tsconfig.json, eslint.config.mjs   as create-next-app generates them, plus the SQLite driver and Vitest
next.config.ts                  standalone output
proxy.ts                        the statuses: 404 for what does not exist, 422 for a search that cannot be made
cluster.mjs                     one worker per hardware thread, for run-all-cores.sh
app/layout.tsx                  the root layout: head, header with the links and the search form, <main>, footer
app/page.tsx                    GET / and /?page=N
app/articles/[slug]/page.tsx    GET /articles/:slug
app/tags/[slug]/page.tsx        GET /tags/:slug and ?page=N
app/search/page.tsx             GET /search?q=
app/search/invalid/page.tsx     the page of a search that cannot be made
app/not-found.tsx               the page of what does not exist
app/ping/route.ts               GET /ping
components/                     card.tsx (a card, a list of tags), pages.tsx (the paging), problem.tsx (an error's text)
lib/site.ts                     the statements, prepared once; the paging rule; the date
lib/search.ts                   what `q` may be, with the largest length
lib/db.ts                       opens the database with the SQLite settings
public/site.css                 the shared stylesheet, byte for byte
test/app.test.tsx               the fourteen tests of the SPEC
```

## Versions

Node 26.13.1, Next.js 16.5.0 (the current stable release, pinned exactly), React 19.3.1, better-sqlite3 13.2.0 (it brings SQLite 3.54.1), TypeScript 5.9. For the check and the tests: ESLint 10 with `eslint-config-next` 16.5.0, Vitest 5.1. Exact versions in `package-lock.json`.

## Which of Next.js's caches are on

None, and this is the choice a reader should know first, because caching is what Next.js is known for.

- **Prerendering (static generation, with or without revalidation, the Full Route Cache): off.** It stores whole responses, which the SPEC forbids for every implementation. No page exports `generateStaticParams`, and every page reads the request (`searchParams`, or a dynamic `params` without static params), so `next build` reports all of them as rendered on demand. Responses carry `Cache-Control: private, no-cache, no-store`.
- **`use cache` for components and data: not available, because Cache Components is off.** `create-next-app` 16.5 turns Cache Components on. Under it a page's response starts with a prerendered shell and status `200`, and what depends on the request is streamed after it and moved into place by an inline script. The SPEC asks for pages that need no JavaScript and for real `404`s, and the documentation says that under Cache Components a check at request time can no longer set the status. So the site uses the model of the guide "Caching without Cache Components": a page is rendered in one piece per request.
- **The Data Cache and `unstable_cache`: not used.** The site never calls `fetch`. `unstable_cache` would cache query results, not rendered pages or fragments, and the SPEC's rule is about those.
- **React's `cache()`: used, and it is not a cache between requests.** It lasts for one render, so that a page and its `generateMetadata` read the article or the tag once (`lib/site.ts`). This is the documented way to share a read between the two.
- **The not-found page is the one prerendered file** (`/_not-found`, written at build time by Next.js for any address no route has). It shows nothing from the database.

With no cache on there is no `run-uncached.sh`: the main figures are every page rendered on every request.

## What Next.js does not provide here, said plainly

- **A page cannot choose its status at request time.** `notFound()` called while a request is rendered answers `404` with an empty document (`<html id="__next_error__">`) and leaves the not-found page to the browser's JavaScript; there is no function at all for `422`. The SPEC asks for error pages in the layout. The documentation's answer is to run the check before the page, in a Proxy file, and that is what `proxy.ts` does: for `/`, `/articles/:slug` and `/tags/:slug` it looks up the slug or the number of pages and rewrites an address that does not exist to one no route has, which Next.js answers with `not-found.tsx` in the layout and `404`. This costs one more query per page (the article page: 4 instead of 3; the listing and the tag page: 4 instead of 3), on a connection of its own, because the Proxy is bundled apart from the pages. The pages keep their own `notFound()` for what the Proxy has already ruled out.
- **`422` for a search that cannot be made** is the one place where this implementation goes beyond the documentation: `NextResponse.rewrite` ignores a status, so `proxy.ts` requests the site's own page `/search/invalid` from the server and passes its HTML on with `422`. Only invalid searches take that path; no measured request does.
- **A page without JavaScript.** Every page the App Router sends loads the client runtime (seven script files here) and carries its content a second time as the payload React reads in the browser, although the site has nothing interactive. That is counted, not removed.

## Choices, one line each

- **`create-next-app` with its defaults** (TypeScript, ESLint, App Router, Turbopack, the `@/*` alias), without Tailwind; its sample page, fonts and images removed.
- **`output: "standalone"` and `node .next/standalone/server.js`**, as the self-hosting guide shows, with `.next/static` and `public` copied next to it in `build.sh`. `HOSTNAME=127.0.0.1`; it reads `PORT` itself.
- **Server Components** for every page, with the shared parts as components (`components/`) and the frame in the root layout.
- **Titles through the Metadata API**: a `title.template` in the layout and `generateMetadata` in each page.
- **`next/link` for every link**, as the documentation says for links between pages. In a browser it prefetches the pages it points to; nothing here measures that.
- **The stylesheet is `public/site.css` with a `<link>` in the layout.** Next.js's own way is to import a stylesheet, which minifies it and gives it a fingerprint; the SPEC asks for the file byte for byte, so it is served from `public`, where Next.js keeps static files. The lint rule against a manual stylesheet tag is switched off on that line.
- **better-sqlite3**, as in the Express implementation, so the two Node stacks differ by framework and not by driver. One connection, statements prepared once, opened at the first request that needs it.
- **SQLite settings**: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`. Nothing else.
- **Queries**: the same statements as the Express implementation (the listing: count, cards with their authors, the tags of all cards in one query), plus the Proxy's one.
- **Text put together in one expression** (`` {`${name} · ${date}`} ``) where JSX would otherwise write two pieces: React separates adjacent pieces of text with an empty comment in the HTML.
- **`outputFileTracingRoot` and `turbopack.root` are this folder**, so that the build does not depend on what lies above it in a checkout.
- **Telemetry off.** Every other setting is the default: gzip for clients that offer it, the `X-Powered-By` header.

## What a specialist might do differently

- **Prerender the articles and revalidate them** (`generateStaticParams`, `revalidate`, or `use cache` under Cache Components). This is how most Next.js content sites run, and it would answer from memory or disk instead of rendering. The SPEC forbids it for everyone; a reader who wants Next.js as it is usually deployed should know these figures are not that.
- **Cache Components with `use cache` on the card list and the article body**, the checks staying in the Proxy. The closest thing to Rails' fragment cache. It was not done because its pages are completed by script.
- **The Pages Router** (`getServerSideProps`), where a page sets any status and sends no second copy of its content as a payload of Server Components. It is still supported; new projects are generated with the App Router.
- **A reverse proxy or CDN in front**, which the self-hosting guide recommends. None of the implementations has one here.
- **Several containers behind a load balancer instead of the cluster module.** The cluster module is what the Express implementation uses.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `npm ci`, `next build`, copy `.next/static` and `public` into `.next/standalone` |
| `run.sh` | `NODE_ENV=production HOSTNAME=127.0.0.1 node .next/standalone/server.js` (reads `PORT`; the site reads `DB`) |
| `run-all-cores.sh` | `node cluster.mjs`: one worker per hardware thread, each that server |
| `test.sh` | `vitest run` |
| `check.sh` | `next typegen`, `tsc --noEmit`, `eslint` |

**What an edit costs.** The check and the tests work from the sources and build nothing: `check.sh` regenerates the route types, type-checks incrementally and lints; `test.sh` is Vitest. The production server only has the edit after `next build`.

## Tests

`test/app.test.tsx` runs under Vitest, the unit-test setup of the Next.js testing guide (with the `node` environment instead of jsdom, and Vite's own reading of the `@/*` alias instead of the plugin the guide names, which looks through every folder above the project). Each test opens a new in-memory database with its own 30 articles and points the site at it.

A request in a test goes the way Next.js sends it: first through the `proxy` function, which decides the status; then the page of the address is called as a function and what it returns is rendered inside the root layout with `react-dom/server`. Two things are Next.js's own and are therefore in the test file as a stand-in: the table of routes (Next.js reads the folders of `app/`) and the `<title>` (the test compares the metadata a page returns, put into the layout's template; Next.js writes and escapes the element). The testing guide recommends end-to-end tests against a built server for async Server Components; those would need `next build` before every run. All fourteen tests of the SPEC are there.
