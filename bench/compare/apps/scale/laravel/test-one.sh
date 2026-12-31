#!/bin/sh
# Test only what an edit to one endpoint affects: ./test-one.sh <domain> <endpoint>.
# An endpoint is a controller with a test class of its own, and PHPUnit takes a file.
set -eu
cd "$(dirname "$0")"
exec bin/php vendor/bin/phpunit "tests/Feature/G${1#g}/S${2#s}Test.php"
