# The content site in Express on Node

The site of [../SPEC.md](../SPEC.md) as a team would ship it on Node today: Express 5, plain JavaScript, SQLite through better-sqlite3, EJS views with partials.

```
package.json, package-lock.json, eslint.config.js
src/server.js          reads PORT and DB, listens, closes on SIGTERM
src/cluster.js         one worker per hardware thread, for run-all-cores.sh
src/app.js             the app: settings, /ping, the static files, the site's router, the error pages
src/db.js              opens the database with the SQLite settings
src/site.js            the router with the four pages, their statements, the edit marker
views/                 home.ejs, article.ejs, tag.ejs, search.ejs, error.ejs
views/partials/        header.ejs and footer.ejs (the layout), card.ejs, pages.ejs
public/site.css        a copy of ../site.css, served at /site.css
test/app.test.js       the fourteen tests of the SPEC
```

## Versions

Node 26.13.1 (the current LTS line), Express 5.3.0, better-sqlite3 13.2.0 (it brings SQLite 3.54.1), EJS 7.0.2. For the check and the tests: ESLint 10.16 with `@eslint/js`, supertest 7.3. Exact versions in `package-lock.json`.

## What renders the pages, and why

**EJS through `res.render`**: Express's own way to render a page is a view engine set with `app.set("view engine", ...)`, and EJS is the most downloaded one for Express and one of the engines its generator offers (`--view=ejs`). Express's guide uses Pug in its examples; a team picks between them by taste, and EJS is plain HTML with JavaScript in it.

- **The layout is two partials**, `partials/header.ejs` and `partials/footer.ejs`, included at the top and the bottom of each view. EJS has no layout inheritance; this is what its documentation shows.
- **Partials for what pages share**: `partials/card.ejs` (home, tag, search) and `partials/pages.ejs` (home, tag), with `include("partials/card", { card })`.
- **Escaping**: `<%= value %>` escapes; `<%- %>` is used only for the includes.
- **A card's tags** are an array on the card, loaded with one query for all cards of the page (`WHERE article_id IN (?, ?, ...)`) and grouped in `src/site.js`.
- **Paragraphs**: the handler splits the body at empty lines and the view loops over them.
- **Dates**: a helper in `app.locals`, `new Date(ms).toISOString().slice(0, 10)`.

## Caching

**No cache for pages or fragments: Express has none.** What Express does cache, by default when `NODE_ENV=production`, is the compiled view functions (the `view cache` setting), so a template is parsed once and then called; that is on, and `run.sh` sets `NODE_ENV=production` as Express's performance guide says. EJS has an optional cache of its own for compiled templates, which Express's view cache makes unnecessary for views; includes are resolved inside the compiled function.

Express also puts a **weak `ETag`** on every page it sends, by default, and answers a request that carries a matching `If-None-Match` with `304`. The load generator never sends that header, so here it only costs: Express hashes each page to make the tag. It is the default and Express's guides do not turn it off, so it is on. `express.static` sends the stylesheet with an `ETag`, `Last-Modified` and `Cache-Control: public, max-age=0`. Nothing compresses: Express's guide recommends the `compression` middleware or, better, a proxy; the SPEC adds nothing to any framework.

## Queries per page

| Page | Queries |
|---|---|
| home | 3: the count, the twenty articles with their authors (a join), the tags of those articles |
| article | 3: the article with its author and body, its tags, five more by the author |
| tag | 3: the tag with its count, the twenty articles with their authors, their tags |
| search | 2: the articles with their authors, their tags |

## Choices, one line each

- **Plain JavaScript with CommonJS `require`**: what Express's own guide and generator use. Many teams add TypeScript; it would change the check (to `tsc`) and nothing the server does.
- **better-sqlite3**: the most used synchronous SQLite library for Node, and faster than the asynchronous ones. Node's built-in `node:sqlite` is still marked "release candidate" in Node 26, so a team shipping today would not build on it yet.
- **One connection, statements prepared once** when the router is built, and reused for every request. The tag query is prepared once per number of cards, when first needed.
- **SQLite settings**: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`. Nothing else.
- **`express.static`** for `public/`, as Express's guide serves static files.
- **`express.Router()`** for the site's four routes.
- **`page` and `q` are checked by hand** with two regular expressions. Express 5 parses the query string with Node's `querystring` by default (`query parser` is `simple`), so `page` and `q` arrive as text, or as an array when repeated, which is refused.
- **`x-powered-by` off**, as Express's security guide says. Every other Express setting is the default.
- **Errors are pages**: `views/error.ejs` in the layout, for an unknown address, an unknown article or tag, a page that does not exist and an invalid search.
- **Closes on SIGTERM**, as Express's guide on graceful shutdown shows.
- **`node --test` with supertest**, and **ESLint with its recommended rules** as the check, as in the invoice app of this suite.

## What a specialist might do differently

- **`app.disable("etag")`**, or a proxy in front that answers conditional requests. See "Caching".
- **Pug, Handlebars or Nunjucks** with real layout inheritance instead of two include partials.
- **A precompiled template function called directly**, or a faster engine. Outside what Express documents.
- **The `compression` middleware**, where no proxy compresses.
- **A reverse proxy in front** (nginx), which Express's guide recommends for TLS, compression, caching and static files. None of the implementations has one here.
- **PM2 or systemd instead of the cluster module**, as process manager.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `npm ci` |
| `run.sh` | `NODE_ENV=production node src/server.js` (reads `PORT` and `DB`) |
| `run-all-cores.sh` | `NODE_ENV=production node src/cluster.js`: one worker per hardware thread |
| `test.sh` | `node --test` |
| `check.sh` | `eslint .` |

What is deployed, and counted as the size: the Node binary, `package.json`, `src/`, `views/`, `public/` and the production packages (`npm ls --omit=dev`).

## Tests

`test/app.test.js` sends requests to the app with supertest under `node --test`. Each test opens a new in-memory database, creates the tables from `../schema.sql` and inserts 30 articles of its own. All fourteen tests of the SPEC are there, one `test` each; the last also checks that `/site.css` is the shared stylesheet, byte for byte.
