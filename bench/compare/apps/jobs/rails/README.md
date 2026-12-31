# The jobs app in Ruby on Rails

The app of [../SPEC.md](../SPEC.md) as a Rails team would ship it today: an API-only app from `rails new`, Active Record models, Active Job on Solid Queue, Action Mailer, Puma in production mode with the settings Rails generates.

```
app/controllers/application_controller.rb   the caller from the x-kumi-actor header; the error answers
app/controllers/ping_controller.rb          GET /ping
app/controllers/signups_controller.rb       POST /signups
app/controllers/reports_controller.rb       POST /accounts/:id/reports and GET /reports/:id
app/models/                                 Account (validation and the edit marker), Order, Report, Sweep
app/jobs/                                   WelcomeJob, ReportJob, SweepJob
app/mailers/account_mailer.rb               the welcome mail, with app/views/account_mailer/welcome.text.erb
config/routes.rb
config/recurring.yml                        the sweep, every 5 seconds
config/queue.yml                            as `solid_queue:install` wrote it
db/migrate/…_create_jobs_app.rb             the app's tables, for development and the tests
db/migrate/…_create_solid_queue_tables.rb   Solid Queue's tables, in the same database
test/                                       the fourteen tests of the SPEC and their fixtures
```

Everything else in the folder is what `rails new` and `solid_queue:install` wrote and nobody edited.

## The job system: Solid Queue

**Solid Queue 1.7 through Active Job**, the default of Rails 8: `rails new` puts it in the Gemfile and its production configuration. It keeps jobs in database tables and needs no other service. The setup follows three sections of [Solid Queue's README](https://github.com/rails/solid_queue):

- **"Single database configuration"**: the queue's tables are in the app's own database. `rails new` gives the queue a database file of its own; the README documents the single-database setup as an alternative, and only with it can a request's row and its job be committed together, which the SPEC asks for where the job system offers it. Its three steps were followed: the contents of `db/queue_schema.rb` moved into a migration, `config.solid_queue.connects_to` removed from `production.rb`, the database migrated.
- **"Puma plugin"**: `plugin :solid_queue if ENV["SOLID_QUEUE_IN_PUMA"]` in `config/puma.rb`, the line Rails 8 generates, and `SOLID_QUEUE_IN_PUMA=true` in `run.sh`, as the deployment configuration Rails generates sets it for one server. Puma then runs Solid Queue's supervisor, which forks a dispatcher, a worker and a scheduler: four processes besides Puma's own.
- **"Recurring tasks"**: the sweep is an entry in `config/recurring.yml` with `schedule: every 5 seconds`.

`config/queue.yml` is as generated: one worker process with 3 threads, and a polling interval of 1 second for the worker and the dispatcher. Nothing else of Solid Queue is configured.

What its documentation promises, and `bench.json` repeats under `promises`:

- **Queueing is part of the request's transaction** in this setup ("Jobs and transactional integrity"). `enqueue_after_transaction_commit` is off by default, and it is left off.
- **A job that was running when its process was killed is not run again.** "Once another process notices the missing heartbeats and prunes the dead process's registration, its in-flight jobs are marked as failed with `SolidQueue::Processes::ProcessPrunedError`. Solid Queue deliberately doesn't retry these automatically" ("Jobs interrupted by non-graceful process death"). A process counts as dead 5 minutes after its last heartbeat. The failed job waits for someone to retry it, by hand or in Mission Control; the README shows a subscriber that retries such jobs automatically for apps whose jobs are safe to repeat, and this app does not install it, because it is not the default. So for a kill, both jobs are **at most once**: jobs still waiting in the queue run after the restart, and the up to three that were running are lost until a person acts.
- **A job that raises is kept as failed** and not retried: "Solid Queue doesn't include any automatic retry mechanism, it relies on Active Job for this", and Active Job retries only what a job class asks for with `retry_on`. `ApplicationJob` is as generated, with no `retry_on`.
- **A recurring task's missed times are not made up**: the scheduler enqueues a task at its time and schedules the next one.

**The common alternatives**: Sidekiq (the most used Ruby job system; needs Redis, which this suite does not run), GoodJob (PostgreSQL only), Delayed Job (database-backed, older, polls every 5 s by default), and Solid Queue with its own database file, which is what `rails new` generates. With that last setup the request commits its row first and Active Job enqueues afterwards, so a crash between the two leaves a row without its job; everything else here would be the same.

## Versions

Ruby 3.3.8 (the operating system's package, **built without YJIT**), Rails 8.1.4.1, Solid Queue 1.7.2, Puma 8.1.4, the sqlite3 gem 2.10.2, bootsnap 1.26. For the check and the tests: RuboCop with rubocop-rails-omakase, Minitest. Exact versions in `Gemfile.lock`.

## How it was set up

```
rails new rails --name compare --database=sqlite3 --api \
  --skip-action-mailbox --skip-action-text --skip-active-storage --skip-action-cable \
  --skip-asset-pipeline --skip-javascript --skip-hotwire --skip-jbuilder --skip-system-test \
  --skip-solid --skip-kamal --skip-thruster --skip-docker --skip-brakeman --skip-bundler-audit --skip-ci --skip-git --skip-keeps
bundle add solid_queue
bin/rails solid_queue:install
```

- **`--api`**: every answer is JSON.
- **`--skip-solid`, then Solid Queue alone.** `rails new` adds Solid Queue together with Solid Cache and Solid Cable, each with a database file of its own. This app has no cache and no WebSockets, and the SPEC allows one database file, so the two others are left out and Solid Queue is added the way its README says to add it to an app ("Installation").
- **Kept: Active Job, Action Mailer, bootsnap, RuboCop.** Skipped: the frameworks the app does not use and the deployment and CI tooling.

After generating: `config/master.key` and `config/credentials.yml.enc` were deleted (a key does not belong in a public repository), `app/views/layouts/mailer.html.erb` was deleted (the mail is plain text), the files above were written, and these generated files were edited:

- `config/environments/production.rb`: `config.solid_queue.connects_to` removed (single database), and `config.action_mailer.smtp_settings` set to the server named in `SMTP_HOST` and `SMTP_PORT`, in place of the commented example.
- `config/puma.rb`: the `plugin :solid_queue` line added.
- `config/recurring.yml`: the sweep added.
- `app/mailers/application_mailer.rb`: the sender.
- `app/models/application_record.rb`: `now_ms`, the clock in milliseconds.
- `test/test_helper.rb`: the job and mail test helpers and one method.

`bundle lock --add-platform x86_64-linux aarch64-linux` was run so that the lock file installs on both.

## Choices, one line each

- **Active Record models** for the four tables; `normalizes` trims the name and trims and lower-cases the email, `validates` has the lengths and the one-`@` rule. One more rule checks that the JSON values were text, because Active Record would cast the number `5` to the name `"5"`.
- **The edit marker is in `app/models/account.rb`**, on the longest email.
- **The sign-up** validates, then in one transaction checks that the email is free, saves the account and calls `WelcomeJob.perform_later`. An email that is taken is `409`, also when the unique index is what notices.
- **`WelcomeJob`** sends with `deliver_now` and then sets `welcomed`: the job is the background part, so the mail is not queued a second time with `deliver_later`.
- **`ReportJob`** is `Report.transaction` with three statements: `find_by`, `pick` of `COUNT(*)` and `COALESCE(SUM(amount), 0)`, `update!`. On SQLite, Rails begins such a transaction with `BEGIN IMMEDIATE`.
- **`SweepJob`** is `update_all` and `create!` in one transaction.
- **The mail** is an Action Mailer mailer with a text template; `headers["X-Account"]` adds the header. The layout `mailer.text.erb` is as generated.
- **SMTP with Action Mailer's defaults**: one connection per message, `STARTTLS` only if the server offers it (the harness's does not), no sign-in.
- **`render json:` with plain hashes** in the order of the SPEC.
- **Errors** through `rescue_from`: `RecordNotFound` is 404, `RecordInvalid` and an unreadable body are 422, `RecordNotUnique` on sign-up is 409, all as JSON.
- **SQLite settings are Active Record's defaults** for every connection: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, a busy timeout of 5000 ms, and three the SPEC does not have (`mmap_size` 128 MB, `journal_size_limit` 64 MB, `cache_size` 2000 pages). They are left as Rails sets them.
- **Puma as generated**: one process, 3 threads, started with `bin/rails server` in the production environment; jemalloc preloaded when the machine has it, as the generated Dockerfile does.
- **`SECRET_KEY_BASE` is a fixed placeholder** in `run.sh`. Rails does not start in production without one, and this app signs nothing.

## What a specialist might do differently, and why it was not done

- **A Ruby with YJIT.** Rails turns YJIT on by default when Ruby has it; the Ruby on the benchmark machine does not. With a current Ruby with YJIT the Rails figures would be higher. Results from this machine say so next to the numbers.
- **`polling_interval: 0.1` for the worker.** That is Solid Queue's own default when no file sets it, and the value its README's example uses for a queue that should react fast. The generated `config/queue.yml`, which every new app starts with, says 1 second, and it is left as generated. The time from a request to its job done is bounded by that second.
- **More worker threads or processes** (`threads`, `JOB_CONCURRENCY`). One process with 3 threads is the generated value.
- **The recovery subscriber** from the README, or `retry_on` in `ApplicationJob`, so that jobs interrupted by a kill or failed by an error run again. Both are a decision about idempotency that the README leaves to the app; the default is that nothing is retried.
- **Solid Queue in its own database file**, as `rails new` generates. See above.
- **`deliver_later`** for the mail, which makes Action Mailer's own delivery job the queued one. The SPEC's job also sets `welcomed` after the mail, so the app has a job of its own.
- **`config.log_level = :warn`.** Rails logs several lines per request and per job in production by default; the default is kept.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `bundle install` into `vendor/bundle`, then `bootsnap precompile` for the production gems and the app: the build steps of the generated Dockerfile |
| `run.sh` | `RAILS_ENV=production SOLID_QUEUE_IN_PUMA=true bin/rails server --binding 127.0.0.1 --port $PORT` with `DATABASE_URL=sqlite3:$DB` |
| `run-all-cores.sh` | the same with `WEB_CONCURRENCY=auto`: one Puma worker per processor for the requests; the queue's processes are the same |
| `test.sh` | `bin/rails test` |
| `check.sh` | `bin/rubocop` |
| `seed.sh` | creates the database from `../schema.sql` and the seed, then adds Solid Queue's tables with the migrations |
| `deploy-files.sh` | lists what a server needs besides the app: the Ruby installation, jemalloc, the production gems |

## The database

The measured server runs on a database whose app tables come from `../schema.sql` and the shared seed, like every implementation's. `seed.sh` creates it that way and then lets Rails add its own: `bin/rails db:migrate:up VERSION=20261203000000` runs the first migration by name (it finds the app's tables there and does nothing, and it gives the database a migration history), then `bin/rails db:migrate` adds Solid Queue's thirteen tables. A plain `db:migrate` on a database Rails has never seen would load `db/schema.rb` instead, which drops and recreates every table. `bench.json` lists the tables that are not the app's under `own_tables`: `solid_queue_%`, `schema_migrations`, `ar_internal_metadata`.

## Tests

`bin/rails test`: Minitest with fixtures, the Rails default; each test runs in a transaction that is rolled back. Fifteen tests for the SPEC's fourteen:

- **Requests** (`test/controllers`, `ActionDispatch::IntegrationTest`): tests 1 to 4, 6, 7 and 11. Queued jobs are counted with Active Job's test adapter (`assert_enqueued_jobs`, `assert_enqueued_with`), which stores them without running them.
- **Jobs** (`test/jobs`, `ActiveJob::TestCase` with `perform_now`): tests 5, 8, 9, 10, 12 and 13. Test 5 reads the mail from Action Mailer's test deliveries. Test 10 adds a trigger that makes the statement after the report's update fail and checks that the report is still queued with `runs = 0`. What Solid Queue then does with the job is its default, which a test with the test adapter cannot show: it keeps the job as failed and does not run it again.
- **Atomic queueing** (`test/integration/atomic_queueing_test.rb`): test 14, in two tests that use the real Solid Queue adapter instead of the test adapter. One shows that a sign-up stores an account, a job and its ready entry. The other makes the insert of the ready entry fail with a trigger, which is the statement after the job's own insert, and checks that neither the account, nor the report, nor the job remains.
