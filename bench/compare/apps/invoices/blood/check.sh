#!/bin/sh
set -eu
cd "$(dirname "$0")"
. ./env.sh
mkdir -p .blood-build
exec blood check --frozen
