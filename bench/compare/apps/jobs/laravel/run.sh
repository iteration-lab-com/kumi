#!/bin/sh
# Everything on one server: one queue worker (`php artisan queue:work` with its defaults: it
# looks for a job every 3 s when the queue is empty, and tries a job once), the scheduler, and
# the web server in the foreground: FrankenPHP's `php-server` over public/, the command of
# Laravel's deployment guide (classic mode: every request starts the framework, as under
# PHP-FPM). Killing the process tree stops all of them.
#
# The scheduler: Laravel's is started by cron once a minute (`schedule:run`, which then stays
# for that minute to run the tasks that are due more often); `schedule:work` does the same in
# the foreground where there is no cron. Both begin at the next full minute. The first
# `schedule:run` below covers what is left of the minute the server was started in.
set -eu
cd "$(dirname "$0")"
export PHP_BINARY="$PWD/bin/php"
bin/php artisan schedule:run > /dev/null 2>&1 &
bin/php artisan schedule:work > /dev/null 2>&1 &
bin/php artisan queue:work &
exec "${FRANKENPHP:-${KUMI_BENCH_TOOLS:-$HOME/.cache/kumi-bench-tools}/frankenphp-1.14.1/frankenphp}" php-server --root public/ --listen "127.0.0.1:${PORT}"
