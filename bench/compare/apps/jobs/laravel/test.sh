#!/bin/sh
set -eu
cd "$(dirname "$0")"
exec bin/php vendor/bin/phpunit
