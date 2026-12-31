#!/bin/sh
# One Node process. src/server.js reads PORT and DB.
set -eu
cd "$(dirname "$0")"
exec env NODE_ENV=production node src/server.js
