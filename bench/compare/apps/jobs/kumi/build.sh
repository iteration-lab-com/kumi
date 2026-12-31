#!/bin/sh
# Production build: one binary at .kumi/release/compare.
set -eu
cd "$(dirname "$0")"
. ./env.sh
exec "$KUMI" build --release
