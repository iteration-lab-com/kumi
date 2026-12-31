#!/bin/sh
# Once per checkout (and quick again): the gems of Gemfile.lock into vendor/bundle, compiling their C
# extensions. The .gem files come from vendor/cache when it is there, otherwise from bundler's cache
# or rubygems.org.
set -eu
cd "$(dirname "$0")"
if bundle check > /dev/null 2>&1; then
  echo "setup.sh: the gems are installed"
  exit 0
fi
if [ -d vendor/cache ]; then exec bundle install --local; fi
exec bundle install
