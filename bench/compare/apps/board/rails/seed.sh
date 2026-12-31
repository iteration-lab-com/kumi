#!/bin/sh
# Create the databases a production start needs. The app's own database, at $DB, is made from
# ../schema.sql and the SQL file $SEED, exactly as the harness makes it for the other
# implementations. The databases of Solid Cable, Solid Queue and Solid Cache are where
# `rails new` puts them, under storage/, and are loaded from their schema files as
# `bin/rails db:prepare` would on a first deploy. They hold only messages and jobs in transit,
# so they are made once per run of the harness and shared by its server starts.
set -eu
cd "$(dirname "$0")"
export RAILS_ENV=production BUNDLE_WITHOUT=development:test
bundle exec ruby -rsqlite3 -e '
  db = SQLite3::Database.new(ENV.fetch("DB"))
  db.execute_batch(File.read("../schema.sql"))
  db.execute_batch(File.read(ENV.fetch("SEED")))
'
rm -f storage/production_cable.sqlite3* storage/production_queue.sqlite3* storage/production_cache.sqlite3*
export SECRET_KEY_BASE_DUMMY=1 DISABLE_DATABASE_ENVIRONMENT_CHECK=1 DATABASE_URL="sqlite3:${DB}"
exec bin/rails db:schema:load:cable db:schema:load:queue db:schema:load:cache
