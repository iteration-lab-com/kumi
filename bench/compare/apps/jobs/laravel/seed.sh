#!/bin/sh
# The database: the app's tables and rows as every implementation has them (../schema.sql and
# the shared seed), then Laravel's migrations, which add the tables of the queue (`jobs`,
# `job_batches`, `failed_jobs`) and of the cache (`cache`, `cache_locks`) as a new Laravel app
# has them, and record themselves in `migrations`. Needs the build (./build.sh) to have run.
set -eu
cd "$(dirname "$0")"
python3 - "$DB" ../schema.sql "$SEED" <<'PY'
import sqlite3, sys
con = sqlite3.connect(sys.argv[1])
for path in sys.argv[2:]:
    con.executescript(open(path).read())
con.close()
PY
exec bin/php artisan migrate --force --no-interaction
