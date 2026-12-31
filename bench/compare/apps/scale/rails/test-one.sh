#!/bin/sh
# Test only what an edit to one endpoint affects: ./test-one.sh <domain> <endpoint>.
# An endpoint is a controller with a test file of its own, and `bin/rails test` takes a file.
set -eu
cd "$(dirname "$0")"
. ./env.sh
exec bin/rails test "test/controllers/$1/$2_controller_test.rb"
