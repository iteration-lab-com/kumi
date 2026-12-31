#!/bin/sh
# One worker per hardware thread with Node's cluster module, each the standalone server.
set -eu
cd "$(dirname "$0")"
export NODE_ENV=production HOSTNAME=127.0.0.1 NEXT_TELEMETRY_DISABLED=1
exec node cluster.mjs
