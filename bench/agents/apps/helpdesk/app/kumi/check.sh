#!/bin/sh
set -eu
cd "$(dirname "$0")"
exec "${KUMI:-kumi}" check
