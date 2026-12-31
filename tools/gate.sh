#!/bin/sh
# The regression gate: everything that must hold before a change to the framework lands.
#
#   tools/gate.sh [--timings <machine class>]
#
# Runs, in this order, and goes on after a failure so that one run shows everything:
#
#   fmt        cargo fmt --all --check
#   clippy     cargo clippy --workspace --all-targets: no errors and no warnings, with or
#              without a place in a file
#   tests      cargo test --workspace
#   apps       kumi test --fresh in every example and every benchmark app's Kumi
#              implementation (examples/*, bench/compare/apps/*/kumi). An app on
#              PostgreSQL is skipped, and listed as skipped, where PostgreSQL is not installed
#   minimal    a release of a small app that uses none of the runtime's optional parts
#              (bench/compare/apps/invoices/kumi): its size to the byte, its memory before
#              the first request and its start, against [minimal-binary] in
#              tools/gate-budget.toml (tools/gate_minimal.py)
#   harness    python3 -m unittest discover -s bench/compare/tests
#   timings    only with --timings: the 300-script app (bench/gen_scale.py) through check,
#              test, build and the edit loop, each against its budget in
#              tools/gate-budget.toml for the named machine class. A step slower than its
#              budget times the class's factor fails.
#
# Timings are off unless asked for, because they mean something only on a machine that is
# otherwise idle and of a class the budget file has numbers for: on a laptop under other
# load the same build took 22 s and, minutes later, 51 s. Run them on the kind of machine
# the numbers were measured on.
#
# It prints one table and exits non-zero when any line failed. Each step's full output is
# kept in target/gate/<step>.log. CARGO_BUILD_JOBS limits cargo's parallel jobs.
set -u

here=$(cd "$(dirname "$0")/.." && pwd)

# clippy_warnings <log>: how many distinct warnings a clippy log (--message-format=short)
# holds. One with a place is `file:line:col: warning: ...`; one about a file as a whole (the
# same file loaded as two modules) is `warning: ...` with no place, and counts as well. The
# line that sums up a target (warning: `kumi` (lib) generated 2 warnings) is no warning.
clippy_warnings() {
  grep -E '^([^ ]+:[0-9]+:[0-9]+: )?warning(\[[^]]*\])?: ' "$1" \
    | grep -Ev '^warning: `[^`]+` \(.*\) generated [0-9]+ warnings?' \
    | sort -u | wc -l | tr -d ' '
}

# For the test of that count (crates/kumi/tests/gate_clippy.rs): print it and stop.
if [ "${1:-}" = --clippy-count ]; then
  [ $# -eq 2 ] || { echo "gate.sh: --clippy-count needs a clippy log" >&2; exit 2; }
  clippy_warnings "$2"
  exit 0
fi

cd "$here" || exit 2
class=""
while [ $# -gt 0 ]; do
  case "$1" in
    --timings)
      [ $# -ge 2 ] || { echo "gate.sh: --timings needs a machine class from tools/gate-budget.toml" >&2; exit 2; }
      class=$2; shift 2 ;;
    -h|--help) sed -n '2,31p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "gate.sh: unknown argument \`$1\` (see --help)" >&2; exit 2 ;;
  esac
done

# One compiler for every step, wherever the step runs: the one this repository pins. (With
# rustup, the timed app, which lies outside the repository, would otherwise be compiled by
# the machine's default.)
if [ -z "${RUSTUP_TOOLCHAIN:-}" ] && command -v rustup >/dev/null 2>&1; then
  pinned=$(rustup show active-toolchain 2>/dev/null | cut -d' ' -f1) || pinned=""
  if [ -n "$pinned" ]; then
    RUSTUP_TOOLCHAIN=$pinned
    export RUSTUP_TOOLCHAIN
  fi
fi

logs="${CARGO_TARGET_DIR:-$here/target}/gate"
rm -rf "$logs"
mkdir -p "$logs"
table="$logs/table"
: > "$table"
failed=0
gate_started=$(date +%s)

# record <step> <ok|FAILED|skipped> <seconds> <note>
record() {
  printf '%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "$4" >> "$table"
  [ "$2" = FAILED ] && failed=1
  printf '  %-40s %-8s %5s s  %s\n' "$1" "$2" "$3" "$4"
}

# run <step> <command...>: the command's output goes to the step's log; the result to the table.
run() {
  step=$1; shift
  started=$(date +%s)
  if "$@" > "$logs/$step.log" 2>&1; then result=ok; else result=FAILED; fi
  note=""
  [ "$result" = FAILED ] && note="see target/gate/$step.log"
  record "$step" "$result" "$(( $(date +%s) - started ))" "$note"
  [ "$result" = ok ]
}

echo "kumi gate: $(git -C "$here" rev-parse --short HEAD 2>/dev/null || echo "no git") on $(uname -sm), $(rustc -V 2>/dev/null || echo "no rustc")"

run fmt cargo fmt --all --check

# Clippy as the workspace configures it: an error fails, and so does any warning.
started=$(date +%s)
if cargo clippy --workspace --all-targets --message-format=short > "$logs/clippy.log" 2>&1; then
  warnings=$(clippy_warnings "$logs/clippy.log")
  if [ "$warnings" -gt 0 ]; then
    record clippy FAILED "$(( $(date +%s) - started ))" "$warnings warnings, none allowed: see target/gate/clippy.log"
  else
    record clippy ok "$(( $(date +%s) - started ))" "no warnings"
  fi
else
  record clippy FAILED "$(( $(date +%s) - started ))" "see target/gate/clippy.log"
fi

if run tests cargo test --workspace; then
  passed=$(sed -n 's/^test result: ok\. \([0-9]*\) passed.*/\1/p' "$logs/tests.log" | awk '{ n += $1 } END { print n + 0 }')
  printf '  %-40s %s tests passed\n' "" "$passed"
fi

# The CLI the tests just built runs the apps.
kumi="${CARGO_TARGET_DIR:-$here/target}/debug/kumi"
if [ ! -x "$kumi" ]; then
  run build-cli cargo build -p kumi
fi
for app in examples/*/ bench/compare/apps/*/kumi/; do
  [ -f "$app/kumi.toml" ] || continue
  app=${app%/}
  step="app-$(printf '%s' "$app" | tr '/' '-')"
  started=$(date +%s)
  if [ ! -x "$kumi" ]; then
    record "$step" FAILED 0 "there is no kumi to run it with"
  elif "$kumi" test --fresh --dir "$app" > "$logs/$step.log" 2>&1; then
    record "$step" ok "$(( $(date +%s) - started ))" "$(sed -n 's/.* · \([0-9]* tests passed\).*/\1/p' "$logs/$step.log" | sed -n 1p)"
  elif grep -q 'no PostgreSQL installation was found' "$logs/$step.log"; then
    record "$step" skipped "$(( $(date +%s) - started ))" "PostgreSQL is not installed here: NOT tested"
  else
    record "$step" FAILED "$(( $(date +%s) - started ))" "see target/gate/$step.log"
  fi
done

if [ -x "$kumi" ]; then
  python3 tools/gate_minimal.py "$kumi" "$logs" "$table" || failed=1
else
  record minimal FAILED 0 "there is no kumi to build it with"
fi

run harness python3 -m unittest discover -s bench/compare/tests

if [ -n "$class" ]; then
  # Timed with an optimized CLI, as a user has it.
  if run build-release-cli cargo build --release -p kumi; then
    python3 tools/gate_timings.py "$class" "${CARGO_TARGET_DIR:-$here/target}/release/kumi" "$logs" "$table"
    [ $? -eq 0 ] || failed=1
  fi
else
  printf '  %-40s %-8s %5s    %s\n' timings "not run" "" "opt in with --timings <machine class> on an idle machine"
fi

total=$(( $(date +%s) - gate_started ))
echo
echo "step                                      result    seconds  note"
echo "----------------------------------------  --------  -------  ----"
while IFS="$(printf '\t')" read -r step result secs note; do
  printf '%-40s  %-8s  %7s  %s\n' "$step" "$result" "$secs" "$note"
done < "$table"
echo
skipped=$(grep -c "$(printf '\tskipped\t')" "$table")
if [ "$failed" = 0 ]; then
  echo "kumi gate: ok in $total s$([ "$skipped" -gt 0 ] && echo " ($skipped skipped: see the table)")$([ -z "$class" ] && echo "; timings not run")"
  exit 0
fi
echo "kumi gate: FAILED in $total s ($(grep -c "$(printf '\tFAILED\t')" "$table") of $(wc -l < "$table" | tr -d ' ') lines)"
for step in $(grep "$(printf '\tFAILED\t')" "$table" | cut -f1); do
  [ -f "$logs/$step.log" ] || continue
  echo
  echo "---- $step (last 30 lines of target/gate/$step.log) ----"
  tail -n 30 "$logs/$step.log"
done
exit 1
