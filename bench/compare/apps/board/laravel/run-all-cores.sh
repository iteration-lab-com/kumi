#!/bin/sh
# Laravel Octane on FrankenPHP in worker mode, with FrankenPHP's Mercure hub in the same
# process: the app is started once per worker and stays in memory, and every worker publishes
# to the one hub. Octane's defaults (two workers per processor, a worker restarted after 500
# requests); the Caddyfile is Octane's own with the hub's two blocks written out.
set -eu
cd "$(dirname "$0")"
export PATH="$PWD/bin:$PATH"
export APP_URL="$(sed -n 's/^APP_URL=//p' .env)" MERCURE_JWT_SECRET="$(sed -n 's/^MERCURE_JWT_SECRET=//p' .env)"
# The hub keeps the updates it sent (so that a page that reconnects can ask for what it missed)
# in a file under Caddy's data folder, by default in the user's home. Here that folder is next
# to the database of the run, and empty at every start.
export XDG_DATA_HOME="${DB:?}.caddy"
rm -rf "$XDG_DATA_HOME"
exec bin/php artisan octane:frankenphp --host=127.0.0.1 --port="${PORT}" --admin-port="$((PORT + 2000))" --caddyfile="$PWD/Caddyfile.octane"
