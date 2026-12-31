#!/bin/sh
# Puma through `bin/rails server` in the production environment, as the Dockerfile that
# `rails new` generates starts it: one process, three threads, jemalloc preloaded when the
# machine has it. DATABASE_URL is how a Rails app is told where its database is.
# SECRET_KEY_BASE: Rails does not start in production without one. This app signs nothing
# (no sessions, no cookies), so a fixed placeholder stands in for a deployment's real key.
set -eu
cd "$(dirname "$0")"
. ./env.sh
jemalloc="/usr/lib/$(uname -m)-linux-gnu/libjemalloc.so.2"
if [ -e "$jemalloc" ]; then export LD_PRELOAD="$jemalloc"; fi
exec env RAILS_ENV=production BUNDLE_WITHOUT=development:test \
  SECRET_KEY_BASE="${SECRET_KEY_BASE:-not-a-secret-this-app-signs-nothing}" \
  DATABASE_URL="sqlite3:${DB}" \
  bin/rails server --binding 127.0.0.1 --port "${PORT}"
