#!/bin/sh
# Ruby has no compile step: the check is RuboCop with the rules `rails new` sets up
# (bin/rubocop) over the whole project, which also reports syntax errors. Its result cache is
# kept in tmp/, so that deleting the build output empties it.
set -eu
cd "$(dirname "$0")"
. ./env.sh
exec env RUBOCOP_CACHE_ROOT="$PWD/tmp/rubocop" bin/rubocop
