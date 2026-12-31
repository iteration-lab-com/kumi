#!/bin/sh
# Default production start: single reactor (`http.serve`, io_uring on Linux).
set -eu
cd "$(dirname "$0")"
export SHARDS=1
exec .blood-build/compare-blood
