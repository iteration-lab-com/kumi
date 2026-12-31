#!/bin/sh
# Laravel Octane on FrankenPHP in worker mode: the app is started once per worker and kept in
# memory between requests. Octane's defaults: the number of workers is left to FrankenPHP
# (two per processor), and a worker is restarted after 500 requests. The admin port is derived
# from PORT so that two servers on one machine do not share Caddy's default 2019. Octane looks
# for `frankenphp` on the PATH: bin/ has it.
set -eu
cd "$(dirname "$0")"
export PATH="$PWD/bin:$PATH"
exec bin/php artisan octane:frankenphp --host=127.0.0.1 --port="${PORT}" --admin-port="$((PORT + 2000))"
