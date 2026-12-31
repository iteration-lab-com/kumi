#!/bin/sh
# Test only what an edit to one endpoint affects: ./test-one.sh <domain> <endpoint>.
# A domain is a crate and an endpoint a module with its tests: cargo builds that crate's tests
# and the filter runs the ones of the module.
set -eu
cd "$(dirname "$0")"
exec cargo test --locked -p "$1" "$2::"
