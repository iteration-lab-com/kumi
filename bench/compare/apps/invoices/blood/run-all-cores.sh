#!/bin/sh
# All-cores start: one SO_REUSEPORT reactor shard per available hardware thread, sharing one sql.sqlite WAL pool.
set -eu
cd "$(dirname "$0")"
export SHARDS="$(nproc)"
exec .blood-build/compare-blood
