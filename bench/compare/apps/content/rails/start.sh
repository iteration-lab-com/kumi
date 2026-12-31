# Sourced by run.sh, run-all-cores.sh and run-uncached.sh: what every start has in common.
# Puma through `bin/rails server` in the production environment, as the Dockerfile that
# `rails new` generates starts it, jemalloc preloaded when the machine has it.
# DATABASE_URL is how a Rails app is told where its (primary) database is.
# CACHE_DATABASE: Solid Cache's own SQLite database, next to the site's. Every start begins with
# an empty one (a copy of the file build.sh made), so that no run inherits what an earlier run cached.
# SECRET_KEY_BASE: Rails does not start in production without one. This site signs nothing a
# visitor depends on (no sessions), so a fixed placeholder stands in for a deployment's real key.
jemalloc="/usr/lib/$(uname -m)-linux-gnu/libjemalloc.so.2"
if [ -e "$jemalloc" ]; then export LD_PRELOAD="$jemalloc"; fi
export RAILS_ENV=production BUNDLE_WITHOUT=development:test
export SECRET_KEY_BASE="${SECRET_KEY_BASE:-not-a-secret-this-site-has-no-sessions}"
export DATABASE_URL="sqlite3:${DB}"
export CACHE_DATABASE="${DB}.cache.sqlite3"
rm -f "$CACHE_DATABASE" "$CACHE_DATABASE-wal" "$CACHE_DATABASE-shm"
cp storage/empty_cache.sqlite3 "$CACHE_DATABASE"
