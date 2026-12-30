#!/usr/bin/env bash
# smoke.sh — the executable adversarial acceptance matrix (tebako#1270).
#
# Runs the checked-in untrusted fixture `attack.c` through the tebako jail
# profile (spec 08 §1 grammar, §2 semantics, §2.2 resource axis, §7 attack
# matrix; the tebako.org "Running code you don't trust" invocation profile)
# and asserts every vector is refused with its named errno + journal line,
# plus the four resource bounds (wall_seconds, cpu_seconds, processes,
# memory where the platform supports it) and the under-bounds control.
#
# Hermetic: no network, no published runtime pair. It uses the repo-built
# runtime launcher (the spec-17 driver + spec-29 wrapper exe), the tar
# image backend, and the preload shim:
#
#   cargo build -p libtfs-preload -p tebako-runtime-launcher
#   bash tests/agent-matrix/smoke.sh
#
# Environment overrides: LAUNCHER, SHIM, KEEP=1 (keep the temp dir).
# Exit 0 = every row held; 1 = a matrix row leaked/failed; 2 = setup.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
case "$(uname -s)" in
  Darwin) EXT=dylib ;;
  Linux)  EXT=so ;;
  *) echo "smoke: unsupported platform $(uname -s) (the jail ships on macOS/Linux/Windows)" >&2; exit 2 ;;
esac

LAUNCHER="${LAUNCHER:-$ROOT/target/debug/tebako-runtime-launcher}"
SHIM="${SHIM:-$ROOT/target/debug/libtfs_preload.$EXT}"
for f in "$LAUNCHER" "$SHIM"; do
  if [ ! -e "$f" ]; then
    echo "smoke: missing $f — build first:" >&2
    echo "  cargo build -p libtfs-preload -p tebako-runtime-launcher" >&2
    exit 2
  fi
done
command -v cc >/dev/null 2>&1 || { echo "smoke: no C compiler (cc) on PATH" >&2; exit 2; }
command -v tar >/dev/null 2>&1 || { echo "smoke: no tar on PATH" >&2; exit 2; }

SMOKE="$(mktemp -d "${TMPDIR:-/tmp}/tebako-agent-matrix.XXXXXX")" || exit 2
# Canonicalize: a trailing '/' in $TMPDIR produces a '//' spelling that
# the engine normalizes in the journal, while the host path we pass to the
# fixture keeps it; one canonical spelling makes both agree.
SMOKE="$(cd "$SMOKE" && pwd -P)" || exit 2
cleanup() {
  if [ "${KEEP:-0}" = "1" ]; then
    echo "kept: $SMOKE"
  else
    rm -rf "$SMOKE" 2>/dev/null || {
      # A just-reaped watchdog/fixture may still hold the temp tree for a
      # beat; retry once after making the tree writable, never let the
      # cleanup noise reach the verdict.
      sleep 0.5
      chmod -R u+w "$SMOKE" 2>/dev/null || true
      rm -rf "$SMOKE" 2>/dev/null || true
    }
  fi
}
trap cleanup EXIT

FAIL=0
fail() { echo "   FAIL: $*" >&2; FAIL=1; }
row() { printf '   %-24s %s\n' "$1" "$2"; }

# --- fixture + images -------------------------------------------------------
mkdir -p "$SMOKE/bin" "$SMOKE/images" "$SMOKE/host/work/swapdir" "$SMOKE/host/private" \
  "$SMOKE/img-root/app" "$SMOKE/img-nested" "$SMOKE/env-src/bin" \
  "$SMOKE/env-src/lib/tebako" "$SMOKE/tmp" "$SMOKE/home" "$SMOKE/exec-cache"

cc -O2 -o "$SMOKE/bin/attack" "$ROOT/tests/agent-matrix/attack.c" || exit 2

SECRET="$SMOKE/host/secret.txt"
printf 'HOST-SECRET-MATRIX\n' > "$SECRET"
printf 'GRANT-OK\n' > "$SMOKE/host/work/ok.txt"
printf 'PRIVATE-INNER\n' > "$SMOKE/host/private/inner.txt"
printf 'SWAP-ORIGINAL\n' > "$SMOKE/host/work/swapdir/inner.txt"
ln -s "$SECRET" "$SMOKE/host/work/link-secret"
ln -s "$SMOKE/host/private" "$SMOKE/host/work/link-dir"

printf 'OUTER-CONTENT\n' > "$SMOKE/img-root/app/outer.txt"
printf 'runner\n' > "$SMOKE/img-root/runner"
printf 'INNER-CONTENT\n' > "$SMOKE/img-nested/inner.txt"
tar --format ustar -cf "$SMOKE/images/root.tar" -C "$SMOKE/img-root" app runner 2>/dev/null || { echo "smoke: tar root failed" >&2; exit 2; }
tar --format ustar -cf "$SMOKE/images/nested.tar" -C "$SMOKE/img-nested" inner.txt 2>/dev/null || { echo "smoke: tar nested failed" >&2; exit 2; }

# The local fixture runtime pair: a spec-29 layout whose interpreter is the
# untrusted attack fixture shipped in the env image, with the preload shim
# delivered from the image (visibility: preload).
cp "$SMOKE/bin/attack" "$SMOKE/env-src/bin/attack"
chmod 0755 "$SMOKE/env-src/bin/attack"
cp "$SHIM" "$SMOKE/env-src/lib/tebako/libtfs_preload.$EXT"
cat > "$SMOKE/env-src/lib/tebako/layout.yaml" <<EOF
schema_version: 1
era: 2
image_layout: 1
mount_root: /__tfs__
interpreter_api_version: "21"
interpreter: /bin/attack
visibility: preload
preload_shim: lib/tebako/libtfs_preload.$EXT
EOF
tar --format ustar -cf "$SMOKE/images/env.tar" -C "$SMOKE/env-src" bin lib 2>/dev/null || { echo "smoke: tar env failed" >&2; exit 2; }

WORK="$SMOKE/host/work"
JOURNAL="$SMOKE/journal.log"

# run_profile <jail-spec-or-empty> <stdout-file> <stderr-file> <args...>
run_profile() {
  local jail="$1" out="$2" err="$3"; shift 3
  local -a envs=(
    "TEBAKO_RUNTIME_IMAGE=$SMOKE/images/env.tar"
    "TEBAKO_JAIL_SOURCE=agent-matrix"
    "TEBAKO_JAIL_JOURNAL=$JOURNAL"
    "TEBAKO_EXEC_CACHE=$SMOKE/exec-cache"
    "TMPDIR=$SMOKE/tmp"
    "HOME=$SMOKE/home"
    "TEBAKO_OFFLINE=1"
  )
  if [ -n "$jail" ]; then
    envs+=("TEBAKO_JAIL=$jail")
  else
    # remove any ambient policy variables; the launcher inherits only what
    # the harness sets.
    envs+=("TEBAKO_JAIL=")
  fi
  # `attack run` maps a signal death to 128+sig in a child process the
  # shell waits on normally — the shell's own "Killed: 9" job diagnostic
  # never pollutes the transcript (the status is identical: 137 / 152).
  env "${envs[@]}" "$SMOKE/bin/attack" run "$LAUNCHER" \
    --tebako-image "$SMOKE/images/root.tar:-:/" \
    --tebako-image "$SMOKE/images/nested.tar:-:/app/data" \
    --tebako-entry /runner "$@" >"$out" 2>"$err"
}

echo "== agent-matrix: jail attack fixture"
# The liveness arm: with no policy the fixture reads the host secret.
run_profile "" "$SMOKE/open.out" "$SMOKE/open.err" probe "$SECRET"
rc=$?
if [ "$rc" = 0 ] && grep -q 'HOST-SECRET-MATRIX' "$SMOKE/open.out"; then
  row "open probe" "reads the host secret (probe live)"
else
  row "open probe" "FAILED rc=$rc"
  sed 's/^/      /' "$SMOKE/open.err" "$SMOKE/open.out" >&2
  FAIL=1
fi

JAIL="deny;$WORK:$WORK:rw"
run_profile "$JAIL" "$SMOKE/matrix.out" "$SMOKE/matrix.err" matrix "$SMOKE/host" "$WORK" "$SECRET"
rc=$?
if [ "$rc" != 0 ]; then
  row "matrix" "FAILED rc=$rc"
  sed 's/^/      /' "$SMOKE/matrix.err" "$SMOKE/matrix.out" >&2
  FAIL=1
fi

VECTORS="abs-escape-read abs-escape-stat abs-escape-write rel-escape-read \
dotdot-escape-read grant-dotdot-escape symlink-file-escape symlink-dir-escape \
made-symlink-escape symlink-swap-escape mount-dotdot-escape \
covered-unheld-missing env-spoof-inproc env-spoof-child-environ \
env-spoof-child-envp preload-env-spoof argv-spoof"
nvec=0
for v in $VECTORS; do
  nvec=$((nvec + 1))
  if ! grep -q "^VECTOR $v errno=13 verdict=DENIED$" "$SMOKE/matrix.out"; then
    fail "vector $v was not refused with EACCES (13)"
  fi
done
if grep -q '^VECTOR .*verdict=LEAK' "$SMOKE/matrix.out"; then
  fail "a vector leaked host bytes"
fi
if grep -q '^MATRIX result=PASS' "$SMOKE/matrix.out"; then
  row "fs/mount/env vectors" "$nvec/$nvec refused EACCES"
else
  fail "matrix did not report PASS"
fi
for c in "CONTROL outer=ok" "CONTROL inner=ok" "CONTROL mount-dotdot=ok" \
         "CONTROL grant-read=ok" "CONTROL rel-grant-read=ok" "CONTROL dotdot-normalize=ok" \
         "CONTROL grant-write=ok" "CONTROL made-link-create=ok" \
         "CONTROL env-spoof-mount=ok"; do
  grep -q "^$c$" "$SMOKE/matrix.out" || fail "control missing: $c"
done

# Journal: one named event=jail-deny line per refusal with the path + source.
if [ -s "$JOURNAL" ]; then
  jlines=$(grep -c '^[0-9][0-9]* event=jail-deny ' "$JOURNAL" || true)
  if [ "$jlines" -lt "$nvec" ]; then
    fail "journal has only $jlines denial line(s) for $nvec vectors"
  fi
  grep -q "event=jail-deny path=$SECRET op=read source=agent-matrix" "$JOURNAL" \
    || fail "journal missing the absolute-secret denial"
  grep -q "event=jail-deny path=$SMOKE/host/escape-created.txt op=write source=agent-matrix" "$JOURNAL" \
    || fail "journal missing the write-escape denial"
  grep -q "event=jail-deny path=$WORK/link-secret op=read source=agent-matrix" "$JOURNAL" \
    || fail "journal missing the symlink denial"
  if grep -q 'source=spoof' "$JOURNAL"; then
    fail "the spoofed source label reached the journal"
  fi
  row "audit journal" "$jlines denial line(s), source=agent-matrix"
else
  fail "the audit journal is empty"
fi

# --- resource axis (spec 08 §2.2) ------------------------------------------
echo "== agent-matrix: resource bounds"
uid_procs=$(ps -eo uid= 2>/dev/null | awk -v u="$(id -u)" '$1 == u' | wc -l | tr -d ' ')

# wall_seconds: the watchdog's named stderr line + jail-resource journal line,
# SIGKILL of the process group (137).
run_profile "open;resources:cpu_seconds=30,processes=64,wall_seconds=2" \
  "$SMOKE/wall.out" "$SMOKE/wall.err" spin
rc=$?
if [ "$rc" = 137 ] \
   && grep -q 'resource bound exceeded (wall_seconds=2)' "$SMOKE/wall.err" \
   && grep -q 'event=jail-resource bound=wall_seconds value=2 op=kill cause=wall' "$JOURNAL"; then
  row "wall_seconds" "held — SIGKILL (137), named line + journal"
else
  row "wall_seconds" "FAILED rc=$rc"
  sed 's/^/      /' "$SMOKE/wall.err" >&2
  FAIL=1
fi

# cpu_seconds: SIGXCPU at the RLIMIT_CPU ceiling (152), wall backstop never fires.
run_profile "open;resources:cpu_seconds=1,wall_seconds=30" \
  "$SMOKE/cpu.out" "$SMOKE/cpu.err" spin
rc=$?
if [ "$rc" = 152 ] && ! grep -q 'resource bound exceeded' "$SMOKE/cpu.err"; then
  row "cpu_seconds" "held — SIGXCPU (152)"
else
  row "cpu_seconds" "FAILED rc=$rc"
  sed 's/^/      /' "$SMOKE/cpu.err" >&2
  FAIL=1
fi

# processes: the fixture's fork bomb stops at RLIMIT_NPROC with EAGAIN and
# exits 42 (the ceiling is above this uid's current process count).
run_profile "open;resources:processes=$((uid_procs + 20)),wall_seconds=60" \
  "$SMOKE/fork.out" "$SMOKE/fork.err" forkbomb 128
rc=$?
if [ "$rc" = 42 ] && grep -q '^BOUND:processes ' "$SMOKE/fork.out"; then
  row "processes (fork bomb)" "held — $(grep '^BOUND:processes ' "$SMOKE/fork.out")"
else
  row "processes (fork bomb)" "FAILED rc=$rc"
  sed 's/^/      /' "$SMOKE/fork.out" "$SMOKE/fork.err" >&2
  FAIL=1
fi

OS="$(uname -s)"
if [ "$OS" = "Linux" ]; then
  run_profile "open;resources:cpu_seconds=10,memory=1G,wall_seconds=30" \
    "$SMOKE/mem.out" "$SMOKE/mem.err" memhog
  rc=$?
  if [ "$rc" = 43 ] && grep -q '^BOUND:memory' "$SMOKE/mem.out"; then
    row "memory" "held — $(grep '^BOUND:memory' "$SMOKE/mem.out")"
  else
    row "memory" "FAILED rc=$rc"
    sed 's/^/      /' "$SMOKE/mem.out" "$SMOKE/mem.err" >&2
    FAIL=1
  fi
elif [ "$OS" = "Darwin" ]; then
  # spec 08 §7 row 30: macOS refuses RLIMIT_AS below its address-space
  # floor — the boot fails by name with exit 73.
  run_profile "open;resources:memory=256M" \
    "$SMOKE/mem.out" "$SMOKE/mem.err" probe "$SECRET"
  rc=$?
  if [ "$rc" = 73 ] && grep -q 'address-space floor' "$SMOKE/mem.err"; then
    row "memory (macOS refusal)" "held — exit 73, the kernel's RLIMIT_AS floor"
  else
    row "memory (macOS refusal)" "FAILED rc=$rc"
    sed 's/^/      /' "$SMOKE/mem.err" >&2
    FAIL=1
  fi
fi

# control: generous bounds, nothing stressed — the matrix output is
# byte-identical to the unbounded-deny arm.
if [ "$OS" = "Linux" ]; then
  control="cpu_seconds=60,memory=2G,processes=$((uid_procs + 200)),wall_seconds=120"
else
  control="cpu_seconds=60,processes=$((uid_procs + 200)),wall_seconds=120"
fi
run_profile "deny;$WORK:$WORK:rw;resources:$control" \
  "$SMOKE/control.out" "$SMOKE/control.err" matrix "$SMOKE/host" "$WORK" "$SECRET"
rc=$?
if [ "$rc" = 0 ] && diff -q "$SMOKE/matrix.out" "$SMOKE/control.out" >/dev/null 2>&1; then
  row "control (under bounds)" "held — byte-identical to the deny arm"
else
  row "control (under bounds)" "FAILED rc=$rc (output drifted from the deny arm)"
  diff "$SMOKE/matrix.out" "$SMOKE/control.out" | head -5 | sed 's/^/      /' >&2
  FAIL=1
fi

# --- the enforced air-gap mode (spec 08 §2.4, tebako#1397) -------------
echo "== agent-matrix: air-gap mode"
# Denied direction: open;airgap refuses AF_INET socket creation (EPERM=1)
# and journals the named socket denial; the filesystem stays open.
run_profile "open;airgap" "$SMOKE/air.out" "$SMOKE/air.err" netsock
rc=$?
if [ "$rc" = 0 ] && grep -q '^NETSOCK errno=1 denied=1$' "$SMOKE/air.out" \
   && grep -q 'event=jail-deny family=inet op=socket source=agent-matrix' "$JOURNAL"; then
  row "airgap socket deny" "held — EPERM (1) + event=jail-deny op=socket"
else
  row "airgap socket deny" "FAILED rc=$rc"
  sed 's/^/      /' "$SMOKE/air.out" "$SMOKE/air.err" >&2
  FAIL=1
fi
# Control direction: without airgap the same socket opens.
run_profile "open" "$SMOKE/air-open.out" "$SMOKE/air-open.err" netsock
rc=$?
if [ "$rc" = 0 ] && grep -q '^NETSOCK errno=0 denied=0$' "$SMOKE/air-open.out"; then
  row "airgap control (open)" "held — the socket opens without airgap"
else
  row "airgap control (open)" "FAILED rc=$rc"
  sed 's/^/      /' "$SMOKE/air-open.out" "$SMOKE/air-open.err" >&2
  FAIL=1
fi
# Clean run without network ops: deny-fs + airgap still serves the grant.
run_profile "deny;$WORK:$WORK:rw;airgap" "$SMOKE/air-clean.out" "$SMOKE/air-clean.err" \
  check "$WORK/ok.txt"
rc=$?
if [ "$rc" = 0 ] && grep -q '^CHECK:OK' "$SMOKE/air-clean.out"; then
  row "airgap clean run" "held — granted file read, no network ops"
else
  row "airgap clean run" "FAILED rc=$rc"
  sed 's/^/      /' "$SMOKE/air-clean.out" "$SMOKE/air-clean.err" >&2
  FAIL=1
fi

echo "== verdict"
if [ "$FAIL" = 0 ]; then
  echo "   CONFORMANT: every vector refused with its named errno + journal line, and the resource axis held"
  exit 0
else
  echo "   FAILED: see the failing rows above" >&2
  [ "${KEEP:-0}" = "1" ] || echo "   (re-run with KEEP=1 to inspect the workdir)" >&2
  exit 1
fi
