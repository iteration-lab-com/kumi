#!/bin/sh
# Check only what an edit to one endpoint affects: ./check-one.sh <domain> <endpoint>.
# TypeScript checks a project, not a file (a file named on the command line is checked without
# tsconfig.json), so this is the whole type check.
set -eu
cd "$(dirname "$0")"
exec bun --bun run tsc --noEmit
