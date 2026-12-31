#!/bin/sh
# The type check of the whole project. --bun runs the compiler's launcher with Bun, so the project needs no Node.
set -eu
cd "$(dirname "$0")"
exec bun --bun run tsc --noEmit
