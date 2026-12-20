#!/usr/bin/env bash
# profile-run.sh — one sandboxed tool call through the documented
# tebako agent-sandbox invocation profile (tebako.org/docs/guides/
# untrusted-code): deny jail + workdir rw grant + the four consumption
# bounds (cpu_seconds / memory on Linux / processes / wall_seconds).
#
# Hermetic local fixture: uses the repo-built runtime launcher + preload
# shim + tar images (the tar backend is the driver's built-in read-only
# backend). For an installed shimmed payload the same
# profile is one env line:
#
#   TEBAKO_JAIL="deny;$work:$work:rw;resources:..." <tool> <args...>
#
# Usage: profile-run.sh <workdir> <mode> [args...]
#   Modes are the attack fixture's: check <file> | matrix <host-root>
#   <grant-dir> <secret> | forkbomb [max] | spin | memhog | probe <file>.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
case "$(uname -s)" in
  Darwin) EXT=dylib; RESOURCES="" ;;
  Linux)  EXT=so;    RESOURCES=",memory=512M" ;;
  *) echo "profile-run: unsupported platform $(uname -s)" >&2; exit 2 ;;
esac

LAUNCHER="${LAUNCHER:-$ROOT/target/debug/tebako-runtime-launcher}"
SHIM="${SHIM:-$ROOT/target/debug/libtfs_preload.$EXT}"
for f in "$LAUNCHER" "$SHIM"; do
  if [ ! -e "$f" ]; then
    echo "profile-run: missing $f — build first:" >&2
    echo "  cargo build -p libtfs-preload -p tebako-runtime-launcher" >&2
    exit 2
  fi
done
command -v tar >/dev/null 2>&1 || { echo "profile-run: no tar on PATH" >&2; exit 2; }

if [ "$#" -lt 2 ]; then
  echo "usage: profile-run.sh <workdir> <mode> [args...]" >&2
  exit 64
fi
WORK_ARG="$1"; shift
mkdir -p "$WORK_ARG" || exit 2
WORK="$(cd "$WORK_ARG" && pwd -P)"

CACHE="${TEBAKO_AGENT_CACHE:-$ROOT/target/agent-matrix-profile}"
mkdir -p "$CACHE/bin" "$CACHE/images" "$CACHE/tmp" "$CACHE/home" "$CACHE/exec-cache" \
  "$CACHE/img-root/app" "$CACHE/img-nested" "$CACHE/env-src/bin" \
  "$CACHE/env-src/lib/tebako"

cc -O2 -o "$CACHE/bin/attack" "$ROOT/tests/agent-matrix/attack.c" || exit 2
printf 'OUTER-CONTENT\n' > "$CACHE/img-root/app/outer.txt"
printf 'runner\n' > "$CACHE/img-root/runner"
printf 'INNER-CONTENT\n' > "$CACHE/img-nested/inner.txt"
if [ "${TEBAKO_AGENT_REBUILD:-0}" = "1" ] || [ ! -f "$CACHE/images/root.tar" ]; then
  tar --format ustar -cf "$CACHE/images/root.tar" -C "$CACHE/img-root" app runner || exit 2
  tar --format ustar -cf "$CACHE/images/nested.tar" -C "$CACHE/img-nested" inner.txt || exit 2
fi
if [ "${TEBAKO_AGENT_REBUILD:-0}" = "1" ] || [ ! -f "$CACHE/images/env.tar" ] \
   || [ "$SHIM" -nt "$CACHE/images/env.tar" ] \
   || [ "$ROOT/tests/agent-matrix/attack.c" -nt "$CACHE/images/env.tar" ]; then
  cp "$CACHE/bin/attack" "$CACHE/env-src/bin/attack"
  chmod 0755 "$CACHE/env-src/bin/attack"
  cp "$SHIM" "$CACHE/env-src/lib/tebako/libtfs_preload.$EXT"
  cat > "$CACHE/env-src/lib/tebako/layout.yaml" <<EOF
schema_version: 1
era: 2
image_layout: 1
mount_root: /__tfs__
interpreter_api_version: "21"
interpreter: /bin/attack
visibility: preload
preload_shim: lib/tebako/libtfs_preload.$EXT
EOF
  tar --format ustar -cf "$CACHE/images/env.tar" -C "$CACHE/env-src" bin lib || exit 2
fi

JOURNAL="${TEBAKO_JAIL_JOURNAL:-$CACHE/journal.log}"
JAIL="deny;$WORK:$WORK:rw;resources:cpu_seconds=60${RESOURCES},processes=64,wall_seconds=300"

TEBAKO_RUNTIME_IMAGE="$CACHE/images/env.tar" \
TEBAKO_JAIL="$JAIL" \
TEBAKO_JAIL_SOURCE="agent-profile" \
TEBAKO_JAIL_JOURNAL="$JOURNAL" \
TEBAKO_OFFLINE=1 \
TEBAKO_EXEC_CACHE="$CACHE/exec-cache" \
TEBAKO_HOME="$CACHE/home" \
TMPDIR="$CACHE/tmp" \
HOME="$CACHE/home" \
  "$LAUNCHER" \
    --tebako-image "$CACHE/images/root.tar:-:/" \
    --tebako-image "$CACHE/images/nested.tar:-:/app/data" \
    --tebako-entry /runner "$@"
