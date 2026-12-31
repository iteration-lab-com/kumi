#!/bin/sh
# Create the database at $DB from the SQL file $SEED, using port $PORT for a moment.
# An Kumi server creates its own database on first start (it records which schema.sql the
# file was made from) and loads KUMI_SEED into it in the same transaction, so the seed file
# must not open a transaction of its own.
set -eu
cd "$(dirname "$0")"
grep -v -x -e 'BEGIN;' -e 'COMMIT;' "$SEED" > "$DB.seed.sql"
KUMI_SECRET="not-a-secret-this-site-has-no-sessions" KUMI_ADDR="127.0.0.1:${PORT}" KUMI_DB="$DB" KUMI_SEED="$DB.seed.sql" .kumi/release/content > /dev/null &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; rm -f "$DB.seed.sql"' EXIT
tries=0
until curl -sf -o /dev/null -H 'accept: application/json' "http://127.0.0.1:${PORT}/ping"; do
  tries=$((tries + 1))
  if [ "$tries" -gt 300 ] || ! kill -0 "$pid" 2>/dev/null; then
    echo "seed.sh: the server did not start" >&2
    exit 1
  fi
  sleep 0.1
done
kill "$pid"
wait "$pid" 2>/dev/null || true
