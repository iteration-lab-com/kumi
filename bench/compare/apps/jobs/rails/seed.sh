#!/bin/sh
# Create the database at $DB: the app's tables from ../schema.sql and the rows of $SEED, as the
# harness makes them for every implementation, then Solid Queue's tables with Rails' migrations.
set -eu
cd "$(dirname "$0")"
python3 - "$DB" ../schema.sql "$SEED" <<'PY'
import sqlite3, sys
con = sqlite3.connect(sys.argv[1])
for path in sys.argv[2:]:
    con.executescript(open(path).read())
con.close()
PY
# `db:migrate` on a database Rails has never seen loads db/schema.rb, which would drop the
# seeded tables. So the first migration is run by name: it finds the app's tables there and
# leaves them alone, and from then on the database has a history and `db:migrate` adds the rest.
export RAILS_ENV=production BUNDLE_WITHOUT=development:test \
  SECRET_KEY_BASE="${SECRET_KEY_BASE:-not-a-secret-this-app-signs-nothing}" \
  DATABASE_URL="sqlite3:${DB}"
bin/rails db:migrate:up VERSION=20261203000000
exec bin/rails db:migrate
