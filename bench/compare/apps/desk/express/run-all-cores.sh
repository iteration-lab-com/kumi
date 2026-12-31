#!/bin/sh
set -eu
cd "$(dirname "$0")"
export NODE_ENV=production
exec node src/cluster.js
