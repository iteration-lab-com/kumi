#!/bin/sh
# The build steps of the Dockerfile that `rails new` generates: install the gems (compiling
# their C extensions), drop the downloaded .gem files that were just unpacked, precompile
# bootsnap's load cache for the gems and the app, and precompile the assets (the stylesheet,
# Turbo's script and the import map entry) into public/assets.
# The gems come from vendor/cache when they are already downloaded (the harness's prepare
# step does that), otherwise from rubygems.org.
set -eu
cd "$(dirname "$0")"
if [ -d vendor/cache ]; then bundle install --local; else bundle install; fi
rm -rf vendor/bundle/ruby/*/cache
export BUNDLE_WITHOUT=development:test
bundle exec bootsnap precompile --gemfile app/ lib/
export RAILS_ENV=production SECRET_KEY_BASE_DUMMY=1
exec bin/rails assets:precompile
