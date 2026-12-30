#!/usr/bin/env bash
# ci/container-jail-e2e.sh — the container-jail acceptance (tebako#1398;
# docs/container-jail.md, "CI acceptance").
#
# Runs a tebako payload inside a minimal container image under the
# hardened run profile the operator guide documents — --read-only,
# --tmpfs /tmp:rw,exec, --cap-drop=ALL, --security-opt no-new-privileges,
# --network none, --pids-limit, --memory, --cpus, a non-root --user, a
# writable TEBAKO_HOME and TEBAKO_OFFLINE=1 — and asserts what the kernel
# answered through ci/container-jail-probe.c:
#
#   * the payload executes and the payload image's file is read through
#     the TFS (CJ_PAYLOAD);
#   * the run is uid 65534, CapEff is empty, no_new_privs is set;
#   * TEBAKO_HOME is writable (the store's journal/locks/tmp);
#   * a write to the container root is refused by name (EROFS);
#   * a socket connect attempt fails by name (ENETUNREACH under
#     --network none) — the outer no-network guarantee.
#
# Two libc legs, one profile:
#
#   --libc gnu   (the linux-gnu leg, ci.yml's `test` job)
#       Stitches a hermetic FAT package from the staged workspace
#       binaries — tebako-bootstrap + the carried runtime pair
#       (tebako-runtime-launcher as the runtime exe, an env image whose
#       layout.yaml declares the probe interpreter + the preload shim)
#       + a payload image — builds a minimal ubuntu:24.04 image with the
#       package as ENTRYPOINT, runs the hardened profile, and also
#       asserts the two package refusals:
#         - unsigned package under TEBAKO_REQUIRE_SIGNED=1 → exit 71
#           (EX_TEBAKO_SIGNATURE, "refusing to execute");
#         - tampered carried-runtime slot → exit 70 (EX_TEBAKO_SHA,
#           "SHA256 mismatch for the carried runtime executable").
#
#   --libc musl  (the linux-musl leg, ci.yml's `test-musl-preload` job)
#       Builds a minimal alpine:3.21 image carrying the musl preload shim
#       (staged by ci/musl-preload-smoke.sh), the payload image and the
#       musl probe as ENTRYPOINT under LD_PRELOAD + TEBAKO_TFS_MOUNTS,
#       and runs the same hardened profile + payload/guard assertions.
#       The package-binary refusals ride the gnu leg (a PR-tier musl
#       launcher build would pull the ENC/signer stack on every PR).
#
# A machine with no container runtime (docker/podman missing or the
# daemon not answering) SKIPS with a clear message and exit 0 — the
# local self-test guard. CI passes --require-runtime so a missing runtime
# is a failure there.
#
#   bash ci/container-jail-e2e.sh --libc gnu --bin-dir target/debug --require-runtime
#   bash ci/container-jail-e2e.sh --libc gnu --bin-dir target/debug --runtime podman
#   bash ci/container-jail-e2e.sh --libc musl --stage-dir ../out/container-jail-musl
#
# Options: --runtime auto|docker|podman (default auto: docker, then
# podman), --probe <path> (prebuilt probe), --keep (keep the workdir).
# Env: CJ_BASE_IMAGE overrides the base image (default ubuntu:24.04 for
# --libc gnu — the floor that carries the debug workspace binaries'
# glibc/libstdc++ — and alpine:3.21 for --libc musl).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

LIB=gnu
BIN_DIR=""
STAGE_DIR=""
PROBE=""
RUNTIME=auto
REQUIRE_RUNTIME=0
KEEP=0

usage() {
    sed -n '2,/^set -euo pipefail$/p' "${BASH_SOURCE[0]}" | sed '$d' | sed 's/^# \{0,1\}//'
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --libc) LIB="${2:?--libc needs gnu|musl}"; shift 2 ;;
        --bin-dir) BIN_DIR="${2:?--bin-dir needs a directory}"; shift 2 ;;
        --stage-dir) STAGE_DIR="${2:?--stage-dir needs a directory}"; shift 2 ;;
        --probe) PROBE="${2:?--probe needs a path}"; shift 2 ;;
        --runtime) RUNTIME="${2:?--runtime needs auto|docker|podman}"; shift 2 ;;
        --require-runtime) REQUIRE_RUNTIME=1; shift ;;
        --keep) KEEP=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "container-jail-e2e: unknown argument: $1" >&2; exit 64 ;;
    esac
done

FAIL=0
fail() { echo "container-jail-e2e: FAIL: $*" >&2; FAIL=1; }
die() { echo "container-jail-e2e: $*" >&2; exit 64; }
ok() { echo "   ok   $*"; }

case "$LIB" in
    gnu) MODE=package ;;
    musl) MODE=preload ;;
    *) die "--libc must be gnu or musl (got '$LIB')" ;;
esac

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d' ' -f1
    else
        shasum -a 256 "$1" | cut -d' ' -f1
    fi
}

absdir() { (cd "$1" && pwd); }

# --- the container runtime ------------------------------------------------
runtime_ready() {
    command -v "$1" >/dev/null 2>&1 && "$1" info >/dev/null 2>&1
}

RT=""
case "$RUNTIME" in
    docker|podman)
        runtime_ready "$RUNTIME" && RT="$RUNTIME"
        ;;
    auto)
        for cand in docker podman; do
            if runtime_ready "$cand"; then RT="$cand"; break; fi
        done
        ;;
    *) die "--runtime must be auto, docker or podman (got '$RUNTIME')" ;;
esac

if [ -z "$RT" ]; then
    msg="no container runtime available (docker/podman missing or the daemon not answering)"
    if [ "$REQUIRE_RUNTIME" = 1 ]; then
        echo "container-jail-e2e: $msg — FAIL (--require-runtime)" >&2
        exit 2
    fi
    echo "container-jail-e2e: SKIP — $msg; install docker or podman (or start the daemon) and re-run" >&2
    exit 0
fi

# The no-new-privileges spelling differs: Docker takes the boolean option
# (`no-new-privileges:true`), Podman the bare flag.
NNP_OPT=no-new-privileges
[ "$RT" = docker ] && NNP_OPT=no-new-privileges:true

WORK=$(mktemp -d "${TMPDIR:-/tmp}/container-jail-e2e.XXXXXX") || die "cannot create a work dir"
# Canonicalize: $TMPDIR often carries a trailing '/' (and /var → /private/var
# on macOS), one spelling keeps the docker build context and the image specs
# byte-identical.
WORK="$(cd "$WORK" && pwd -P)" || die "cannot resolve the work dir"
IMAGE="container-jail-e2e-${LIB}-$$"
BUILT_IMAGE=0
cleanup() {
    if [ "$BUILT_IMAGE" = 1 ]; then
        "$RT" rmi -f "$IMAGE" >/dev/null 2>&1 || true
    fi
    if [ "$KEEP" = 1 ]; then
        echo "container-jail-e2e: kept $WORK"
    else
        rm -rf "$WORK" 2>/dev/null || true
    fi
}
trap cleanup EXIT

# --- the hardened run profile (docs/container-jail.md) -------------------
# The one command every arm below runs. The writable TEBAKO_HOME is a
# tmpfs (the guide's writable volume: journal, locks, tmp) because a
# single-use CI container has no volume to reuse. `exec` is required on
# the tmpfs mounts: the loader materializes the runtime executable under
# TEBAKO_HOME and the runtime launcher its interpreter under the exec
# directory (/tmp by default), then execs them — and Docker's tmpfs
# defaults to noexec.
run_hardened() {
    "$RT" run --rm \
        --read-only \
        --tmpfs /tmp:rw,exec \
        --tmpfs /run \
        --tmpfs /var/lib/tebako:rw,exec,mode=1777 \
        --user 65534:65534 \
        --cap-drop=ALL \
        --security-opt "$NNP_OPT" \
        --network none \
        --pids-limit 256 \
        --memory 512m \
        --cpus 2 \
        -e TEBAKO_HOME=/var/lib/tebako \
        -e TEBAKO_OFFLINE=1 \
        "$@"
}

# Assert the probe transcript of the positive hardened run.
assert_profile() { # <transcript> <rc>
    local out="$1" rc="$2"
    if [ "$rc" != 0 ]; then
        fail "the hardened run exited $rc (want 0)"
        printf '%s\n' "$out" | sed 's/^/      /' >&2
        return
    fi
    printf '%s\n' "$out" | sed 's/^/   | /'
    check '^CJ_UID uid=65534 euid=65534 gid=65534$' \
        "non-root --user 65534:65534"
    check '^CJ_CAPEFF 0+$' \
        "--cap-drop=ALL (CapEff empty)"
    check '^CJ_NNP 1$' \
        "--security-opt no-new-privileges (no_new_privs set)"
    check '^CJ_PAYLOAD path=/app/greeting\.txt errno=0 name=OK text=CONTAINER-JAIL-PAYLOAD-OK$' \
        "the payload image's file is read through the TFS"
    check '^CJ_HOME_WRITE path=/var/lib/tebako/cj-probe-write\.txt errno=0 name=OK readback=CONTAINER-JAIL-HOME-OK$' \
        "TEBAKO_HOME is writable (journal/locks/tmp)"
    check '^CJ_ROOTFS_WRITE path=/cj-rootfs-probe errno=30 name=EROFS$' \
        "--read-only rootfs refuses a write by name (EROFS)"
    check '^CJ_NET_CONNECT host=192\.0\.2\.1 port=443 errno=[0-9]+ name=(ENETUNREACH|EHOSTUNREACH|EACCES|EPERM)$' \
        "--network none: the socket attempt fails by name"
    check '^CJ_PROBE done$' \
        "the probe ran every check"
}

check() { # <regex> <description>  (reads OUT)
    if printf '%s\n' "$OUT" | grep -qE -- "$1"; then
        ok "$2"
    else
        fail "$2 (want a line matching: $1)"
    fi
}

# =========================================================================
# linux-gnu: the stitched fat package as the image ENTRYPOINT
# =========================================================================
stage_package_leg() {
    [ -n "$BIN_DIR" ] || die "--libc gnu needs --bin-dir (e.g. target/debug)"
    BIN_DIR="$(absdir "$BIN_DIR")"
    for b in tebako-bootstrap tebako-pkg tebako-runtime-launcher; do
        [ -x "$BIN_DIR/$b" ] || die "missing $BIN_DIR/$b — build the workspace first (cargo build --workspace)"
    done
    [ -f "$BIN_DIR/libtfs_preload.so" ] || die "missing $BIN_DIR/libtfs_preload.so — build the workspace first (cargo build --workspace)"

    if [ -n "$PROBE" ]; then
        PROBE="$(cd "$(dirname "$PROBE")" && pwd)/$(basename "$PROBE")"
    else
        command -v "${CC:-cc}" >/dev/null 2>&1 || die "no C compiler (cc) on PATH — pass --probe"
        "${CC:-cc}" -O2 -o "$WORK/probe" "$ROOT/ci/container-jail-probe.c" \
            || die "cannot compile the probe fixture"
        PROBE="$WORK/probe"
    fi

    # The env image: layout.yaml names the probe as the interpreter and the
    # preload shim in-image (the spec-29 layout the spec-17 driver reads).
    mkdir -p "$WORK/env/bin" "$WORK/env/lib/tebako" "$WORK/payload" "$WORK/stage"
    cp "$PROBE" "$WORK/env/bin/probe"
    chmod 0755 "$WORK/env/bin/probe"
    cp "$BIN_DIR/libtfs_preload.so" "$WORK/env/lib/tebako/libtfs_preload.so"
    chmod 0755 "$WORK/env/lib/tebako/libtfs_preload.so"
    cat > "$WORK/env/lib/tebako/layout.yaml" <<'EOF'
schema_version: 1
era: 2
image_layout: 1
mount_root: /__tfs__
interpreter_api_version: "21"
interpreter: /bin/probe
visibility: preload
preload_shim: lib/tebako/libtfs_preload.so
EOF

    # The payload image: the marker file the probe reads through the VFS and
    # the entry token the driver resolves against the first mount (/app).
    printf 'CONTAINER-JAIL-PAYLOAD-OK\n' > "$WORK/payload/greeting.txt"
    printf 'entry\n' > "$WORK/payload/probe-entry"

    # tar (ustar) images: the tar backend preserves the interpreter's exec
    # bit (the zip backend pins files to 0644) and the driver sniffs the
    # format from the slot's magic.
    tar --format ustar -cf "$WORK/env.tar" -C "$WORK/env" bin lib \
        || die "cannot write the env image"
    tar --format ustar -cf "$WORK/payload.tar" -C "$WORK/payload" greeting.txt probe-entry \
        || die "cannot write the payload image"

    cp "$BIN_DIR/tebako-runtime-launcher" "$WORK/launcher"
    cp "$WORK/launcher" "$WORK/launcher-tampered"
    printf 'TAMPER' >> "$WORK/launcher-tampered"

    local sha_exe sha_env sha_payload
    sha_exe="$(sha256_of "$WORK/launcher")"
    sha_env="$(sha256_of "$WORK/env.tar")"
    sha_payload="$(sha256_of "$WORK/payload.tar")"

    # The L2 package manifest: one entry on slot 0 (the payload image at
    # /app), the carried two-slot runtime pair in the lock (slot 1 = the
    # runtime exe, slot 2 = the env image — tebako press's self-contained
    # shape, spec 19 §6.1), pinned by digest.
    cat > "$WORK/package-manifest.yaml" <<EOF
schema_version: 1
package:
  name: container-jail
  version: 0.0.0
  producer:
    tool: tebako-cli
    tool_version: 0.0.0
  created: "2026-01-01T00:00:00Z"
entries:
  - name: container-jail
    slot: 0
    entrypoint: /probe-entry
    runtime_ref: "ruby@3.3.7;tebako=9.9.9;image"
mounts:
  - slot: 0
    point: /app
    mode: exclusive
lock:
  runtime:
    version: "3.3.7"
    carry: true
    exe:
      slot: 1
      sha256: "$sha_exe"
    image:
      slot: 2
      sha256: "$sha_env"
  slices:
    - name: container-jail
      version: "0.0.0"
      carry: true
      slot: 0
      mount: /app
      sha256: "$sha_payload"
  spawned: []
EOF
    echo "== stitch the fat package (bootstrap + carried runtime pair + payload) =="
    "$BIN_DIR/tebako-pkg" bundle \
        --bootstrap "$BIN_DIR/tebako-bootstrap" \
        --image "$WORK/payload.tar:/app" \
        --image "$WORK/launcher" \
        --image "$WORK/env.tar" \
        --package-manifest "$WORK/package-manifest.yaml" \
        --runtime-ref "ruby@3.3.7;tebako=9.9.9;image" \
        --launcher-abi 1 \
        --exact-mounts \
        -o "$WORK/stage/container-jail" || die "tebako-pkg bundle failed"
    # The tampered twin: the SAME lock pins, a launcher slot with extra
    # trailing bytes — the carried-runtime sha256 refusal arm.
    "$BIN_DIR/tebako-pkg" bundle \
        --bootstrap "$BIN_DIR/tebako-bootstrap" \
        --image "$WORK/payload.tar:/app" \
        --image "$WORK/launcher-tampered" \
        --image "$WORK/env.tar" \
        --package-manifest "$WORK/package-manifest.yaml" \
        --runtime-ref "ruby@3.3.7;tebako=9.9.9;image" \
        --launcher-abi 1 \
        --exact-mounts \
        -o "$WORK/stage/container-jail-tampered" || die "tebako-pkg bundle (tampered) failed"
    chmod 0755 "$WORK/stage/container-jail" "$WORK/stage/container-jail-tampered"

    local base="${CJ_BASE_IMAGE:-ubuntu:24.04}"
    {
        echo "FROM $base"
        cat <<'EOF'
COPY container-jail /usr/local/bin/container-jail
COPY container-jail-tampered /usr/local/bin/container-jail-tampered
ENV TEBAKO_HOME=/var/lib/tebako \
    TEBAKO_OFFLINE=1 \
    CJ_ROOTFS_PROBE_PATH=/cj-rootfs-probe
ENTRYPOINT ["/usr/local/bin/container-jail"]
EOF
    } > "$WORK/stage/Dockerfile"
}

run_package_leg() {
    local out rc
    echo "== build the minimal image ($RT, ${CJ_BASE_IMAGE:-ubuntu:24.04}) =="
    "$RT" build -t "$IMAGE" "$WORK/stage" || die "$RT build failed"
    BUILT_IMAGE=1

    echo "== hardened run: the package as the container ENTRYPOINT =="
    set +e
    out="$(run_hardened "$IMAGE" 2>&1)"
    rc=$?
    set -e
    OUT="$out"
    assert_profile "$out" "$rc"

    echo "== refusal arm: unsigned package under TEBAKO_REQUIRE_SIGNED=1 =="
    if [ "$FAIL" = 0 ]; then
        set +e
        out="$(run_hardened -e TEBAKO_REQUIRE_SIGNED=1 "$IMAGE" 2>&1)"
        rc=$?
        set -e
        if [ "$rc" = 71 ] \
            && printf '%s\n' "$out" | grep -qF 'TEBAKO_REQUIRE_SIGNED=1' \
            && printf '%s\n' "$out" | grep -qF 'refusing to execute'; then
            ok "unsigned refusal is the named EX_TEBAKO_SIGNATURE (71)"
        else
            fail "unsigned refusal exited $rc (want 71 with the named refusing-to-execute message)"
            printf '%s\n' "$out" | sed 's/^/      /' >&2
        fi
    fi

    echo "== refusal arm: tampered carried-runtime slot =="
    if [ "$FAIL" = 0 ]; then
        set +e
        out="$(run_hardened --entrypoint /usr/local/bin/container-jail-tampered "$IMAGE" 2>&1)"
        rc=$?
        set -e
        if [ "$rc" = 70 ] \
            && printf '%s\n' "$out" | grep -qF 'SHA256 mismatch for the carried runtime executable'; then
            ok "tampered carried-runtime slot is the named EX_TEBAKO_SHA (70)"
        else
            fail "tampered refusal exited $rc (want 70 with the named SHA256-mismatch message)"
            printf '%s\n' "$out" | sed 's/^/      /' >&2
        fi
    fi
}

# =========================================================================
# linux-musl: the runtime-pair shape — the musl preload shim + payload
# image + the probe as ENTRYPOINT
# =========================================================================
stage_preload_leg() {
    [ -n "$STAGE_DIR" ] || die "--libc musl needs --stage-dir (ci/musl-preload-smoke.sh stages it)"
    STAGE_DIR="$(absdir "$STAGE_DIR")"
    for f in probe libtfs_preload.so; do
        [ -f "$STAGE_DIR/$f" ] || die "missing $STAGE_DIR/$f — run the alpine build (ci/musl-preload-smoke.sh) first"
    done
    command -v zip >/dev/null 2>&1 || die "zip is required for the payload image"

    mkdir -p "$WORK/payload" "$WORK/stage"
    printf 'CONTAINER-JAIL-PAYLOAD-OK\n' > "$WORK/payload/greeting.txt"
    printf 'entry\n' > "$WORK/payload/probe-entry"
    (cd "$WORK/payload" && zip -q -r "$WORK/payload.zip" .) || die "cannot write the payload image"

    cp "$WORK/payload.zip" "$WORK/stage/payload.zip"
    cp "$STAGE_DIR/probe" "$WORK/stage/probe"
    cp "$STAGE_DIR/libtfs_preload.so" "$WORK/stage/libtfs_preload.so"
    chmod 0755 "$WORK/stage/probe"
    chmod 0644 "$WORK/stage/libtfs_preload.so"
    {
        echo "FROM ${CJ_BASE_IMAGE:-alpine:3.21}"
        cat <<'EOF'
COPY libtfs_preload.so /opt/cj/libtfs_preload.so
COPY payload.zip /opt/cj/payload.zip
COPY probe /opt/cj/probe
ENV LD_PRELOAD=/opt/cj/libtfs_preload.so \
    TEBAKO_TFS_MOUNTS=/opt/cj/payload.zip:/app \
    TEBAKO_HOME=/var/lib/tebako \
    TEBAKO_OFFLINE=1 \
    CJ_ROOTFS_PROBE_PATH=/cj-rootfs-probe
ENTRYPOINT ["/opt/cj/probe"]
EOF
    } > "$WORK/stage/Dockerfile"
}

run_preload_leg() {
    local out rc
    echo "== build the minimal image ($RT, ${CJ_BASE_IMAGE:-alpine:3.21}) =="
    "$RT" build -t "$IMAGE" "$WORK/stage" || die "$RT build failed"
    BUILT_IMAGE=1

    echo "== hardened run: the musl preload shim + payload image =="
    set +e
    out="$(run_hardened "$IMAGE" 2>&1)"
    rc=$?
    set -e
    OUT="$out"
    assert_profile "$out" "$rc"
}

echo "== container-jail acceptance (libc=$LIB mode=$MODE runtime=$RT) =="
if [ "$MODE" = package ]; then
    stage_package_leg
    run_package_leg
else
    stage_preload_leg
    run_preload_leg
fi

if [ "$FAIL" = 0 ]; then
    echo "CONTAINER-JAIL OK (libc=$LIB mode=$MODE runtime=$RT)"
    exit 0
fi
echo "CONTAINER-JAIL FAILED (libc=$LIB mode=$MODE)" >&2
exit 1
