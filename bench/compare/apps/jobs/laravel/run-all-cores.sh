#!/bin/sh
# The same as run.sh with what Laravel's documentation gives for more load: the web server is
# Laravel Octane on FrankenPHP in worker mode with its defaults (see ../../invoices/laravel),
# and the queue workers are those of the Supervisor configuration in the queue guide, as it is
# written there: eight processes (`numprocs=8`) of `queue:work --sleep=3 --tries=3
# --max-time=3600`. Supervisor itself is not here: the workers are started once and nothing
# restarts one that ends.
set -eu
cd "$(dirname "$0")"
export PATH="$PWD/bin:$PATH" PHP_BINARY="$PWD/bin/php"
bin/php artisan schedule:run > /dev/null 2>&1 &
bin/php artisan schedule:work > /dev/null 2>&1 &
for worker in 1 2 3 4 5 6 7 8; do
  bin/php artisan queue:work --sleep=3 --tries=3 --max-time=3600 &
done
exec bin/php artisan octane:frankenphp --host=127.0.0.1 --port="${PORT}" --admin-port="$((PORT + 2000))"
