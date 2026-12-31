#!/bin/sh
# Create the database at $DB from the SQL file $SEED, using port $PORT for a moment.
# An Kumi server creates its own database on first start (it records which schema.sql the
# file was made from) and loads KUMI_SEED into it in the same transaction, so the seed file
# must not open a transaction of its own.
#
# This app has a job on a schedule, and a server that has run once remembers when the job is
# next due. A measured start must be a first start for the schedule too, like the other
# implementations' (whose queues are empty tables until their server runs). So the server is
# started just after a 5-second mark and stopped well before the next one, which keeps the
# sweep from running here, and what it noted about the schedule is removed again. If the
# machine was so slow that the sweep ran all the same, the database is made again.
set -eu
cd "$(dirname "$0")"
grep -v -x -e 'BEGIN;' -e 'COMMIT;' "$SEED" > "$DB.seed.sql"
pid=
trap 'kill "$pid" 2>/dev/null || true; rm -f "$DB.seed.sql"' EXIT

seed_once() {
  rm -f "$DB" "$DB-wal" "$DB-shm"
  python3 -c 'import time; time.sleep((0.3 - time.time() % 5) % 5)'
  KUMI_DEV=1 KUMI_ADDR="127.0.0.1:${PORT}" KUMI_DB="$DB" KUMI_SEED="$DB.seed.sql" .kumi/release/compare > /dev/null &
  pid=$!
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
  python3 - "$DB" <<'PY'
import sqlite3, sys
con = sqlite3.connect(sys.argv[1])
if con.execute("SELECT COUNT(*) FROM sweeps").fetchone()[0] or con.execute("SELECT COUNT(*) FROM kumi_jobs").fetchone()[0]:
    sys.exit(1)  # the sweep ran while the database was being seeded
con.execute("DELETE FROM kumi_schedules")
con.commit()
PY
}

for attempt in 1 2 3; do
  if seed_once; then exit 0; fi
done
echo "seed.sh: the sweep ran while the database was being seeded, three times" >&2
exit 1
