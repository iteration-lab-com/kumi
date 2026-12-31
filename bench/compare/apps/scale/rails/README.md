# The scale app in Rails

`gen.py` writes the Rails implementation of [the scale app](../SPEC.md) for any number of endpoints; this folder is its output for six endpoints in two domains (`python3 gen.py . 6 3`), checked in so that it can be read.

```
python3 gen.py <out dir> [endpoints=300] [per_domain=25]
```

Rails 8.1 on Ruby 3.3, Active Record on SQLite, Minitest, RuboCop with the omakase rules. The skeleton (`bin/`, `config/` except the routes, `public/`, `Gemfile`, `Gemfile.lock`) is the invoice app's, which is `rails new --minimal` with the settings its README lists.

## Layout

```
app/
  models/                         a model per table (Invoice, Contract, ...), LedgerEntry
  controllers/
    application_controller.rb     the signed-in caller, errors as JSON
    ping_controller.rb
    g00/s000_controller.rb        an endpoint: G00::S000Controller#create
    g01/ ...
config/
  routes.rb                       `draw :g00`, `draw :g01`, ...
  routes/g00.rb                   a domain's routes: `namespace :g00 do post "s000/:id", to: "s000#create", as: :s000 ... end`
test/
  fixtures/*.yml                  two rows per table: the caller's and another user's
  controllers/g00/s000_controller_test.rb    the three tests of an endpoint
```

**Why this.** A namespace per domain with its controllers in a folder of the same name is how Rails groups an app's areas; one controller per endpoint with the standard action `create` is the "new controller instead of a custom action" convention; `draw` with a file per domain under `config/routes/` is what the routing guide gives for very large route files; and Rails' generators write one test file per controller. The models are shared between the endpoints, as they would be: each endpoint's controller holds its limits and its transaction, about 25 lines.

## What runs after an edit

- `./check.sh`: `bin/rubocop`, the whole project; unchanged files are answered from RuboCop's result cache, which is on by default. `./check-one.sh <domain> <endpoint>`: `bin/rubocop app/controllers/<domain>/<endpoint>_controller.rb`.
- `./test.sh`: `bin/rails test`: boots the app, runs every test in a transaction that is rolled back. From 50 tests on it forks one worker per processor (`parallelize(workers: :number_of_processors)` in `test_helper.rb`, as `rails new` writes it).
- `./test-one.sh <domain> <endpoint>`: `bin/rails test test/controllers/<domain>/<endpoint>_controller_test.rb`: the same boot, three tests.

## Choices, and the alternatives

- **No Spring.** A new Rails app has not included Spring since 7.0. With it, the boot that every `bin/rails test` pays would be paid once; a team may add it. Bootsnap's load cache is on, as generated.
- **`eager_load` is off in the test environment** (the generated `config/environments/test.rb`), so a narrow run loads only the classes it touches.
- **Fixtures inside a rolled-back transaction** instead of a fresh database per test: the way Rails' test tools work, allowed by the SPEC.
- **Validation in the controller.** The limits are the endpoint's, not the table's (ten tables, 300 endpoints with different limits), so they are constants of the endpoint's controller, which raises `ActionController::BadRequest` for the application controller to answer. Form objects per endpoint would be the heavier alternative.
- **The gems are installed once per machine.** `env.sh` sets `BUNDLE_PATH` to `vendor/bundle` in this folder (what the generated Dockerfile does), or to `SCALE_GEMS` when that is set; the harness points every generated size at the gems the sample's build installed. `.bundle/config` therefore has no path of its own.
- **Active Record's SQLite defaults stay**, as in the invoice app.
