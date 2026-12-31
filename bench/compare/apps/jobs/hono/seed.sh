#!/bin/sh
# Create the database at $DB: the app's tables from ../schema.sql and the rows of $SEED, as the
# harness makes them for every implementation, then the queue's own tables (src/migrate.ts).
set -eu
cd "$(dirname "$0")"
python3 - "$DB" ../schema.sql "$SEED" <<'PY'
import sqlite3, sys
con = sqlite3.connect(sys.argv[1])
for path in sys.argv[2:]:
    con.executescript(open(path).read())
con.close()
PY
exec bun run src/migrate.ts
