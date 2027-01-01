#!/bin/bash
# finalize.sh — write the per-asset `.sha256` sidecars for every
# released asset (tools, preload shims, link-unit tarballs, CycloneDX
# SBOMs, installer containers) and append the size table to the release
# notes. Runs in the finalize job after actions/download-artifact has
# laid every frag-<platform> directory flat into ./fragments.
#
# Spec 13 §2a/§5a + tebako#1323: the release index IS the published
# asset set plus each asset's write-once `<asset>.sha256` sidecar — no
# aggregate SHA256SUMS / manifest.json monolith is composed, uploaded,
# or signed. Every non-signature asset (SBOMs and link-unit tarballs
# included) gets its own sidecar here; sign-release.sh then signs each
# asset and its sidecar exactly alike (spec 09 §5).
#
# The release compliance bundle's sidecar joins the same `out/sidecars/`
# set: the archive does not exist until lib/compliance-bundle.sh composes
# it from the published SBOMs anchored to the sidecars written here, so
# that script writes `out/sidecars/tebako-compliance-<VERSION>.tar.gz.sha256`
# immediately after this one (spec 45 §10, tebako#1390). The sidecar
# upload below carries it like every other one.
#
# Required env: VERSION (tag minus v), TAG (release tag).
set -euo pipefail

mkdir -p out/sidecars
FRAG=fragments

# The asset → SBOM asset naming grammar (spec 13 §5a) has one owner:
# lib/sbom-names.sh (shared with lib/stack-sbom.sh).
source "$(dirname "${BASH_SOURCE[0]}")/sbom-names.sh"

# One coreutils-format sidecar (`<sha>  <asset>`), written once beside
# every asset (spec 09 §5, tebako#1323).
emit_sidecar() {  # <asset> <sha256>
  echo "$2  $1" > "out/sidecars/${1}.sha256"
}

for platform_dir in "$FRAG"/frag-*; do
  case "$platform_dir" in */frag-installers-*) continue ;; esac   # installer frags: their own section below
  platform="${platform_dir##*/frag-}"
  for tool in tebako-bootstrap tebako-verify tfs tebako-pkg tebako tebako-shim tebako-runtime-launcher libtfs_preload; do
    # A partial platform leg (windows-ucrt-arm64 ships tfs + tebako-pkg
    # + tebako-runtime-launcher, roadmap 02 phase 2; windows legs never
    # carry the preload shim) carries only its own fragments.
    [ -f "$platform_dir/${tool}-${platform}.sha256" ] || continue
    emit_sidecar "$(asset_name "$tool" "$platform")" "$(cat "$platform_dir/${tool}-${platform}.sha256")"
  done
done

# ---- link-unit tarballs -------------------------------------------------
# The link-unit legs write a `<link-unit-token>.sha256` fragment beside
# the SBOM fragments (the token is the tarball's own name token — the
# windows-arm64 leg ships aarch64-windows-gnu from its windows-ucrt-arm64
# frag dir). The Cargo-capture tarballs are published assets like every
# binary and carry their own sidecar (tebako#1323).
for platform_dir in "$FRAG"/frag-*; do
  case "$platform_dir" in */frag-installers-*) continue ;; esac
  for shafile in "$platform_dir"/link-unit-*.sha256; do
    [ -e "$shafile" ] || continue
    base=$(basename "$shafile")
    case "$base" in *.cdx.sha256) continue ;; esac
    token="${base#link-unit-}"
    token="${token%.sha256}"
    emit_sidecar "link-unit-${VERSION}-${token}.tar.gz" "$(cat "$shafile")"
  done
done

# ---- CycloneDX SBOM fragments (spec 13 §5a, tebako#1120) ------------------
# Every .cdx.json is a published asset and carries its own sidecar like
# every other asset (tebako#1323; supersedes spec 13 §5a's pre-1323
# no-sidecar rule). The naming + classification grammar is
# lib/sbom-names.sh's (shared with lib/stack-sbom.sh); an
# unclassifiable fragment is a named failure: a silently dropped sidecar
# would leave an asset uncovered and fail the completeness guard.
for platform_dir in "$FRAG"/frag-*; do
  case "$platform_dir" in */frag-installers-*) continue ;; esac
  for cdxfrag in "$platform_dir"/*.cdx.sha256; do
    [ -e "$cdxfrag" ] || continue
    stem=$(basename "$cdxfrag" .cdx.sha256)
    sbom_asset=$(sbom_asset_of_stem "$stem") || {
      echo "finalize: unclassifiable SBOM fragment $cdxfrag — the stem matches no known tool id" >&2
      exit 1
    }
    emit_sidecar "$sbom_asset" "$(cat "$cdxfrag")"
  done
done

# ---- installer fragments (roadmap 83, spec 16 §7) -------------------------
# The installer legs upload frag-installers-<platform>/ dirs holding one
# <asset>.sha256 + <asset>.size per SHIPPED installer container (asset
# names are complete: tebako-setup-<VERSION>-<platform>.{msi,pkg}). A leg
# whose signing gate was disarmed ships nothing and uploads a .disabled
# marker instead — the glob simply finds no hashes. Installers get the
# same sidecar treatment as every released part.
for installer_dir in "$FRAG"/frag-installers-*/; do
  [ -d "$installer_dir" ] || continue
  for shafile in "$installer_dir"*.sha256; do
    [ -e "$shafile" ] || continue
    asset=$(basename "$shafile" .sha256)
    emit_sidecar "$asset" "$(cat "$shafile")"
  done
done

echo "== per-asset sidecars =="
ls out/sidecars/

# ---- size table into the release notes ----------------------------------
{
  echo ""
  echo "## Binary sizes"
  echo ""
  echo "| platform | binary | size (bytes) |"
  echo "|---|---|---|"
  for platform_dir in $(ls -d "$FRAG"/frag-* | grep -v '/frag-installers-' | sort); do
    platform="${platform_dir##*/frag-}"
    for tool in tebako-bootstrap tebako-verify tfs tebako-pkg tebako tebako-shim tebako-runtime-launcher libtfs_preload; do
      [ -f "$platform_dir/${tool}-${platform}.size" ] || continue
      size=$(cat "$platform_dir/${tool}-${platform}.size")
      echo "| $platform | $tool | $size |"
    done
  done
  for installer_dir in "$FRAG"/frag-installers-*/; do
    [ -d "$installer_dir" ] || continue
    for sizefile in "$installer_dir"*.size; do
      [ -e "$sizefile" ] || continue
      asset=$(basename "$sizefile" .size)
      echo "| installer | $asset | $(cat "$sizefile") |"
    done
  done
  echo ""
  echo "tebako-bootstrap is size-gated at < 3 MB (rnp/botan feature-gated out — unverified-first)."
  echo "tebako-verify is size-gated at < 3 MiB (the standalone offline verifier: pure-Rust OpenPGP engine, no librnp/Botan)."
} > out/release-notes.md

if [ -n "${UPLOAD:-}" ]; then
  gh release edit "$TAG" --notes-file out/release-notes.md
fi
