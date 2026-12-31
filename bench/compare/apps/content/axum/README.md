# The content site in axum

The site of [../SPEC.md](../SPEC.md) as a Rust team would ship it today: axum on tokio, SQLite through rusqlite and a connection pool, askama templates compiled into the binary, tower-http for the stylesheet.

```
Cargo.toml, Cargo.lock
src/main.rs        reads PORT and DB, serves until SIGTERM
src/lib.rs         the router: /ping, the four pages, /assets, the fallback
src/db.rs          the pool and the SQLite settings
src/error.rs       the error type; every error is a page in the layout
src/site.rs        the four handlers and their queries, the edit marker
src/views.rs       one struct per page, the card, the paging, the date filter
templates/         base.html, home.html, article.html, tag.html, search.html, error.html, _card.html, _pages.html
assets/site.css    a copy of ../site.css, served at /assets/site.css
tests/site.rs      the fourteen tests of the SPEC
```

## Versions

Rust 1.98.1 (the toolchain pinned for this repository). Direct dependencies, exact versions in `Cargo.lock`: axum 0.8.9, tokio 1, rusqlite 0.43 (bundled SQLite), deadpool-sqlite 0.15, askama 0.16, tower-http 0.6 (`fs`), time 0.3, serde 1. For the tests: tower 0.5, http-body-util 0.1, tempfile 3.

## What renders the pages, and why

**askama**: templates checked and compiled into the binary at build time, the most used compiled template engine for Rust and the one axum's own examples use for HTML (`examples/templates`). axum has no template system of its own; its documentation leaves the choice open and returns `Html<String>`.

- **Template inheritance** for the layout: `base.html` has the head, the header and the footer, with a `title` and a `content` block that each page fills.
- **Includes** for what pages share: `_card.html` (used by home, tag and search) and `_pages.html` (home and tag).
- **Escaping** is askama's default for `.html` templates: every `{{ value }}` is escaped, with numeric character references (`&#60;`).
- **A card's tags are a `Vec<Tag>` inside the card**, loaded with one query for all cards of the page (`WHERE article_id IN (?, ?, ...)`) and put on their cards in the handler.
- **Paragraphs**: `Article::paragraphs()` splits the body at empty lines, and the template loops over it.
- **Dates** with a small custom filter over the `time` crate.
- **Rendering happens on the async worker**, after the queries have run on tokio's blocking threads. A page renders in tens of microseconds, which is what axum's guidance treats as fine to do inline.

## Caching

**None.** axum has no cache for responses or fragments and its documentation does not add one, so every request runs its queries and renders its template. Nothing compresses (tower-http has a `CompressionLayer`; adding it is a choice a deployment makes, usually in the proxy, and the SPEC adds nothing to any framework). The pages carry no `ETag`. The stylesheet is served by tower-http's `ServeDir`, which sends `Last-Modified` and answers a conditional request with `304`. Templates are compiled into the binary.

## Queries per page

| Page | Queries |
|---|---|
| home | 3: the count, the twenty articles with their authors (a join), the tags of those articles |
| article | 3: the article with its author and body, its tags, five more by the author |
| tag | 3: the tag with its count, the twenty articles with their authors, their tags |
| search | 2: the articles with their authors, their tags |

## Choices, one line each

- **axum 0.8 and tokio's multi-threaded runtime** with its default of one worker per hardware thread: the most used Rust web stack, in its default production shape. It uses every core, so there is no `run-all-cores.sh`.
- **rusqlite** rather than sqlx: the most used SQLite library for Rust and the faster of the two for SQLite, and the library Kumi's runtime uses, in the same version with the same bundled SQLite, so the database engine is identical on both sides.
- **deadpool-sqlite** as the pool, with the library's default size (four per hardware thread); each page's queries run in one closure on tokio's blocking threads (`interact`).
- **No writer pool**: the site only reads.
- **SQLite settings**, set on every new connection: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`. Nothing else.
- **`prepare_cached` for every statement**, so statements are compiled once per connection. The tag query is built for the number of cards on the page, which is 20 on all but a few pages.
- **Plain statements, not a transaction** around the queries of a page.
- **`Query<...>` with `page` as text**, parsed by hand: the SPEC wants `404` for a page that is not a number, and a typed `Query<u32>` would answer `400`.
- **Errors are an enum that implements `IntoResponse`** and renders `error.html` in the layout; the router's fallback returns the same `404`.
- **`tower_http::services::ServeDir`** for `/assets`, as axum's static-file example does.
- **The system allocator.** Some teams link jemalloc or mimalloc; the default is what most ship.
- **Graceful shutdown on SIGTERM**, as a deployed server needs.

## What a specialist might do differently

- **`CompressionLayer`** from tower-http, where no proxy compresses. It would make every page smaller over the wire and cost CPU per request.
- **A faster template engine or hand-written `write!` calls**, or rendering inside the blocking closure. Outside what the documentation suggests for pages of this size.
- **`include_dir` or `rust-embed`** to put the stylesheet into the binary instead of a folder next to it.
- **A join that returns the cards with their tags in one query.** One query fewer per list; the two-query form is the usual one.
- **sqlx**, for compile-time checked queries, at some cost in speed on SQLite.

## Build profiles

```toml
[profile.release]
codegen-units = 1
lto = "fat"
strip = true
```

The usual settings for the fastest and smallest binary. They make the cold build several times longer than cargo's default release profile, so the harness also times a cold build with the default profile (`build_variants` in `bench.json`) and reports both. The server that is measured is the LTO build. The dev profile, used by `check.sh` and `test.sh`, is cargo's default.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `cargo build --release --locked` |
| `run.sh` | `target/release/content-axum` (reads `PORT` and `DB`, serves `assets/` from this folder) |
| `test.sh` | `cargo test --locked` |
| `check.sh` | `cargo check --locked` |

What is deployed, and counted as the size: the binary and `assets/`.

## Tests

`tests/site.rs` drives the router in-process with `tower::ServiceExt::oneshot`, the way axum's documentation tests handlers. Each test creates a database file in a temporary folder from `../schema.sql` and 30 articles of its own. All fourteen tests of the SPEC are there, one test function each; the last also checks that `/assets/site.css` is the shared stylesheet, byte for byte.
