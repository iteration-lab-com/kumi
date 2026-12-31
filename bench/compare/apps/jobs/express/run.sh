#!/bin/sh
# Two Node processes under one parent (src/start.js): the web server and the queue's worker.
# They read PORT, DB, SMTP_HOST and SMTP_PORT.
set -eu
cd "$(dirname "$0")"
export NODE_ENV=production
exec node src/start.js
