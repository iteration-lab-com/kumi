#!/bin/sh
# What a developer runs once after a checkout, before the first check: install the gems.
# Where they are already installed (SCALE_GEMS, or vendor/bundle) this only verifies them.
set -eu
cd "$(dirname "$0")"
. ./env.sh
if [ -d vendor/cache ]; then exec bundle install --local; else exec bundle install; fi
