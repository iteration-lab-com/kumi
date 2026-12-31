# The content site

A read-heavy, server-rendered site: articles with authors and tags, a paginated listing, an article page, a tag page and a search by title prefix, all in one layout with a stylesheet. Nothing is written while it runs. Every implementation lives in `bench/compare/apps/content/<name>/` and follows this file exactly. If the spec is unclear or wrong, fix the spec in the same change and say so.

Status: **implemented in eight frameworks** (`kumi`, `axum`, `hono`, `express`, `laravel`, `laravel-rust`, `nextjs`, `rails`). `python3 bench/compare/run.py --list` shows what is missing.

## Rules for every implementation

The rules of [the invoice app](../invoices/SPEC.md#rules-for-every-implementation) apply unchanged: idiomatic and in production mode; SQLite in one file with WAL, `synchronous=NORMAL`, foreign keys on and no other speed setting (an adapter's own defaults stay and are listed); `PORT` and `DB`; the database is created by the harness from `schema.sql` and `python3 gen_seed.py` (or by the implementation's `seed.sh`); the same `README.md`, `bench.json` and scripts (`build.sh`, `run.sh`, `test.sh`, `check.sh`, optional `run-all-cores.sh` and `seed.sh`); compiler caches shared between projects are off. In addition:

- **Every page is rendered on the server by the framework's usual template system**, from the database. The measured default (`run.sh`, `run-all-cores.sh`) is the framework in production as its generator and its documentation leave it. Where that includes a cache for rendered pages or fragments that the documentation tells a site to use (Rails: fragment caching is on in production, and its guides write the views with `cache`), the cache is on, with its default store, and the implementation also has `run-uncached.sh` (below). A framework without such a cache renders every page on every request. No implementation adds a cache its framework does not document, and none caches whole responses.
- **Every page is a complete HTML document in the shared layout** (below) and links the stylesheet `site.css` of this folder, which the app itself serves, byte for byte unchanged (2,661 bytes; a fingerprint in its address is fine, minifying is not), from wherever the framework keeps static files.
- **The pages need no JavaScript.** An implementation ships a script only if the project its framework generates ships one by default (Rails with Turbo and Stimulus through importmap), and then ships exactly that. The bytes are counted.
- **No proxy in front.** The app server answers the harness directly. Compression, caching headers and ETags are whatever the framework does by itself in production; nothing is added and nothing is taken away.
- **Queries per page are bounded, not prescribed**: at most six on the site's database for any page, the same number whatever the page lists, and never one per article of a list. Reads and writes of a cache's own store are not counted; a store that is a database file of its own (Rails: Solid Cache) is listed in `bench.json` under `"own_databases"`, as in the board app. The framework's usual eager loading counts as usual (one query per association is fine, and two for an association through a join table). The search must use the two comparisons given below, so that every implementation scans the same index range.
- No authentication: every page is public.
- **What a framework cannot render** is declared in `bench.json` as `"cannot": ["card_tags"]`, with a sentence in `notes`. The harness then skips the checks for that part, and the report names the gap above the app's own tables and in its notes: a page that does less is not faster in any sense that counts, so its figures must not be read as a win. The parts that can be declared: `card_tags` (the tag links on each card of a list), `page_title` (a `<title>` that depends on the page's data), `paragraphs` (the body as one `<p>` per paragraph). None of the implementations declares one.
- `./run-uncached.sh`, only for a framework whose default start caches rendered pages or fragments: the all-cores start (`run-all-cores.sh`, or `run.sh` where that uses every core) with that cache switched off and nothing else changed. The README says how it is switched off.

## Data

`schema.sql`: `authors`, `articles`, `tags`, `article_tags`. `gen_seed.py` (read its header for the exact rules): 50 authors with 40 articles each; 40 tags with 150 articles each; 2,000 articles with three tags each, a summary of one sentence and a body of 14 paragraphs (about 6 KB) separated by one empty line. A higher `id` is a newer article. Every 97th article has a title and a first paragraph with `&`, `<`, `>` and `"` in them. `title_key` is the title in lower case.

## The layout

Every page, error pages included:

- `<!doctype html>`, `<html lang="en">`, a `<head>` with `<meta name="viewport" content="width=device-width, initial-scale=1">` (with or without the space), the `<title>` given for the page, and the link to the stylesheet. The response says `charset=utf-8` in its content type; a `<meta charset="utf-8">` as well is usual and not required (the layout `rails new` generates has none). A framework whose generated layout puts more into the head (Rails: CSRF and CSP tags, icons, its own empty stylesheet, the import map) keeps it.
- A `<header>` with the site's name `Field Notes` linking to `/`; five links `Architecture`, `Bicycles`, `Cartography`, `Design`, `Economics` to `/tags/architecture` and so on (fixed text in the layout, not a query); and a search form: `<form action="/search" method="get">` with one text input, named `q`, and a `<button>` `Search`. The input is not filled in. The header shows nothing else.
- The page's content in `<main>`.
- A `<footer>` with the sentence `Field Notes: a made-up site for measuring web frameworks.` and nothing else.

Markup inside these is free; what they show is not (see "What is compared"). `site.css` styles the classes `site-header`, `site-name`, `site-footer`, `card`, `meta`, `tags`, `pages`, `count`, `bio`, `more` and `empty`; use them so that the page looks finished. All text from the database is HTML-escaped, with named or numeric entities. Dates are the UTC date of `published_ms` as `YYYY-MM-DD`. The response's content type is `text/html` with `charset=utf-8`.

**A card** is how an article appears in a list, in this order: its title as a link to `/articles/<slug>`; the author's name, ` · ` (a middle dot, U+00B7, with a space on each side) and the date; the summary; and its three tags, each a link to `/tags/<slug>` with the tag's name, in order of tag id.

**Paging** of a list of `T` articles, 20 to a page: `M = ceil(T / 20)` pages, and 1 for an empty list. After the cards, in this order: a link `Newer` to page `N - 1` when `N > 1`, the text `Page N of M`, and a link `Older` to page `N + 1` when `N < M`. The links are the page's own address with `?page=`. Page 1 has the address without `page` (a `Newer` link to it may be written either way, and `?page=1` is answered like the address without it). A `page` that is not written as decimal digits only, or is not from 1 to `M`, is `404` (`0`, `101`, `abc`, `1.5`, `-1`, `2x`).

## Pages

| # | Request | `<title>` | Content |
|---|---|---|---|
| 0 | `GET /ping` with `Accept: application/json` | | `200 {"ok":true}`, no layout |
| 1 | `GET /` and `GET /?page=N` | `Field Notes`, from page 2 `Field Notes, page N` | a heading `Latest articles`, the 20 articles of that page as cards, newest first (`ORDER BY id DESC`), and the paging (100 pages) |
| 2 | `GET /articles/:slug` | `<article title> \| Field Notes` | the article |
| 3 | `GET /tags/:slug` and `?page=N` | `<tag name> \| Field Notes` | a heading with the tag's name, `150 articles` (the tag's count; `1 article` for one), the 20 articles of that page as cards, newest first, and the paging (8 pages, the last with 10) |
| 4 | `GET /search?q=<prefix>` | `Search: <q> \| Field Notes` | a heading `Search: <q>`, then up to 20 cards, or the sentence `No articles.` |

A slug that does not exist is `404`. An error is an HTML page in the layout (the same head, header and footer) with a `<title>` that names the error and a sentence in `<main>`; the status and the layout are checked, the wording is free.

**2. The article.** In this order: a heading with the title; the author's name, ` · ` and the date; its three tags as links, in order of tag id; the body, one `<p>` per paragraph (the body split at empty lines; no other markup is in it); a box with the author's name and then the bio; a heading `More by <author name>`; and the titles of that author's five newest other articles (`ORDER BY id DESC`, without this one), each a link.

**4. The search.** `q` is trimmed of spaces at both ends and put in lower case (ASCII). It must then be 1 to 40 characters, each a letter `a` to `z`, a digit or a space; anything else, or no `q`, is `422`. A `+` in the query string is a space, as in every form. The articles are those whose `title_key` starts with `q`, found with a range on the index and never with `LIKE`:

```sql
SELECT ... FROM articles ... WHERE title_key >= :q AND title_key < :upper ORDER BY title_key, id LIMIT 20
```

where `upper` is `q` with its last character replaced by the next one in ASCII (`amb` gives `amc`; a space becomes `!`, `z` becomes `{`, `9` becomes `:`). The heading `Search: <q>` shows `q` as it was used, and the title too. Then the cards, in the order of the query; with none, the sentence `No articles.` There is no paging.

## What is compared

Markup is free, so the harness does not compare HTML. It compares the **normalised form** of each page with the same form written from the database (`Page` and `Site` in `app.py`):

- **`<title>`**: its text, character references decoded, white space in any amount written as one space, none at the ends.
- **The header, `<main>` and the footer** (the first `<header>`, `<main>` and `<footer>` element of the page), each as one line of text: character references decoded; comments, scripts and styles left out; a link written `[text](address)`; the start and the end of every element counted as white space, except those of `a`, `span`, `strong`, `em`, `b`, `i`, `small`, `time`, `mark`, `abbr`, `cite`, `code`, `u`, `s`, `sub`, `sup` and `label`; white space in any amount written as one space, none at the ends or just inside a link's text. In an address, `?page=1` is left out.
- **Paragraphs**: every `<p>` inside `<main>`, each in that form. The paragraphs of an article's body must be 14 of them in a row, one each.
- **The search form**: its `action`, its `method`, that its only text input is `q` and has no value, and its one button `Search`.
- **The head**: the doctype, `lang="en"`, the viewport (spaces aside), a `<meta charset>` only if the page has one, and that one of the stylesheets the page links is `site.css` byte for byte. A stylesheet or script counts as the page's own when its address is written from the root (`/assets/site.css`) or in full with the server's own origin (`http://127.0.0.1:<port>/build/assets/site.css`, as Laravel's `@vite` writes it); the harness fetches both forms.
- **The response**: its status, `text/html` with `charset=utf-8`.

So the header of every page is `[Field Notes](/) [Architecture](/tags/architecture) [Bicycles](/tags/bicycles) [Cartography](/tags/cartography) [Design](/tags/design) [Economics](/tags/economics) Search`, and a card is `[Amber harbour notes, part 26](/articles/amber-harbour-notes-26) Ada Archer · 2026-09-22 <summary> [Farming](/tags/farming) [Science](/tags/science) [Housing](/tags/housing)` (with that article's own author, date, summary and tags). Escaping is checked twice: the decoded text must be the database's text, and the raw HTML must not contain `<notes>`, `R&D `, `3 < 5` or the quoted words as they stand in the database. Nothing is normalised beyond this list: a missing space between two tags, a separator other than ` · `, a date in another form or a link to `?page=3` instead of `?page=2` is a difference, and one difference stops the run.

## Tests

Each implementation has these fourteen tests, written the way its framework tests such things, each on a fresh database with a small seed of its own (30 articles, 3 authors, 4 tags are enough), or the framework's fixtures:

1. ping answers
2. the first page lists the 20 newest articles in order, each with its author, date, summary and link
3. the second page lists the next ones; `Newer` and `Older` point to the right pages and the first page has no `Newer`
4. a page past the last, page 0 and `page=abc` are each 404
5. a card shows the article's three tags as links in order of tag id
6. the article page has the title, author, date, tags and bio
7. the article page renders each paragraph of the body in its own `<p>`
8. a title and a paragraph with `<`, `&` and `"` are escaped, on the article page and on a card
9. "More by" lists at most five other articles of the same author, newest first, and never the article itself
10. an article that does not exist is 404, in the layout
11. the tag page lists only that tag's articles, newest first, with their count; its second page continues; an unknown tag is 404
12. the search finds titles by prefix whatever the case of `q`, in order of title, at most 20
13. a search with no match says `No articles.`; a missing `q`, an empty one and one with `%` in it are each 422 (no test sends a long `q`: the harness edits the largest length, see below)
14. every kind of page has the header with its five links and the search form, the footer, the stylesheet link and its own `<title>`

A framework whose tests cannot express one of these says so in its README and in the `notes` of its `bench.json`, and leaves it out instead of faking it.

## What the harness measures

The measures every app has (cold build, edit to check and edit to tested, memory after start, size to deploy, hand-written lines) are taken as for the invoice app. The `bench-edit` constant is the largest allowed length of `q` (40), and the harness only ever makes it larger; the tests must not send a `q` longer than 40 characters. Before anything is measured the harness requests 22 pages, some of every type, and 20 addresses that must be refused, and compares each with the database as "What is compared" says: the status and content type; the `<title>`; that the cards of a list are the right articles in the right order with their author, date, summary, tags and links; the paging; every paragraph, the bio and the five "more" links of an article; that the articles with `<notes>` in their title are escaped on the article page, on a card of the listing and on a card of a search; the errors, each in the layout; and that a stylesheet the page links is the 2,661 bytes of `site.css`. After every load run it checks that the database still has the seeded rows and no other table.

| Measure | How |
|---|---|
| Pages per second and latency, per page type | `wrk`, 4 threads, 64 connections, keep-alive, 5 s warm-up then 20 s, three runs with the median reported, default start and all cores, as for the invoice app. `home`: pages 1 to 100 in turn. `article`: the 2,000 articles in turn. `tag`: the 8 pages of each of the 40 tags in turn. `search`: the first three letters of each of the 26 adjectives the titles start with, in lower case, in turn (`amb`, `bri`, ...). `home` asks for page 1 as `/?page=1`. `wrk` offers no compression. Any response that is not 2xx, a socket error, or an average response smaller than the text a correct page must show (the mean over those addresses of the bytes of `<main>` in normalised form) fails the run. |
| Time to first byte | The harness's own client (pinned to the load generator's hardware threads), one connection, one request after another, against the default start (`run.sh`): per page type 200 requests, spread evenly over the same addresses as above, after each of those addresses has been requested once without being counted (so a framework that caches what it rendered is measured as a site that has been visited, as in the load runs after their warm-up). Per request: the time from writing it to the first byte of the response, and to the last. Reported: median and p99 of both. |
| Bytes per page | For `/`, `/articles/<slug of article 1000>`, `/tags/architecture` and `/search?q=amb`: the bytes of the HTML; of every stylesheet it links; and of every script a browser would fetch for it (`<script src>`, `<link rel="modulepreload">`, every address in an inline import map), each fetched once. Reported per page type: HTML, CSS and JavaScript in bytes as the browser uses them, the number of requests, and the total of the bodies over the wire when the client offers `gzip` (what the framework compresses by itself shows here). Response headers are not counted. |
| Cold start | Start-up to the first `GET /ping`, as for the invoice app; and start to first page: from starting `./run.sh` on a fresh process to the last byte of `GET /articles/<slug of article 1000>` sent as its very first request (the client tries to connect every half millisecond until the server listens), median of 10 starts. Also reported: that first request alone, and how many times longer it takes than the median for an article in the time-to-first-byte run. |
| Memory | Resident memory of the process tree 2 s after start, and its peak during the load runs. |
| Without a cache | Where `run-uncached.sh` exists: pages per second and latency again with that script, in a table of their own. In the summary this is one more measure per page type, "requests per second without a cache", in which a framework that has no cache stands with its all-cores figure. |

The quiet-moment rule, the machine-wide lock and the pinning of the invoice app's harness apply.

## Rules that keep it fair

1. **Same pages.** The same rows, the same required content on every page, the same stylesheet, checked before measuring. A page that leaves something out is marked and not compared.
2. **Rendering and reading are what is measured.** The database is 14 MB and nothing is written, so no implementation waits for a disk. What differs is the template system, the database layer and the HTTP layer; what is the same for all is SQLite doing the same queries, and on the listing that part is large (see "Paging by `OFFSET`" below).
3. **Each framework as its generator and its documentation leave it**: its template engine, its way of loading associated rows, its headers, its default scripts. Nothing is stripped to make a number better and nothing is added to make one worse.
4. **A cache is reported apart from rendering**, and both are reported: the main tables are each framework as it ships, the "Without a cache" table is every framework rendering every page.
5. **Bytes are counted by the harness from what the server sends**, not taken from the implementation.

## Judgement calls a specialist might dispute

- **Laravel starts a session for every page and keeps it in a database.** A new Laravel app puts its pages in the `web` middleware group and its sessions in the database, so a visitor without a cookie, which is every request of the load generator, costs a read and an insert in the sessions table besides the page. That is the framework as generated, like Rails' session cookie, and it is kept; the table is in a SQLite file of its own (`own_databases`), because the site's database may hold no other table. A Laravel specialist would take the session off public pages first; the README says so. The generated app's asset pipeline (Vite) is kept too, with CSS minifying off, and its empty script is linked as generated.
- **Rails ships Turbo and Stimulus on a site that needs no script.** That is what `rails new` generates, and every other figure of Rails here is Rails as generated. The JavaScript bytes are a column of their own, so a reader who would pass `--skip-javascript` can see what that changes. Turbo also makes the second page view faster in a real browser, which no measure here credits.
- **Fragment caching in Rails' main figures.** Rails turns fragment caching on in production, its generator sets up a store for it (Solid Cache, in a SQLite database of its own), and its guides write views with `cache`. A Rails site built from the documentation has it, so the main figures have it; switching it off there would measure a Rails nobody ships. It also means the main figures compare Rails reading fragments from its cache with four frameworks that render: the "Without a cache" table puts all five on the same work, and the summary has a line for each. Every start begins with an empty cache, which the warm-up of each run fills, and filling is slower than not caching at all: each new fragment is a write to the cache's SQLite file, which all workers share. With 2,000 articles and a server that renders a few hundred pages a second, a 5 s warm-up does not reach every article, so part of the measured run on `article` is still filling the cache; the report's two tables together show how much that is. A site that has been up for a while has a full cache, and one with far more articles than its cache holds would see less of it.
- **Next.js without its caches.** A Next.js content site is usually prerendered and revalidated, which stores whole responses: the one kind of cache this file forbids for everyone. Its cache for parts of a page (`use cache`) needs Cache Components, under which a page starts with a prerendered shell and status 200 and is completed by a script, against two other rules here (real 404s, pages that need no JavaScript). So Next.js is measured rendering every page on every request, with the App Router's payload and scripts on each page, and its figures say what its renderer costs, not what a Next.js site behind its caches serves. Its README lists every cache and why it is off. It also needs a Proxy file to give error pages their status, which costs one more query per page.
- **No proxy, so no Thruster or nginx doing compression and asset caching.** Every production site has one, and it would do the same for every framework. Measuring the app server alone keeps the proxy's work out of the comparison.
- **Laravel for Rust: pages on its `web` routes, and the session in a cookie.** Its guides put pages in the `web` group, whose middleware starts a session and sets two encrypted cookies on every response: about 1.1 KB of headers this site never reads, on every page, as a Laravel site sends them. The session driver its skeleton names writes a row per visitor into the application's database, which this app forbids, so the implementation uses the cookie driver, the framework's own when none is named. `/ping` is outside the group.
- **Paging by `OFFSET`.** Keyset paging scales better; with 100 pages `OFFSET` is what most sites do and what every ORM gives, and "Page N of M" needs the count anyway. It has a price here that a reader should know: an article's row is about 6 KB, so walking to page 50 of the listing crosses some 2 MB of the table, which is all of SQLite's default page cache (2 MB per connection). Timed alone on the seeded file, the listing's query takes about 1.1 ms at the default cache size and about 0.25 ms with a larger cache or memory mapping. The suite's rule is the same SQLite settings for all and no setting that changes speed, so the default stays for every implementation that sets its own (Active Record's adapter maps 128 MB by default, which the rules for adapters allow, and Rails does not join the authors in that query). The `home` figures therefore say less about the frameworks than the other three page types do, and a framework that has to walk to the offset twice pays twice.
- **Search by a range on a lower-case column instead of `LIKE` or full-text search.** `LIKE` means something different in each database layer (case, index use, escaping of `%`). The range is the same scan everywhere, and every ORM can express two comparisons.
- **Query budgets instead of fixed SQL.** Active Record's `includes` makes one query per association (two through a join table) where a hand-written join makes one in all. Prescribing the join would make Rails unidiomatic; allowing a query per row would measure a mistake. Six per page allows the first (a tag page in Rails: the tag, the count, the articles, their authors, the join rows, the tags) and forbids the second.
- **The visible text is fixed, the markup is not.** Fixing the markup would be simplest to check and would forbid a framework's own helpers (`form_with`, a JSX component). Fixing only what a reader sees lets each write its templates its own way and still makes "the same page" something the harness can check. The five implementations here use the same elements and classes, so their HTML differs only by what each engine does with white space and by what a framework adds to the head.
- **The body is plain paragraphs, not Markdown.** A Markdown library per framework would be measured instead of the framework, and each sanitises differently.
- **Template engines.** Each framework's default or the one its guide uses: ERB for Rails, EJS for Express, Hono's own JSX or `html` helper, a compiled template crate for axum, Kumi's templates. A specialist may know a faster engine; the README has to justify the pick from the framework's documentation, not from a benchmark.
- **Sixty-four connections on loopback.** A content site's real limit is usually the network and the cache in front of it. This measures what is left when those are taken away.

## Where Kumi has no good answer

- **A list of ids** reaches a query as one list argument (`WHERE article_id IN (:ids)`, since December 2026), as in the other implementations. Before that the same rows were found again in a subquery, and the listing walked to its offset twice; results measured before the change show that.
- **Lists inside lists.** A script's output is flat: values and rows from queries. When this app was specified a template could not show a card's own tags. Kumi now has a loop that keeps the rows belonging to the row around it (`{% for tag in tags where tag.article_id = card.id %}`), added for this app; the output stays two flat lists, and every tag row is looked at once per card (60 × 20 comparisons on a page here).
- **Paragraphs.** A template has no expressions, so the body is split in `body.rs` and the output holds the paragraphs as a list of texts, which the view walks. (Before lists existed in an output the script read the body in a query of its own and made a row per paragraph: four queries on the article page instead of three.)
- **A card cannot be one included file.** Kumi has partials, but a partial sees the one value it is given and a card needs its row and the page's tag rows. The card is written out in three views and the page shell in two layouts.
- **Tests cannot render the error page.** An example that expects an error checks its code; see the implementation's README. (That something is absent from a page, and a request without a required input, can be written since December 2026.)
- **No cache** for pages or fragments. Kumi's figures are the same in the main tables and in "Without a cache".
- **No compression, no ETag**, so a repeat visitor downloads every page again in full. No measure here credits a framework that answers `304`.
- **No script by default** and a small binary will make its bytes and size look good. Those are real, and they are the easy part of this app.
