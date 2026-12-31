#!/bin/sh
# Downloads what this implementation runs on, once, into a folder outside the repository
# (KUMI_BENCH_TOOLS, by default ~/.cache/kumi-bench-tools), each file pinned to a version
# and checked against its SHA-256:
#   FrankenPHP 1.14.1, the glibc build for Linux (one binary: PHP 8.6.0 with its extensions, and the web server)
#   Composer 2.11.3
#   php.ini-production of PHP 8.6.0
# Nothing is installed system-wide. Needs curl and sha256sum.
set -eu
tools="${KUMI_BENCH_TOOLS:-$HOME/.cache/kumi-bench-tools}"

fetch() { # folder, file, url, sha256
  if [ -f "$tools/$1/$2" ] && echo "$4  $tools/$1/$2" | sha256sum -c --status; then return; fi
  mkdir -p "$tools/$1"
  curl -fsSL -o "$tools/$1/$2.part" "$3"
  echo "$4  $tools/$1/$2.part" | sha256sum -c --status || { echo "$3: the checksum is not $4" >&2; exit 1; }
  mv "$tools/$1/$2.part" "$tools/$1/$2"
}

case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) build=x86_64 sum=64c71bcba54c7f3ba92d2194d42166d9ab17e387f74bf1256655f3dcbbe4c0df ;;
  *) echo "get-runtime.sh pins FrankenPHP for Linux on x86_64 only; set FRANKENPHP to a FrankenPHP 1.14.1 binary on this system" >&2; exit 1 ;;
esac
fetch frankenphp-1.14.1 frankenphp "https://github.com/php/frankenphp/releases/download/v1.14.1/frankenphp-linux-$build-gnu" "$sum"
chmod +x "$tools/frankenphp-1.14.1/frankenphp"
fetch composer-2.11.3 composer.phar https://getcomposer.org/download/2.11.3/composer.phar 04f8b003da4e3a2459056591fbfebd02b4dc3e5adeb158616b90cf55a65113ec
fetch php-ini-8.6.0 php.ini-production https://raw.githubusercontent.com/php/php-src/php-8.6.0/php.ini-production 4f4da45214ba31fe238849ea6e1da6a6adaafb7302ddc3af8f75797d41d55bca
