# The content site in Kumi

The site of [../SPEC.md](../SPEC.md), written the way [AGENTS.md](../../../../../AGENTS.md) says to write a Kumi app, with the `kumi` CLI of this repository.

```
kumi.toml                 name, schema, seed for the property tests, the rows the examples share
schema.sql                  a copy of ../schema.sql (the harness checks the database it produces)
seed.sql                    a few rows for `kumi serve` and the property tests
layouts/main.html           the page shell: head, header with the five links and the search form, footer
layouts/error.html          the same shell around an error
static/site.css             a copy of ../site.css, served at /static/site.css
scripts/health/ping/        GET /ping
scripts/site/home/          GET /                 the listing, twenty cards to a page
scripts/site/article/       GET /articles/:slug   the article
scripts/site/tag/           GET /tags/:slug       a tag's articles
scripts/site/search/        GET /search?q=        titles by prefix
```

Each script is a `spec.toml` (route, input rules, queries, examples), a `body.rs` and a `view.html`. Everything else is generated.

## What renders the pages, and why

**Kumi's own templates** (`view.html` in a layout), which `kumi build` compiles into the binary as plain Rust that appends to a string. It is the only way Kumi has to make a page, so there was nothing to choose. `{{ x }}` always escapes; there is no way to print unescaped text.

- **The layout** holds everything that is the same on every page. A layout sees only the page's title and its content, which is enough here: the header's links are fixed text.
- **The `<title>`** comes from the page's output: `title = "{{ article.title }} | Field Notes"` in `spec.toml`.
- **A card's tags** are a second list in the output (`tags = "rows:card_tags"`, one query for all the cards of the page) and a loop in the view that keeps the rows of the card around it: `{% for tag in tags where tag.article_id = card.id %}`. That loop was added to Kumi for this app.
- **Paragraphs** are a list of texts in the output (`paragraphs = "list:text"`). `scripts/site/article/body.rs` splits the body, which the article's own row carries, at its empty lines, and the view walks the list: `{% for paragraph in paragraphs %}<p>{{ paragraph }}</p>{% end %}`.
- **Dates** with the `date` filter, which prints `YYYY-MM-DD` in UTC.
- **`page` is declared as text** and read as a number in `body.rs`: an `int` input that is not a number is answered `422` by the framework, and the SPEC wants `404`.

## Caching

**This app does not cache rendered pages.** No script declares `cache = true`. Every request runs its queries and renders its view. The harness leaves `KUMI_ETAG` off for dynamic pages. Kumi compresses public text responses and static files of at least 1,024 bytes with gzip when the client sends `Accept-Encoding: gzip` (the runtime's default). The stylesheet is sent with `cache-control: public, max-age=3600`, which is what the runtime does for every file in `static/`. Templates are compiled into the binary, so nothing is parsed at run time.

## Queries per page

| Page | Queries |
|---|---|
| home | 3: the count, the twenty articles with their authors (a join), the tags of those articles |
| article | 3: the article with its author and its body, its tags, five more by the author |
| tag | 3: the tag with its count, the twenty articles with their authors, their tags |
| search | 2: the articles with their authors, their tags |

Every page is one read transaction. The tags of a list are fetched by the ids of its cards, as the other implementations do: `WHERE article_tags.article_id IN (:ids)` with `args = { ids = "list:int" }`, one statement whatever the number of cards (the list is bound as one JSON value and read with `json_each`). Until Kumi had list arguments (December 2026) that query found the same twenty articles again in a subquery, which on the listing meant walking to the page's offset twice, and the article page read the body in a query of its own: four queries where it now makes three.

## Choices, and where they matter for the numbers

- **Nothing is tuned.** The server is what `docs/deploy.md` describes: a pool of reactor workers with thread-local SQLite readers, prepared statements cached per connection.
- **`KUMI_SECRET` is a fixed placeholder** in `run.sh`. The server does not start in production without one; it signs session cookies, and this site has none.
- **SQLite settings** are the runtime's own: WAL, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`. It also sets `temp_store=MEMORY` and `cache_size=-500` (`-2000` on the one write connection). Server readers on databases over 8000 KiB start with a four-page cache and request `mmap_size=33554432` once busy (16 calls within a second, between transactions). It enables SQLite's query planner stability guarantee (`SQLITE_DBCONFIG_ENABLE_QPSG`), under which a statement keeps the plan it has before any value is bound. It is there because the statement cache clears a statement's bindings, and without the setting SQLite then plans a statement by key again on every call. What it costs: a `LIKE` or `GLOB` whose pattern is an argument does not use an index. Kumi compiles SQLite at `-Os` with `SQLITE_DEFAULT_MEMSTATUS=0` (no process-wide memory statistics) and `SQLITE_DEFAULT_PCACHE_INITSZ=0` (page-cache pages allocated on demand). How the runtime writes is its own too, in every app, and is not SQLite's default behaviour: one connection does every write transaction, with writers waiting in arrival order; checkpoints run on a thread of their own behind the writers (started every 1,000 log pages, SQLite's own interval), and the log is started over at most about once a second; once the log holds 2,000 pages that no checkpoint has seen, writers are slowed (100 to 500 microseconds a turn) so that they do not outrun the disk. After a power failure the last commits can be missing in either case, which is what `synchronous=NORMAL` means: up to 1,000 log pages of them with SQLite's own checkpoints, a few thousand pages with Kumi's (the database is whole either way, and a crash of the server alone loses nothing). `KUMI_SQLITE_CHECKPOINT=inline` gives SQLite's own checkpoints back; the benchmark does not set it. `docs/how-it-works.md` and `docs/deploy.md` describe all of it.
- **Two queries are marked `allow_scan = true`**: the count of all articles and the listing that pages through all of them newest first. Kumi refuses a query that reads a whole table unless it says so.

## Tests

`kumi test` runs 27 examples and 5 generated property tests (64 generated calls per script). The SPEC's fourteen tests map onto the examples like this:

| SPEC test | Example |
|---|---|
| 1 | `health/ping`: answers without a caller |
| 2 | `site/home`: the first page lists the 20 newest articles in order, each with its author, date, summary and link |
| 3 | `site/home`: the second page lists the next ones, with Newer and without Older (the first page's example says the page lacks `Newer`: `html_lacks`) |
| 4 | `site/home`: a page past the last; page 0; a page that is not a number |
| 5 | `site/home`: a card shows the article's three tags as links in order of tag id |
| 6 | `site/article`: the article page has the title, author, date, tags and bio |
| 7 | `site/article`: each paragraph of the body is in its own p |
| 8 | `site/article`: a title and a paragraph with <, & and a quote are escaped; `site/home`: ... is escaped on a card |
| 9 | `site/article`: More by lists the author's five newest other articles, and its `html_lacks` says the article itself is not among them; an author with one article has an empty More list |
| 10 | `site/article`: an article that does not exist is not found (an example checks the error, not the error page) |
| 11 | `site/tag`: lists only that tag's articles with their count; its second page continues; an unknown tag; a page past the last; a tag with one article says so |
| 12 | `site/search`: finds titles by prefix whatever the case of q, in order of title, at most 20; a few matches are all shown |
| 13 | `site/search`: a search with no match says so; a missing q; an empty q; a q with a percent sign; a q with a comma |
| 14 | `site/home`: the page has the header with its five links and the search form, the footer, the stylesheet and its title; every page's first example checks its own `<title>` |

An example compares the script's output and looks for text in the rendered page (`html_contains`), so order is checked with one piece of text that runs from the end of one card into the start of the next.

## What Kumi could not express

- **The error page in an example.** An example that expects an error checks its code; the page a browser gets (`layouts/error.html`) is not rendered in tests.
- **A card as one included file.** Kumi has partials (`{% include "card.html" with card %}`), but a partial sees the one value it is given, and a card needs two: its row and the page's tag rows, of which it keeps its own. So the card is still written out in three views, and the shell in both layouts.

## One line written for the quick run

`site/article` collects its paragraphs with `collect::<Vec<_>>()`, not with a bare `collect()` whose type the `Output` further down decides. Kumi's guide documents the typed form: the interpreter behind `kumi test --quick` takes a `collect()` only where it can see the type, and leaves a script it cannot run to the compiled tests, which costs the quick run a compiler call for that shard. The compiled code is the same either way (the type was `Vec<String>` before and is now), the 32 tests pass as before, and `kumi engines` compares all five scripts in both engines: identical.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `kumi build --release` → `.kumi/release/content`, one binary with the stylesheet in it |
| `run.sh` | that binary with `KUMI_ADDR=127.0.0.1:$PORT`, `KUMI_DB=$DB` and a placeholder `KUMI_SECRET` |
| `test.sh` | `kumi test` |
| `check.sh` | `kumi check` |
| `quick.sh` | `kumi test --quick --json`: a quick answer after an edit that is not the verdict (the interpreter runs the examples and the property tests while the compiler type-checks). Timed beside `test.sh`, never compared |
| `seed.sh` | starts the binary once with `KUMI_SEED`, because a Kumi server creates its own database |

`env.sh` points the scripts at the CLI (`target/release/kumi` of this repository, built by the `prepare` step in `bench.json`) and moves Kumi's cache from `~/.cache/kumi` into `.cache/` here, so the harness can delete it for the cold build without touching the cache of other projects on the machine. The server uses every core in its default start, so there is no `run-all-cores.sh`.
