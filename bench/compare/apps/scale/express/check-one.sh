#!/bin/sh
# Check only what an edit to one endpoint affects: ./check-one.sh <domain> <endpoint>.
# ESLint's rules here look at one file at a time, so linting the edited router file finds what
# linting the project would.
set -eu
cd "$(dirname "$0")"
exec node_modules/.bin/eslint "src/routes/$1.js"
