#!/usr/bin/env bash
# A throwaway PostgreSQL cluster for tests and benchmarks: its own data folder, its own port,
# trust authentication, listening on localhost only. Nothing is shared with a system cluster.
#
#   scripts/dev-postgres.sh start [port]   start (creating the cluster first if needed); prints the URL
#   scripts/dev-postgres.sh stop  [port]   stop it
#   scripts/dev-postgres.sh rm    [port]   stop it and delete its data
#
# The port defaults to 54329. Data lives in ${KUMI_PG_DIR:-${TMPDIR:-/tmp}/kumi-pg-<port>}.
# KUMI_PG_BIN names the folder that holds initdb and pg_ctl, as it does for the kumi command
# (an installation unpacked somewhere, not on the PATH); set, it is the only place looked in.
set -euo pipefail
cmd=${1:-start}
port=${2:-54329}
dir=${KUMI_PG_DIR:-${TMPDIR:-/tmp}/kumi-pg-$port}

bin=""
if [ -n "${KUMI_PG_BIN:-}" ]; then
  if [ -x "$KUMI_PG_BIN/initdb" ] && [ -x "$KUMI_PG_BIN/pg_ctl" ] && [ -x "$KUMI_PG_BIN/postgres" ]; then
    bin=$KUMI_PG_BIN
  else
    echo "dev-postgres: KUMI_PG_BIN names $KUMI_PG_BIN, which does not hold initdb, pg_ctl, and postgres." >&2
    exit 1
  fi
else for candidate in "$(dirname "$(command -v initdb 2>/dev/null || true)")" /usr/lib/postgresql/*/bin /opt/homebrew/opt/postgresql@*/bin /usr/local/opt/postgresql@*/bin /opt/homebrew/bin /usr/local/bin; do
  if [ -x "$candidate/initdb" ] && [ -x "$candidate/pg_ctl" ] && [ -x "$candidate/postgres" ]; then bin=$candidate; fi
done; fi
if [ -z "$bin" ]; then
  echo "dev-postgres: no PostgreSQL found (need initdb and pg_ctl). Install the postgresql package." >&2
  exit 1
fi

case "$cmd" in
  start)
    if [ ! -f "$dir/PG_VERSION" ]; then
      "$bin/initdb" -D "$dir" -U kumi --auth=trust --encoding=UTF8 --locale=C >/dev/null
    fi
    if ! "$bin/pg_ctl" -D "$dir" status >/dev/null 2>&1; then
      "$bin/pg_ctl" -D "$dir" -w -l "$dir/server.log" -o "-p $port -c listen_addresses=127.0.0.1 -c unix_socket_directories='' -c fsync=off -c synchronous_commit=off -c full_page_writes=off -c max_connections=200" start >/dev/null
      "$bin/createdb" -h 127.0.0.1 -p "$port" -U kumi kumi 2>/dev/null || true
    fi
    echo "postgres://kumi@127.0.0.1:$port/kumi"
    ;;
  stop)
    "$bin/pg_ctl" -D "$dir" -m fast stop >/dev/null 2>&1 || true
    ;;
  rm)
    "$bin/pg_ctl" -D "$dir" -m fast stop >/dev/null 2>&1 || true
    rm -rf "$dir"
    ;;
  *)
    echo "usage: $0 start|stop|rm [port]" >&2
    exit 2
    ;;
esac
