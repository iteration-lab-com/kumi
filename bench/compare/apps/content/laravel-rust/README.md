# The content site in Laravel for Rust

The site of [../SPEC.md](../SPEC.md) in [Laravel for Rust](https://laravel.com/rust) ("Laravel Rust"; the crate [`laravel-rust`](https://crates.io/crates/laravel-rust), MIT), Laravel's own framework for Rust: pages on its `web` routes, SQLite through its database layer, MiniJinja views with a layout and includes, the stylesheet from `public/`. What the framework is, its versions, the Rust toolchain the scripts fetch and why the release profile is cargo's default are in [the invoice app's README](../../invoices/laravel-rust/README.md); this file says what differs.

```
Cargo.toml, Cargo.lock, build.rs
src/main.rs                    runs the application; the allocator, as in the skeleton
src/app.rs                     migrations, the two route files, the date filter
src/config/database.rs         the connection
src/routes/web.rs              the four pages and the fallback, in the web group
src/routes/ping.rs             GET /ping, outside it
src/http/handlers/site.rs      the four handlers and their queries, the edit marker
src/http/views.rs              one struct per page, the card, the paging, the date filter
src/testing.rs                 the application the tests get
resources/views/               layouts/site.html, home.html, article.html, tag.html, search.html,
                               partials/card.html, partials/pages.html, errors/404.html, 4xx.html, 5xx.html
public/site.css                a copy of ../site.css, served at /site.css
database/migrations/           the tables, for development and the tests
database/seeders/mod.rs        the rows the tests read
tests/site.rs                  the fourteen tests of the SPEC
env.sh, prepare.sh             the Rust toolchain the framework needs
```

## Versions

Laravel for Rust 0.2.0 on Rust 1.99.1; axum 0.8.9, tokio 1.54.1, SQLx 0.9.1 with its bundled SQLite (libsqlite3-sys 0.40.0), MiniJinja 2.24.0, mimalloc 0.1.52. The same `Cargo.lock` as the invoice app but for the package's name.

## What renders the pages, and why

**MiniJinja**, the framework's built-in view engine (its `minijinja` feature, on by default): `.html` files in `resources/views` in Jinja's syntax, returned from a handler with `view("name", data)`. The skeleton's other way to make pages is Inertia with React, which renders in the browser or through a Node process next to the server; a site whose pages need no JavaScript is what the views guide is for.

- **A layout** (`layouts/site.html`) with a `title` and a `content` block, extended by every page.
- **Includes** for what pages share: `partials/card.html` (home, tag, search) and `partials/pages.html` (home, tag).
- **Error pages in the layout** are the framework's own mechanism: a view named after the status (`errors/404.html`) or its class (`errors/4xx.html`, `errors/5xx.html`) replaces the built-in error page.
- **Escaping** is MiniJinja's default for `.html` views, with named entities (`&lt;`, `&amp;`, `&quot;`).
- **Data** is one `Serialize` struct per page (the views guide's alternative to its `data!` macro, with which the compiler checks that a handler gives the view every field). Views themselves are not compiled with the application: a variable a view names is looked up when the page renders.
- **A card's tags** are loaded with one query for all cards of the page (`WHERE article_id IN ({...ids})`, the list spread of `db::query!`) and put on their cards in the handler.
- **Paragraphs**: the view splits the body with MiniJinja's `split` filter (`article.body|split("\n\n")`).
- **Dates** with a filter of the app's own (`day`), registered in `with_views`; the framework's `date` filter reads date text, and the column is milliseconds.
- **Views are read from disk**, compiled at their first use and kept until the server stops (outside debug mode). `resources/views` is deployed next to the binary.

## The web group, and the session

The four pages are in `src/routes/web.rs`, where the routing guide says pages go. Every request there passes the framework's `web` middleware: encrypted cookies, the session, the CSRF check. So **every page carries two `Set-Cookie` headers** (the session and the CSRF token, 1,107 bytes of headers together, encrypted with `APP_KEY`), which this site never reads. They are what a Laravel site sends, and they are in every figure. The load generator does not send them back, so every request starts a new session, as a first visit does.

**The session is kept in the cookie** (`SESSION_DRIVER=cookie`). The skeleton names the `database` driver, which writes a row per visitor into a `sessions` table of the application's database; the SPEC allows no write and no other table in the site's database while it runs. The cookie driver needs no storage, and it is the driver the framework uses when none is named.

`/ping` is registered outside the group (`routing.routes`): a health check gets no session and no cookie.

## Caching

**None.** The framework has a cache (`laravel::cache`), and its guides do not use it for rendered pages or fragments; views have no `cache` construct. Every request runs its queries and renders its view, so there is no `run-uncached.sh`. Nothing compresses by default (the middleware guide shows how to add tower-http's compression layer; the SPEC adds nothing). Pages carry no `ETag`. The stylesheet is served from `public/` by the framework itself, with `ETag` and `Last-Modified`.

## Queries per page

| Page | Queries |
|---|---|
| home | 3: the count, the twenty articles with their authors (a join), the tags of those articles |
| article | 3: the article with its author and body, its tags, five more by the author |
| tag | 3: the tag with its count, the twenty articles with their authors, their tags |
| search | 2: the articles with their authors, their tags |

The same statements as the axum implementation, through `db::query!` and `db::FromRow`. The framework's models with eager loading would make one query per relationship instead of the joins.

## Choices, one line each

- **The default connection with the framework's pool of 10.** The site only reads, so there is no writer connection.
- **SQLite settings**, through the database URL: `journal_mode=wal`, `synchronous=normal`, `busy_timeout=5000`; SQLx sets `foreign_keys=ON` and keeps prepared statements per connection. Nothing else.
- **`page` is read as text** (`#[laravel::query]` with `Option<String>`) and checked by hand: a typed field with a fallback would drop `abc` and show page 1, and the SPEC wants `404`.
- **`q` is checked in the handler** and refused with `abort!(422, …)`: the framework's validation would redirect a browser back to the form with the errors in the session, and the SPEC wants a `422` page. The framework's middleware trims `q` before the handler sees it. The edit marker is the largest length of `q`.
- **`or_abort(404)`** for a slug or a page that does not exist; the fallback route answers every other address with the same `404` page.
- **All cores by default**, so there is no `run-all-cores.sh`.

## What `run.sh` sets

As in the invoice app (`APP_ENV=production`, `APP_DEBUG=false`, `APP_URL`, `SERVER_HOST`, `SERVER_PORT`, `DB_CONNECTION=sqlite`, `DATABASE_URL` with the three SQLite settings), and:

| Variable | Value | Why |
|---|---|---|
| `APP_KEY` | a key of thirty-two zeros | encrypts the two cookies. A real site has a secret key; this site keeps nothing in its session |
| `SESSION_DRIVER` | `cookie` | above |

## The scripts the harness calls

| Script | Command |
|---|---|
| `prepare.sh` (not timed) | Rust 1.99.1 into `~/.cache/kumi-bench-tools/` if it is missing, then `cargo fetch --locked` |
| `build.sh` | `cargo build --release --locked` |
| `run.sh` | the variables above, then `target/release/content-laravel-rust` |
| `test.sh` | `cargo test --locked` |
| `check.sh` | `cargo check --locked` |

## Tests

`tests/site.rs`: the fourteen tests of the SPEC on the framework's test client (`#[laravel::test]`, `app.get(...)`), each on an in-memory SQLite database of its own, built from the migration and seeded by `seeders::site` (3 authors, 4 tags, 30 articles). Escaping is asserted with the client's `assert_see`, which finds a text in its escaped form, and `assert_dont_see_html` for the raw one. Nothing of the SPEC had to be left out.
