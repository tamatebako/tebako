#!/bin/bash
# release-counts.sh — the single owner of the release's asset arithmetic.
# Sourced by lib/sign-release.sh, release.yml's completeness gate, and
# repair-sign.yml. Never copy these numbers into another file.
#
# Reads the gate env vars: WINDOWS_SIGNING_ENABLED, APPLE_SIGNING_ENABLED,
# APPLE_INSTALLER_SIGNING_ENABLED, TEBAKO_RELEASE_SIGNING_ENABLED,
# TEBAKO_PQC_RELEASE_SIGNING_KEY (presence arms the second signature arm).
#
# Recall (tebako#1323): the product release carries NO aggregate
# SHA256SUMS / manifest.json monoliths. Every asset owns a write-once
# `<asset>.sha256` sidecar, and on a signing line every asset AND every
# sidecar carries its own signature arms (spec 09 §5).

# The installer containers join the release exactly when their OS planes
# armed them (the same gate vars the installer legs ship on): the MSI
# ships signed-only; the pkgs signed+notarized+stapled or not at all.
release_installer_count() {
  local n=0
  [ "${WINDOWS_SIGNING_ENABLED:-}" = "true" ] && n=$(( n + 1 ))
  if [ "${APPLE_INSTALLER_SIGNING_ENABLED:-}" = "true" ] && [ "${APPLE_SIGNING_ENABLED:-}" = "true" ]; then
    n=$(( n + 2 ))
  fi
  echo "$n"
}

# The release compliance bundle's asset stem (spec 45 §10, tebako#1390):
# `tebako-compliance-<VERSION>` for a `v<VERSION>` tag. The one owner of
# the spelling — lib/compliance-bundle.sh names the staged archive from
# it, lib/compliance-verify.sh and lib/release-guard.sh audit it.
release_compliance_stem() {
  echo "tebako-compliance-${1#v}"
}

# The release compliance bundle archive (the deterministic tar.gz of the
# compliance bundle directory).
release_compliance_asset() {
  echo "$(release_compliance_stem "$1").tar.gz"
}

# The shipped triplets (release.yml's per-platform legs — the platform
# ids the per-asset SBOM set carries). The stack SBOM is published once
# per shipped triplet (spec 15 §8c.6, tebako#1476): the single owner of
# the platform list, read by lib/stack-sbom.sh and release.yml.
release_stack_platforms() {
  echo "macos-arm64 macos-x86_64 linux-gnu-x86_64 linux-gnu-arm64 linux-musl-x86_64 linux-musl-arm64 windows-ucrt64 windows-ucrt-arm64"
}

# The number of stack SBOMs per release (one per shipped triplet).
release_stack_count() {
  echo $(release_stack_platforms | wc -w | tr -d ' ')
}

# The stack SBOM asset's file name (spec 15 §8c.6, tebako#1476):
# `tebako-<ver>-stack-<triplet>.cdx.json` for a `v<ver>` tag (or a bare
# version). The one owner of the spelling — lib/stack-sbom.sh,
# release.yml and lib/release-guard.sh read it; the CLI's
# lib/release-counts.sh twin is the consumer side's
# `BootstrapResolver::stack_sbom_name`.
release_stack_asset() {  # <tag-or-version> <triplet>
  echo "tebako-${1#v}-stack-${2}.cdx.json"
}

# Published object assets: 7 tools x 7 platforms (tebako-verify joins the
# six tools on every full release platform — spec 49) + the wasi-wasm32
# bootstrap module (tebako-bootstrap-<ver>-wasi-wasm32 — spec 17 §1a,
# tebako#1466: the portable wasm bootstrap form `tebako press --platform
# wasm32-wasi` resolves) + 8 link-unit tarballs (7 POSIX/ucrt64 + the
# windows-arm64 aarch64-windows-gnu tarball) + the windows-arm64 partial
# trio + the preload shim cdylib x 6 POSIX platforms + one CycloneDX
# SBOM per non-installer part (67 — spec 13 §5a, tebako#1120) + one stack
# SBOM per shipped triplet (8 — spec 15 §8c.6, tebako#1476) + the release
# compliance bundle archive (spec 45 §10, tebako#1390 — one asset,
# sidecarred and signed like every other) + the armed installers.
# = 143 + installers.
release_expected_parts() {
  echo $(( 67 + 67 + $(release_stack_count) + 1 + $(release_installer_count) ))
}

# Every object asset has its own per-asset `.sha256` sidecar (tebako#1323:
# SBOMs and link-unit tarballs included).
release_expected_sidecars() {
  release_expected_parts
}

# Objects the signer signs: every part + every sidecar (spec 09 §5: the
# sidecar is signed exactly like the asset it anchors).
release_expected_signed() {
  echo $(( $(release_expected_parts) * 2 ))
}

# True when the signing plane is armed and the PQC key is present: every
# signed object then carries a second `.pqc.asc` arm beside its `.asc`
# (spec 09 §5b's dual-signature transition — the classical key stays the
# one every toolchain reads).
release_pqc_armed() {
  [ "${TEBAKO_RELEASE_SIGNING_ENABLED:-}" = "true" ] && [ -n "${TEBAKO_PQC_RELEASE_SIGNING_KEY:-}" ]
}

# One .asc per signed object (parts + sidecars), doubled when the PQC arm
# is armed (one .pqc.asc beside every .asc).
release_expected_sigs() {
  local base
  base=$(release_expected_signed)
  if release_pqc_armed; then
    echo $(( base * 2 ))
  else
    echo "$base"
  fi
}

# Every asset on the release: parts + their sidecars + the .asc set when
# the signing plane is armed. No monolith index files (tebako#1323).
release_expected_assets() {
  local n
  n=$(( $(release_expected_parts) + $(release_expected_sidecars) ))
  if [ "${TEBAKO_RELEASE_SIGNING_ENABLED:-}" = "true" ]; then
    n=$(( n + $(release_expected_sigs) ))
  fi
  echo "$n"
}
