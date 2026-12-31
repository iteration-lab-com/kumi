#!/bin/sh
# Test only what an edit to one endpoint affects: ./test-one.sh <domain> <endpoint>.
# `kumi test` decides that by itself: it reruns the shards whose files changed and takes the
# results of the others from its cache.
set -eu
cd "$(dirname "$0")"
. ./env.sh
exec "$KUMI" test
