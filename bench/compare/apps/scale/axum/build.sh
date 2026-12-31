#!/bin/sh
# Production build: one binary at target/release/scale-axum.
set -eu
cd "$(dirname "$0")"
exec cargo build --release --locked -p server
