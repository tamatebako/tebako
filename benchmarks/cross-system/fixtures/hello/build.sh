#!/bin/sh
# Deterministic build step for the reproducibility probe: writes the fixture
# payload bytes to $1. Two runs must produce byte-identical output.
set -eu
out="$1"
mkdir -p "$(dirname "$out")"
cp "$(dirname "$0")/hello.sh" "$out"
