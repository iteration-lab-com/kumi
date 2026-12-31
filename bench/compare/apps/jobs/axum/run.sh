#!/bin/sh
# The binary reads PORT and DB itself.
set -eu
cd "$(dirname "$0")"
exec target/release/compare-axum
