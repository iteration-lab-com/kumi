#!/bin/sh
# Check only what an edit to one endpoint affects: ./check-one.sh <domain> <endpoint>.
# RuboCop's rules look at one file at a time, so this checks the edited controller.
set -eu
cd "$(dirname "$0")"
. ./env.sh
exec env RUBOCOP_CACHE_ROOT="$PWD/tmp/rubocop" bin/rubocop "app/controllers/$1/$2_controller.rb"
