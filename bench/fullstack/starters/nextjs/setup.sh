#!/bin/sh
# Once per checkout (and quick again): the dependencies exactly as locked, from npm's cache when they
# are in it. --ignore-scripts: better-sqlite3 ships prebuilt binaries, and its install script would
# otherwise try to download Node's headers.
set -eu
cd "$(dirname "$0")"
if [ -f node_modules/.package-lock.json ] && [ ! package-lock.json -nt node_modules/.package-lock.json ]; then
  echo "setup.sh: node_modules is up to date"
  exit 0
fi
exec npm ci --prefer-offline --no-audit --no-fund --ignore-scripts
