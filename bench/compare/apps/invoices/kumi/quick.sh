#!/bin/sh
# A quick answer after an edit that is not the verdict: kumi's interpreter runs the examples and the
# property tests while the compiler type-checks the code. No test is built; `kumi test` (test.sh)
# stays the judge. One JSON line per part, each with "engine", "proves" and "is_verdict".
set -eu
cd "$(dirname "$0")"
. ./env.sh
exec "$KUMI" test --quick --json
