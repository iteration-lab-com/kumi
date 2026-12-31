#!/bin/sh
# Production build: one binary at .kumi/release/scale.
set -eu
cd "$(dirname "$0")"
. ./env.sh
exec "$KUMI" build --release
