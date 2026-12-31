#!/bin/sh
# Bring the database at $DB up to date: `bin/rails db:migrate` in the production environment.
# Run before the server starts on a new version. Safe to run again.
set -eu
cd "$(dirname "$0")"
exec env RAILS_ENV=production BUNDLE_WITHOUT=development:test \
  SECRET_KEY_BASE="${SECRET_KEY_BASE:-not-a-secret-this-app-signs-nothing}" \
  DATABASE_URL="sqlite3:${DB}" \
  bin/rails db:migrate
