#!/bin/sh
# Bring the database at $DB up to date: applies the migrations it has not seen (compiled into
# the binary in migrate.blood, so build first). Run before the server starts on a new version.
set -eu
cd "$(dirname "$0")"
exec .blood-build/compare-blood migrate
