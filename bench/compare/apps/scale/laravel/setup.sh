#!/bin/sh
# What a developer runs once after a checkout, before the first check: install the packages
# exactly as locked, from Composer's download cache, and make the folders Laravel writes to
# (a new Laravel app has them checked in; here they are build output).
set -eu
cd "$(dirname "$0")"
mkdir -p bootstrap/cache storage/app storage/logs storage/framework/cache/data storage/framework/sessions storage/framework/views resources/views
exec bin/composer install --no-interaction --no-progress --prefer-dist
