#!/bin/sh
# Test only what an edit to one endpoint affects: ./test-one.sh <domain> <endpoint>.
# The tests of a domain are one file, and Node's test runner takes a file.
set -eu
cd "$(dirname "$0")"
exec node --test "test/$1.test.js"
