#!/bin/sh
# Plain JavaScript: nothing to compile. The production build is installing the dependencies
# exactly as locked (express, better-sqlite3, ejs; eslint and supertest for check.sh and test.sh).
set -eu
cd "$(dirname "$0")"
exec npm ci --no-audit --no-fund
