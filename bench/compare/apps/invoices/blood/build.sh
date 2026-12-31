#!/bin/sh
# Production build: one self-contained native binary at .blood-build/compare-blood.
set -eu
cd "$(dirname "$0")"
BLOOD_OBJ_CACHE="${BLOOD_OBJ_CACHE:-0}"
. ./env.sh
if [ ! -f .blood-build/.store-init ]; then
  rm -rf "$BLOOD_DB"
  mkdir -p .blood-build "$BLOOD_DB"
  : > .blood-build/.store-init
fi
exec blood build --frozen --release -o .blood-build/compare-blood
