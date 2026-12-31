#!/bin/bash
# install-cli.sh — install the tebako tool set from a published release
# into <dest>, every asset sha256-verified against its own `.sha256`
# sidecar (spec 09 §2's trust anchor, spec 16 §3.2's curl|sh contract).
# The press GitHub Action's setup step, and runnable by hand:
#
#   TEBAKO_VERSION=v2.8.113 ci/press-action/install-cli.sh "$PWD/bin"
#
# Env:
#   TEBAKO_VERSION  the release tag (`v2.8.113`) or bare version
#                   (`2.8.113`); empty = the latest published release
#   TEBAKO_REPO     the release's owner/repo (default tamatebako/tebako)
# Output: `bin-dir=<dest>` on stdout (the action reads it) and the
# directory on PATH when GITHUB_PATH is set.
#
# Fail-closed: a missing sidecar, a missing asset, a digest mismatch or an
# unsupported host is a named failure and NOTHING is installed.
set -euo pipefail

REPO="${TEBAKO_REPO:-tamatebako/tebako}"
TOOLS="tebako tebako-shim tfs tebako-pkg tebako-bootstrap"

die() {
    echo "install-cli.sh: $*" >&2
    exit 1
}

dest="${1:-}"
[ -n "$dest" ] || die "usage: install-cli.sh <dest-dir>"

# ------------------------------------------------------------------------
# 1. Platform (the release-asset spelling: tpkg::Platform::release_asset_name)
# ------------------------------------------------------------------------
os="$(uname -s)"
arch="$(uname -m)"
case "$arch" in
    arm64 | aarch64) arch="arm64" ;;
    x86_64 | amd64) arch="x86_64" ;;
    *) die "unsupported architecture: $arch" ;;
esac
ext=""
case "$os" in
    Darwin) platform="macos-$arch" ;;
    Linux)
        if ldd --version 2>&1 | grep -qi musl; then
            platform="linux-musl-$arch"
        else
            platform="linux-gnu-$arch"
        fi
        ;;
    MINGW* | MSYS* | CYGWIN*)
        case "$arch" in
            x86_64) platform="windows-ucrt64" ;;
            arm64) platform="windows-ucrt-arm64" ;;
            *) die "unsupported windows architecture: $arch" ;;
        esac
        ext=".exe"
        ;;
    *) die "unsupported OS: $os (supported: macOS, Linux, Windows via git-bash)" ;;
esac

# ------------------------------------------------------------------------
# 2. Version (pin with TEBAKO_VERSION; default: the latest release tag)
# ------------------------------------------------------------------------
version="${TEBAKO_VERSION:-}"
if [ -z "$version" ]; then
    version="$(curl -fsSL -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest" | sed 's|.*/||')" \
        || die "could not resolve the latest release of $REPO"
fi
version="${version#v}"
[ -n "$version" ] || die "could not resolve the latest release tag"
vnum="$version"
tag="v$version"
base="${TEBAKO_BASE_URL:-https://github.com/$REPO/releases/download/$tag}"
echo "install-cli.sh: tebako $tag for $platform -> $dest"

# ------------------------------------------------------------------------
# 3. Download + verify every asset BEFORE installing anything
# ------------------------------------------------------------------------
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

if command -v sha256sum >/dev/null 2>&1; then
    S256() { sha256sum "$1" | awk '{print $1}'; }
elif command -v shasum >/dev/null 2>&1; then
    S256() { shasum -a 256 "$1" | awk '{print $1}'; }
else
    die "need sha256sum or shasum for verification"
fi

verify_sidecar() { # <asset-name> <downloaded-file>
    local asset="$1" file="$2" want got
    curl -fsSL -o "$tmp/$asset.sha256" "$base/$asset.sha256" \
        || die "$asset has no .sha256 sidecar in $tag — refusing an unanchored install (spec 09 §2)"
    want="$(awk 'NR == 1 { print $1 }' "$tmp/$asset.sha256")"
    [ -n "$want" ] || die "$asset.sha256 carries no digest — refusing an unanchored install"
    got="$(S256 "$file")"
    [ "$got" = "$want" ] \
        || die "SHA256 MISMATCH for $asset (sidecar pins $want, downloaded bytes hash to $got) — refusing to install"
}

assets=""
for tool in $TOOLS; do
    asset="$tool-$vnum-$platform$ext"
    curl -fsSL -o "$tmp/$asset" "$base/$asset" \
        || die "download failed: $asset (does the $tag release ship the $platform leg?)"
    verify_sidecar "$asset" "$tmp/$asset"
    assets="$assets $asset"
done

# The preload shim (spec 16 §3.2a): release cargo beside the `tfs`
# binary. Windows has no LD_PRELOAD delivery — the lane skips it there.
preload=""
if [ -z "$ext" ]; then
    case "$os" in
        Darwin) preload_ext="dylib" ;;
        *) preload_ext="so" ;;
    esac
    preload_asset="libtfs_preload-$vnum-$platform.$preload_ext"
    if curl -fsSL -o "$tmp/$preload_asset" "$base/$preload_asset"; then
        verify_sidecar "$preload_asset" "$tmp/$preload_asset"
        preload="$preload_asset"
    else
        echo "install-cli.sh: WARNING: the $tag release ships no $preload_asset — installing the binaries without the preload shim ('tfs exec' will name the missing library)" >&2
    fi
fi

# ------------------------------------------------------------------------
# 4. Install
# ------------------------------------------------------------------------
mkdir -p "$dest"
for tool in $TOOLS; do
    install -m 0755 "$tmp/$tool-$vnum-$platform$ext" "$dest/$tool$ext"
done
if [ -n "$preload" ]; then
    preload_name="libtfs_preload.${preload##*.}"
    install -m 0755 "$tmp/$preload" "$dest/$preload_name"
fi
echo "install-cli.sh: installed $TOOLS${ext:+$ext}${preload:+ + $preload_name} -> $dest"

if [ -n "${GITHUB_PATH:-}" ]; then
    echo "$dest" >>"$GITHUB_PATH"
fi
if [ -n "${GITHUB_OUTPUT:-}" ]; then
    echo "bin-dir=$dest" >>"$GITHUB_OUTPUT"
fi
echo "bin-dir=$dest"
