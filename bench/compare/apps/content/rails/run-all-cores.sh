#!/bin/sh
# The same as run.sh with one Puma worker per processor: WEB_CONCURRENCY=auto, as the
# generated config/puma.rb describes. Each worker has three threads.
set -eu
cd "$(dirname "$0")"
. ./start.sh
export WEB_CONCURRENCY=auto
exec bin/rails server --binding 127.0.0.1 --port "${PORT}"
