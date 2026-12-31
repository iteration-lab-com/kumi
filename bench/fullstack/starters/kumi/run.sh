#!/bin/sh
# The built server on 127.0.0.1:$PORT with the database file $DB. It creates a new database itself
# from schema.sql, schema/*.sql and, when there is one, seed.sql; on an existing one it applies the
# files in migrations/ the database has not seen. KUMI_SECRET signs the session cookies; a fixed
# placeholder stands in for a deployment's real one.
set -eu
cd "$(dirname "$0")"
if [ -f seed.sql ]; then export KUMI_SEED="$PWD/seed.sql"; fi
export KUMI_ADDR="127.0.0.1:${PORT}" KUMI_DB="${DB}" KUMI_SECRET="${KUMI_SECRET:-a-placeholder-for-a-benchmark-on-loopback}"
exec .kumi/release/pulseboard
