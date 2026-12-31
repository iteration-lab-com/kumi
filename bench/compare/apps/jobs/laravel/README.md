# Jobs and mail in Laravel

The app of [../SPEC.md](../SPEC.md) as a Laravel team would ship it today: what `composer create-project laravel/laravel` generates, Laravel's own queue on its `database` driver, queued job classes, a mailable sent by SMTP, a task in Laravel's scheduler.

```
routes/api.php                               the four routes
routes/console.php                           the schedule: the sweep every five seconds
app/Http/Controllers/SignupController.php    POST /signups
app/Http/Controllers/ReportController.php    POST /accounts/{id}/reports, GET /reports/{id}
app/Http/Requests/SignupRequest.php          the rules of a sign-up (and the edit marker)
app/Http/Middleware/Actor.php                the caller from the x-kumi-actor header
app/Jobs/WelcomeAccount.php, ComputeReport.php   the two queued jobs
app/Mail/Welcome.php, resources/views/mail/  the welcome mail
app/Tasks/SweepDormantAccounts.php           the sweep
app/Models/                                  Account, Order, Report, Sweep
database/migrations/                         the queue's and the cache's tables as generated; the app's, for the tests
database/seeders/DatabaseSeeder.php, tests/  the rows the tests start from; the fourteen tests of the SPEC
bin/, *.sh, bench.json                       for the benchmark: the runtime and the scripts the harness calls
```

The runtime (one pinned FrankenPHP binary with PHP 8.6 inside, Composer, `php.ini-production`, each downloaded by `bin/get-runtime.sh` and checked against its SHA-256), the web server (`frankenphp php-server`, classic mode, in `run.sh`; Laravel Octane in `run-all-cores.sh`), PHP's settings, logging and the SQLite settings are those of the invoice app's implementation: [../../invoices/laravel/README.md](../../invoices/laravel/README.md) gives the reason for each. This file has what is different here.

## Versions

Laravel 13.45 (its queue, mailer and scheduler are part of the framework), Symfony Mailer 8 underneath the mailer, Laravel Octane 2.26, PHP 8.6.0, FrankenPHP 1.14.1, PHPUnit 12.5, Pint 1.32. Exact versions in `composer.lock`.

## The job system

**Laravel's queue with the `database` driver**, which is what a new Laravel app is set to (`QUEUE_CONNECTION=database`) and keeps its jobs in the app's own database: the tables `jobs`, `job_batches` and `failed_jobs` of the migration every new app has. The setup follows the queue guide, <https://laravel.com/docs/13.x/queues> ("Driver Notes and Prerequisites: Database", "Running the Queue Worker", "Supervisor Configuration"), and the scheduling guide, <https://laravel.com/docs/13.x/scheduling> ("Sub-Minute Scheduled Tasks", "Running the Scheduler").

The values that matter here, all defaults:

| What | Value | Where it is set |
|---|---|---|
| Workers | 1 process, one job at a time | `php artisan queue:work`, started once |
| Looking for work | at once after a job; 3 s of sleep when the queue was empty | `--sleep=3` |
| Tries | 1 | `--tries=1` |
| Longest run of a job | 60 s | `--timeout=60` |
| A dead worker's job is taken again after | 90 s | `retry_after` in `config/queue.php` |
| Queueing inside a transaction | part of it (`after_commit` is `false`, the queue uses the app's connection) | `config/queue.php` |
| Schedule | cron-style, once a minute, tasks down to one second inside the minute | `Schedule::call(...)->everyFiveSeconds()` |

- **Jobs are classes with `ShouldQueue`** that take an Eloquent model; Laravel stores the model's id in the job and reads the row again when the job runs.
- **Queueing is `Job::dispatch()` inside `DB::transaction()`.** With the database driver the job is a row inserted through the same connection, so it commits or rolls back with the request's own rows. Test 14 shows it on the real database queue.
- **The welcome mail is a mailable** (`App\Mail\Welcome`) with a plain-text Blade view, a sender, a subject and the `X-Account` header, sent with `Mail::to(...)->send()` from the welcome job, which then sets `welcomed`. Laravel could queue the mailable itself (`Mail::queue`); the SPEC's job also updates the row afterwards, so it is a job that sends.
- **The mailer is SMTP** (`MAIL_MAILER=smtp`; a new app has `log`), to `SMTP_HOST` and `SMTP_PORT`, which are read when a process starts (`AppServiceProvider`), because the configuration is cached by the build. No TLS and no sign-in: the sink offers neither, and Symfony Mailer then uses neither. A worker keeps its connection to the mail server open from one message to the next.
- **The report job** is one transaction: one query for the count and the sum, one `UPDATE` with `runs = runs + 1`.
- **The sweep is an invokable class the scheduler calls directly** (`Schedule::call(new SweepDormantAccounts)`), in the scheduler's own process. The scheduling guide recommends that tasks which run more often than once a minute hand their work to a queued job, so that a slow task cannot delay the next one; this one is two statements, and as a queued job it would wait for the worker's 3 s sleep.
- **Errors**: as in the invoice app; an email that is taken is found by the unique index (`UniqueConstraintViolationException`) and answered `409 {"error":"taken"}`, so two sign-ups at the same moment cannot both pass.
- **`transaction_mode` is `IMMEDIATE`** (see the invoice app's README): with the default, two workers looking for a job at the same moment, or a worker and a request, fail with "database is locked" instead of waiting.

## How it is started

Laravel's documentation runs the three parts with three tools: a web server, Supervisor for `queue:work`, cron for `schedule:run`. A benchmark that installs nothing has neither Supervisor nor cron, so `run.sh` starts the same commands itself, as processes of one tree that the harness stops (and kills) together:

```
php artisan schedule:run  &      # what is left of the minute the server was started in
php artisan schedule:work &      # every following minute, as cron would
php artisan queue:work    &      # one worker with its defaults
exec frankenphp php-server --root public/ --listen 127.0.0.1:$PORT
```

- **Nothing restarts a worker that ends.** Supervisor would. The harness's kill test kills the whole tree and starts `run.sh` again, which is what it does with every implementation.
- **The scheduler and the first minute.** Cron calls `schedule:run` at the start of every minute, and that call stays until the minute ends to run the tasks that are due more often; `schedule:work` is the same loop for a machine without cron. Both begin at the next full minute, so after a start in the middle of a minute a Laravel server runs no five-second task for up to 59 seconds. The harness expects the first sweep within 12 s of a start and 12 or 13 sweeps in 62 s. `run.sh` therefore also calls `schedule:run` once when it starts: that is the call cron would have made at the start of the minute, made late. Its sweeps are 5 s apart counted from the start; from the next minute on they are at seconds 0, 5, 10 and so on. **This is the one place where this implementation does more than Laravel's documentation says, and it changes what the schedule table shows after a restart:** the sweep right after the start is this extra call. On a server run by cron the sweeps would begin at the next full minute, and no missed time is made up (`promises.schedule.missed` is `none`).
- **`run-all-cores.sh`**: Laravel Octane for the requests, and the queue workers of the Supervisor configuration in the queue guide, as written there: eight processes of `queue:work --sleep=3 --tries=3 --max-time=3600`. With three tries a job that fails is tried again, so that start is not the one the promises below describe; the harness's kill test uses `run.sh`.

## What Laravel promises, and what the kill test will show

- **A job that was running when its worker was killed is not run again** with the defaults. After 90 s (`retry_after`) a worker takes it, finds a second attempt where one is allowed, and stores it in `failed_jobs` with `MaxAttemptsExceededException`. So the report and the mail are **at most once**, and `recovery_seconds` is 90: the time until such a job is marked as failed. A job no worker had taken yet runs after the restart.
- **Queueing is atomic**: the row and its job are in one transaction of one database.
- **A failed job is kept, not retried** (test 10): with one try a job that throws goes to `failed_jobs` and waits for `php artisan queue:retry`. The test shows the report still queued with no runs and the job in `failed_jobs`, then retries it and sees it done.

## What a specialist might do differently, and why it was not done

- **`--tries=3` and a backoff** on the worker or on the job classes: then a killed or failed job is run again, the promise becomes "at least once", and a job can run twice. One try is the default.
- **Redis with Horizon.** What most Laravel teams with real load run; it needs another service, and the SPEC keeps the queue in the app's database.
- **More workers, or `--sleep=0`**, in the default start. One process and three seconds are what the command does when it is started as the guide first shows it.
- **`after_commit` on the queue connection.** Recommended by the guide for drivers whose workers could take a job before the request has committed; with the database driver on the same connection the job is not visible before the commit anyway.
- **`Schedule::job()`** for the sweep, see above.
- **`CACHE_STORE=file` or `array`** to spare the worker its read of the cache table before every job. The generated app keeps its cache in the database.

## The scripts the harness calls

| Script | Command |
|---|---|
| `bin/get-runtime.sh` (prepare) | downloads FrankenPHP, Composer and `php.ini-production`; then `composer install --download-only` fills Composer's cache |
| `build.sh` | `composer install --optimize-autoloader`, `.env` from `.env.example`, `php artisan key:generate`, `php.ini`, `php artisan optimize` |
| `seed.sh` | the app's tables and rows from `../schema.sql` and the shared seed, then `php artisan migrate --force` for the tables of the queue and the cache |
| `run.sh` | the scheduler, one queue worker, and `frankenphp php-server` in the foreground |
| `run-all-cores.sh` | the scheduler, eight queue workers, and `php artisan octane:frankenphp` in the foreground |
| `test.sh` | `vendor/bin/phpunit` |
| `check.sh` | `vendor/bin/pint --test` |
| `deploy-files.sh` | lists what a server needs besides the app's own files |

## The database

`seed.sh` makes it: the tables and rows of the SPEC exactly as the other implementations have them, then Laravel's migrations. These add `jobs`, `job_batches`, `failed_jobs`, `cache` and `cache_locks` (the two migrations a new Laravel app has, unedited) and `migrations`, where Laravel records them; `bench.json` lists the six under `own_tables`. The migration of the app's own tables does nothing when they are already there; it is what the tests build their database from.

## Tests

`vendor/bin/phpunit`: feature tests on an in-memory SQLite database, each in a transaction that is rolled back (`RefreshDatabase`, seeded once by `DatabaseSeeder`). All fourteen tests of the SPEC are there, each the way Laravel tests such a thing: `Queue::fake()` to see what a request queued without running it; `dispatchSync()` to run a job; Laravel's `array` mail transport, which keeps the message exactly as it would go to the mail server (sender, recipient, subject, header, text); and for tests 10 and 14 the real database queue with `queue:work --once`. Test 10 is what Laravel does with a failed job by default (kept in `failed_jobs`, run again by `queue:retry`), not a retry by itself. Test 14 makes the request fail right after its job was queued (a listener on `JobQueued` that throws) and finds neither the row nor the job.
