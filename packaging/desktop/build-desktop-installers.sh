#!/bin/bash
# build-desktop-installers.sh — render + build the OS-native installer
# containers for a pressed DESKTOP package (pkg / MSI / deb), spec 16 §9.
#
#   packaging/desktop/build-desktop-installers.sh \
#     --package <pressed-package> --name <ProductName> --version <v> \
#     --platform <macos-arm64|macos-x86_64|windows-ucrt64|windows-ucrt-arm64|linux-gnu-x86_64|linux-gnu-arm64> \
#     --out <dir> [--id <product-id>] [--org-id <org.tamatebako>] \
#     [--min-macos <12.0>] [--description <text>] [--homepage <url>] \
#     [--categories <GTK;Utility>] [--upgrade-code <GUID>] [--dry-run]
#
# A desktop payload is ONE pressed executable (bootstrap + payload + tpkg
# trailer). Each container installs that same file — no channel rebuilds,
# wraps or patches a binary (spec 00 invariant 1, spec 54 §4's same-
# artifacts law):
#
#   macOS   pkg  -> /Applications/<Name>.app/Contents/MacOS/<id> + a
#                   /usr/local/bin/<id> symlink (postinstall); built with
#                   pkgbuild + productbuild (build-time tooling).
#   Windows MSI  -> %ProgramFiles%\<Name>\bin\<id>.exe + PATH (WiX v5).
#   Linux   deb  -> /opt/<id>/<id> + /usr/bin/<id> symlink + a .desktop
#                   entry (dpkg-deb, build-time tooling).
#
# --dry-run renders every template and writes the build plan (the exact
# commands) into <out>/plan.txt WITHOUT invoking pkgbuild / productbuild
# / wix / dpkg-deb — the rehearsal CI and tests run with it. A real
# build invokes the tools the host has; a missing tool is a named
# failure (exit 69).
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
templates="$here/templates"

die() {
    echo "build-desktop-installers.sh: $*" >&2
    exit 1
}

package=""
name=""
product_id=""
version=""
platform=""
out="out"
org_id="org.tamatebako"
min_macos="12.0"
description="self-contained desktop package"
homepage="https://tebako.org"
categories="Utility"
upgrade_code=""
dry_run=0

while [ "$#" -gt 0 ]; do
    case "$1" in
        --package) package="${2:-}"; shift 2 ;;
        --name) name="${2:-}"; shift 2 ;;
        --id) product_id="${2:-}"; shift 2 ;;
        --version) version="${2:-}"; shift 2 ;;
        --platform) platform="${2:-}"; shift 2 ;;
        --out) out="${2:-}"; shift 2 ;;
        --org-id) org_id="${2:-}"; shift 2 ;;
        --min-macos) min_macos="${2:-}"; shift 2 ;;
        --description) description="${2:-}"; shift 2 ;;
        --homepage) homepage="${2:-}"; shift 2 ;;
        --categories) categories="${2:-}"; shift 2 ;;
        --upgrade-code) upgrade_code="${2:-}"; shift 2 ;;
        --dry-run) dry_run=1; shift ;;
        -h|--help) sed -n '2,32p' "$0"; exit 0 ;;
        *) die "unknown option '$1' (try --help)" ;;
    esac
done

[ -n "$package" ] || die "--package is required (the pressed package executable)"
[ -f "$package" ] || die "the package $package does not exist"
[ -n "$name" ] || die "--name is required (the product name)"
[ -n "$version" ] || die "--version is required (the package manifest's version)"
[ -n "$platform" ] || die "--platform is required"
version="${version#v}"
if [ -z "$product_id" ]; then
    product_id="$(printf '%s' "$name" | tr '[:upper:]' '[:lower:]' | tr -cd 'a-z0-9-')"
fi
[ -n "$product_id" ] || die "cannot derive a product id from '$name' — pass --id"

case "$platform" in
    macos-arm64) kind="pkg"; arch="arm64"; host_archs="arm64" ;;
    macos-x86_64) kind="pkg"; arch="x86_64"; host_archs="x86_64" ;;
    windows-ucrt64) kind="msi"; arch="x64"; host_archs="x64" ;;
    windows-ucrt-arm64) kind="msi"; arch="arm64"; host_archs="arm64" ;;
    linux-gnu-x86_64) kind="deb"; arch="amd64"; host_archs="" ;;
    linux-gnu-arm64) kind="deb"; arch="arm64"; host_archs="" ;;
    *) die "unsupported desktop platform '$platform' (macos-arm64, macos-x86_64, windows-ucrt64, windows-ucrt-arm64, linux-gnu-x86_64, linux-gnu-arm64)" ;;
esac

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum < "$1" | cut -d' ' -f1
    else shasum -a 256 < "$1" | cut -d' ' -f1; fi
}

render() {
    # render <template> <destination>
    sed -e "s|@@PRODUCT_NAME@@|$name|g" \
        -e "s|@@PRODUCT_ID@@|$product_id|g" \
        -e "s|@@VERSION@@|$version|g" \
        -e "s|@@ORG_ID@@|$org_id|g" \
        -e "s|@@MIN_MACOS@@|$min_macos|g" \
        -e "s|@@ARCH@@|$arch|g" \
        -e "s|@@HOST_ARCHS@@|$host_archs|g" \
        -e "s|@@DESCRIPTION@@|$description|g" \
        -e "s|@@HOMEPAGE@@|$homepage|g" \
        -e "s|@@CATEGORIES@@|$categories|g" \
        -e "s|@@INSTALLED_KB@@|$installed_kb|g" \
        -e "s|@@COMPONENT_PKG@@|$product_id-component.pkg|g" \
        -e "s|@@COMPONENT_GUID@@|$(guid_of "component:$product_id")|g" \
        -e "s|@@PATH_GUID@@|$(guid_of "path:$product_id")|g" \
        "$1" > "$2"
    if grep -qE '@@[A-Z_]+@@' "$2"; then
        die "unrendered template token left in $(basename "$2")"
    fi
}

# A stable GUID derived from a label (the deterministic default for the
# two Windows component GUIDs; a publisher passes --upgrade-code for the
# product UpgradeCode and locks it forever, packaging/README.md).
guid_of() {
    local hex
    hex="$(printf '%s' "$1" | { if command -v sha256sum >/dev/null 2>&1; then sha256sum; else shasum -a 256; fi; } | cut -c1-32)"
    printf '%s-%s-5%s-a%s-%s' \
        "${hex:0:8}" "${hex:8:4}" "${hex:13:3}" "${hex:17:3}" "${hex:20:12}" | tr '[:lower:]' '[:upper:]'
}

mkdir -p "$out"
package_sha="$(sha256_of "$package")"
package_size="$(wc -c < "$package" | tr -d ' ')"
installed_kb=$(( (package_size + 1023) / 1024 ))
plan="$out/plan.txt"
: > "$plan"
echo "# desktop installer plan (spec 16 §9) — package $name $version ($platform)" >> "$plan"
echo "# package: $package (sha256 $package_sha, $package_size bytes)" >> "$plan"

case "$kind" in
    pkg)
        asset="$name-setup-$version-$platform.pkg"
        stage="$out/stage/macos"
        app="$stage/Applications/$name.app/Contents"
        rm -rf "$stage"
        mkdir -p "$app/MacOS" "$stage/scripts" "$out/out"
        cp "$package" "$app/MacOS/$product_id"
        chmod 755 "$app/MacOS/$product_id"
        render "$templates/macos/Info.plist.template" "$app/Info.plist"
        render "$templates/macos/distribution.xml.template" "$out/distribution.xml"
        render "$templates/macos/postinstall.template" "$stage/scripts/postinstall"
        chmod 755 "$stage/scripts/postinstall"
        {
            echo "pkgbuild --root $stage --install-location / --identifier $org_id.$product_id.pkg --version $version --scripts $stage/scripts $out/out/$product_id-component.pkg"
            echo "productbuild --distribution $out/distribution.xml --package-path $out/out $out/out/$asset"
            echo "# sign with a Developer ID Installer identity (productsign) and notarize before shipping (spec 31 §5a)"
            echo "# sidecar: $(basename "$asset").sha256 -> finalize after signing (sign-then-hash, spec 34 §1.3)"
        } >> "$plan"
        ;;
    msi)
        asset="$name-setup-$version-$platform.msi"
        [ -n "$upgrade_code" ] || die "--upgrade-code is required for an MSI (the locked per-product UpgradeCode GUID)"
        stage="$out/stage/windows"
        rm -rf "$stage"
        mkdir -p "$stage" "$out/out"
        cp "$package" "$stage/$product_id.exe"
        render "$templates/windows/desktop.wxs.template" "$out/desktop.wxs"
        {
            echo "wix build -arch $arch $out/desktop.wxs -d ProductName=$name -d ProductId=$product_id -d ProductVersion=$version -d Manufacturer=$org_id -d UpgradeCode=$upgrade_code -d PackageExe=$stage/$product_id.exe -o $out/out/$asset"
            echo "# sign with Azure Trusted Signing (spec 34) before shipping"
            echo "# sidecar: $(basename "$asset").sha256 -> finalize after signing (sign-then-hash, spec 34 §1.3)"
        } >> "$plan"
        ;;
    deb)
        asset="${product_id}_${version}_${arch}.deb"
        stage="$out/stage/deb"
        rm -rf "$stage"
        mkdir -p "$stage/opt/$product_id" "$stage/usr/share/applications" "$stage/DEBIAN" "$out/out"
        cp "$package" "$stage/opt/$product_id/$product_id"
        chmod 755 "$stage/opt/$product_id/$product_id"
        render "$templates/deb/control.template" "$stage/DEBIAN/control"
        render "$templates/deb/postinst.template" "$stage/DEBIAN/postinst"
        chmod 755 "$stage/DEBIAN/postinst"
        render "$templates/deb/desktop-entry.template" "$stage/usr/share/applications/$product_id.desktop"
        {
            echo "dpkg-deb --build --root-owner-group $stage $out/out/$asset"
            echo "# sidecar: $out/out/$asset.sha256"
        } >> "$plan"
        ;;
esac
echo "asset: $out/out/$asset" >> "$plan"
echo "channel: publish the package + channel.yaml (tebako channel build) beside this installer; the app updates itself with tebako self-update --channel <doc>" >> "$plan"

if [ "$dry_run" = 1 ]; then
    echo "dry-run: rendered the $kind installer inputs for $name $version ($platform) into $out"
    echo "dry-run: the build plan (not executed) is at $plan:"
    sed -e 's/^/  /' "$plan"
    exit 0
fi

# ---- the real build (build-time tooling; never shipped) -----------------
while IFS= read -r line; do
    case "$line" in
        '#'*|'') continue ;;
        'asset:'*|'channel:'*) continue ;;
    esac
    tool="${line%% *}"
    command -v "$tool" >/dev/null 2>&1 || die "build tool '$tool' is not on PATH — install it on the release runner (build-time tooling only; nothing it makes ships inside tebako)"
    bash -c "$line"
done < "$plan"
echo "built $out/out/$asset"
