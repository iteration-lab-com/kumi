#!/bin/sh
# Production build: one binary at target/release/content-axum.
set -eu
cd "$(dirname "$0")"
exec cargo build --release --locked
