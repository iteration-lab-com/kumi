#!/bin/sh
# Production build, as the framework's deployment guide gives it: one binary at target/release/board-laravel-rust.
set -eu
cd "$(dirname "$0")"
. ./env.sh
exec cargo build --release --locked
