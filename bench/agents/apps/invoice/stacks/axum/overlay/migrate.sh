#!/bin/sh
# Bring the database at $DB up to date: applies the migrations it has not seen (they are compiled
# into the binary, so build first). Run before the server starts on a new version. Safe to run again.
set -eu
cd "$(dirname "$0")"
exec target/release/compare-axum migrate
