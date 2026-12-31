#!/bin/sh
# PHP has no compile step: the check is Pint, the linter a new Laravel app ships with, which
# also reports syntax errors. Its result cache is a file of its own in this folder.
set -eu
cd "$(dirname "$0")"
exec bin/php vendor/bin/pint --test --cache-file=.pint.cache
