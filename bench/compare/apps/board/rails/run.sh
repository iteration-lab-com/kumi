#!/bin/sh
# Puma through `bin/rails server` in the production environment, as the Dockerfile that
# `rails new` generates starts it: one process, three threads, jemalloc preloaded when the
# machine has it. DATABASE_URL is how a Rails app is told where its (primary) database is.
# SOLID_QUEUE_IN_PUMA runs the job supervisor inside Puma (the generated config/puma.rb reads
# it): the jobs that broadcast changes need no separate process then.
# SECRET_KEY_BASE: Rails does not start in production without one. It signs the names of the
# Turbo streams a page subscribes to; a fixed placeholder stands in for a deployment's real key.
set -eu
cd "$(dirname "$0")"
jemalloc="/usr/lib/$(uname -m)-linux-gnu/libjemalloc.so.2"
if [ -e "$jemalloc" ]; then export LD_PRELOAD="$jemalloc"; fi
export RAILS_ENV=production \
  BUNDLE_WITHOUT=development:test \
  SOLID_QUEUE_IN_PUMA=1 \
  SECRET_KEY_BASE="${SECRET_KEY_BASE:-not-a-secret-only-stream-names-are-signed}" \
  DATABASE_URL="sqlite3:${DB}"
exec bin/rails server --binding 127.0.0.1 --port "${PORT}"
