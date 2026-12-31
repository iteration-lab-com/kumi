#!/bin/sh
# The production build: the dependencies exactly as locked, then `next build`, which compiles, type-checks
# and writes the self-contained server to .next/standalone. Its static files and the public folder are
# copied next to it, as the Next.js guide for self-hosting says.
set -eu
cd "$(dirname "$0")"
export NEXT_TELEMETRY_DISABLED=1
npm ci --no-audit --no-fund
node_modules/.bin/next build
cp -r .next/static .next/standalone/.next/static
cp -r public .next/standalone/public
