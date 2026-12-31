#!/bin/sh
# The type check and the linter of the generated project: the route types first (`next typegen`), then
# `tsc --noEmit`, then ESLint with eslint-config-next.
set -eu
cd "$(dirname "$0")"
export NEXT_TELEMETRY_DISABLED=1
node_modules/.bin/next typegen
node_modules/.bin/tsc --noEmit
exec node_modules/.bin/eslint
