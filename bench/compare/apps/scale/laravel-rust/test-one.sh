#!/bin/sh
# Test only what an edit to one endpoint affects: ./test-one.sh <domain> <endpoint>.
# A domain's tests are one file in tests/ and an endpoint's a module in it: cargo builds the
# application and that file's test binary, and the filter runs the three tests of the module.
set -eu
cd "$(dirname "$0")"
. ./env.sh
exec cargo test --locked --test "$1" "$2::"
