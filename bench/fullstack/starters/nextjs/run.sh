#!/bin/sh
# One Node process: the standalone server of `next build` on 127.0.0.1:$PORT with the database file
# $DB. The server changes into .next/standalone when it starts, so lib/db.ts is told where the
# migrations are.
set -eu
cd "$(dirname "$0")"
export NODE_ENV=production HOSTNAME=127.0.0.1 NEXT_TELEMETRY_DISABLED=1 PORT DB MIGRATIONS="$PWD/migrations"
exec node .next/standalone/server.js
