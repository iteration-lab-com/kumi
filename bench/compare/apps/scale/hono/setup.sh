#!/bin/sh
# What a developer runs once after a checkout, before the first check: install the packages
# exactly as locked, from Bun's download cache.
set -eu
cd "$(dirname "$0")"
exec bun install --frozen-lockfile
