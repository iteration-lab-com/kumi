#!/bin/sh
# The production build, as Laravel's deployment guide lists it: install the packages with an
# optimized autoloader, write the environment file, cache configuration, events, routes and
# views (`php artisan optimize`). The packages come from Composer's download cache when the
# harness's prepare step has filled it.
# The development packages (PHPUnit, Pint) are installed too, because test.sh and check.sh run
# in this folder; deploy-files.sh leaves them out of the size.
set -eu
cd "$(dirname "$0")"
tools="${KUMI_BENCH_TOOLS:-$HOME/.cache/kumi-bench-tools}"
mkdir -p bootstrap/cache storage/app storage/logs storage/framework/cache/data storage/framework/sessions storage/framework/views resources/views
bin/composer install --no-interaction --no-progress --prefer-dist --optimize-autoloader
cp .env.example .env
bin/php artisan key:generate --force --no-interaction
# PHP's production settings, where a static FrankenPHP binary reads them: the folder it is started in.
cp "$tools/php-ini-8.6.0/php.ini-production" php.ini
exec bin/php artisan optimize
