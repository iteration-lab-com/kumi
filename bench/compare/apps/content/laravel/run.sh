#!/bin/sh
# FrankenPHP's `php-server` over public/, the command of Laravel's deployment guide: classic
# mode, where every request starts the framework anew, as under PHP-FPM. It starts two PHP
# threads per processor. APP_ENV, APP_DEBUG and the rest come from the configuration the build
# cached; DB is read when the app starts (app/Providers/AppServiceProvider.php).
set -eu
cd "$(dirname "$0")"
# The sessions (Laravel's `database` session driver) get an empty database of their own next to
# the site's, made by the build: the harness wants no other table in the site's database.
sessions="${DB}.sessions.sqlite3"
rm -f "$sessions" "$sessions-wal" "$sessions-shm"
cp storage/empty_sessions.sqlite3 "$sessions"
exec "${FRANKENPHP:-${KUMI_BENCH_TOOLS:-$HOME/.cache/kumi-bench-tools}/frankenphp-1.14.1/frankenphp}" php-server --root public/ --listen "127.0.0.1:${PORT}"
