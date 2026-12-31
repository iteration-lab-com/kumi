#!/bin/sh
# The build steps of the Dockerfile that `rails new` generates: install the gems (compiling
# their C extensions), drop the downloaded .gem files that were just unpacked, precompile
# bootsnap's load cache for the gems and the app, and precompile the assets (the stylesheets
# and the JavaScript of the import map, with a digest in each name) into public/assets.
# The gems come from vendor/cache when they are already downloaded (the harness's prepare
# step does that), otherwise from rubygems.org.
# Last, an empty cache database with Solid Cache's table, which run.sh copies for every start:
# the generated entrypoint creates that database on the first start with `db:prepare`, which
# would also write Rails' bookkeeping tables into the site's database, and the harness wants
# that file to be exactly ../schema.sql.
set -eu
cd "$(dirname "$0")"
if [ -d vendor/cache ]; then bundle install --local; else bundle install; fi
rm -rf vendor/bundle/ruby/*/cache
export BUNDLE_WITHOUT=development:test
bundle exec bootsnap precompile --gemfile app/ lib/
SECRET_KEY_BASE_DUMMY=1 RAILS_ENV=production bin/rails assets:precompile
mkdir -p storage tmp
rm -f storage/empty_cache.sqlite3 tmp/build.sqlite3
SECRET_KEY_BASE_DUMMY=1 RAILS_ENV=production DISABLE_DATABASE_ENVIRONMENT_CHECK=1 \
  DATABASE_URL="sqlite3:tmp/build.sqlite3" CACHE_DATABASE=storage/empty_cache.sqlite3 \
  bin/rails db:schema:load:cache
rm -f tmp/build.sqlite3 storage/empty_cache.sqlite3-wal storage/empty_cache.sqlite3-shm
