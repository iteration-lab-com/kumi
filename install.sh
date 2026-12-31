#!/bin/sh
# Install the kumi command.
#
#   curl -fsSL https://getkumi.dev/install.sh | sh
#
# It finds this machine's platform, fetches the newest release for it, checks the archive
# against its checksum, and puts `kumi` in ~/.local/bin (or $KUMI_HOME/bin). It runs
# nothing it downloads and prints what else you need (Rust and a C compiler).
# The checksum tells a broken download from a whole one. It is fetched from the same place
# as the archive, so it does not prove who made the release.
#
# Settings (environment):
#   KUMI_RELEASES     where releases live (default: GitHub Releases for iteration-lab-com/kumi)
#   KUMI_LATEST_URL   where the newest version's number is read from
#                     (default: GitHub Releases latest/download/LATEST, or $KUMI_RELEASES/LATEST when KUMI_RELEASES is set)
#   KUMI_VERSION      install this version instead of the newest
#   KUMI_HOME         install to $KUMI_HOME/bin instead of ~/.local/bin
#   KUMI_PREBUILT=0   do not fetch the prebuilt cache
#   KUMI_CACHE        kumi's cache folder, if you moved it (default: ~/.cache/kumi)
set -eu

# Where releases live: GitHub Releases by default, or any web/file:// folder laid out as
# tools/release.sh writes it (LATEST, and v<version>/kumi-<version>-<target>.tar.gz with
# its .sha256 beside it). Passing KUMI_RELEASES="" explicitly disables the default.
DEFAULT_RELEASES="https://github.com/iteration-lab-com/kumi/releases/download"
DEFAULT_LATEST_URL="https://github.com/iteration-lab-com/kumi/releases/latest/download/LATEST"
RELEASES="${KUMI_RELEASES-$DEFAULT_RELEASES}"
if [ -n "${KUMI_LATEST_URL+x}" ]; then
  LATEST_URL="$KUMI_LATEST_URL"
elif [ -n "${KUMI_RELEASES+x}" ]; then
  LATEST_URL=""
else
  LATEST_URL="$DEFAULT_LATEST_URL"
fi

say() { printf '%s\n' "$*"; }
fail() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }

case "${1:-}" in
  -h|--help) sed -n '2,19p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
  "") ;;
  *) fail "unknown argument \`$1\` (see --help)" ;;
esac

[ -n "$RELEASES" ] || fail "no place to fetch releases from is set.
  fix: KUMI_RELEASES=<url or file:///path of a release folder> sh install.sh
       (to build from a clone instead: cargo install --path crates/kumi)"
RELEASES=${RELEASES%/}
[ -n "$LATEST_URL" ] || LATEST_URL="$RELEASES/LATEST"

# The platform, as the target a release is named by.
os=$(uname -s)
arch=$(uname -m)
case "$arch" in
  arm64|aarch64) arch=aarch64 ;;
  x86_64|amd64) arch=x86_64 ;;
esac
case "$os" in
  Darwin) target="$arch-apple-darwin" ;;
  Linux) target="$arch-unknown-linux-gnu" ;;
  *) target="" ;;
esac
target="${KUMI_TARGET:-$target}"
[ -n "$target" ] || fail "there are no releases for $os on $arch.
  fix: build it from a clone: cargo install --path crates/kumi"
case "$target" in
  .*|-*|*[!0-9A-Za-z_-]*) fail "invalid target \`$target\`" ;;
esac

# Fetch $1 to the file $2. A file:// address is copied; nothing else needs a tool but curl or wget.
fetch() {
  case "$1" in
    file://*) cp "${1#file://}" "$2" 2>/dev/null ;;
    *)
      # An https address is never answered over plain http after a redirect.
      case "$1" in https://*) only='=https' ;; *) only='=https,http' ;; esac
      if command -v curl >/dev/null 2>&1; then curl -fsSL --proto "$only" --proto-redir "$only" -o "$2" --url "$1" 2>/dev/null
      elif command -v wget >/dev/null 2>&1; then wget -q -O "$2" "$1" 2>/dev/null
      else fail "neither curl nor wget is installed, and one is needed to fetch $1"
      fi ;;
  esac
}

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | cut -d' ' -f1
  elif command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1" | cut -d' ' -f1
  else fail "neither sha256sum nor shasum is installed, so the download cannot be checked"
  fi
}

# Fetch an archive and its checksum, and stop unless they agree. $1: the file's name.
fetch_checked() {
  fetch "$base/$1" "$work/$1" || return 1
  fetch "$base/$1.sha256" "$work/$1.sha256" || fail "$base/$1 has no checksum beside it ($1.sha256), so it was not installed"
  want=$(awk '{print $1; exit}' < "$work/$1.sha256" | tr 'A-F' 'a-f')
  case "$want" in
    ""|*[!0-9a-f]*) fail "$1.sha256 does not contain a valid SHA-256 checksum, so nothing was installed" ;;
  esac
  [ "${#want}" = 64 ] || fail "$1.sha256 does not contain a valid SHA-256 checksum, so nothing was installed"
  have=$(sha256_of "$work/$1")
  [ "$want" = "$have" ] || fail "$1 does not match its checksum, so nothing was installed.
  expected $want
  got      $have
  fix: run install.sh again; if it happens twice, the release itself is damaged"
}

# Reject archives containing absolute paths or parent-directory (`..`) components before unpacking.
check_archive_paths() {
  tar -tzf "$1" > "$work/entries" 2>/dev/null || fail "$2 is not a valid tar.gz archive"
  while IFS= read -r entry; do
    case "$entry" in
      /*|..|../*|*/..|*/../*)
        fail "$2 contains an unsafe path (\`$entry\`), so nothing was installed" ;;
    esac
  done < "$work/entries"
}

work=$(mktemp -d "${TMPDIR:-/tmp}/kumi-install.XXXXXX")
trap 'rm -rf "$work"' EXIT INT TERM

version="${KUMI_VERSION:-}"
if [ -z "$version" ]; then
  fetch "$LATEST_URL" "$work/LATEST" || fail "cannot read the newest version from $LATEST_URL
  fix: check KUMI_RELEASES, or name a version: KUMI_VERSION=0.0.1 sh install.sh"
  version=$(tr -d ' \t\r\n' < "$work/LATEST")
fi
case "$version" in
  ""|.|..|.*|-*|*[!0-9A-Za-z.+-]*) fail "\`$version\` is not a version number" ;;
esac
version=${version#v}
base="$RELEASES/v$version"
name="kumi-$version-$target"

fetch_checked "$name.tar.gz" || fail "there is no kumi $version for $target at $base/$name.tar.gz
  fix: build it from a clone: cargo install --path crates/kumi"
check_archive_paths "$work/$name.tar.gz" "$name.tar.gz"
mkdir "$work/unpacked"
# Only the command is taken out of the archive, whatever else it names.
tar -xzf "$work/$name.tar.gz" -C "$work/unpacked" "$name/kumi" 2>/dev/null || true
{ [ ! -L "$work/unpacked/$name" ] && [ -f "$work/unpacked/$name/kumi" ] && [ ! -L "$work/unpacked/$name/kumi" ] && [ -s "$work/unpacked/$name/kumi" ]; } || fail "$name.tar.gz does not hold a kumi command"

bin="${KUMI_HOME:+$KUMI_HOME/bin}"
bin="${bin:-$HOME/.local/bin}"
mkdir -p "$bin"
# Written beside its place and moved there: a kumi that is running is never half replaced.
cp "$work/unpacked/$name/kumi" "$bin/.kumi.$$"
chmod 755 "$bin/.kumi.$$"
mv -f "$bin/.kumi.$$" "$bin/kumi"
say "installed kumi $version ($target) to $bin/kumi (checksum ok)"

# The prebuilt cache: SQLite and the runtime as the release compiled them, for one exact
# rustc. With that rustc here, the first run skips under a minute of compiling; otherwise the
# file is of no use, and kumi compiles as it always has.
say ""
cache="${KUMI_CACHE:-$HOME/.cache/kumi}"
if [ "${KUMI_PREBUILT:-1}" = 0 ]; then
  say "prebuilt cache: skipped (KUMI_PREBUILT=0); the first run compiles SQLite (under a minute, once)"
elif ! rustc -vV >/dev/null 2>&1; then
  say "prebuilt cache: skipped, since it is made for one exact rustc and there is none configured here yet; run install.sh again after installing Rust, or let the first run compile SQLite (under a minute, once)"
elif ! fetch_checked "$name-prebuilt.tar.gz"; then
  say "prebuilt cache: this release has none for $target; the first run compiles SQLite (under a minute, once)"
else
  check_archive_paths "$work/$name-prebuilt.tar.gz" "$name-prebuilt.tar.gz"
  mkdir "$work/pre"
  tar -xzf "$work/$name-prebuilt.tar.gz" -C "$work/pre" prebuilt
  [ -z "$(find "$work/pre" -type l 2>/dev/null)" ] || fail "$name-prebuilt.tar.gz contains a symbolic link, so it was not installed"
  theirs=$(sed -n 's/^rustc //p' "$work/pre/prebuilt/MANIFEST" 2>/dev/null || true)
  ours=$(rustc -vV 2>/dev/null | sed -n 1p || true)
  if [ -z "$theirs" ]; then
    say "prebuilt cache: skipped, the file in this release cannot be read; the first run compiles SQLite (under a minute, once)"
  elif [ "$theirs" != "$ours" ]; then
    say "prebuilt cache: skipped, it is for \`$theirs\` and the compiler here is \`$ours\`; the first run compiles SQLite (under a minute, once)"
  else
    # kumi's cache is one user's alone (mode 0700): a new one is made so, an old one is
    # left as it is, and kumi says what to do about one that others can write to.
    [ -d "$cache" ] || { mkdir -p "$cache" && chmod 700 "$cache"; }
    lib_pre="${bin%/bin}/lib/kumi/prebuilt"
    mkdir -p "$(dirname "$lib_pre")"
    rm -rf "$lib_pre"
    mv "$work/pre/prebuilt" "$lib_pre"
    say "prebuilt cache: installed to $lib_pre (checksum ok, made for $ours): the first run does not compile SQLite or the runtime"
  fi
fi

# What the command needs at run time: it compiles each app, and once SQLite, on this machine.
missing=0
say ""
say "kumi needs on this machine:"
if rust_ver=$(rustc -V 2>/dev/null) && cargo -V >/dev/null 2>&1; then
  say "  [ok]      Rust: $rust_ver (kumi needs 1.98 or newer; \`rustup update stable\` if it is older)"
elif command -v rustup >/dev/null 2>&1; then
  missing=1
  say "  [missing] Rust toolchain (rustup is installed, but no default toolchain is active)"
  say "            fix: rustup default stable"
else
  missing=1
  say "  [missing] Rust (rustc and cargo, 1.98 or newer). Get it with rustup: https://rustup.rs"
  say "            (download its installer, read it, run it; then open a new shell)"
fi
if command -v cc >/dev/null 2>&1 || command -v gcc >/dev/null 2>&1 || command -v clang >/dev/null 2>&1; then
  say "  [ok]      a C compiler: $(command -v cc || command -v gcc || command -v clang)"
else
  missing=1
  case "$os" in
    Darwin) say "  [missing] a C compiler. Get it with: xcode-select --install" ;;
    *) say "  [missing] a C compiler. Get it with: sudo apt install build-essential   (Debian, Ubuntu)"
       say "                                    or: sudo dnf install gcc               (Fedora)" ;;
  esac
fi

say ""
case ":$PATH:" in
  *":$bin:"*) ;;
  *) say "$bin is not on your PATH. Add it, for example in ~/.profile:"
     say "  export PATH=\"$bin:\$PATH\""
     say "" ;;
esac
if [ "$missing" = 1 ]; then
  say "next: install what is marked [missing] above, then: kumi init myapp"
else
  say "next: kumi init myapp   (it prints the steps to a first passing test)"
fi
