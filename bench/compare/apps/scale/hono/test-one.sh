#!/bin/sh
# Test only what an edit to one endpoint affects: ./test-one.sh <domain> <endpoint>.
# The tests of a domain are one file, and `bun test <file>` runs one file.
set -eu
cd "$(dirname "$0")"
exec bun test "test/$1.test.ts"
