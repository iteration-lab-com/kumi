#!/bin/sh
# Check only what an edit to one endpoint affects: ./check-one.sh <domain> <endpoint>.
# TypeScript checks a project, not a file (a file named on the command line is checked without
# tsconfig.json), so the type check is the whole one, incremental as the generated tsconfig.json
# sets it. ESLint takes a path: only the endpoint's Route Handler is linted. The route types are
# written only where a check has not written them yet: an edit to a handler does not change them.
set -eu
cd "$(dirname "$0")"
export NEXT_TELEMETRY_DISABLED=1
[ -f next-env.d.ts ] || node_modules/.bin/next typegen
node_modules/.bin/tsc --noEmit
exec node_modules/.bin/eslint "app/$1/$2"
