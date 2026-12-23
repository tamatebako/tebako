#!/usr/bin/env bash
# The real-packaged TEBAKO_PACKAGE_PATH acceptance (tamatebako/tebako#1304,
# spec 17 section 2.4). Builds three small self-contained packages with the
# released tebako CLI and the released runtime pair, exercises the contract
# end to end, and hands the captured outputs to check.rb.
#
# Environment:
#   TEBAKO_BIN       path to the tebako CLI binary (required)
#   RUNTIME_VERSION  the tebako link-unit version of the runtime (required)
#   RUBY_VERSION     the ruby language version of the runtime (required)
#   PROOF_EXT        the package suffix ("" on POSIX, ".exe" on windows)
#   PROOF_DIR        the scratch directory (default: $PWD)

set -euo pipefail

: "${TEBAKO_BIN:?TEBAKO_BIN is required}"
: "${RUNTIME_VERSION:?RUNTIME_VERSION is required}"
: "${RUBY_VERSION:?RUBY_VERSION is required}"
EXT="${PROOF_EXT:-}"
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
WORK="${PROOF_DIR:-$PWD}"

mkdir -p "$WORK/pkg" "$WORK/home"
WORK=$(cd "$WORK" && pwd)
export TEBAKO_HOME="$WORK/home"
case "$(uname -s)" in
  MINGW* | MSYS* | CYGWIN*) TEBAKO_HOME=$(cygpath -w "$TEBAKO_HOME") ;;
esac
export TEBAKO_HOME

# No inherited value may reach any of these boots: the driver derives the
# value from the handoff, never from the environment.
unset TEBAKO_PACKAGE_PATH

press() {
  local root=$1 out=$2 out_arg=$2
  # press appends the platform executable suffix itself on windows
  [ -n "$EXT" ] && out_arg="${out%$EXT}"
  echo "=== press $root -> $out"
  "$TEBAKO_BIN" press -r "$root" -e main.rb \
    -R "$RUBY_VERSION" --tebako-version "$RUNTIME_VERSION" \
    -m self-contained -o "$out_arg"
}

run_capture() {
  local out=$1
  shift
  echo "=== run $* -> $out"
  if ! "$@" >"$out" 2>&1; then
    echo "command failed: $*"
    cat "$out"
    exit 1
  fi
}

press "$HERE/app" "$WORK/pkg/slovoklad$EXT"
press "$HERE/inner" "$WORK/pkg/inner$EXT"
press "$HERE/app2" "$WORK/pkg/v2$EXT"
cp "$WORK/pkg/slovoklad$EXT" "$WORK/pkg/update$EXT"

run_capture "$WORK/normal.out" "$WORK/pkg/slovoklad$EXT"

if [ -z "$EXT" ]; then
  ln -sf "$WORK/pkg/slovoklad$EXT" "$WORK/pkg/link$EXT"
else
  W=$(cygpath -w "$WORK/pkg/slovoklad$EXT")
  L=$(cygpath -w "$WORK/pkg/link$EXT")
  powershell -NoProfile -Command \
    "New-Item -ItemType SymbolicLink -Path '$L' -Target '$W' | Out-Null"
fi
run_capture "$WORK/symlink.out" "$WORK/pkg/link$EXT"

run_capture "$WORK/child.out" "$WORK/pkg/slovoklad$EXT" --child-env
run_capture "$WORK/inner-alone.out" "$WORK/pkg/inner$EXT"
run_capture "$WORK/nested.out" "$WORK/pkg/slovoklad$EXT" --nested "$WORK/pkg/inner$EXT" "$WORK/nested-inner.out"

# Managed-run absence: the engine surface boots the runtime directly with
# no package image, so the driver sets the variable to the empty string.
export TEBAKO_RUBY_VERSION="$RUBY_VERSION"
run_capture "$WORK/managed.out" \
  "$TEBAKO_BIN" run ruby -e \
  'print "PKG=" + ENV["TEBAKO_PACKAGE_PATH"].inspect'

# Update-replacement smoke: run v1, replace the file at the reported path
# with v2, run again.
run_capture "$WORK/update-v1.out" "$WORK/pkg/update$EXT"
mv -f "$WORK/pkg/v2$EXT" "$WORK/pkg/update$EXT"
run_capture "$WORK/update-v2.out" "$WORK/pkg/update$EXT"

ruby "$HERE/check.rb" "$WORK" "$EXT"
