#!/bin/sh
# Not timed: installs Blood 0.0.25 (SHA-256 verified) into $KUMI_BENCH_TOOLS/blood-0.0.25
# and pre-fetches the locked packages into $KUMI_BENCH_TOOLS/blood-cache.
set -eu
cd "$(dirname "$0")"
. ./env.sh
VERSION=0.0.25
case "$(uname -sm)" in
  "Linux x86_64")
    HOST=linux-x86_64
    SHA256=0c5e90877eda2a174500dbe02f37b35b0c5e771a7e60919b3eb42cb517fd7e84
    ;;
  "Linux aarch64")
    HOST=linux-arm64
    SHA256=68a0dd09f4386ee8a39c4120857e015fc94afa1830ca98341bb7a0fb294b2249
    ;;
  *)
    echo "prepare.sh: unsupported platform $(uname -sm) for Blood $VERSION" >&2
    exit 1
    ;;
esac
if ! "$BLOOD_HOME/blood" --version 2>/dev/null | grep -q "^blood $VERSION "; then
  mkdir -p "$BLOOD_TOOLS"
  tmp="$(mktemp -d "$BLOOD_TOOLS/blood-dl.XXXXXX")"
  trap 'rm -rf "$tmp"' EXIT
  archive="blood-$VERSION-$HOST.tar.gz"
  curl -sSfL -o "$tmp/$archive" "https://github.com/anomalyco/blood/releases/download/v$VERSION/$archive"
  echo "$SHA256  $tmp/$archive" | sha256sum -c - >/dev/null
  mkdir -p "$tmp/unpacked"
  tar -xzf "$tmp/$archive" -C "$tmp/unpacked"
  rm -rf "$BLOOD_HOME"
  mv "$tmp/unpacked" "$BLOOD_HOME"
  rm -rf "$tmp"
  trap - EXIT
fi
mkdir -p "$BLOOD_CACHE_DIR"
chmod 0700 "$BLOOD_CACHE_DIR"
exec blood pkg fetch
