# The content site in Laravel

The site of [../SPEC.md](../SPEC.md) as a Laravel team would ship it today: what `composer create-project laravel/laravel` generates, Eloquent models with eager loading, three controllers, Blade components for the layout and the card, the stylesheet through Vite, served by FrankenPHP with Laravel's production caches.

```
routes/web.php                               the four pages
routes/api.php                               GET /ping, outside the session
app/Http/Controllers/ArticleController.php   the listing and the article page
app/Http/Controllers/TagController.php       the tag page
app/Http/Controllers/SearchController.php    the search (and the edit marker)
app/Http/Controllers/Concerns/Paginates.php  which page, and 404 for one that does not exist
app/Models/                                  Article, Author, Tag
resources/views/components/                  layout, card, tags, pages
resources/views/articles, tags, search       the pages
resources/views/errors/                      404, 422 and 500 in the layout
resources/css/site.css, resources/js/app.js  the shared stylesheet; the empty script of a new app
database/migrations/                         the tables, for development and the tests; sessions/ for the sessions' database
database/seeders/DatabaseSeeder.php, tests/  the rows the tests start from; the fourteen tests of the SPEC
bin/, *.sh, bench.json                       for the benchmark: the runtime and the scripts the harness calls
```

The runtime (one pinned FrankenPHP binary with PHP 8.6 inside, Composer, `php.ini-production`, each downloaded by `bin/get-runtime.sh` and checked against its SHA-256), the two ways it is served (`run.sh`: `frankenphp php-server`, classic mode, the command of Laravel's deployment guide; `run-all-cores.sh`: Laravel Octane in worker mode with its defaults), PHP's settings (OPcache on with its defaults, no JIT), logging and the SQLite settings are those of the invoice app's implementation: [../../invoices/laravel/README.md](../../invoices/laravel/README.md) gives the reason for each. This file has what is different here. Node with npm is needed for the build (Vite).

## Versions

Laravel 13.45, Laravel Octane 2.26, PHP 8.6.0, FrankenPHP 1.14.1, Vite 8.4 with laravel-vite-plugin 3, PHPUnit 12.5, Pint 1.32. Exact versions in `composer.lock` and `package-lock.json`.

## Choices, one line each

- **The pages are in `routes/web.php`**, where a new Laravel app puts its pages. That is the `web` middleware group: encrypted cookies, a session, the CSRF token. See "Sessions" below. `GET /ping` is in `routes/api.php` (registered without the `/api` prefix), the stateless group, so a health check starts no session.
- **Eloquent with eager loading**: `Article::cards()` selects the columns a card shows (the 6 KB body stays in the database) and loads `author` and `tags` for the whole list, one query per relation. Queries per page: the listing 4 (count, articles, authors, tags), an article 4 (article, author, tags, "more by"), a tag page 5 (tag, count, articles, authors, tags), a search 3.
- **Paging by hand, not `paginate()`.** Laravel's paginator answers `?page=abc` and `?page=0` with page 1 and a page past the last with an empty list; the SPEC wants 404 for each, and its "Newer / Page N of M / Older" is not the paginator's markup. A small trait decides the page; the query uses `forPage()`.
- **`orderByPivot('article_id', 'desc')`** on the tag page: newest first straight from the join table's index.
- **The search** is the two comparisons of the SPEC as a local scope (`titleStartingWith`), ordered by `title_key`, then `id`.
- **Blade components** (`<x-layout>`, `<x-card>`, `<x-tags>`, `<x-pages>`): anonymous components are the first way Laravel's Blade guide builds a layout and reusable pieces. `{{ }}` escapes everything.
- **Links are written from the root**: `route('articles.show', $slug, false)`. Laravel's `route()` writes a full address with the host by default; the SPEC compares addresses, and the other implementations write them from the root.
- **Errors**: `abort(404)`, `abort(422)` and `firstOrFail()`, rendered by `resources/views/errors/404.blade.php` and `422.blade.php` in the layout, which is where Laravel looks for the page of a status.
- **The stylesheet goes through Vite**, as a new Laravel app builds its assets: `@vite(['resources/css/site.css', 'resources/js/app.js'])` in the layout, `npm run build` in the build, a fingerprinted file under `public/build/`. Two things differ from the generated `vite.config.js`: `build.cssMinify` is `false`, because the SPEC wants the stylesheet byte for byte, and Tailwind and its font plugin are gone, because the stylesheet is given. `@vite` writes addresses in full (`http://127.0.0.1:<port>/build/assets/site-….css`); the harness was taught to fetch those (SPEC.md, "What is compared").
- **The script is the one a new app has: an empty `resources/js/app.js`.** The SPEC says an implementation ships a script only if the generated project ships one, and then exactly that. So every page links one module of 0 bytes, which costs a browser one more request and nothing else.
- **No cache for rendered pages.** Laravel's documentation has no fragment cache for a site to switch on (its cache is for values a program stores), so every page is rendered on every request and there is no `run-uncached.sh`.
- **Compression** is FrankenPHP's: `php-server` and Octane's Caddyfile both compress (zstd, Brotli, gzip) for a client that offers it. Nothing was added or removed.

## Sessions

A new Laravel app starts a session for every request of the `web` group and keeps sessions in the database (`SESSION_DRIVER=database`, the `sessions` table of its first migration). This site needs no session, and it has one anyway, as the Rails implementation has its session cookie: that is the framework as generated.

What it costs: a request without a session cookie, which is every request of the load generator and every first visit of a person, reads the sessions table once and inserts one row, and the response carries two cookies (`laravel-session` and `XSRF-TOKEN`) and `cache-control: no-cache, private`. One request in fifty also deletes the sessions that ran out (Laravel's "lottery").

One thing had to change. In a new app the `sessions` table is in the app's own database. The harness checks that the site's database has the tables of `schema.sql` and no other, so the table lives in a SQLite file of its own next to it, `$DB.sessions.sqlite3` (`own_databases` in `bench.json`): a second connection in `config/database.php` with the same settings, `SESSION_CONNECTION=sessions`, a migration in `database/migrations/sessions/` that `build.sh` runs once into `storage/empty_sessions.sqlite3`, and `run.sh` copies that empty file into place at every start. The writes are the same; they just do not share a file with the site's reads.

## What a specialist might do differently, and why it was not done

- **No session on public pages**: `SESSION_DRIVER=cookie` or `array`, or the pages in a middleware group without `StartSession`. This is the first thing a Laravel developer would do for a site with this much anonymous traffic, and it would take a read and a write out of every request. It is not what the generator leaves, and the suite measures each framework as generated (Rails keeps its session cookie and its fragment cache for the same reason).
- **A cache in front** (`Cache::remember` around the queries, a full-page cache package, a CDN). The SPEC allows only a cache the framework's documentation tells a site to use for rendered pages.
- **`@include` instead of components**, or the cards in one `@each`. Slightly less work per card; components are what the guide teaches first.
- **Joins instead of eager loading**: one query per list instead of three. Eager loading is the way Eloquent's guide loads relations.
- **`public/site.css` and no Vite.** One file in `public/` needs no build step and no script request. Vite is what the generated app has.
- **`opcache.validate_timestamps=0`, preloading, the JIT, fixed worker counts**: see the invoice app's README.

## The scripts the harness calls

| Script | Command |
|---|---|
| `bin/get-runtime.sh` (prepare) | downloads FrankenPHP, Composer and `php.ini-production`; then `composer install --download-only` and `npm ci` fill the download caches |
| `build.sh` | `composer install --optimize-autoloader`, `.env` from `.env.example`, `php artisan key:generate`, `php.ini`, `npm ci` and `npm run build`, the empty sessions database, `php artisan optimize` |
| `run.sh` | puts an empty sessions database next to `$DB`, then `frankenphp php-server --root public/ --listen 127.0.0.1:$PORT` |
| `run-all-cores.sh` | the same, then `php artisan octane:frankenphp --host=127.0.0.1 --port=$PORT` |
| `test.sh` | `vendor/bin/phpunit` |
| `check.sh` | `vendor/bin/pint --test` |
| `deploy-files.sh` | lists what a server needs besides the app's own files: the FrankenPHP binary and everything `composer install --no-dev` installs |

## Tests

`vendor/bin/phpunit`: feature tests with Laravel's HTTP test helpers on an in-memory SQLite database; `RefreshDatabase` creates the tables and runs `DatabaseSeeder` once (3 authors, 4 tags, 30 articles), and each test runs in a transaction that is rolled back. In the tests the session driver is `array`, as the generated `phpunit.xml` sets it. All fourteen tests of the SPEC are there. They render the real layout, so they need the Vite manifest that the build writes (`npm run build`); `phpunit.xml` points the configuration, route and event caches at files that do not exist, for the reason the invoice app's README gives.
