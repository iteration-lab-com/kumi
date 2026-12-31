#!/bin/sh
# One Bun process per hardware thread on the same port (SO_REUSEPORT), as Bun's cluster guide shows.
set -eu
cd "$(dirname "$0")"
export NODE_ENV=production
exec bun run src/cluster.ts
