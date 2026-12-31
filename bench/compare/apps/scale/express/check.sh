#!/bin/sh
# JavaScript has no compile step: the check is the linter over the whole project (syntax errors, undefined names, unused variables).
set -eu
cd "$(dirname "$0")"
exec node_modules/.bin/eslint .
