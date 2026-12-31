# Sourced by the benchmark scripts: pins Blood 0.0.25 and places its compiler store outside the
# git checkout (Blood refuses --db inside a checkout), keyed by working directory under
# $KUMI_BENCH_TOOLS/stores/. build.sh wipes BLOOD_DB whenever .blood-build/ is absent so cold
# builds always start with an empty store, while downloaded packages stay in blood-cache.
BLOOD_TOOLS="${KUMI_BENCH_TOOLS:-$HOME/.cache/kumi-bench-tools}"
BLOOD_HOME="${BLOOD_HOME:-$BLOOD_TOOLS/blood-0.0.25}"
BLOOD_CACHE_DIR="${BLOOD_CACHE_DIR:-$BLOOD_TOOLS/blood-cache}"
BLOOD_KEY="$(printf '%s' "$PWD" | sha256sum | cut -c1-12)"
BLOOD_DB="${BLOOD_DB:-$BLOOD_TOOLS/stores/invoices-$BLOOD_KEY}"
BLOOD_OBJ_CACHE="${BLOOD_OBJ_CACHE:-0}"
PATH="$BLOOD_HOME:$PATH"
export PATH BLOOD_HOME BLOOD_CACHE_DIR BLOOD_DB
if [ "$BLOOD_OBJ_CACHE" = "1" ]; then
  # Blood treats any non-0 BLOOD_OBJ_CACHE value as a cache directory path;
  # unsetting it enables Blood's default machine-wide object cache ($BLOOD_CACHE_DIR/objs).
  unset BLOOD_OBJ_CACHE
else
  export BLOOD_OBJ_CACHE
fi
