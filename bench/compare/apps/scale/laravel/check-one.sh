#!/bin/sh
# Check only what an edit to one endpoint affects: ./check-one.sh <domain> <endpoint>.
# Pint looks at one file at a time, so this checks the edited controller.
set -eu
cd "$(dirname "$0")"
exec bin/php vendor/bin/pint --test --cache-file=.pint.cache "app/Http/Controllers/G${1#g}/S${2#s}Controller.php"
