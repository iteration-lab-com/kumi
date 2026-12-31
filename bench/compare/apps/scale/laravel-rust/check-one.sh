#!/bin/sh
# Check only what an edit to one endpoint affects: ./check-one.sh <domain> <endpoint>.
# The application is one crate, as the framework lays an application out, so this checks all of it:
# cargo has nothing narrower than a crate. It is the same command as ./check.sh.
set -eu
cd "$(dirname "$0")"
. ./env.sh
exec cargo check --locked
