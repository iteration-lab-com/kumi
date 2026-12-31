#!/bin/sh
# Puma through `bin/rails server` in the production environment, as the Dockerfile that
# `rails new` generates starts it: one process, three threads, jemalloc preloaded when the
# machine has it. SOLID_QUEUE_IN_PUMA makes Puma run the Solid Queue supervisor, which forks
# the dispatcher, the worker and the scheduler: Solid Queue's documented single-server setup
# and what Rails' generated deployment sets. DATABASE_URL is how a Rails app is told where its
# database is; SMTP_HOST and SMTP_PORT are read in config/environments/production.rb.
# SECRET_KEY_BASE: Rails does not start in production without one. This app signs nothing
# (no sessions, no cookies), so a fixed placeholder stands in for a deployment's real key.
set -eu
cd "$(dirname "$0")"
jemalloc="/usr/lib/$(uname -m)-linux-gnu/libjemalloc.so.2"
if [ -e "$jemalloc" ]; then export LD_PRELOAD="$jemalloc"; fi
export RAILS_ENV=production \
  BUNDLE_WITHOUT=development:test \
  SOLID_QUEUE_IN_PUMA=true \
  SECRET_KEY_BASE="${SECRET_KEY_BASE:-not-a-secret-this-app-signs-nothing}" \
  DATABASE_URL="sqlite3:${DB}"
exec bin/rails server --binding 127.0.0.1 --port "${PORT}"
