#!/bin/sh
# KUMI_DEV=1 makes the server read the caller from the x-kumi-actor header, which is the
# authentication bench/compare/apps/board/SPEC.md gives every implementation. A real deployment sets
# KUMI_SECRET instead and signs callers in with a session cookie. No other setting: the limits on
# open live pages are the defaults (100,000 in all, 64 per signed-in caller).
set -eu
cd "$(dirname "$0")"
export KUMI_DEV=1 KUMI_ADDR="127.0.0.1:${PORT}" KUMI_DB="${DB}"
exec .kumi/release/compare
