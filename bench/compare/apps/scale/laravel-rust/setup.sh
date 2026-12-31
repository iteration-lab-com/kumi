#!/bin/sh
# What a developer runs once after a checkout, before the first check: nothing that is not part
# of the first `cargo check` itself. The crates come from cargo's download cache; cargo compiles
# them into this checkout's target/ the first time they are needed.
set -eu
cd "$(dirname "$0")"
. ./env.sh
exec cargo fetch --locked
