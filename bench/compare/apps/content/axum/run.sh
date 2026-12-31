#!/bin/sh
# The binary reads PORT and DB itself, and serves assets/ from this folder.
set -eu
cd "$(dirname "$0")"
exec target/release/content-axum
