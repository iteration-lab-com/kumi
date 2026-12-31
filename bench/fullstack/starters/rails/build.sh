#!/bin/sh
# The build steps of the Dockerfile that `rails new` generates: precompile bootsnap's load cache for
# the gems and the app, and the assets (stylesheets, Turbo, the import map) into public/assets.
set -eu
cd "$(dirname "$0")"
./setup.sh
export BUNDLE_WITHOUT=development:test
bundle exec bootsnap precompile --gemfile app/ lib/
export RAILS_ENV=production SECRET_KEY_BASE_DUMMY=1
exec bin/rails assets:clobber assets:precompile
