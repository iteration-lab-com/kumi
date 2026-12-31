#!/bin/sh
set -eu
cd "$(dirname "$0")"
export KUMI_DEV=1 KUMI_ADDR="127.0.0.1:${PORT}" KUMI_DB="${DB}"
exec .kumi/release/compare
