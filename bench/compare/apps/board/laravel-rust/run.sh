#!/bin/sh
# The production environment of the framework's deployment guide, then the binary with no arguments.
set -eu
cd "$(dirname "$0")"
export APP_ENV=production
export APP_DEBUG=false
# Not a secret: thirty-two zeros. Nothing here sets a cookie for this key to encrypt.
export APP_KEY=base64:MDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDA=
# In production the framework answers only requests for this host.
export APP_URL="http://127.0.0.1:$PORT"
export SERVER_HOST=127.0.0.1
export SERVER_PORT="$PORT"
export DB_CONNECTION=sqlite
export DATABASE_URL="sqlite://$DB?journal_mode=wal&synchronous=normal&busy_timeout=5000"
export DB_WRITE_CONNECTION=writer
# The deployment guide: "raise it if your application holds thousands of long-lived connections open at once".
# The default is 8,192, open event streams included; this board is measured with 10,000 of them.
export SERVER_MAX_CONNECTIONS=16384
exec target/release/board-laravel-rust
