# The comparison app in Ruby on Rails

The app of [../SPEC.md](../SPEC.md) as a Rails team would ship it today: what `rails new` generates, Active Record models, two controllers with `render json:` and one ERB page, Puma in production mode with the settings Rails generates.

```
app/controllers/application_controller.rb   the caller from the x-kumi-actor header; the error answers
app/controllers/ping_controller.rb          GET /ping
app/controllers/invoices_controller.rb      GET /invoices and GET /invoices/:id (JSON or the page)
app/controllers/lines_controller.rb         POST /invoices/:id/lines
app/models/                                 User, Customer, Invoice, Line (validation and the edit marker)
app/helpers/application_helper.rb           money
app/views/invoices/show.html.erb            the page, in app/views/layouts/application.html.erb
config/routes.rb
db/migrate/…_create_invoicing.rb            the tables, for development and the tests
test/controllers/, test/fixtures/           the eleven tests of the SPEC and their rows
```

Everything else in the folder is what `rails new` wrote and nobody edited.

## Versions

Ruby 3.3.8 (the operating system's package, **built without YJIT**), Rails 8.1.4.1, Puma 8.1.4, the sqlite3 gem 2.10.2 (it brings SQLite 3.54.1), bootsnap 1.26. For the check and the tests: RuboCop with rubocop-rails-omakase 1.1, Minitest. Exact versions in `Gemfile.lock`.

## How it was set up

```
rails new rails --name compare --database=sqlite3 \
  --skip-action-mailer --skip-action-mailbox --skip-action-text --skip-active-job --skip-active-storage --skip-action-cable \
  --skip-asset-pipeline --skip-javascript --skip-hotwire --skip-jbuilder --skip-system-test \
  --skip-solid --skip-kamal --skip-thruster --skip-docker --skip-brakeman --skip-bundler-audit --skip-ci --skip-git --skip-keeps
```

- **The full stack, not `--api`.** The app has an HTML page with a layout, and one action answers JSON or HTML by the `Accept` header. That is `ActionController::Base` with `respond_to`. An `--api` app was tried first: adding `ActionView::Layouts` to an `ActionController::API` controller made `render json:` in the same controller look for a template.
- **Skipped: the frameworks the app does not use** (mail, jobs, storage, cable, assets, JavaScript, Hotwire, Jbuilder, system tests, the Solid gems) **and the deployment and CI tooling** (Kamal, Thruster, Docker, Brakeman, bundler-audit, CI). `rails new` leaves each of these out of the Gemfile and out of `config/application.rb`, so they are neither installed nor loaded.
- **Kept: bootsnap and RuboCop**, both Rails defaults: one makes it start faster, the other is the check.

After generating: `config/master.key` and `config/credentials.yml.enc` were deleted (a key does not belong in a public repository; see `SECRET_KEY_BASE` below), the files above were written, and three generated files were edited:

- `app/controllers/application_controller.rb`: `allow_browser versions: :modern` removed (it refuses old browsers, and this is an API for programs), `skip_forgery_protection` added (callers are identified by a header on every request, not by a session cookie).
- `app/views/layouts/application.html.erb`: replaced by the same plain page shell the other implementations use (the generated one links icons, a stylesheet and CSRF tags this app does not have).
- `test/test_helper.rb`: one helper method added.

`bundle lock --add-platform x86_64-linux aarch64-linux` was run so that the lock file installs on both.

## Choices, one line each

- **Active Record models** for the four tables, with associations, and two scopes that add the joined customer columns and the computed `amount`, as the SPEC asks (the join and `quantity * unit_price` are done in SQL).
- **`render json:` with plain hashes** in the order of the SPEC. Jbuilder templates are slower and an API of this size does not need them.
- **`respond_to`** chooses between JSON and the page for `GET /invoices/:id`.
- **Validation in the model** (`validates`, `normalizes` for the trimmed description). One more rule checks that the JSON values had the right types, because Active Record would cast the number `5` to the description `"5"`, and the SPEC wants a mistyped field rejected.
- **The edit marker is in `app/models/line.rb`**, on the largest unit price: in Rails the rules for a new line live in the model, and the controller action that adds a line is five lines that call it.
- **`params.expect`** for the body; `wrap_parameters` (a Rails default for JSON) puts the three fields under `line`.
- **The write** is `Invoice.transaction` with `find`, `lines.create!`, `lines.sum("quantity * unit_price")` and `update!`: four statements where the others use three. On SQLite, Rails begins such a transaction with `BEGIN IMMEDIATE`.
- **Errors** through `rescue_from`: `RecordNotFound` is 404, `RecordInvalid` and an unreadable body are 422, all as JSON.
- **ERB with a layout.**
- **Money with a four-line helper in plain Ruby**, not `number_to_currency`. The Rails helper is what most apps would call; timed here it took about 0.09 ms per call, and the page calls it seven times, which was more than a quarter of the whole request. The plain helper is the choice in Rails' favour.
- **SQLite settings are Active Record's defaults** for every connection: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, a busy timeout of 5000 ms (`timeout:` in `config/database.yml`), and three the SPEC does not have: `mmap_size` 128 MB, `journal_size_limit` 64 MB, `cache_size` 2000 pages. They are left as Rails sets them; SPEC.md says so.
- **`DATABASE_URL=sqlite3:$DB`** tells the app where the database is; `config/database.yml` is as generated.
- **Puma as generated** (`config/puma.rb` untouched): one process, 3 threads, started with `bin/rails server` in the production environment, which is what the generated Dockerfile runs (there behind Thruster, which is left out, like every proxy in this benchmark).
- **jemalloc is preloaded** when the machine has it, as the generated Dockerfile does.
- **Everything in `config/environments/production.rb` is as generated**: eager loading, `force_ssl` with `assume_ssl` (so plain HTTP from the load generator is treated as if a TLS proxy stood in front), request logging at level `info` to standard output.
- **`SECRET_KEY_BASE` is a fixed placeholder** in `run.sh`. Rails does not start in production without one. This app has no sessions, no cookies and signs nothing, so the value is never used on a request. A deployment would pass its real key the same way.

## What a specialist might do differently, and why it was not done

- **A Ruby with YJIT.** This is the largest one. Rails turns YJIT on by default when Ruby has it, and the Ruby in the image Rails' Dockerfile starts from has it. The Ruby installed on the benchmark machine does not, and it is 3.3, not the current release. With a current Ruby with YJIT every Rails figure for requests per second would be higher. Results from this machine say so next to the numbers.
- **`config.log_level = :warn`**, or logging to a file asynchronously. Rails writes several lines per request in production by default; many high-traffic apps log less. The default is kept.
- **`ActionController::API` and the `--api` middleware stack** for the JSON endpoints (no cookies, session or flash middleware). See above for why the app is not `--api`.
- **Skipping Active Record objects on the read paths** (`pluck`, `select_all`) and a single `UPDATE … SET total = (SELECT SUM…)`. Faster, and no longer the way the Rails guides write an app.
- **More threads or workers by hand.** `run.sh` is Rails' default of 3 threads in one process; `run-all-cores.sh` is `WEB_CONCURRENCY=auto`, the setting the generated `config/puma.rb` names for using every processor.
- **Individual `rails` gems** in the Gemfile (`railties`, `activerecord`, `actionpack`, `actionview`) instead of `gem "rails"`, to make the deployment smaller. `rails new` writes `gem "rails"`, so the unused frameworks are installed and counted in the size.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `bundle install` into `vendor/bundle`, then `bootsnap precompile` for the production gems and the app: the build steps of the generated Dockerfile |
| `run.sh` | `RAILS_ENV=production bin/rails server --binding 127.0.0.1 --port $PORT` with `DATABASE_URL=sqlite3:$DB` |
| `run-all-cores.sh` | the same with `WEB_CONCURRENCY=auto`: one Puma worker per processor |
| `test.sh` | `bin/rails test` |
| `check.sh` | `bin/rubocop` |
| `deploy-files.sh` | lists what a server needs besides the app: the Ruby installation, jemalloc, the production gems |

`.bundle/config` makes Bundler install into `vendor/bundle` and refuse to change the lock file. The harness's prepare step downloads the gems into `vendor/cache` (`bundle cache --no-install`), so that the timed build installs and compiles them without the network.

**The check** is RuboCop with the rules `rails new` sets up. Ruby has no compile step; RuboCop reports syntax errors and the usual mistakes, and it is what the generated `bin/ci` runs. `ruby -c` on one file would be faster and find only syntax errors.

## The database

The measured server runs on the database the harness creates from `../schema.sql` and the shared seed, like every implementation; Rails only opens it. The migration describes the same tables in Rails' terms for development and the tests (`db/schema.rb` is what `bin/rails db:migrate` wrote from it). In the test database Rails declares ids `AUTOINCREMENT` and text columns `varchar`, which SQLite treats as the same types.

## Tests

`bin/rails test`: Minitest integration tests (`ActionDispatch::IntegrationTest`) with fixtures, the Rails default. The fixtures are loaded once, and each test runs in a transaction that is rolled back, which is how Rails gives every test the same fresh rows. All eleven tests of the SPEC are there. Test 11 creates a trigger that makes the update of the total fail (inside the test's transaction, so it is gone afterwards) and checks that the inserted line is gone and the total unchanged. The first run after a cold build also creates the test database from `db/schema.rb`.
