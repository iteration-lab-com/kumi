#!/bin/sh
# Once per machine (and harmless again): check that kumi is there and new enough, then fill its
# caches (the compiled runtime, SQLite, this app's shards) so later commands need no network.
# KUMI names the program (default: `kumi`); KUMI_CACHE its cache folder (default: ~/.cache/kumi).
set -eu
cd "$(dirname "$0")"
KUMI="${KUMI:-kumi}"
command -v "$KUMI" > /dev/null || { echo "setup.sh: no kumi program at '$KUMI'. Install it, or set KUMI to its path." >&2; exit 1; }
"$KUMI" --version
"$KUMI" test
"$KUMI" build --release
