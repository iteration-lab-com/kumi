#!/bin/sh
# One Bun process, as Bun's deployment guide starts an app. src/index.ts reads PORT and DB.
set -eu
cd "$(dirname "$0")"
exec env NODE_ENV=production bun run src/index.ts
