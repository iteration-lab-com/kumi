#!/bin/sh
# Bun runs the TypeScript sources directly, so the production build is installing the
# dependencies exactly as locked (hono; typescript and the Bun types for check.sh).
set -eu
cd "$(dirname "$0")"
exec bun install --frozen-lockfile
