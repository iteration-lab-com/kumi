#!/bin/sh
# One Node process. src/server.js reads PORT and DB.
set -eu
cd "$(dirname "$0")"
export NODE_ENV=production
exec node src/server.js
