#!/bin/sh
# The production environment of the framework's deployment guide, then the binary with no arguments.
set -eu
cd "$(dirname "$0")"
export APP_ENV=production
export APP_DEBUG=false
# Not a secret: thirty-two zeros. The session cookie this key encrypts holds nothing on this site.
export APP_KEY=base64:MDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDA=
# In production the framework answers only requests for this host.
export APP_URL="http://127.0.0.1:$PORT"
export SERVER_HOST=127.0.0.1
export SERVER_PORT="$PORT"
export DB_CONNECTION=sqlite
export DATABASE_URL="sqlite://$DB?journal_mode=wal&synchronous=normal&busy_timeout=5000"
export SESSION_DRIVER=cookie
exec target/release/content-laravel-rust
