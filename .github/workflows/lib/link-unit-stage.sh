#!/bin/bash
# link-unit-stage.sh — stage the v2 link unit for one POSIX release leg:
# bridge the pre-installed squashfs tree into the shape the closure
# harvest expects, run tools/stage_link_unit with --skip-build (the libs
# were built by the leg's own build step), and tar the result.
#
# Required env: VERSION (tag minus v), PLATFORM (tebako platform id).
# Optional: TARGET (rust triple — when set, the leg built with --target
# and the tool must be told; unset = the cargo default-target layout
# target/release, e.g. the musl leg's no---target build),
# SQFS_SYS_VCPKG_INSTALLED_DIR.
set -euo pipefail

TARGET="${TARGET:-}"
build_dir="target/release"
target_args=()
if [ -n "$TARGET" ]; then
  build_dir="target/$TARGET/release"
  target_args=(--target "$TARGET")
fi

# sqfs-sys short-circuits its own vcpkg install when
# SQFS_SYS_VCPKG_INSTALLED_DIR points at a serialized pre-install
# (parallel build scripts would otherwise race dwarfs-t-sys on the
# vcpkg-root lock) — its <out>/vcpkg_installed then stays empty, and the
# harvest's <sqfs-out>/vcpkg_installed/{*-static,*-linux-musl}/lib glob
# finds no libsquashfs.a (run 30745532174, both macOS legs). Bridge the
# pre-installed tree into the newest sqfs-sys out dir (same newest-mtime
# pick the tool makes).
if [ -n "${SQFS_SYS_VCPKG_INSTALLED_DIR:-}" ]; then
  sqfs_out=$(ls -dt "$build_dir"/build/sqfs-sys-*/out 2>/dev/null | head -1 || true)
  if [ -z "$sqfs_out" ]; then
    echo "link-unit-stage: no sqfs-sys build under $build_dir/build (build the libs first)" >&2
    exit 64
  fi
  trip=$(basename "$SQFS_SYS_VCPKG_INSTALLED_DIR")
  if [ ! -e "$sqfs_out/vcpkg_installed/$trip/lib" ]; then
    mkdir -p "$sqfs_out/vcpkg_installed"
    ln -sfn "$SQFS_SYS_VCPKG_INSTALLED_DIR" "$sqfs_out/vcpkg_installed/$trip"
    echo "link-unit-stage: bridged $SQFS_SYS_VCPKG_INSTALLED_DIR -> $sqfs_out/vcpkg_installed/$trip"
  fi
fi

mkdir -p "out/link-unit-$PLATFORM"
# The exe-shape archive (spec 22 §3.6) is built by the leg before this
# script runs, into its OWN target dir (a shared one would shadow the
# injected shim's constructor-ful cdylib — tebako#951's finding). POSIX
# legs carry it; windows never does.
exe_shape_args=()
if [ -n "$TARGET" ]; then
  exe_shape_dir="target/exe-shape/$TARGET/release"
else
  exe_shape_dir="target/exe-shape/release"
fi
if [ -f "$exe_shape_dir/libtfs_preload.a" ]; then
  exe_shape_args=(--exe-shape-archive "$exe_shape_dir/libtfs_preload.a")
fi
# bash 3.2 (the macOS runners' /bin/bash) calls an empty "${array[@]}"
# unbound under set -u — the [@]+ guard expands to nothing instead.
ruby tools/stage_link_unit "out/link-unit-$PLATFORM" ${target_args[@]+"${target_args[@]}"} --skip-build ${exe_shape_args[@]+"${exe_shape_args[@]}"}

# tebako#413 floor gate: the SCOPED archives must carry no
# STB_GNU_UNIQUE definitions. The scoper's rewrite drops the SHT_GROUP
# COMDAT the binding folds through, and binutils ld < 2.35 (the
# factory's ubuntu:20.04 floor) reads a group-less UNIQUE as a STRONG
# definition — every second archive member defining the same inline is a
# "multiple definition" error (v0.1.9's libtfs.a carried 1356). arscope
# demotes them to STB_WEAK; nm prints a unique symbol as "u", so any
# survivor fails this gate before the unit ships. The closure archives
# are NOT gated: their groups survive (nothing rewrites them) and fold
# normally at any binutils. Mach-O/musl legs carry none by construction
# (nm prints no "u" type there) — the gate is a no-op, kept fail-closed.
for a in "out/link-unit-$PLATFORM/libtfs.a" "out/link-unit-$PLATFORM/libtebako_driver.a" "out/link-unit-$PLATFORM/libtfs_preload.a"; do
  [ -f "$a" ] || continue
  uniq_count=$(nm "$a" 2>/dev/null | grep -cE ' u [^ ]' || true)
  if [ "$uniq_count" != "0" ]; then
    echo "::error::link-unit-stage GATE-FAIL: $a carries $uniq_count STB_GNU_UNIQUE symbol(s) — binutils 2.34 reads group-less UNIQUE as strong (tebako#413); the scoper must demote them to weak" >&2
    exit 65
  fi
done

# The exe-shape surface gate lives in arscope itself (spec 22 §3.6): when
# --keep-symbol is passed, the scoper verifies every kept name is defined
# in the archive it just wrote and fails the stage otherwise. No nm here:
# the release profile is fat-LTO and binutils nm reads no bitcode symtab —
# an nm check is blind exactly where it matters.

# The build-time crate capture rides IN the tarball (spec 15 §8a,
# tebako#1121): emitted into the staged tree before the tar, so the
# shipped bytes carry the inventory of the crates they vendored — the
# runtime factories' exe SBOM reads it back out of the same tarball.
TARGET="$TARGET" bash .github/workflows/lib/link-unit-capture.sh "out/link-unit-$PLATFORM"

tar -czf "out/link-unit-${VERSION}-${PLATFORM}.tar.gz" -C out "link-unit-$PLATFORM"

# The tarball's sha256 fragment — finalize emits its per-asset .sha256
# sidecar from it (tebako#1323: the link-unit tarballs are released
# assets and carry their own sidecar like every other asset).
mkdir -p "fragments/frag-$PLATFORM"
if command -v sha256sum >/dev/null 2>&1; then
  sha256sum "out/link-unit-${VERSION}-${PLATFORM}.tar.gz" | cut -d' ' -f1 \
    > "fragments/frag-$PLATFORM/link-unit-$PLATFORM.sha256"
else
  shasum -a 256 "out/link-unit-${VERSION}-${PLATFORM}.tar.gz" | cut -d' ' -f1 \
    > "fragments/frag-$PLATFORM/link-unit-$PLATFORM.sha256"
fi
