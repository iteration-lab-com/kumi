#!/bin/sh
# One Node process: the standalone server of `next build`. It reads PORT and HOSTNAME; the app reads DB.
set -eu
cd "$(dirname "$0")"
export NODE_ENV=production HOSTNAME=127.0.0.1 NEXT_TELEMETRY_DISABLED=1
exec node .next/standalone/server.js
