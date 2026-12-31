# The comparison app in Laravel

The app of [../SPEC.md](../SPEC.md) as a Laravel team would ship it today: what `composer create-project laravel/laravel` generates, Eloquent models, two controllers that answer JSON and one Blade page, a form request with the rules of a new line, served by FrankenPHP with Laravel's production caches.

```
routes/api.php                               the five routes
bootstrap/app.php                            routing without the /api prefix; the error answers
app/Http/Middleware/Actor.php                the caller from the x-kumi-actor header
app/Http/Controllers/InvoiceController.php   GET /invoices and GET /invoices/{id} (JSON or the page)
app/Http/Controllers/LineController.php      POST /invoices/{id}/lines
app/Http/Requests/StoreLineRequest.php       the rules of a new line (and the edit marker)
app/Models/                                  Invoice, Line, Customer
app/Providers/AppServiceProvider.php         the database path from DB; the @money directive
resources/views/invoices/show.blade.php      the page, in resources/views/layouts/app.blade.php
database/migrations/…_create_invoicing_tables.php   the tables, for development and the tests
database/seeders/DatabaseSeeder.php, tests/  the rows the tests start from; the eleven tests of the SPEC
bin/, *.sh, bench.json                       for the benchmark: the runtime and the scripts the harness calls
```

Everything else in the folder is what the installer wrote and nobody edited.

## Versions, and where PHP comes from

Laravel 13.45, Laravel Octane 2.26, PHP 8.6.0, FrankenPHP 1.14.1 (Caddy 2.11), PHPUnit 12.5, Pint 1.x, Composer 2.11.3. Exact package versions in `composer.lock`.

PHP is not taken from the operating system. `bin/get-runtime.sh` (the harness's prepare step) downloads three files into `~/.cache/kumi-bench-tools/` (or `KUMI_BENCH_TOOLS`), each pinned and checked against its SHA-256, and installs nothing system-wide:

| What | From | SHA-256 |
|---|---|---|
| FrankenPHP 1.14.1, the glibc build for Linux x86_64: one binary with PHP 8.6.0 (thread-safe), about 70 extensions and the web server | `https://github.com/php/frankenphp/releases/download/v1.14.1/frankenphp-linux-x86_64-gnu` | `64c71bcba54c7f3ba92d2194d42166d9ab17e387f74bf1256655f3dcbbe4c0df` |
| Composer 2.11.3 | `https://getcomposer.org/download/2.11.3/composer.phar` | `04f8b003da4e3a2459056591fbfebd02b4dc3e5adeb158616b90cf55a65113ec` |
| `php.ini-production` of PHP 8.6.0 | `https://raw.githubusercontent.com/php/php-src/php-8.6.0/php.ini-production` | `4f4da45214ba31fe238849ea6e1da6a6adaafb7302ddc3af8f75797d41d55bca` |

`bin/frankenphp` runs that binary, `bin/php` is its PHP command line (`frankenphp php-cli`), `bin/composer` runs Composer with it. `FRANKENPHP=/path/to/frankenphp` uses another FrankenPHP 1.14 binary (on another system, say). The glibc build is the one FrankenPHP's performance guide recommends for production and the one Octane's installer downloads; the fully static musl build is slower.

## How it is served

Laravel's deployment guide gives two server setups: nginx in front of PHP-FPM, and FrankenPHP (`frankenphp php-server -r public/`). Its Octane guide gives a third, faster one. Both FrankenPHP setups are measured:

- **`run.sh`, the default: `frankenphp php-server --root public/`**, the command of the deployment guide. This is FrankenPHP's classic mode: a PHP thread takes a request, loads the framework (from OPcache), answers, and forgets everything, exactly the life of a request under PHP-FPM. It stands in for nginx with PHP-FPM, which would need two programs and their configuration files installed. It is not PHP-FPM: there is no FastCGI hop between two processes, which is in FrankenPHP's favour, and PHP is a thread-safe build, which costs a little. FrankenPHP starts two PHP threads per processor, so this default already uses every core the server is given.
- **`run-all-cores.sh`: Laravel Octane on FrankenPHP in worker mode** (`php artisan octane:frankenphp`). The framework is started once per worker and stays in memory between requests. Octane's defaults are kept: the number of workers is left to FrankenPHP (two per processor: Octane's "auto"), and a worker is restarted after 500 requests. `--admin-port` is derived from `PORT`, so that two servers on one machine do not both take Caddy's 2019.

Neither puts a proxy in front, like every implementation in this benchmark. `php artisan serve` is a development server and is not used.

## How it was set up

```
composer create-project laravel/laravel laravel
composer remove --dev laravel/pail laravel/pao
composer require laravel/octane
php artisan octane:install --server=frankenphp
```

- **Removed: what the app does not use.** The two development tools above (a log tailer and a test-output formatter; Pail's service provider would otherwise run in every request of the measured folder, which also holds the development packages), the front-end build (`package.json`, `vite.config.js`, `resources/css`, `resources/js`), the welcome page with `routes/web.php`, the generated `User` model with its factory, the three generated migrations (users, cache, jobs) and the example tests.
- **`storage/` and `bootstrap/cache/` are created by `build.sh`** instead of being checked in with `.gitignore` files inside, so that the harness can delete all build output as whole folders.
- **Edited generated files:** `config/database.php` (four SQLite values, below), `.env.example` (`APP_ENV=production`, `APP_DEBUG=false`, `OCTANE_SERVER=frankenphp`), `phpunit.xml` (below), `bootstrap/app.php` and `app/Providers/AppServiceProvider.php` (rewritten).

## Choices, one line each

- **The routes are in `routes/api.php`, registered with `apiPrefix: ''`.** The `api` middleware group is Laravel's stateless one: no session, no cookies, no CSRF token. Callers are identified by a header on every request, so that is the right group, also for the one HTML page; the paths of the SPEC have no `/api` in front.
- **Eloquent models** for the tables the app reads and writes, with relations, and local scopes that add the joined customer columns and the computed `amount` (the join and `quantity * unit_price` are done in SQL, as the SPEC asks).
- **`response()->json()` with the models themselves**: a model serializes its selected columns in the order of the query, which is the order of the SPEC. API resources would add a class per shape and are for shapes that differ from the rows.
- **`$request->expectsJson()`** chooses between JSON and the page for `GET /invoices/{id}`.
- **A form request** (`StoreLineRequest`) holds the rules of a new line, and the edit marker on the largest unit price: that is where Laravel keeps such rules. `integer:strict` rejects a number sent as a string. The description arrives trimmed: `TrimStrings` and `ConvertEmptyStringsToNull` are global middleware of every Laravel app.
- **The write** is `DB::transaction` around `findOrFail`, `lines()->create()`, `lines()->sum()` and `update()`: four statements where the hand-written SQL of others uses three.
- **Errors** in `bootstrap/app.php`: a validation error is 422 with `error`, `message` and Laravel's `errors`; `abort(401)` and a model that is not found answer `{"error":"unauthorized"}` and `{"error":"not_found"}` to a JSON request and Laravel's error page to a page request.
- **Blade with a layout.** Money is a Blade directive (`@money`) over PHP's `number_format`.
- **SQLite settings** in `config/database.php`: `journal_mode` `wal`, `synchronous` `normal`, `busy_timeout` 5000 (all three unset in a new app) and `foreign_key_constraints` on (Laravel's default). Laravel's connection sets nothing beyond what that file names: no `mmap_size`, no `cache_size`; its PDO options are the framework's defaults (exceptions, native prepared statements, numbers as numbers). Each new connection runs these four `PRAGMA` statements; in classic mode that is every request that touches the database.
- **`transaction_mode` is `IMMEDIATE`**, not Laravel's default `DEFERRED`. With `DEFERRED`, a transaction that reads and then writes fails at once with "database is locked" when another connection wrote in between, whatever the busy timeout; under 64 connections that is a certainty, and the harness stops at the first response that is not 2xx. Laravel has the setting for this.
- **The database path comes from `DB` when the server starts**, in `AppServiceProvider::register`. A deployed Laravel app has its configuration cached at build time, so `config/database.php` cannot read a variable that is only known at start; the harness hands every run a new copy of the database.
- **Production settings as the deployment guide lists them:** `APP_ENV=production`, `APP_DEBUG=false`, `composer install --optimize-autoloader`, `php artisan optimize` (configuration, events, routes and views cached).
- **PHP's settings are `php.ini-production`, unchanged**, copied to `php.ini` by the build: the folder a static FrankenPHP binary is started in is where it reads it. **OPcache is on with its defaults** (128 MB, a changed file is noticed within 2 s). **No JIT**: it is off by default in PHP, and neither Laravel's nor FrankenPHP's documentation asks for it.
- **Logging is Laravel's default**: the `stack` channel writes errors to `storage/logs/laravel.log`; nothing is written per request. FrankenPHP's access log is off by default, and Octane starts Caddy at log level `WARN` in production.
- **`APP_KEY` is generated by the build** (`php artisan key:generate`). This app has no sessions or cookies and encrypts nothing.

## What a specialist might do differently, and why it was not done

- **`opcache.validate_timestamps=0` and preloading.** Common on servers whose code only changes with a deployment; PHP's manual describes both. Neither is in Laravel's deployment guide or in `php.ini-production`, so they are off. In classic mode they would help a little; in worker mode hardly at all.
- **The JIT** (`opcache.jit=tracing`). Off by default; helps code that computes, rarely a request that waits for SQLite.
- **nginx with PHP-FPM**, the first setup of the deployment guide, with a non-thread-safe PHP. See above for why FrankenPHP stands in for it.
- **A fixed number of Octane workers** (`--workers=N`) and `--max-requests=0`. The defaults are kept.
- **The query builder instead of Eloquent** on the read paths, and one `UPDATE … SET total = (SELECT SUM…)`. Faster, and no longer the way Laravel's documentation writes an app.
- **`composer install --no-dev`** on the server. The measured folder also holds PHPUnit and Pint, because the harness tests in the folder it then serves from. The size counts only what `--no-dev` installs (`deploy-files.sh`). At run time the difference is one service provider of a development package (Collision), which registers in every request and does nothing outside the console, and a larger class map.

## The scripts the harness calls

| Script | Command |
|---|---|
| `bin/get-runtime.sh` (prepare) | downloads FrankenPHP, Composer and `php.ini-production`, see above; then `composer install --download-only` fills Composer's cache |
| `build.sh` | `composer install --optimize-autoloader`, `.env` from `.env.example`, `php artisan key:generate`, `php.ini`, `php artisan optimize` |
| `run.sh` | `frankenphp php-server --root public/ --listen 127.0.0.1:$PORT` |
| `run-all-cores.sh` | `php artisan octane:frankenphp --host=127.0.0.1 --port=$PORT` |
| `test.sh` | `vendor/bin/phpunit` |
| `check.sh` | `vendor/bin/pint --test` |
| `deploy-files.sh` | lists what a server needs besides the app's own files: the FrankenPHP binary and everything `composer install --no-dev` installs |

**The check** is Pint, the code-style linter every new Laravel app has in its `composer.json`. PHP has no compile step; Pint parses every file, so it reports syntax errors as well as style, and it keeps a cache, so that after an edit only the changed file is read again. `php -l` on one file would be faster and find only syntax errors.

## The database

The measured server runs on the database the harness creates from `../schema.sql` and the shared seed, like every implementation; Laravel only opens it. The migration describes the same tables in Laravel's terms for development and the tests.

## Tests

`vendor/bin/phpunit`, the first of the commands Laravel's testing guide names: feature tests (`Tests\TestCase` with Laravel's HTTP test helpers) on an in-memory SQLite database, as the generated `phpunit.xml` sets it. `RefreshDatabase` creates the tables once and runs `DatabaseSeeder` once, and each test runs in a transaction that is rolled back, which is how Laravel gives every test the same fresh rows. All eleven tests of the SPEC are there. Test 11 creates a trigger that makes the update of the total fail (inside the test's transaction, so it is gone afterwards) and checks that the answer is a 500, the inserted line is gone and the total unchanged.

`phpunit.xml` has three lines more than the generated one: `APP_CONFIG_CACHE`, `APP_ROUTES_CACHE` and `APP_EVENTS_CACHE` point the tests at cache files that do not exist. Laravel's own advice is to run `php artisan config:clear` before the tests, because a cached configuration would make them use the production settings; here the tests run in the built folder, and clearing its caches would change the server that is measured next.
