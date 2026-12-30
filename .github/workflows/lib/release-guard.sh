#!/bin/bash
# release-guard.sh — spec 13 §2a/§5a + tebako#1323: the product
# release's structural gate. Fails NAMED when:
#   - any aggregate monolith (SHA256SUMS / SHA256SUMS.txt / manifest.json)
#     is present on the release (the index is the published asset set +
#     per-asset sidecars, never a shared mutable file);
#   - the release carries no compliance bundle asset
#     (`tebako-compliance-<version>.tar.gz` — spec 45 §10, tebako#1390);
#   - any published object lacks its `<asset>.sha256` sidecar;
#   - signing is armed and any object or sidecar lacks its `.asc`, or the
#     PQC arm is armed and any lacks `.pqc.asc`.
#
# Usage: release-guard.sh <tag>
# Env:   GH_TOKEN, GITHUB_REPOSITORY (gh reads the release's asset
#        listing), plus the gate vars release-counts.sh reads:
#        TEBAKO_RELEASE_SIGNING_ENABLED, TEBAKO_PQC_RELEASE_SIGNING_KEY.
# Test seam: RELEASE_GUARD_ASSETS_FILE=<file> reads the asset names
#        (one per line) from the file instead of the GitHub API.
set -euo pipefail

TAG="${1:?release-guard: usage: release-guard.sh <tag>}"

source "$(dirname "${BASH_SOURCE[0]}")/release-counts.sh"

if [ -n "${RELEASE_GUARD_ASSETS_FILE:-}" ]; then
  mapfile -t NAMES < "$RELEASE_GUARD_ASSETS_FILE"
  ASSETS_LIST="$RELEASE_GUARD_ASSETS_FILE"
else
  mapfile -t NAMES < <(gh release view "$TAG" --json assets --jq '.assets[].name')
  ASSETS_LIST="$(mktemp)"
  trap 'rm -f "$ASSETS_LIST"' EXIT
  printf '%s\n' "${NAMES[@]}" > "$ASSETS_LIST"
fi
if [ "${#NAMES[@]}" -eq 0 ]; then
  echo "release-guard: NAMED FAILURE: $TAG lists no assets" >&2
  exit 1
fi

# Search the listing file, never `printf | grep -q`: under `set -o
# pipefail` a match makes grep exit early and the still-writing printf
# fails with SIGPIPE, turning a present sidecar into a false refusal as
# soon as the asset list outgrows a pipe buffer (v2.8.111: 726 assets).
contains() {  # <name>
  grep -Fxq -- "$1" "$ASSETS_LIST"
}

fail() {
  echo "release-guard: NAMED FAILURE: $*" >&2
  exit 1
}

# ---- 1. the monolith ban ------------------------------------------------
# A monolith name is forbidden in every spelling: the bare name, its
# sidecar, and its signature arms. Per-package shards
# (`<stem>.manifest.json`) are not the aggregate name and stay allowed.
for n in "${NAMES[@]}"; do
  base="$n"
  case "$base" in
    *.pqc.asc) base="${base%.pqc.asc}" ;;
    *.asc) base="${base%.asc}" ;;
    *.sha256) base="${base%.sha256}" ;;
  esac
  case "$base" in
    SHA256SUMS | SHA256SUMS.txt | manifest.json)
      fail "$TAG publishes the aggregate monolith '$n' — the release index is the published asset set + per-asset .sha256 sidecars; monoliths are client-side derived (spec 13 §2a, tebako#1323)"
      ;;
  esac
done

# ---- 1a. the release compliance bundle (spec 45 §10, tebako#1390) ---------
# Every release carries its compliance bundle; a missing bundle fails the
# audit BY NAME, never as a bare count mismatch.
COMPLIANCE_ASSET="$(release_compliance_asset "$TAG")"
contains "$COMPLIANCE_ASSET" \
  || fail "$TAG publishes no release compliance bundle asset '$COMPLIANCE_ASSET' — every release carries its compliance bundle (spec 45 §10, tebako#1390)"

# ---- 2. every object has a signed sidecar, and (armed) both arms --------
signed=0
pqc=0
if [ "${TEBAKO_RELEASE_SIGNING_ENABLED:-}" = "true" ]; then
  signed=1
  if [ -n "${TEBAKO_PQC_RELEASE_SIGNING_KEY:-}" ]; then
    pqc=1
  fi
fi

for n in "${NAMES[@]}"; do
  case "$n" in
    *.asc | *.sha256) continue ;;
  esac
  contains "$n.sha256" || fail "$TAG asset '$n' has no '$n.sha256' sidecar"
  if [ "$signed" = 1 ]; then
    contains "$n.asc" || fail "$TAG asset '$n' has no '$n.asc' signature"
    contains "$n.sha256.asc" || fail "$TAG sidecar '$n.sha256' has no '$n.sha256.asc' signature"
    if [ "$pqc" = 1 ]; then
      contains "$n.pqc.asc" || fail "$TAG asset '$n' has no '$n.pqc.asc' signature"
      contains "$n.sha256.pqc.asc" || fail "$TAG sidecar '$n.sha256' has no '$n.sha256.pqc.asc' signature"
    fi
  fi
done

if [ "$signed" = 1 ]; then
  if [ "$pqc" = 1 ]; then
    echo "release-guard: $TAG OK — ${#NAMES[@]} assets, no monolith, every object sidecarred, signed (classical + pqc)"
  else
    echo "release-guard: $TAG OK — ${#NAMES[@]} assets, no monolith, every object sidecarred, signed (classical)"
  fi
else
  echo "release-guard: $TAG OK — ${#NAMES[@]} assets, no monolith, every object sidecarred, unsigned-first"
fi
