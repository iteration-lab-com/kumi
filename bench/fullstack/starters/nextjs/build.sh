#!/bin/sh
# The production build: `next build` compiles, type-checks and writes the self-contained server to
# .next/standalone. Its static files (and public/, when there is one) are copied next to it, as the
# Next.js guide for self-hosting says.
set -eu
cd "$(dirname "$0")"
export NEXT_TELEMETRY_DISABLED=1
[ -d node_modules ] || ./setup.sh
node_modules/.bin/next build
rm -rf .next/standalone/.next/static .next/standalone/public
cp -r .next/static .next/standalone/.next/static
if [ -d public ]; then cp -r public .next/standalone/public; fi
