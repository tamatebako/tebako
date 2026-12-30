#!/usr/bin/env bash
# ci/sealed-network.sh — the sealed-network air-gap proof (tebako#1166;
# hermeticity arc's item 3): a machine with NO network dispatches a real
# payload from a warm cache — and a SYSCALL-LEVEL audit proves the run
# attempted zero network egress, not merely that it survived.
#
# The proof is two docker phases and one independent auditor. The seal
# is airtight by construction — phase 2's namespace HAS no network
# (`--network none`), so a smuggled fetch cannot succeed. But "the run
# passed" alone would not prove the run never TRIED: a rescue-and-
# fallback (the stale-registry serve, a lazy-mount cache hit after a
# failed probe) would pass silently while attempting egress. So every
# sealed arm runs under strace and its capture is audited:
#
#   phase 1 (networked): fetch the tebako CLI release assets (each
#     sha256-verified against the release's own sidecar), `tebako
#     install metanorma` — install seeds the payload's requires-closure
#     AND warms the entrypoint's own runtime (spec 07's chain, spec 16
#     §3.3/§6): the store is complete the moment install returns. Then
#     `tebako bundle metanorma --archive tar.gz` (spec 16 §6's
#     pre-seeded store), and ONE warm dispatch with TEBAKO_OFFLINE=1 —
#     the offline cache-only mode fails closed on any missing entry, so
#     the warm dispatch is a proof that install alone readied the store,
#     not a fetch dressed as warmup: the machine the air-gap claim
#     serves ran the payload before it went dark. Then stage the strace
#     binary (apt --download-only + dpkg-deb extract, dependencies
#     included, so it runs in the pristine sealed container).
#
#   phase 2 (`--network none`): three arms, every one traced with
#     `strace -f -e trace=%network,execve` and graded by
#     ci/sealed-network-audit.sh:
#       selftest — the audit proves its own teeth BEFORE it may
#         certify: a forced /dev/tcp connect (blocked by the namespace
#         with ENETUNREACH, but the ATTEMPT is in the capture) must read
#         red; a trace that never shows its subject must read vacuous;
#         a clean trace must read green. A rotten audit fails the leg.
#       lean — `metanorma compile` from the phase-1 store with
#         TEBAKO_OFFLINE=1: the shim → bootstrap → cache → runtime
#         dispatch path, fail-closed (a cache miss is a named error,
#         not a fetch).
#       bundle — the same compile from the unpacked bundle's own store
#         (the arc's acceptance shape: a pre-seeded store, no day-1
#         fetch), TEBAKO_OFFLINE=1 as well.
#     Any egress attempt in any capture = red. The traces, the phase
#     logs, and the audit summaries are left in out/sealed-network/.
#
# The workload is `metanorma compile -t iso -x xml --no-install-fonts
# --continue-without-fonts`: the arc's acceptance gate was always the
# ISO XML. The PDF leg is out of this cell's question twice over — it
# spawns the store's JVM into mn2pdf, which needs host fontconfig a
# pristine image does not carry, and metanorma 1.18.9's fontist layer
# otherwise shells out to `git` for its formulas repo on a cold
# fontist home (the payload's own network habit, not the dispatch
# chain's — and exactly the kind of egress this audit exists to name
# when it is IN scope). With installs off, the workload has NO
# legitimate network reason: any attempt the trace shows is
# unambiguous.
#
# Why strace and not a packet capture: a namespace without a route
# drops an attempt before the wire (ENETUNREACH at connect leaves no
# packets), so a pcap can show "nothing left" while the payload tried
# its hardest. The syscall layer sees the attempt either way — and it
# sees the product's OWN fetch machinery (resolver, lazy byte source)
# and the payload's libc sockets with the same eyes, including a raw
# syscall(2) that bypasses the interposed libc surface (spec 08 §5's
# named caveat — the audit matches both arches' socket-family numbers).
#
# Platform: the seal is the namespace, not the arch. The host arch
# picks the docker platform (arm64 host → linux/arm64 + the
# linux-gnu-arm64 assets; x86_64 → linux/amd64 + linux-gnu-x86_64) so
# strace runs NATIVE — under qemu-user emulation strace's syscall
# decode is garbage (the audit's vacuity guard then fails the leg LOUD;
# it can never false-green). SEALED_PLATFORM overrides.
#
# What this leg does NOT claim: the jail's fs/network policy matrix is
# ci/jail-conformance.sh's cell, and the arc's uncovered vectors (`..`
# escape out of a grant, case folding, alternate data streams, TOCTOU
# on materialization, the per-probe CPU ceiling) stay named there and
# in the arc — this proof covers exactly one cell: with no network at
# all, a warm-cache dispatch and a real workload attempt zero egress.
#
# Requires: docker. Honest failure, never a silent skip: docker absent
# or the daemon down exits 2 with the reason named.
#
#   ci/sealed-network.sh [metanorma-version]
#   env: TEBAKO_CLI_VERSION (default v2.8.89), SEALED_PLATFORM
#        (default: host arch), MN_VERSION (alternative to the arg)

set -euo pipefail

MN_VERSION="${1:-${MN_VERSION:-}}"
TEBAKO_CLI_VERSION="${TEBAKO_CLI_VERSION:-v2.8.89}"
export MN_VERSION TEBAKO_CLI_VERSION
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="$ROOT/out/sealed-network"
IMAGE=debian:12-slim

case "${SEALED_PLATFORM:-}" in
  "")
    case "$(uname -m)" in
      arm64|aarch64) SEALED_PLATFORM=linux/arm64 ;;
      x86_64|amd64)  SEALED_PLATFORM=linux/amd64 ;;
      *) echo "sealed-network: unmapped host arch $(uname -m) — set SEALED_PLATFORM=linux/amd64|linux/arm64" >&2; exit 2 ;;
    esac
    ;;
  linux/arm64|linux/amd64) ;;
  *) echo "sealed-network: SEALED_PLATFORM must be linux/amd64 or linux/arm64 (got '$SEALED_PLATFORM')" >&2; exit 2 ;;
esac
case "$SEALED_PLATFORM" in
  linux/arm64) ASSET_PLATFORM=linux-gnu-arm64 ;;
  linux/amd64) ASSET_PLATFORM=linux-gnu-x86_64 ;;
esac
export ASSET_PLATFORM

if ! docker info > /dev/null 2>&1; then
  echo "sealed-network: the docker daemon does not answer — start it and re-run" >&2
  exit 2
fi

rm -rf "$WORK"
mkdir -p "$WORK"

# The compile fixture, owned here so phase 1's warm run and both sealed
# arms compile byte-identical input.
cat > "$WORK/fixture.adoc" <<'EOF'
= Sealed
Author
:nodoc:
:novalid:
:no-isobib:

== Scope

A sealed network compiles.
EOF

# The inner scripts are FILES, not nested quoting: the phase-1 false
# green (an inner single-quoted script truncated by an apostrophe in
# the fixture) is the lesson — heredocs carry no inner-quote hazard.
cat > "$WORK/phase1.sh" <<'EOF'
set -euxo pipefail
apt-get update -qq && apt-get install -y -qq curl ca-certificates > /dev/null
cd /work
# The bundle verb copies the CLI tool set from beside the running exe
# (spec 16 §6: a partial set is a named error) — fetch all four, each
# sha256-verified against the release sidecar.
for tool in tebako tebako-shim tfs tebako-pkg; do
  curl -fsSL --retry 10 --retry-delay 8 --retry-all-errors -o "$tool" "https://github.com/tamatebako/tebako/releases/download/${TEBAKO_CLI_VERSION}/${tool}-${TEBAKO_CLI_VERSION#v}-${ASSET_PLATFORM}"
  curl -fsSL --retry 10 --retry-delay 8 --retry-all-errors -o "$tool.sha256" "https://github.com/tamatebako/tebako/releases/download/${TEBAKO_CLI_VERSION}/${tool}-${TEBAKO_CLI_VERSION#v}-${ASSET_PLATFORM}.sha256"
  echo "$(cut -d" " -f1 "$tool.sha256")  $tool" | sha256sum -c -
  chmod +x "$tool"
done
export TEBAKO_HOME=/work/home
./tebako add-registry tfs:github:tebako-packages/metanorma
# The sealed phase's auditor: strace from the matching debian debs.
# `--download-only` pulls the package plus every dependency the base
# image lacks (amd64's strace links libunwind8; arm64's links libc
# only — apt's own resolution is the arch-correct answer, a hand-list
# would drift), and the extracted tree runs in the pristine
# --network none container with no apt. Staged EARLY: a later step's
# failure must not leave the work dir without the auditor. The
# phase-2 container is the same pristine image, so exactly the same
# dep set is missing there and the extracted tree covers it.
mkdir -p /work/tools/debs/partial /work/tools/root
apt-get install -y -qq --download-only -o Dir::Cache::Archives=/work/tools/debs strace
for deb in /work/tools/debs/*.deb; do dpkg-deb -x "$deb" /work/tools/root; done
# The debs are consumed by the extraction — and apt's debs/partial is
# mode 700 root, unreadable to the CI artifact upload (the container
# is root; the upload runs as the host user). Leave neither behind.
rm -rf /work/tools/debs
# The extracted deps are not on the loader's default path — the staged
# tree is only found via LD_LIBRARY_PATH (arm64's strace deb ships no
# libs at all, so this resolves empty there, which env tolerates).
STRACE_LIB="$(ls -d /work/tools/root/usr/lib/*-linux-gnu 2> /dev/null | head -1 || true)"
env LD_LIBRARY_PATH="$STRACE_LIB" /work/tools/root/usr/bin/strace -V
target="metanorma"
[ -n "$MN_VERSION" ] && target="metanorma@$MN_VERSION"
# A pinned payload must pin the DISPATCH too: the shim's version chain
# (TEBAKO_<TOOL>_VERSION -> .tebako-tools.yaml -> config defaults ->
# registry default) otherwise resolves the registry default — which is
# not the version installed above — and refuses by name (exit 65).
[ -n "$MN_VERSION" ] && export TEBAKO_METANORMA_VERSION="$MN_VERSION"
./tebako install "$target"
./tebako bundle "$target" --output /work/bundle --archive tar.gz
ls -la /work/bundle
# The entrypoint's OWN runtime (spec 07 §2, spec 16 §3.3/§6): install
# warms it itself in the era that carries the fix — the warm dispatch
# then runs under TEBAKO_OFFLINE=1 (cache-or-named-error), proving
# install alone readied the store. A CLI release predating the fix
# still stages only the requires-closure (java/python); it falls back
# LOUD to the first-dispatch warm (the pre-era behavior) so the leg
# stays honest rather than red on an old pinned default — the strict
# gate arms automatically on the release that ships the fix.
warm_compile() {
  metanorma compile -t iso -x xml sealed.adoc \
    --agree-to-terms --no-install-fonts --continue-without-fonts
}
if find /work/home/runtimes -maxdepth 2 -name '*ruby*.tfs' | grep -q .; then
  echo "entrypoint runtime warmed by install (spec 16 §3.3)"
  warm_offline=1
else
  echo "note: this CLI predates install-time entrypoint-runtime warming — warming via first dispatch (pre-era)" >&2
  warm_offline=0
fi
export PATH="/work/home/shims:/work:$PATH"
mkdir -p /work/warm && cd /work/warm
cp /work/fixture.adoc sealed.adoc
if [ "$warm_offline" = "1" ]; then
  TEBAKO_OFFLINE=1 warm_compile
else
  warm_compile
fi
grep -qE '^<metanorma .*flavor="iso"' sealed.xml
cd /work
EOF

cat > "$WORK/phase2.sh" <<'EOF'
set -euxo pipefail
# The sealed phases dispatch the same pinned payload the warm phase
# installed (see phase1's TEBAKO_METANORMA_VERSION note).
[ -n "${MN_VERSION:-}" ] && export TEBAKO_METANORMA_VERSION="$MN_VERSION"
STRACE_BIN=/work/tools/root/usr/bin/strace
STRACE_LIB="$(ls -d /work/tools/root/usr/lib/*-linux-gnu 2> /dev/null | head -1 || true)"
# The auditor's own deps (amd64's strace links libunwind8) live in the
# staged tree: LD_LIBRARY_PATH lets strace itself load, and strace's
# `-E LD_LIBRARY_PATH` strips the variable back out of the TRACEE's
# environment — the subject under audit runs with the pristine
# container's env, never the auditor's.
STRACE="env LD_LIBRARY_PATH=$STRACE_LIB $STRACE_BIN -E LD_LIBRARY_PATH"
AUDIT="bash /ci/sealed-network-audit.sh"
# --seccomp-bpf is not optional: without the kernel pre-filter strace
# ptrace-stops at EVERY syscall, and the runtime boot's VFS file traffic
# turns a ~1 minute compile into a ~20 minute one (measured on this
# branch's probe: 15+ min killed vs 56 s traced vs 49 s bare). The
# traced set (%network, execve) still stops exactly the same.
STRACE_OPTS="--seccomp-bpf -f -s 256 -e trace=%network,execve"
# The dispatch's own runtime exe is the liveness pattern every real arm
# must show: a capture without its execve never traced the subject.
SUBJECT='tebako-runtime-'

# The audit grades a captured run; the selftest pins its three verdicts
# before any arm may be certified — a rotten audit fails the leg here,
# never certifies below.
check_red() { # <want-rc> <trace> <pattern> <label>
  local want="$1" trace="$2" pattern="$3" label="$4" rc
  set +e
  $AUDIT "$trace" "$pattern" "$label"
  rc=$?
  set -e
  if [ "$rc" -ne "$want" ]; then
    echo "sealed-network: SELFTEST FAIL[$label] — the audit answered rc=$rc, expected $want; the audit cannot certify" >&2
    exit 1
  fi
}

# Each arm's PATH is built from the BASE path only — never from the
# previous arm's, or a bundle shim that failed would silently fall
# through to the lean store and "pass" from the wrong cache. The
# provenance asserts below read the store prefix straight off the
# trace's execve lines.
BASE_PATH="$PATH"

echo "== selftest: the audit's teeth, inside the seal"
$STRACE $STRACE_OPTS -o /work/trace-selftest-clean.log bash -c 'true'
check_red 0 /work/trace-selftest-clean.log 'bash' selftest-clean
check_red 2 /work/trace-selftest-clean.log 'no-such-subject' selftest-vacuity
# The forced-egress control: bash's /dev/tcp connect. The namespace
# answers ENETUNREACH — the bytes never leave — but the ATTEMPT is in
# the capture, and the audit must read it red (rc 1, not the vacuous
# 2: the attempt was seen, named, and failed).
timeout 10 $STRACE $STRACE_OPTS -o /work/trace-selftest-egress.log \
  bash -c 'echo x > /dev/tcp/203.0.113.1/443' 2>/dev/null || true
check_red 1 /work/trace-selftest-egress.log 'bash' selftest-egress
echo "SEALED-SELFTEST-OK"

# The fixture rides ONE file written by the outer script (no inner
# quoting anywhere — the phase-1 false green was an apostrophe
# truncating a nested script): a minimal ISO-flavoured document (the
# feedstock smoke shape — nodoc/novalid/no-isobib keep the compile
# offline and fast, which the seal demands anyway).
write_fixture() { # <dir>
  mkdir -p "$1"
  cp /work/fixture.adoc "$1/sealed.adoc"
}

echo "== arm lean: the warm store, TEBAKO_OFFLINE=1, under strace"
export TEBAKO_HOME=/work/home
export TEBAKO_OFFLINE=1
export PATH="/work/home/shims:$BASE_PATH"
write_fixture /work/arm-lean
cd /work/arm-lean
timeout 1800 $STRACE $STRACE_OPTS -o /work/trace-lean.log \
  metanorma compile -t iso -x xml sealed.adoc \
    --agree-to-terms --no-install-fonts --continue-without-fonts
ls -la sealed.xml
grep -qE '^<metanorma .*flavor="iso"' sealed.xml
$AUDIT /work/trace-lean.log "$SUBJECT" lean
grep -qE 'execve\("/work/home/' /work/trace-lean.log || {
  echo "sealed-network: the lean arm's trace names no exec from /work/home — the dispatch did not run from the warm store" >&2
  exit 1
}
echo "SEALED-LEAN-OK"

echo "== arm bundle: the pre-seeded store, TEBAKO_OFFLINE=1, under strace"
cd /work
mkdir -p /work/tree
tar -xzf bundle.tar.gz -C /work/tree
# The tree root is wherever BUNDLE.yaml sits in the archive (the
# packer's own descriptor is the anchor, never a guessed prefix).
bundle_yaml="$(find /work/tree -maxdepth 3 -name BUNDLE.yaml | head -1)"
[ -n "$bundle_yaml" ] || { echo "no BUNDLE.yaml in the archive — the bundle is malformed"; exit 1; }
tree="$(dirname "$bundle_yaml")"
export TEBAKO_HOME="$tree/home"
export PATH="$tree/home/shims:$tree/bin:$BASE_PATH"
write_fixture /work/arm-bundle
cd /work/arm-bundle
timeout 1800 $STRACE $STRACE_OPTS -o /work/trace-bundle.log \
  metanorma compile -t iso -x xml sealed.adoc \
    --agree-to-terms --no-install-fonts --continue-without-fonts
ls -la sealed.xml
grep -qE '^<metanorma .*flavor="iso"' sealed.xml
$AUDIT /work/trace-bundle.log "$SUBJECT" bundle
grep -qE "execve\(\"$tree/" /work/trace-bundle.log || {
  echo "sealed-network: the bundle arm's trace names no exec from $tree — the dispatch did not run from the bundle store" >&2
  exit 1
}
echo "SEALED-BUNDLE-OK"
EOF

echo "== phase 1: warm the store + bundle (networked, $SEALED_PLATFORM)"
docker run --rm --platform "$SEALED_PLATFORM" \
  -v "$WORK:/work" -w /work \
  -e TEBAKO_CLI_VERSION -e MN_VERSION -e ASSET_PLATFORM \
  "$IMAGE" bash /work/phase1.sh 2>&1 | tee "$WORK/phase1.log"

echo "== phase 2: the sealed run (--network none — no route exists)"
docker run --rm --platform "$SEALED_PLATFORM" --network none \
  -v "$WORK:/work" -v "$ROOT/ci:/ci:ro" -w /work \
  -e MN_VERSION \
  "$IMAGE" bash /work/phase2.sh 2>&1 | tee "$WORK/phase2.log"

# The verdict is the markers, never the exit code alone: an inner
# script truncated by a quoting slip exits 0 without proving anything
# (the phase-1 false green). pipefail keeps a docker failure fatal;
# the greps name a false green.
for marker in SEALED-SELFTEST-OK SEALED-LEAN-OK SEALED-BUNDLE-OK; do
  grep -q "$marker" "$WORK/phase2.log" || {
    echo "sealed-network: the sealed run never printed $marker — the arm did not prove itself (the transcript: $WORK/phase2.log)" >&2
    exit 1
  }
done

echo "sealed-network: PROOF GREEN — selftest + lean + bundle, zero egress attempts in a networkless namespace (traces: $WORK/trace-*.log)"
