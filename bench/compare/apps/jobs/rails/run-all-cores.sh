#!/bin/sh
# The same as run.sh with one Puma worker per processor: WEB_CONCURRENCY=auto, as the
# generated config/puma.rb describes. Each worker has three threads. The Solid Queue
# supervisor still runs once, under Puma's master process, with its one worker process.
set -eu
cd "$(dirname "$0")"
jemalloc="/usr/lib/$(uname -m)-linux-gnu/libjemalloc.so.2"
if [ -e "$jemalloc" ]; then export LD_PRELOAD="$jemalloc"; fi
export RAILS_ENV=production \
  BUNDLE_WITHOUT=development:test \
  SOLID_QUEUE_IN_PUMA=true \
  WEB_CONCURRENCY=auto \
  SECRET_KEY_BASE="${SECRET_KEY_BASE:-not-a-secret-this-app-signs-nothing}" \
  DATABASE_URL="sqlite3:${DB}"
exec bin/rails server --binding 127.0.0.1 --port "${PORT}"
