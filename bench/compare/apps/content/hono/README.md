# The content site in Hono on Bun

The site of [../SPEC.md](../SPEC.md) as a team would ship it on Bun today: Hono, TypeScript run directly by Bun, SQLite through `bun:sqlite`, Hono's `html` helper for the pages.

```
package.json, bun.lock, tsconfig.json
src/index.ts       reads PORT and DB; the object Bun serves
src/cluster.ts     one server per hardware thread, for run-all-cores.sh
src/app.ts         the app: /ping, /static, the site's routes, the error pages
src/db.ts          opens the database with the SQLite settings
src/site.ts        the four pages: their statements and handlers, the edit marker
src/views.ts       the layout, the card, the paging and the pages
static/site.css    a copy of ../site.css, served at /static/site.css
test/app.test.ts   the fourteen tests of the SPEC
```

## Versions

Bun 1.4.4 (it brings SQLite 3.53.4), Hono 4.13.23. For the check: TypeScript 7.0.2 and `@types/bun` 1.4.5. Exact versions in `bun.lock`.

## How it was set up

The files of Hono's Bun starter (`bun create hono@latest`, template `bun`): `package.json` with `hono` and `@types/bun`, `tsconfig.json` with `strict` and the Bun types, `src/index.ts`. Added: `typescript` for `tsc --noEmit`, and the files above.

## What renders the pages, and why

**Hono's `html` helper** (`hono/html`): tagged template literals that escape every interpolated value and can be nested, so a layout is a function that takes a title and the content, and a partial is a function that returns a piece of HTML. `src/views.ts` has the layout, the card (used by home, tag and search), the tag list, the paging, and one function per page.

Hono documents two ways to make HTML, both its own and both escaping by default: JSX (`hono/jsx`, with the `jsxRenderer` middleware for layouts) and this helper. The invoice app of this suite tried both on its one page and the helper took about half the time ([its README](../../invoices/hono/README.md)); the helper is used here for the same reason. A team that prefers JSX components pays that difference on every page of this site, and gains type-checked props.

- **A card's tags** are an array on the card, loaded with one query for all cards of the page (`WHERE article_id IN (?, ?, ...)`) and grouped in `src/site.ts`.
- **Paragraphs**: `article.body.split("\n\n").map(...)` in the template.
- **Dates**: `new Date(ms).toISOString().slice(0, 10)`.
- **`c.html(page, status)`** sends the page with `text/html; charset=UTF-8`.

## Caching

**None.** Hono has a cache middleware (`hono/cache`), but it stores responses in the Cache API of Cloudflare Workers or Deno and does nothing on Bun, and it caches whole responses, which the SPEC rules out for every framework. Nothing in Hono's or Bun's documentation caches rendered fragments. So every request runs its queries and builds its page. Nothing compresses: Hono's `compress` middleware exists and is optional, and the SPEC adds nothing to any framework. The pages carry no `ETag` (Hono's `etag` middleware is optional too). The stylesheet is served by `serveStatic` from `hono/bun` without caching headers. There is no template compilation to cache: the templates are functions.

## Queries per page

| Page | Queries |
|---|---|
| home | 3: the count, the twenty articles with their authors (a join), the tags of those articles |
| article | 3: the article with its author and body, its tags, five more by the author |
| tag | 3: the tag with its count, the twenty articles with their authors, their tags |
| search | 2: the articles with their authors, their tags |

## Choices, one line each

- **Bun runs the TypeScript sources**, with `NODE_ENV=production`: this is how Bun's own deployment guide starts an app (`bun run index.ts`). There is no bundle and no compile step.
- **`export default { hostname, port, fetch: app.fetch }`**: how Hono's Bun page says to set the port; Bun serves the object.
- **`bun:sqlite`**: Bun's built-in SQLite driver, the one its documentation recommends; synchronous, like every SQLite driver that is fast in JavaScript.
- **One connection, statements prepared once** with `db.query` when the app is built, and reused for every request. The tag query is written for the number of cards on the page; `db.query` keeps one prepared statement per text, so it too is prepared once (twice, counting the last page of a tag).
- **SQLite settings**: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`. Nothing else.
- **`serveStatic({ root: "./" })`** on `/static/*`, as Hono's Bun guide serves static files.
- **`page` and `q` are checked by hand** with two regular expressions: the SPEC's rules are a line each.
- **A sub-app** holds the site's routes (`app.route`); `app.notFound` and `app.onError` answer with a page in the layout.

## What a specialist might do differently

- **JSX with `jsxRenderer`** instead of the `html` helper; see above.
- **`compress()` and `etag()`** middleware, where no proxy does that work.
- **Compile to one executable** (`bun build --compile`) or bundle and minify. It changes how the app is shipped and how fast it starts, not how fast it answers; Bun's guide runs the sources, so this does too.
- **`node:cluster` instead of `reusePort`** for all cores. Bun's guide calls `reusePort` the faster of the two on Linux.
- **Streaming the page** (`c.stream`, or `html` with async parts), which would send the head before the queries finish. The queries here are synchronous and take microseconds.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `bun install --frozen-lockfile` |
| `run.sh` | `NODE_ENV=production bun run src/index.ts` (reads `PORT` and `DB`) |
| `run-all-cores.sh` | `NODE_ENV=production bun run src/cluster.ts`: one of the above per hardware thread, same port |
| `test.sh` | `bun test` |
| `check.sh` | `tsc --noEmit`, run by Bun |

What is deployed, and counted as the size: the Bun binary, `package.json`, `src/`, `static/` and `node_modules/hono` (all that `bun install --production` installs).

## Tests

`test/app.test.ts` calls the app in-process with `app.request()`, the way Hono's testing guide does, under `bun test`. Each test opens a new in-memory database, creates the tables from `../schema.sql` and inserts 30 articles of its own. All fourteen tests of the SPEC are there, one `test` each; the last also checks that `/static/site.css` is the shared stylesheet, byte for byte.
