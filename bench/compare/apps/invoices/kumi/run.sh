#!/bin/sh
# KUMI_DEV=1 makes the server read the caller from the x-kumi-actor header, which is the
# authentication bench/compare/apps/invoices/SPEC.md gives every implementation. A real deployment sets
# KUMI_SECRET instead and signs callers in with a session cookie.
set -eu
cd "$(dirname "$0")"
# The variables are exported and the server takes the shell's place: starting it through
# `env` would run one more program before it, which is counted in the start-up time.
export KUMI_DEV=1 KUMI_ADDR="127.0.0.1:${PORT}" KUMI_DB="${DB}"
exec .kumi/release/compare
