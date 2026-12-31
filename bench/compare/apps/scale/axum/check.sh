#!/bin/sh
# The compile check of the whole workspace.
set -eu
cd "$(dirname "$0")"
exec cargo check --locked
