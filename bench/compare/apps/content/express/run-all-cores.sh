#!/bin/sh
# One worker per hardware thread with Node's cluster module.
set -eu
cd "$(dirname "$0")"
export NODE_ENV=production
exec node src/cluster.js
