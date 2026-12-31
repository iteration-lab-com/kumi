#!/bin/sh
# Build a release of the kumi command for this machine's target.
#
#   tools/release.sh [--out <dir>] [--binary <path>] [--prebuilt]
#
# Writes, under <dir> (default: dist/), the layout install.sh reads:
#
#   LATEST                                         the version, on one line
#   v<version>/kumi-<version>-<target>.tar.gz    the command, the licences, the changelog
#   v<version>/kumi-<version>-<target>.tar.gz.sha256
#   v<version>/kumi-<version>-<target>-prebuilt.tar.gz (+ .sha256), with --prebuilt
#
# The command is one file. It carries the runtime's sources inside it and compiles them,
# with SQLite, on the machine it runs on, so whoever uses it needs installed: Rust (rustc
# and cargo, 1.98 or newer) and a C compiler. (This script, which compiles the command
# itself, also needs libclang: see CONTRIBUTING.md.)
#
# --prebuilt adds what that first compile produces: the compiled SQLite and runtime, for
# exactly the rustc on this machine (`rustc -vV`, commit and all) and this target. A machine
# with that same rustc skips the compile and cargo's build; any other ignores the file. Because it holds compiled C, build it (like the command itself) on
# the oldest system you mean to support.
#
# --binary packages a command that is already built, instead of building one.
set -eu

here=$(cd "$(dirname "$0")/.." && pwd)
out="$here/dist"
binary=""
prebuilt=0
while [ $# -gt 0 ]; do
  case "$1" in
    --out) out=$2; shift 2 ;;
    --binary) binary=$2; shift 2 ;;
    --prebuilt) prebuilt=1; shift ;;
    -h|--help) sed -n '2,24p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "release.sh: unknown argument \`$1\` (see --help)" >&2; exit 2 ;;
  esac
done

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1
  elif command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1" | cut -d' ' -f1
  else echo "release.sh: neither sha256sum nor shasum is installed" >&2; exit 1
  fi
}

command -v rustc >/dev/null 2>&1 || { echo "release.sh: rustc is not on the PATH" >&2; exit 1; }
# One compiler for every step, wherever the step runs: the one this repository pins. (With
# rustup, a folder outside the repository would otherwise get the machine's default.)
if [ -z "${RUSTUP_TOOLCHAIN:-}" ] && command -v rustup >/dev/null 2>&1; then
  pinned=$(cd "$here" && rustup show active-toolchain 2>/dev/null | cut -d' ' -f1) || pinned=""
  if [ -n "$pinned" ]; then
    RUSTUP_TOOLCHAIN=$pinned
    export RUSTUP_TOOLCHAIN
  fi
fi
target=$(rustc -vV | sed -n 's/^host: //p')
[ -n "$target" ] || { echo "release.sh: cannot read the target from \`rustc -vV\`" >&2; exit 1; }

if [ -z "$binary" ]; then
  echo "release.sh: building kumi for $target (release)"
  (cd "$here" && cargo build --release --locked -p kumi)
  binary="${CARGO_TARGET_DIR:-$here/target}/release/kumi"
fi
[ -x "$binary" ] || { echo "release.sh: $binary is not a command that can be run" >&2; exit 1; }

# The version is asked of the command itself: "kumi 0.0.1 (format 1)".
said=$("$binary" version)
version=$(printf '%s\n' "$said" | sed -n 's/^kumi \([^ ]*\) (format [0-9]*)$/\1/p')
[ -n "$version" ] || { echo "release.sh: \`$binary version\` printed \`$said\`, not a version" >&2; exit 1; }

work=$(mktemp -d "${TMPDIR:-/tmp}/kumi-release.XXXXXX")
trap 'rm -rf "$work"' EXIT INT TERM
name="kumi-$version-$target"
mkdir -p "$out/v$version" "$work/$name"
out=$(cd "$out" && pwd)

cp "$binary" "$work/$name/kumi"
chmod 755 "$work/$name/kumi"
cp "$here/LICENSE" "$here/LICENSE-MIT" "$here/LICENSE-APACHE" "$here/CHANGELOG.md" "$work/$name/"
archive="$out/v$version/$name.tar.gz"
tar -czf "$archive" -C "$work" "$name"
printf '%s  %s\n' "$(sha256_of "$archive")" "$name.tar.gz" > "$archive.sha256"

if [ "$prebuilt" = 1 ]; then
  # An app from the template, checked, tested and built with an empty cache: what is in the
  # cache afterwards is what every first run on a machine compiles.
  cache="$work/cache"
  mkdir -p "$work/app"
  started=$(date +%s)
  (
    cd "$work/app"
    KUMI_CACHE="$cache" "$work/$name/kumi" init probe >/dev/null
    cd probe
    KUMI_CACHE="$cache" "$work/$name/kumi" new notes/add >/dev/null
    KUMI_CACHE="$cache" "$work/$name/kumi" test >/dev/null
    KUMI_CACHE="$cache" "$work/$name/kumi" build --release >/dev/null
  )
  # Also warm the FTS5 SQLite + runtime variant so apps using `USING fts5(...)` hit the
  # prebuilt cache on first run instead of compiling SQLite + kumi-rt from scratch.
  (
    cd "$work/app"
    KUMI_CACHE="$cache" "$work/$name/kumi" init probe_fts >/dev/null
    cd probe_fts
    printf '\nCREATE VIRTUAL TABLE notes_fts USING fts5(body);\n' >> schema.sql
    KUMI_CACHE="$cache" "$work/$name/kumi" new notes/add >/dev/null
    KUMI_CACHE="$cache" "$work/$name/kumi" test >/dev/null
    KUMI_CACHE="$cache" "$work/$name/kumi" build --release >/dev/null
  )
  echo "release.sh: compiled SQLite (plain + FTS5) and the runtime in $(( $(date +%s) - started )) s (what a first run costs without the prebuilt cache)"
  pre="$work/prebuilt"
  mkdir -p "$pre"
  {
    echo "kumi-prebuilt 1"
    echo "kumi $version"
    echo "target $target"
    echo "rustc $(rustc -vV | sed -n 1p)"
  } > "$pre/MANIFEST"
  # Every compiled dependency library (using the actual .rlib files rather than Cargo package
  # names, because crates like `rustls-webpki` emit `libwebpki-*.rlib`), plus the runtime and
  # prebuilt libsqlite3.a. Skip only the dummy wrapper crate `libkumi_deps-*`.
  : > "$work/files"
  for dep in "$cache"/deps/*/; do
    key=$(basename "$dep")
    (cd "$cache" && find "deps/$key/target/release/deps" -name "lib*.rlib" ! -name "libkumi_deps-*" -type f) >> "$work/files"
  done
  (cd "$cache" && find rt \( -name '*.rlib' -o -name '*.so' -o -name '*.dylib' \) -type f) >> "$work/files"
  if [ -d "$cache/sqlite" ]; then
    (cd "$cache" && find sqlite -name 'libsqlite3.a' -type f) >> "$work/files"
  fi
  LC_ALL=C sort -u "$work/files" -o "$work/files"
  grep -q '/librusqlite-' "$work/files" && grep -q '^rt/' "$work/files" || { echo "release.sh: the cache does not hold the compiled SQLite and runtime after a build" >&2; exit 1; }
  while IFS= read -r f; do
    mkdir -p "$pre/$(dirname "$f")"
    cp "$cache/$f" "$pre/$f"
    printf 'file %s %s\n' "$(sha256_of "$pre/$f")" "$f" >> "$pre/MANIFEST"
  done < "$work/files"
  # Proof before it ships: with nothing but this prebuilt cache, both plain and FTS5 apps
  # are tested and built again, and nothing is compiled for the machine.
  mkdir -p "$work/cache2"
  chmod 700 "$work/cache2"  # a cache is one user's alone: kumi refuses one that others can write to
  cp -R "$pre" "$work/cache2/prebuilt"
  # Simulate upgrading over local Cargo builds of both recipes. Their crate
  # hashes differ from the shipped libraries, so neither can back the shipped rt.
  for dep in "$pre"/deps/*/; do
    local_dep="$work/cache2/deps/$(basename "$dep")"
    mkdir -p "$local_dep"
    printf %s 00000000000000000000000000000000 > "$local_dep/deps.fp"
    : > "$local_dep/ok"
  done
  started=$(date +%s)
  (
    cd "$work/app/probe"
    rm -rf .kumi
    KUMI_CACHE="$work/cache2" "$work/$name/kumi" test 2>&1
    KUMI_CACHE="$work/cache2" "$work/$name/kumi" build --release 2>&1
    cd "$work/app/probe_fts"
    rm -rf .kumi
    KUMI_CACHE="$work/cache2" "$work/$name/kumi" test 2>&1
    KUMI_CACHE="$work/cache2" "$work/$name/kumi" build --release 2>&1
  ) > "$work/proof" || { cat "$work/proof" >&2; echo "release.sh: the prebuilt cache does not work on the machine that made it" >&2; exit 1; }
  if grep -q -e 'building SQLite' -e 'prebuilt cache' "$work/proof"; then
    cat "$work/proof" >&2
    echo "release.sh: the prebuilt cache was not used on the machine that made it" >&2
    exit 1
  fi
  echo "release.sh: the same first run with the prebuilt cache: $(( $(date +%s) - started )) s"
  parchive="$out/v$version/$name-prebuilt.tar.gz"
  tar -czf "$parchive" -C "$work" prebuilt
  printf '%s  %s\n' "$(sha256_of "$parchive")" "$name-prebuilt.tar.gz" > "$parchive.sha256"
fi

printf '%s\n' "$version" > "$out/LATEST"

# Also emit the GitHub-Releases / `kumi self-update` layout alongside `v<version>/`:
#   download/v<version>/kumi-<os>-<arch>.tar.gz  (binary at archive root)
#   download/v<version>/SHA256SUMS               (merged across targets)
#   latest/download/kumi-<os>-<arch>.tar.gz + SHA256SUMS
platform=""
case "$target" in
  x86_64-unknown-linux-gnu) platform="linux-x86_64" ;;
  aarch64-unknown-linux-gnu) platform="linux-aarch64" ;;
  aarch64-apple-darwin) platform="macos-aarch64" ;;
  x86_64-apple-darwin) platform="macos-x86_64" ;;
esac
if [ -n "$platform" ]; then
  dl_dir="$out/download/v$version"
  latest_dl="$out/latest/download"
  mkdir -p "$dl_dir"
  su_name="kumi-$platform.tar.gz"
  su_archive="$dl_dir/$su_name"
  tar -czf "$su_archive" -C "$work/$name" kumi LICENSE LICENSE-MIT LICENSE-APACHE CHANGELOG.md
  su_sum="$(sha256_of "$su_archive")"
  sums="$dl_dir/SHA256SUMS"
  if [ -f "$sums" ]; then
    grep -v "  $su_name\$" "$sums" > "$sums.tmp" || true
    mv "$sums.tmp" "$sums"
  fi
  printf '%s  %s\n' "$su_sum" "$su_name" >> "$sums"
  LC_ALL=C sort -u "$sums" -o "$sums"
  chmod 644 "$sums"
  # Case-insensitive filesystems (e.g. macOS APFS) treat `LATEST` and `latest` as the same entry,
  # so only mirror into `latest/download/` when `$out/latest` is not already a regular file.
  if [ ! -f "$out/latest" ]; then
    mkdir -p "$latest_dl"
    cp "$su_archive" "$latest_dl/$su_name"
    cp "$sums" "$latest_dl/SHA256SUMS"
  fi
fi

echo "release.sh: kumi $version for $target"
for f in "$out/v$version/$name"*; do
  printf '  %8s KB  %s\n' "$(( $(wc -c < "$f") / 1024 ))" "$f"
done
echo "  LATEST says $version"
echo "At run time the command needs rustc and cargo (1.98 or newer) and a C compiler."
if [ "$prebuilt" = 1 ]; then
  echo "The prebuilt cache is used only with exactly: $(rustc -vV | sed -n 1p), on $target."
fi
