#!/bin/sh
# FrankenPHP in classic mode (every request starts the framework anew, as under PHP-FPM) with
# its built-in Mercure hub, which holds the open pages' event streams: `frankenphp run` with
# the Caddyfile of this folder. The hub's key and the app's address come from .env.
set -eu
cd "$(dirname "$0")"
export APP_URL="$(sed -n 's/^APP_URL=//p' .env)" MERCURE_JWT_SECRET="$(sed -n 's/^MERCURE_JWT_SECRET=//p' .env)"
# The hub keeps the updates it sent (so that a page that reconnects can ask for what it missed)
# in a file under Caddy's data folder, by default in the user's home. Here that folder is next
# to the database of the run, and empty at every start.
export XDG_DATA_HOME="${DB:?}.caddy"
rm -rf "$XDG_DATA_HOME"
exec "${FRANKENPHP:-${KUMI_BENCH_TOOLS:-$HOME/.cache/kumi-bench-tools}/frankenphp-1.14.1/frankenphp}" run --config Caddyfile
