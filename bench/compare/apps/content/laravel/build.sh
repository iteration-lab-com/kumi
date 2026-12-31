#!/bin/sh
# The production build, as Laravel's deployment guide lists it: install the packages with an
# optimized autoloader, write the environment file, cache configuration, events, routes and
# views (`php artisan optimize`), and the assets with Vite. The packages come from Composer's
# and npm's download caches when the harness's prepare step has filled them.
# The development packages (PHPUnit, Pint) are installed too, because test.sh and check.sh run
# in this folder; deploy-files.sh leaves them out of the size.
set -eu
cd "$(dirname "$0")"
tools="${KUMI_BENCH_TOOLS:-$HOME/.cache/kumi-bench-tools}"
mkdir -p bootstrap/cache storage/app storage/logs storage/framework/cache/data storage/framework/sessions storage/framework/views
bin/composer install --no-interaction --no-progress --prefer-dist --optimize-autoloader
cp .env.example .env
bin/php artisan key:generate --force --no-interaction
# PHP's production settings, where a static FrankenPHP binary reads them: the folder it is started in.
cp "$tools/php-ini-8.6.0/php.ini-production" php.ini
# The stylesheet and the (empty) script through Vite, as a new Laravel app builds its assets.
npm ci --no-audit --no-fund
npm run build
# An empty database for the sessions, which run.sh copies next to the site's database at every start.
rm -f storage/empty_sessions.sqlite3
: > storage/empty_sessions.sqlite3
SESSION_DATABASE="$PWD/storage/empty_sessions.sqlite3" bin/php artisan migrate --force --no-interaction --database=sessions --path=database/migrations/sessions
exec bin/php artisan optimize
