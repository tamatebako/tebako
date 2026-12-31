#!/bin/bash
# build-deb.sh — assemble the tebako .deb from the release's own Linux
# binaries (spec 54 §4). Build-time tooling: it needs `dpkg-deb` (the
# Debian build tool, never shipped inside tebako).
#
#   VERSION=2.8.113 PLATFORM=linux-gnu-x86_64 \
#     BIN_DIR=<dir of tebako-2.8.113-linux-gnu-x86_64 …> \
#     OUT_DIR=out packaging/deb/build-deb.sh
#
# Env:
#   VERSION   the bare release version (2.8.113)
#   PLATFORM  linux-gnu-x86_64 | linux-gnu-arm64 (musl legs are the
#             apk channel's; a musl platform is a named refusal here)
#   BIN_DIR   directory holding the release assets for PLATFORM
#   OUT_DIR   the output directory (default: out)
# Output: <OUT_DIR>/tebako_<VERSION>_<arch>.deb, verified afterwards
# with `dpkg-deb --info` / `--contents`.
#
# The package's trust anchors (the `.sha256` sidecar and the detached
# `.asc` arms) are the release's own — the repo's `Packages` / `Release`
# metadata (packaging/README.md, docs/distribution-channels.md) is what
# an apt client verifies.
set -euo pipefail

die() {
    echo "build-deb.sh: $*" >&2
    exit 1
}

here="$(cd "$(dirname "$0")" && pwd)"
version="${VERSION:?VERSION is required (bare, e.g. 2.8.113)}"
platform="${PLATFORM:?PLATFORM is required (linux-gnu-x86_64 | linux-gnu-arm64)}"
bin_dir="${BIN_DIR:-$here/../../out/bin}"
out_dir="${OUT_DIR:-out}"
version="${version#v}"

case "$platform" in
    linux-gnu-x86_64) arch="amd64" ;;
    linux-gnu-arm64) arch="arm64" ;;
    linux-musl-*)
        die "musl binaries ($platform) target Alpine/apk — the .deb rides the linux-gnu legs"
        ;;
    *) die "unsupported PLATFORM '$platform' (linux-gnu-x86_64 | linux-gnu-arm64)" ;;
esac

tools="tebako tfs tebako-pkg tebako-shim tebako-bootstrap"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/DEBIAN" "$stage/usr/bin"

for tool in $tools; do
    src="$bin_dir/$tool-$version-$platform"
    [ -f "$src" ] || die "missing release binary: $src"
    install -m 0755 "$src" "$stage/usr/bin/$tool"
done
preload_src="$bin_dir/libtfs_preload-$version-$platform.so"
[ -f "$preload_src" ] || die "missing release library: $preload_src (spec 16 §3.2a: the preload shim is install-lane cargo)"
install -m 0755 "$preload_src" "$stage/usr/bin/libtfs_preload.so"

installed_kb="$(du -sk "$stage/usr/bin" | awk '{ print $1 }')"
sed -e "s/@@VERSION@@/$version/g" \
    -e "s/@@ARCH@@/$arch/g" \
    -e "s/@@INSTALLED_KB@@/$installed_kb/g" \
    "$here/control.template" >"$stage/DEBIAN/control"

command -v dpkg-deb >/dev/null 2>&1 || die "dpkg-deb is required to build the package (apt install dpkg)"
mkdir -p "$out_dir"
deb="$out_dir/tebako_${version}_${arch}.deb"
dpkg-deb --build --root-owner-group "$stage" "$deb"
dpkg-deb --info "$deb"
echo "build-deb.sh: built $deb"
echo "build-deb.sh: sha256 $(sha256sum "$deb" | awk '{print $1}')"
