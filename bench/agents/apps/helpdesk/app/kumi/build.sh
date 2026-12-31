#!/bin/sh
# Production build: one binary at .kumi/release/helpdesk.
set -eu
cd "$(dirname "$0")"
exec "${KUMI:-kumi}" build --release
