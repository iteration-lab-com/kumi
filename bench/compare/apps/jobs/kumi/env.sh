# Sourced by the scripts next to it.
# KUMI: the kumi CLI of this repository (built by the "prepare" step in bench.json).
# KUMI_CACHE: kumi keeps compiled artifacts in one cache per machine (~/.cache/kumi).
# The benchmark moves it into this folder so that "delete all build output" can include it
# without touching the cache other projects on the machine use.
KUMI="${KUMI:-../../../../../target/release/kumi}"
export KUMI_CACHE="${KUMI_CACHE:-$PWD/.cache}"
