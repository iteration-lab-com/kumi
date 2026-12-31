#!/bin/sh
# Check only what an edit to one endpoint affects: ./check-one.sh <domain> <endpoint>.
# `kumi check` decides that by itself: it rechecks the shards whose files changed.
set -eu
cd "$(dirname "$0")"
. ./env.sh
exec "$KUMI" check
