#!/bin/sh
# As run.sh, with the worker running four jobs at once (`--concurrency=4`, the value of the
# production example in the framework's queue guide) instead of its default of one. The server
# uses every core either way.
set -eu
cd "$(dirname "$0")"
. ./env-production.sh
app=target/release/jobs-laravel-rust
trap 'kill 0' TERM INT
"$app" &
"$app" queue:work --concurrency=4 &
"$app" schedule:run --no-interaction &
"$app" schedule:work &
wait
