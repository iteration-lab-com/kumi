#!/bin/sh
# Bring the database at $DB up to date: applies the files in migrations/ it has not seen.
# Run before the server starts on a new version. Safe to run again.
set -eu
cd "$(dirname "$0")"
exec bun run src/migrate.ts
