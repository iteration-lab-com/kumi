# The live board in Laravel

The board of [../SPEC.md](../SPEC.md) as a Laravel team would ship it on FrankenPHP: Eloquent models, a controller for the board and one for a change, a form request with the rules of a change, a Blade page, and Laravel's event broadcasting for the push, with the Mercure driver on FrankenPHP's built-in hub and Laravel Echo in the page.

```
routes/api.php                               the three routes
routes/channels.php                          the channels (the board's is public: nothing to authorize)
bootstrap/app.php                            routing, broadcasting, the error answers
app/Http/Controllers/BoardController.php     GET /boards/{id} (JSON or the page)
app/Http/Controllers/TaskController.php      POST /boards/{id}/tasks/{task}
app/Http/Requests/UpdateTaskRequest.php      the rules of a change (and the edit marker)
app/Events/TaskChanged.php                   the broadcast event
app/Http/Middleware/Actor.php                the caller from the x-kumi-actor header
app/Models/                                  Board, Task, User
resources/views/boards/show.blade.php        the page
resources/js/app.js                          the page's script: Laravel Echo and fifteen lines
Caddyfile, Caddyfile.octane                  the web server with its Mercure hub, for the two starts
database/seeders/DatabaseSeeder.php, tests/  the rows the tests start from; the twelve tests of the SPEC
bin/, *.sh, bench.json                       for the benchmark: the runtime and the scripts the harness calls
```

The runtime (one pinned FrankenPHP binary with PHP 8.6 inside, Composer, `php.ini-production`, each downloaded by `bin/get-runtime.sh` and checked against its SHA-256), PHP's settings, logging and the SQLite settings are those of the invoice app's implementation: [../../invoices/laravel/README.md](../../invoices/laravel/README.md) gives the reason for each. This file has what is different here. Node with npm is needed for the build (Vite).

## Versions

Laravel 13.45, symfony/mercure 0.8 and web-token/jwt-library 4.1 (what the broadcasting guide installs for the Mercure driver), Laravel Octane 2.26, PHP 8.6.0, FrankenPHP 1.14.1 with its built-in Mercure hub, Laravel Echo 2.6, Vite 8.4, PHPUnit 12.5, Pint 1.32. Exact versions in `composer.lock` and `package-lock.json`.

## How a change reaches the open pages

The page of the documentation this follows is Laravel's broadcasting guide, <https://laravel.com/docs/13.x/broadcasting>: "Mercure", "FrankenPHP's Built-In Hub" and "Synchronous Broadcasting" for the server, "Client Side Installation: Mercure" for the page.

- **Laravel's guide for pushing from the server to an open page is "Broadcasting"**, and it names four drivers: Reverb, Pusher Channels, Ably and Mercure. Pusher and Ably are services. Reverb is Laravel's own WebSocket server: a process of its own on a port of its own (`php artisan reverb:start`), which the guide puts behind a reverse proxy, and for more than about a thousand connections it needs a PHP extension (`ext-uv`) that this PHP does not have. The SPEC allows no separate push server and asks for the documented alternative without one. That is **Mercure with FrankenPHP's built-in hub**: the guide says that an app served by FrankenPHP publishes "directly to the hub, without any HTTP request, and browsers subscribe to `/.well-known/mercure` on your application's domain".
- **The transport is server-sent events**, on the app's own port, held by the hub, which is Go code inside the web server. An open page costs a connection in the hub and no PHP thread.
- **The event** is `App\Events\TaskChanged` with `ShouldBroadcast`, on the public channel `board.<id>`, carrying the task's id, status, title and the board's version (`broadcastWith`), under the name `task.changed`. `TaskController` dispatches it after the transaction has committed. With the Mercure driver a broadcast is sent at once, in the request (the guide: "the Mercure driver broadcasts events immediately instead of queueing them, so it doesn't require a queue worker"); the hub then writes to the open streams by itself, so the answer does not wait for the pages.
- **The page** loads one script, built by Vite: Laravel Echo with `broadcaster: 'mercure'`, which listens on `board.<id>` for `task.changed`. **How the page applies an update, in two sentences:** the event's JSON names the task, its status and its title; the script finds the task's list item by its id (`task-<id>`), sets its title, and moves it into the list of its status, in order of id. Nothing is asked of the server again.
- **What is pushed** is that JSON in Mercure's envelope, one event of the stream with its id: `{"channels":["board.1"],"event":"task.changed","payload":{"id":1,"status":"todo","title":"…","version":7}}`.
- **`bench.json` `live`**: `sse`, `GET /.well-known/mercure?match=<topic>`, where the topic of a channel is `https://laravel.alt/echo/channel/board.<id>`: the address Echo's Mercure connector opens.

## Who may open the push connection

This is the one place where the benchmark's rules and Laravel's way do not meet, and what was done about it:

- In a Laravel app with sessions the board would be a **private channel**. Echo first posts to `/broadcasting/auth`; Laravel checks the session and answers with a cookie that holds a signed token; the browser sends the cookie when it opens the event stream; the hub checks the token.
- The benchmark has no sessions: the caller is the `x-kumi-actor` header on every request, the push connection's included, and the harness opens ten thousand push connections with nothing but that header. It cannot post to `/broadcasting/auth` for each of them first.
- So the board's channel is a **public channel**, the hub lets a subscriber in without a token (`anonymous`), and **the header is checked where the push connection is opened: three lines of the Caddyfile refuse a request to the hub without `x-kumi-actor` with 401.** That is the same point every other implementation checks it at, and the same check (the header is there). What the measures leave out against the private channel is the hub verifying one HS256 signature when a connection opens.
- The page's script is unchanged by this: Echo always posts to `/broadcasting/auth` before it listens, here too (the route is in the stateless `api` group with the `Actor` middleware, registered with `withBroadcasting`), gets its token cookie, and the hub accepts it (its `issuer`, key and `resource_identifier` in the Caddyfile are the ones Laravel signs with).

**Not opened in a browser.** The harness reads the bytes of the push connection. By hand, with `curl`: `/broadcasting/auth` answers with the token cookie; the hub answers 200 to a stream opened with the header and that cookie, and to one with the header alone; 401 without the header. The script itself was built and read, not run in a browser, in this environment.

## How it is served

- **`run.sh`: FrankenPHP in classic mode with the hub**, `frankenphp run` with the `Caddyfile` of this folder: the Caddyfile of FrankenPHP's Laravel guide (root, compression except for the hub, `php_server`), the `mercure` block of its Mercure guide, and the header rule. (`frankenphp php-server --mercure`, the one-line form, cannot be given `anonymous` or the rule.) Classic mode starts two PHP threads per processor; the hub is one for all of them.
- **`run-all-cores.sh`: Laravel Octane in worker mode**, with the hub in the same process. The broadcasting guide: "When using Laravel Octane, the built-in hub is configured automatically"; every worker publishes to that one hub, which is the documented way to reach every watcher from every worker without another service. `Caddyfile.octane` is Octane's own Caddyfile with the hub's block written out, for the same two reasons.
- **The hub's history.** By default the hub writes every update to a file (a Bolt database under Caddy's data folder), so that a page that reconnects can ask for what it missed. That default is kept: a change is written there in the request, before its answer. The scripts point Caddy's data folder next to the run's database (`$DB.caddy`, `own_databases` in `bench.json`) and empty it at every start; by default it would be in the user's home.
- **Connection limits** are the defaults of FrankenPHP and the hub; nothing was raised. Checked without measuring: 10,000 push connections open, and one change reaches all of them.

## Choices, one line each

- **The routes are stateless** (`routes/api.php` without the `/api` prefix), as in the invoice app: the caller is a header, there is no session.
- **Two queries for the board** (the board; its tasks joined with their assignee, ordered by id), the same for the page and the JSON; the page groups them into the three columns.
- **A change is four statements in one transaction**: find the task by id and board, update it, `increment('version')`, read the version back. Eloquent has no `UPDATE … RETURNING`.
- **The rules of a change** are a form request: `required_without` makes one of the two fields enough, and a field that is given is checked whatever the other is. A blank title arrives as `null` (the global `TrimStrings` and `ConvertEmptyStringsToNull` middleware) and is refused as "not a string".
- **JSON without `\/` and `é`.** Laravel's `response()->json()` escapes `/` and every character beyond ASCII by default. The SPEC gives its bytes without those escapes, so the two JSON answers pass `JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE` (`Controller::json`).
- **The key of the hub's tokens** (`MERCURE_JWT_SECRET`) is made by the build, at random, like the app key.

## What a specialist might do differently, and why it was not done

- **Reverb**, with `ext-uv` and a reverse proxy in front: Laravel's first-party WebSocket server and the first choice of most new Laravel apps. See above for why it is not what this suite's rules pick.
- **`transport local`** for the hub (no history file, no write per update), or a history with a size limit. The default is kept.
- **A private channel.** See "Who may open the push connection".
- **`ShouldBroadcastNow`**, or `MERCURE_ASYNC=true` to broadcast from a queue worker. The Mercure driver already broadcasts in the request by default.
- **Sending rendered HTML** instead of JSON. Laravel's guide and Echo are built around events with data that the page's script applies.

## The scripts the harness calls

| Script | Command |
|---|---|
| `bin/get-runtime.sh` (prepare) | downloads FrankenPHP, Composer and `php.ini-production`; then `composer install --download-only` and `npm ci` fill the download caches |
| `build.sh` | `composer install --optimize-autoloader`, `.env` from `.env.example` with a random app key and hub key, `php.ini`, `npm ci` and `npm run build`, `php artisan optimize` |
| `run.sh` | `frankenphp run --config Caddyfile` |
| `run-all-cores.sh` | `php artisan octane:frankenphp --host=127.0.0.1 --port=$PORT --caddyfile=Caddyfile.octane` |
| `test.sh` | `vendor/bin/phpunit` |
| `check.sh` | `vendor/bin/pint --test` |
| `deploy-files.sh` | lists what a server needs besides the app's own files |

## Tests

`vendor/bin/phpunit`: feature tests on an in-memory SQLite database, each in a transaction that is rolled back (`RefreshDatabase`, seeded once by `DatabaseSeeder`). All twelve tests of the SPEC are there. **Tests 10, 11 and 12 observe a push with Laravel's event fake** (`Event::fake([TaskChanged::class])`): that a change dispatched exactly one broadcast event, that it names the channel of the changed board and no other, and that it carries the new title; or that nothing was dispatched. That is Laravel's tool for testing broadcasts. It does not open a stream and read the update: nothing is sent to a hub in a test, and the harness checks the wire from outside.
