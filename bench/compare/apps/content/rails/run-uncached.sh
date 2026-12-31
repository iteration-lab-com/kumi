#!/bin/sh
# The same as run-all-cores.sh with fragment caching switched off: every card and every article
# is rendered on every request. PERFORM_CACHING=false is read in config/environments/production.rb.
set -eu
cd "$(dirname "$0")"
. ./start.sh
export WEB_CONCURRENCY=auto PERFORM_CACHING=false
exec bin/rails server --binding 127.0.0.1 --port "${PORT}"
