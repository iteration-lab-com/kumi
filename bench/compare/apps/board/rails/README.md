# The live board in Ruby on Rails

The app of [../SPEC.md](../SPEC.md) as a Rails team would ship it today: what `rails new` generates, with Hotwire. The board's page subscribes to a Turbo Stream over Action Cable; the Task model broadcasts itself when it changes; Solid Cable and Solid Queue carry the broadcast, each in a SQLite file of its own; Puma serves everything.

```
app/controllers/application_controller.rb         the caller from the x-kumi-actor header; the error answers
app/controllers/ping_controller.rb                GET /ping
app/controllers/boards_controller.rb              GET /boards/:id (JSON or the page)
app/controllers/tasks_controller.rb               POST /boards/:id/tasks/:task_id
app/channels/application_cable/connection.rb      who may open the cable
app/models/                                       User, Board, Task (validation, the broadcast, the edit marker)
app/views/boards/show.html.erb                    the page: subscribes to the board's stream, renders the tasks
app/views/tasks/_task.html.erb                    one task: on the page, and in every broadcast
app/assets/stylesheets/application.css            the three columns
config/routes.rb
db/migrate/…_create_board.rb                      the tables, for development and the tests
test/controllers/, test/channels/, test/fixtures/ the tests of the SPEC and their rows
```

Everything else in the folder is what `rails new` and the installers it runs wrote.

## Versions

Ruby 3.3.8 (the operating system's package, **built without YJIT**), Rails 8.1.4.1, Puma 8.1.4, turbo-rails 2.0.23, Solid Cable 4.1.0, Solid Queue 1.7.2, Solid Cache 1.0.10, importmap-rails 2.2.3, Propshaft 1.3.2, the sqlite3 gem 2.10.2 (it brings SQLite 3.54.1), bootsnap 1.26. For the check and the tests: RuboCop with rubocop-rails-omakase, Minitest. Exact versions in `Gemfile.lock`.

## How it was set up

```
rails new rails --name compare --database=sqlite3 \
  --skip-action-mailer --skip-action-mailbox --skip-action-text --skip-active-storage \
  --skip-jbuilder --skip-system-test \
  --skip-kamal --skip-thruster --skip-docker --skip-brakeman --skip-bundler-audit --skip-ci --skip-git --skip-keeps
```

- **Kept, unlike the invoice app: Action Cable, Active Job, the asset pipeline (Propshaft), import maps, Hotwire and the three Solid gems.** They are what pushes an update in a Rails 8 app, and `rails new` sets them up: `config/cable.yml` with Solid Cable for production, `config/queue.yml` and `config.active_job.queue_adapter = :solid_queue`, `config/puma.rb` with the Solid Queue plugin, `config/database.yml` with a database each for the cable, the queue and the cache.
- **Skipped: the frameworks the app does not use** (mail, mailbox, Action Text, Active Storage, Jbuilder, system tests) **and the deployment and CI tooling**.

After generating: `config/master.key` and `config/credentials.yml.enc` were deleted (a key does not belong in a public repository; see `SECRET_KEY_BASE` below), the files above were written, and these generated files were edited:

- `Gemfile`, `config/importmap.rb`, `app/javascript/application.js`: Stimulus removed, with its example controller. The app has no behaviour of its own in the browser, and the page should not be charged for a script it does not use.
- `config/database.yml`: the three lines that say where the cable, queue and cache databases are (`storage/production_cable.sqlite3` and so on). `rails new` leaves them as comments to be filled in.
- `app/controllers/application_controller.rb`: `allow_browser versions: :modern` removed and `skip_forgery_protection` added, as in the invoice app.
- `app/views/layouts/application.html.erb`: the plain page shell the other implementations use, with the stylesheet and `javascript_importmap_tags`.
- `test/test_helper.rb`: one helper method added.

## How updates are pushed, and why this way

The Rails guides and the [Turbo handbook](https://turbo.hotwired.dev/handbook/streams) describe one way to bring a change to an open page, and this is it: [Turbo Streams broadcast from a model](https://rubydoc.info/github/hotwired/turbo-rails/Turbo/Broadcastable) over Action Cable.

- **The page subscribes**: `<%= turbo_stream_from @board %>` in `app/views/boards/show.html.erb`. It renders a `<turbo-cable-stream-source>` element carrying the signed name of the board's stream; Turbo's script opens the WebSocket to `/cable` and subscribes to `Turbo::StreamsChannel` with that name.
- **The model broadcasts**: `broadcasts_to :board` in `app/models/task.rb`. After an update is committed, Turbo enqueues a job (`broadcast_replace_later_to`) that renders `tasks/_task.html.erb` for the task and broadcasts `<turbo-stream action="replace" target="task_7">` with that HTML to the board's stream. Turbo's script replaces the element with that id. Turbo's documentation asks for the `later` forms ("you should use the later versions for all but remove"), so that rendering does not hold up the request.
- **One element per task, the status as its class.** The page is one list of tasks in order of id; the stylesheet puts each status into its column (a CSS grid with dense flow). So replacing a task is all it takes, whether its title or its status changed: a task whose status changes moves to the other column because its class does. With a `<ul>` per column a status change would need a `remove` and an insert at the right place, which Turbo Streams cannot express in one action.
- **Solid Cable** carries the broadcast from the job's process to Puma, through its own SQLite database: the adapter `rails new` configures for production, and it needs no other service. It looks for new messages every 0.1 seconds (the generated `polling_interval`).
- **Solid Queue, inside Puma** (`SOLID_QUEUE_IN_PUMA=1`, which the generated `config/puma.rb` reads): the supervisor forks a dispatcher, a worker with three threads and a scheduler. A worker looks for new jobs once a second (the generated `polling_interval: 1` in `config/queue.yml`).
- **So a change reaches the pages about half a second after it was made, on average**: up to a second until a worker picks the job up, then up to a tenth of a second until Puma's cable server sees the message. Both are defaults of the generated app and both are kept, as the SPEC asks for every polling interval. Nothing here is slow because of the load.
- **Who may open the cable**: `ApplicationCable::Connection` reads the same `x-kumi-actor` header as every request and calls `reject_unauthorized_connection` without one. Action Cable also checks the `Origin` of the WebSocket request against the host, as it does by default in production.
- **No limit is raised.** Puma's thread pool (3) serves requests; an open WebSocket is taken over by Action Cable's own event loop and holds no thread.

## Choices, one line each

- **Active Record models** for the three tables, with a scope that joins the assignee's name, as the SPEC asks (two queries for the board).
- **`render json:` with plain hashes** in the order of the SPEC, and **`respond_to`** for JSON or the page.
- **Validation in the model** (`validates`, `normalizes` for the trimmed title). One more rule checks that the JSON values were text, because Active Record would cast the number `5` to the title `"5"`.
- **The edit marker is in `app/models/task.rb`**, on the longest title.
- **The write** is `Board.transaction` with `Board.find`, `board.tasks.find`, `task.update!` and `board.increment!(:version)`: four statements where the others use three. On SQLite, Rails begins such a transaction with `BEGIN IMMEDIATE`, and the board is read inside it, so the version it answers with is the one it wrote.
- **The route** is `post "tasks/:id"` inside `resources :boards`: the SPEC's verb for a change is `POST`, where Rails' own resources would use `PATCH`.
- **`params.expect`** for the body; `wrap_parameters` puts the two fields under `task`, and a body with neither is a missing parameter, answered `422`.
- **Three more SQLite files**, as generated: `storage/production_cable.sqlite3`, `…_queue.sqlite3`, `…_cache.sqlite3`. The cache is configured and never used.
- **Puma, jemalloc, logging, `force_ssl` with `assume_ssl`, the SQLite settings of Active Record**: all as generated, and as described in [the invoice app's README](../../invoices/rails/README.md).
- **`SECRET_KEY_BASE` is a fixed placeholder** in `run.sh`. Here it is used: it signs the stream name on the page. A deployment would pass its real key the same way.

## What a specialist might do differently, and why it was not done

- **A Ruby with YJIT**, as in the invoice app: the largest single difference for everything Ruby computes.
- **Redis as the cable adapter**, which pushes a broadcast on without polling. It is what most large Rails sites run, and it is another service, which the SPEC rules out for every implementation.
- **A shorter polling interval for the queue** (`polling_interval: 0.1` for the worker is common advice), or **broadcasting in the request** (`broadcast_replace_to` instead of the `later` form). Either takes most of the half second away. The first changes a generated default, the second goes against Turbo's own advice; the SPEC keeps defaults, and says so next to the number.
- **`broadcasts_refreshes` with morphing** (Turbo 8): the page is told to load itself again and Turbo merges the new HTML in. It is the newer, simpler pattern, and it makes every open page send a request for each change; the SPEC wants the pushed update itself to carry the change.
- **A separate process for jobs** (`bin/jobs`) instead of the Puma plugin, on a larger deployment.
- **Skipping Solid Cache**, which the app never uses. `rails new` installs it, so it is there.

## The scripts the harness calls

| Script | Command |
|---|---|
| `build.sh` | `bundle install` into `vendor/bundle`, `bootsnap precompile`, `bin/rails assets:precompile`: the build steps of the generated Dockerfile |
| `run.sh` | `RAILS_ENV=production SOLID_QUEUE_IN_PUMA=1 bin/rails server --binding 127.0.0.1 --port $PORT` with `DATABASE_URL=sqlite3:$DB` |
| `run-all-cores.sh` | the same with `WEB_CONCURRENCY=auto`: one Puma worker per processor |
| `seed.sh` | makes the app's database from `../schema.sql` and the shared seed, and loads the schemas of the cable, queue and cache databases |
| `test.sh` | `bin/rails test` |
| `check.sh` | `bin/rubocop` |
| `deploy-files.sh` | lists what a server needs besides the app: the Ruby installation, jemalloc, the production gems |

**All cores.** With several Puma workers each has its own Action Cable server and its own share of the open pages. A broadcast reaches all of them because every worker's Solid Cable listener polls the same database: this is what the adapter is for, and Rails' documentation of it is the reason this start exists.

## The databases

The measured server runs on the database the harness would create from `../schema.sql` and the shared seed; `seed.sh` creates it the same way (the harness checks that), because the same script must also create what Rails needs besides: the databases of Solid Cable, Solid Queue and Solid Cache, loaded from `db/cable_schema.rb`, `db/queue_schema.rb` and `db/cache_schema.rb` as `bin/rails db:prepare` does on a first deploy. Those three hold messages and jobs in transit and nothing of the app's, so they are made once per run of the harness, under `storage/`, and every server start of that run uses them; the app's own database is a fresh copy for every measurement, as for every implementation. The migration describes the app's tables in Rails' terms for development and the tests (`db/schema.rb` is what `bin/rails db:migrate` wrote from it).

## Tests

`bin/rails test`: Minitest with fixtures, the Rails default. 15 tests, which cover the twelve of the SPEC: integration tests for the endpoints (`ActionDispatch::IntegrationTest`), and for the push Rails' own tools. Tests 10 to 12 run the request inside `perform_enqueued_jobs` and look at what was broadcast with Turbo's test helpers (`capture_turbo_stream_broadcasts`, `assert_no_turbo_stream_broadcasts`), on Action Cable's test adapter: test 10 finds one `replace` of `task_2` with the new title in its HTML, test 11 finds nothing on the other board's stream, and test 12 makes the update of the version fail with a trigger and finds the task and the version unchanged and nothing broadcast. `test/channels/application_cable/connection_test.rb` checks that the cable opens for a signed-in caller and is refused without one (`ActionCable::Connection::TestCase`).
