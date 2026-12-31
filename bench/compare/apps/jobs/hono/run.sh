#!/bin/sh
# One Bun process: the server, the queues and their workers (bunqueue's embedded mode).
# src/index.ts reads PORT and DB, src/jobs.ts reads SMTP_HOST and SMTP_PORT.
set -eu
cd "$(dirname "$0")"
export NODE_ENV=production
exec bun run src/index.ts
