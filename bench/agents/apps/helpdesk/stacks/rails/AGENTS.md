# Working in this project

The helpdesk app of [SPEC.md](SPEC.md), written with Ruby on Rails: Active Record on SQLite, controllers that render JSON, one ERB page.

## Commands

| Command | What it does |
|---|---|
| `./build.sh` | installs the gems into `vendor/bundle` and precompiles bootsnap's cache |
| `./check.sh` | the fast check of an edit: RuboCop (`bin/rubocop`) |
| `./test.sh` | `bin/rails test` |
| `./run.sh` | Puma in the production environment on `127.0.0.1:$PORT` with the database file `$DB` |
| `./migrate.sh` | `bin/rails db:migrate` on the database at `$DB`, in the production environment |

One test: `bin/rails test test/controllers/tickets_controller_test.rb -n "/part of its name/"`.

## Layout

```
config/routes.rb                             the routes
app/controllers/application_controller.rb    the caller from the x-kumi-actor header, require_role, the error answers
app/controllers/tickets_controller.rb        GET /tickets, GET /tickets/:id (JSON or the page), POST /tickets
app/controllers/replies_controller.rb        POST /tickets/:id/replies
app/models/                                  Organization, User, Ticket, Reply, Tag, TicketTag, CannedResponse, SlaPolicy
app/views/tickets/show.html.erb              the page, in app/views/layouts/application.html.erb
db/migrate/, db/schema.rb                    the migrations, and the schema Rails writes from them
test/controllers/, test/fixtures/            the tests and their rows
```

## Adding an endpoint

1. Add the route in `config/routes.rb` and the action in a controller, a new one for a new resource.
2. Put the rules in the model (`validates`). `ApplicationController` answers `RecordInvalid` and `BadRequest` with `422`, `RecordNotFound` with `404`, `Forbidden` with `403` and `Conflict.new(code, message)` with `409`.
3. Add tests in `test/controllers/` (fixtures in `test/fixtures/`) for the success and each refusal.
4. `./check.sh`, then `./test.sh`.

## Changing the schema

1. `bin/rails generate migration <Name>`, then write it: the change and, where existing rows need values, the statements that carry them over.
2. `bin/rails db:migrate` runs it on the development database and rewrites `db/schema.rb`, which the tests load. Commit both.
3. Never edit a migration that has been applied; add a new one. `./migrate.sh` applies it to a real database.

## Conventions

- The caller is `actor`, a `User` with the role from the header `x-kumi-actor: <user id>:<role>`. Every query for a ticket starts from `Ticket.visible_to(actor)`: a customer sees their own tickets, an agent or admin those of their organization; any other row is `404 not_found`, never `403`.
- Errors are JSON `{"error": code, "message": text}`; an invalid input is `422 invalid`, a state that does not allow the action `409` with its own code.
- Times are Unix milliseconds (`ApplicationRecord.now`). Active Record sets `created_at` and `updated_at` when it saves a record; `update_all` does not.
- An internal reply is never shown to a customer.
- A write of more than one statement is one `Ticket.transaction` block.

## Done means

`./check.sh` and `./test.sh` pass, and what changed has tests.
