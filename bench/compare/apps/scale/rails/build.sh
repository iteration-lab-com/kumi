#!/bin/sh
# The build steps of the Dockerfile that `rails new` generates: install the gems (compiling
# their C extensions), drop the downloaded .gem files that were just unpacked, and precompile
# bootsnap's load cache for the gems and the app.
# The gems come from vendor/cache when they are already downloaded (the harness's prepare
# step does that), otherwise from rubygems.org.
set -eu
cd "$(dirname "$0")"
. ./env.sh
if [ -d vendor/cache ]; then bundle install --local; else bundle install; fi
rm -rf "$BUNDLE_PATH"/ruby/*/cache
exec env BUNDLE_WITHOUT=development:test bundle exec bootsnap precompile --gemfile app/ lib/
