#!/bin/sh
# Bring the database file $DB up to date (migrations, then the idempotent db/seeds.rb), then Puma in
# the production environment on 127.0.0.1:$PORT: one process, jemalloc preloaded when the machine has
# it. SECRET_KEY_BASE signs the cookies; a fixed placeholder stands in for a deployment's real key.
set -eu
cd "$(dirname "$0")"
jemalloc="/usr/lib/$(uname -m)-linux-gnu/libjemalloc.so.2"
if [ -e "$jemalloc" ]; then export LD_PRELOAD="$jemalloc"; fi
export RAILS_ENV=production \
  BUNDLE_WITHOUT=development:test \
  RAILS_MAX_THREADS="${RAILS_MAX_THREADS:-8}" \
  SECRET_KEY_BASE="${SECRET_KEY_BASE:-a-placeholder-for-a-benchmark-on-loopback}" \
  DATABASE_URL="sqlite3:$(realpath -m "$DB")" \
  PIDFILE="$(realpath -m "$DB").pid"
bin/rails db:migrate db:seed
exec bin/rails server --binding 127.0.0.1 --port "${PORT}"
