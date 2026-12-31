#!/bin/sh
# Not timed: gets what a build needs before the first one. The framework needs Rust 1.99 or later; this puts
# Rust 1.99.1 (rustc, cargo and the standard library, from the official archive, checked against its SHA-256)
# into ~/.cache/kumi-bench-tools/rust-1.99.1, installs nothing system-wide, and downloads the crates.
set -eu
cd "$(dirname "$0")"
. ./env.sh
VERSION=1.99.1
case "$(uname -m)" in
  x86_64) TARGET=x86_64-unknown-linux-gnu SHA256=231fcae47ee950621374725b5fc3b5441d2fbda2955ac45dd7dc816d8876cfe7 ;;
  *) echo "prepare.sh: add this machine's target and the SHA-256 of its Rust $VERSION archive" >&2; exit 1 ;;
esac
if ! "$RUST_HOME/bin/rustc" --version 2>/dev/null | grep -q "^rustc $VERSION "; then
  mkdir -p "$RUST_HOME/dl"
  curl -sSf -o "$RUST_HOME/dl/rust.tar.xz" "https://static.rust-lang.org/dist/rust-$VERSION-$TARGET.tar.xz"
  echo "$SHA256  $RUST_HOME/dl/rust.tar.xz" | sha256sum -c - >/dev/null
  tar -xJf "$RUST_HOME/dl/rust.tar.xz" -C "$RUST_HOME/dl"
  "$RUST_HOME/dl/rust-$VERSION-$TARGET/install.sh" --prefix="$RUST_HOME" --components="rustc,cargo,rust-std-$TARGET" --disable-ldconfig >/dev/null
  rm -rf "$RUST_HOME/dl"
fi
exec cargo fetch --locked
