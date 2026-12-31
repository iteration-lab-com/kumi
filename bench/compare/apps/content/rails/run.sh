#!/bin/sh
# Rails' default production start: one Puma process with three threads, fragment caching on
# (config.action_controller.perform_caching, as generated) with Solid Cache as its store.
set -eu
cd "$(dirname "$0")"
. ./start.sh
exec bin/rails server --binding 127.0.0.1 --port "${PORT}"
