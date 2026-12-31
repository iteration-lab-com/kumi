#!/bin/sh
# Everything on one server, as the framework's deployment guide lists it: the server, one queue
# worker with its defaults, and the scheduler. The guide runs each under a process manager and the
# scheduler from cron; here this script is their parent, and the framework's `schedule:work` stands
# in for cron (it runs `schedule:run` at the start of every minute), after one `schedule:run` for
# the minute that has already begun.
set -eu
cd "$(dirname "$0")"
. ./env-production.sh
app=target/release/jobs-laravel-rust
trap 'kill 0' TERM INT
"$app" &
"$app" queue:work &
"$app" schedule:run --no-interaction &
"$app" schedule:work &
wait
