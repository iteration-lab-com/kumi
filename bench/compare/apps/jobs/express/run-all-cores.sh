#!/bin/sh
# One web process per hardware thread with Node's cluster module, and still one worker process.
set -eu
cd "$(dirname "$0")"
export NODE_ENV=production
exec node src/start.js --cluster
