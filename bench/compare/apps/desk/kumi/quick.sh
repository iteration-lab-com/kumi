#!/bin/sh
set -eu
cd "$(dirname "$0")"
. ./env.sh
exec "$KUMI" test --quick --json
