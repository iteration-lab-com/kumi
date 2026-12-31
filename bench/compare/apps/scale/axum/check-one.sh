#!/bin/sh
# Check only what an edit to one endpoint affects: ./check-one.sh <domain> <endpoint>.
# A domain is a crate, so this checks that crate. (The binary depends on it and is checked by ./check.sh.)
set -eu
cd "$(dirname "$0")"
exec cargo check --locked -p "$1"
