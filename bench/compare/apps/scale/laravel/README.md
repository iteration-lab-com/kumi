# The scale app in Laravel

`gen.py` writes the Laravel implementation of [the scale app](../SPEC.md) for any number of endpoints; this folder is its output for six endpoints in two domains (`python3 gen.py . 6 3`), checked in so that it can be read.

```
python3 gen.py <out dir> [endpoints=300] [per_domain=25]
```

Laravel 13 on PHP 8.6 (inside the pinned FrankenPHP binary), Eloquent on SQLite, PHPUnit, Pint. The skeleton (`bin/`, `config/`, `public/`, `composer.json`, `composer.lock`, the scripts) is the invoice app's, with the settings its README lists: [../../invoices/laravel/README.md](../../invoices/laravel/README.md).

## Layout

```
app/
  Models/                         a model per table (Invoice, Contract, ...), LedgerEntry
  Models/Concerns/HasOwner.php    what the ten tables share: no timestamps, the rows of one user
  Http/Middleware/Actor.php       the signed-in caller
  Http/Controllers/
    G00/S000Controller.php        an endpoint: a single-action controller (__invoke)
    G01/ ...
routes/
  api.php                         /ping, then `require __DIR__.'/domains/g00.php';` and so on
  domains/g00.php                 a domain's routes: Route::prefix('g00')->group(... Route::post('s000/{id}', S000Controller::class) ...)
database/seeders/DatabaseSeeder.php   two rows per table for the tests: the caller's and another user's
tests/Feature/
  AppTest.php                     ping; a signed-out caller
  G00/S000Test.php                the three tests of an endpoint
```

**Why this.** A namespace per area with its controllers in a folder of the same name is how a Laravel app of this size is grouped, and PSR-4 makes the folders follow. A controller that handles one action is Laravel's "single action controller" (`php artisan make:controller --invokable`). Laravel's routing guide has no rule for splitting a large routes file; requiring a file per area from the main routes file is the common way and needs nothing but PHP. `php artisan make:test` writes one test class per subject. The models are shared between the endpoints, as they would be; each endpoint's controller holds its limits and its transaction, about 40 lines.

## What runs after an edit

- `./check.sh`: `vendor/bin/pint --test`, the whole project; unchanged files are answered from Pint's cache. `./check-one.sh <domain> <endpoint>`: Pint on `app/Http/Controllers/<Domain>/<Endpoint>Controller.php`.
- `./test.sh`: `vendor/bin/phpunit`: one process, every test one after the other. Each test starts the framework anew, which here means reading every routes file again (a development checkout has no route cache), and runs in a transaction that is rolled back.
- `./test-one.sh <domain> <endpoint>`: `vendor/bin/phpunit tests/Feature/<Domain>/<Endpoint>Test.php`: the same start, three tests.
- `./setup.sh`: `composer install` from Composer's download cache, and the folders Laravel writes to.

## Choices, and the alternatives

- **Validation in the controller** (`$request->validate([...])`), which is how Laravel's validation guide starts. The limits are the endpoint's, not the table's, so they are constants of its controller. A form request class per endpoint is the alternative the guide gives for larger rule sets: one more class per endpoint.
- **`TrimStrings` and `ConvertEmptyStringsToNull` are removed** (`bootstrap/app.php`, the way Laravel's request guide gives to switch them off): the SPEC allows an empty note and stores the note as it was sent, and with the two middleware an empty note would arrive as `null` and a note that ends in a space would lose it.
- **`memory_limit` is lifted for the tests** (one line in `phpunit.xml`). PHP's own default is 128 MB, which is what this PHP has without a `php.ini`; at 1,000 endpoints PHPUnit's process is at about 60 MB after two tests and peaks near 300 MB over the 3,002 (every test starts the framework with all 1,000 routes), and with the default limit the whole suite stops at its third test. A team with a suite of this size has this line (or a PHP whose command line has no limit, as the packages of several Linux distributions set it). It changes nothing at the small sizes.
- **No parallel tests.** `php artisan test --parallel` needs `brianium/paratest`, which a new Laravel app does not have, so the tests run in one process, the default. With it Laravel would use one process per processor.
- **No route cache in the loop.** `php artisan route:cache` is a deployment step; with it, tests would not see an edited routes file. Every test therefore registers all routes when it starts the framework: at 1,000 endpoints that is most of a test's time.
- **`RefreshDatabase` on an in-memory SQLite database**, seeded once, each test in a transaction that is rolled back: the way Laravel's test tools work, allowed by the SPEC.
- **`vendor/` per checkout.** Composer installs into the project; there is no shared installation between checkouts as Ruby's gems have, so `setup.sh` installs about 110 packages from the download cache every time.
- **Pint, not PHPStan.** Pint is what a new Laravel app has. A static analyser (PHPStan with Larastan) is what many teams add for a check that finds more than syntax and style; it is not in the generated app.
- **SQLite settings** as in the invoice app.

## The sample as an implementation of the suite

This folder is also measured like the small apps (build, start-up, size, the edit loop on `S000Controller`'s `MAX_AMOUNT`). `build.sh` is the invoice app's: `composer install --optimize-autoloader`, `.env`, `php artisan optimize`; `run.sh` is `frankenphp php-server` in classic mode and `run-all-cores.sh` Laravel Octane, as there.

## Tests

Three per endpoint (adds and posts; hides other owners; rejects a zero change) and two for the app (ping; a signed-out caller): `3 N + 2`, each written out in its endpoint's test class.
