#!/bin/sh
# The production build, started as docs/deploy.md says: the address, the database and the secret
# from the environment. KUMI_SECRET signs session cookies and the server does not start without
# one. This site has no sessions, so a fixed placeholder stands in for a deployment's real secret.
set -eu
cd "$(dirname "$0")"
# The variables are exported and the server takes the shell's place: starting it through
# `env` would run one more program before it, which is counted in the start-up time.
export KUMI_SECRET="${KUMI_SECRET:-not-a-secret-this-site-has-no-sessions}" KUMI_ADDR="127.0.0.1:${PORT}" KUMI_DB="${DB}"
exec .kumi/release/content
