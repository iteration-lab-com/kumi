#!/bin/sh
# One web process per hardware thread with Node's cluster module; one of them runs the queue's worker.
set -eu
cd "$(dirname "$0")"
export NODE_ENV=production HOSTNAME=127.0.0.1 NEXT_TELEMETRY_DISABLED=1
exec node cluster.mjs
