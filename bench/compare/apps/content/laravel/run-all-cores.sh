#!/bin/sh
# Laravel Octane on FrankenPHP in worker mode: the app is started once per worker and kept in
# memory between requests. Octane's defaults: the number of workers is left to FrankenPHP
# (two per processor), and a worker is restarted after 500 requests. The admin port is derived
# from PORT so that two servers on one machine do not share Caddy's default 2019. Octane looks
# for `frankenphp` on the PATH: bin/ has it.
set -eu
cd "$(dirname "$0")"
export PATH="$PWD/bin:$PATH"
# The sessions (Laravel's `database` session driver) get an empty database of their own next to
# the site's, made by the build: the harness wants no other table in the site's database.
sessions="${DB}.sessions.sqlite3"
rm -f "$sessions" "$sessions-wal" "$sessions-shm"
cp storage/empty_sessions.sqlite3 "$sessions"
exec bin/php artisan octane:frankenphp --host=127.0.0.1 --port="${PORT}" --admin-port="$((PORT + 2000))"
