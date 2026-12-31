#!/bin/bash
# sign-release.sh — spec 09 §2/§5: every released object ships a detached
# .asc, and so does every per-asset .sha256 sidecar (the sidecar is the
# trust anchor, signed exactly like the asset — tebako#1323). There is no
# aggregate index file to sign: the release index IS the published asset
# set + its signed sidecars.
# Runs in release.yml's finalize job AFTER the per-leg uploads and the
# sidecar uploads — so the release it signs is already byte-complete (the
# completeness guard then counts the .asc files too) — and in
# repair-sign.yml against an already-published tag whose first-contact
# signing failed (adds the missing .asc files only).
#
# Required env: TAG (release tag), GH_TOKEN (gh).
# Gate env: TEBAKO_RELEASE_SIGNING_ENABLED ("true" arms; anything else =
# unsigned-first, exit 0 — unsigned stays first-class, spec 09 §3).
# Armed + an empty TEBAKO_RELEASE_SIGNING_KEY is a fast NAMED failure
# (the spec 31 §5 house style: a gate that cannot run must say so).
#
# TEBAKO_RELEASE_SIGNING_KEY: base64 of the unprotected armored export
# of the release signing SUBKEY (not the root primary — a CI compromise
# costs a subkey revocation, not the root).
#
# TEBAKO_PQC_RELEASE_SIGNING_KEY (optional): base64 of the second key
# whose composite arm signs `<asset>.pqc.asc` beside every `.asc` — the
# dual-signature transition (spec 09 §5b). The classical key stays the
# one every toolchain reads; unset, the pass is exactly classical-only.
#
# The signer binary is a previous COMPLETE release's tebako-pkg (a
# partial release — one whose finalize never finished its sidecars/index
# — is skipped), pinned by name and sha256-verified against that
# release's own per-asset sidecar (or, on a pre-sidecar legacy release,
# its SHA256SUMS) — a release is never the first execution of its own
# bits, and the signing tool's provenance is exactly as pinned as the
# artifacts it signs.
set -euo pipefail
: "${TAG:?TAG is required}"

# The release asset arithmetic lives in exactly one place (sourced after
# the disarmed check would be too late for the count echoes below — but the
# source itself is side-effect-free, so it is safe to do up front).
source "$(dirname "${BASH_SOURCE[0]}")/release-counts.sh"

if [ "${TEBAKO_RELEASE_SIGNING_ENABLED:-}" != "true" ]; then
  echo "release signing disarmed (TEBAKO_RELEASE_SIGNING_ENABLED != 'true') — unsigned-first (spec 09 §3)"
  exit 0
fi
if [ -z "${TEBAKO_RELEASE_SIGNING_KEY:-}" ]; then
  echo "NAMED FAILURE: TEBAKO_RELEASE_SIGNING_ENABLED=true but the TEBAKO_RELEASE_SIGNING_KEY secret is not set" >&2
  exit 1
fi

WORK=sign-work
rm -rf "$WORK"
mkdir -p "$WORK/tool" "$WORK/assets" out/signatures

# ---- the signing key -----------------------------------------------------
printf '%s' "$TEBAKO_RELEASE_SIGNING_KEY" | base64 -d > "$WORK/release-key.asc"
chmod 600 "$WORK/release-key.asc"

# ---- the second signature key (the PQC arm) ------------------------------
PQC_KEY_FILE=
if [ -n "${TEBAKO_PQC_RELEASE_SIGNING_KEY:-}" ]; then
  printf '%s' "$TEBAKO_PQC_RELEASE_SIGNING_KEY" | base64 -d > "$WORK/pqc-release-key.asc"
  chmod 600 "$WORK/pqc-release-key.asc"
  PQC_KEY_FILE="$WORK/pqc-release-key.asc"
  echo "pqc arm armed: every signed name carries a .pqc.asc beside its .asc"
else
  echo "pqc arm not armed (TEBAKO_PQC_RELEASE_SIGNING_KEY is unset) — signing classical-only"
fi

# ---- the signer: a previous COMPLETE release's tebako-pkg, pinned + verified ----
# The v2.8.x lesson: "the previous release" is not enough — a release whose
# own finalize died before its index landed (a partial release) cannot pin
# the signer. Walk the release list past those to the first complete one.
# Completeness has two shapes: the sidecar era (tebako#1323: the release
# carries `<pkg>.sha256` beside the pkg, and no monolith) and the legacy
# shape (a pre-sidecar release with SHA256SUMS). Both pin the signer.
#
# Each complete release's signer is PROBED against the release key before
# it is chosen: v2.8.112's tebako-pkg refused the org's subkeys-only
# release key as `passphrase-missing` (its primary is protected, the
# signing subkey is not), so every factory publish and the next product
# finalize would have died at the first signature. A signer that cannot
# sign a one-line probe is skipped and the walk continues to the next
# complete release — the pin, the sha256 check and the probe are all the
# same for every candidate.
ABS_WORK="$(pwd)/$WORK"
PREV_TAG=
PREV_PKG=
PREV_PIN_MODE=
while read -r t; do
  [ "$t" = "$TAG" ] && continue
  names=$(gh release view "$t" --json assets --jq '.assets[].name' 2>/dev/null || true)
  pkg=$(printf '%s\n' "$names" | grep -E '^tebako-pkg-[0-9][^-]*-linux-gnu-x86_64$' | head -1 || true)
  mode=
  if [ -n "$pkg" ] && printf '%s\n' "$names" | grep -qx "$pkg.sha256"; then
    mode=sidecar
  elif [ -n "$pkg" ] && printf '%s\n' "$names" | grep -qx "SHA256SUMS"; then
    mode=legacy
  fi
  if [ -z "$mode" ]; then
    echo "skipping partial release $t (no linux-gnu-x86_64 tebako-pkg sidecar or SHA256SUMS — its finalize never completed)"
    continue
  fi
  rm -rf "$WORK/tool"
  mkdir -p "$WORK/tool"
  if [ "$mode" = sidecar ]; then
    gh release download "$t" --dir "$WORK/tool" \
      --pattern "$pkg" --pattern "$pkg.sha256" --clobber
    WANT=$(awk 'NR == 1 { print $1 }' "$WORK/tool/$pkg.sha256")
  else
    gh release download "$t" --dir "$WORK/tool" \
      --pattern "$pkg" --pattern 'SHA256SUMS' --clobber
    WANT=$(grep "  $pkg\$" "$WORK/tool/SHA256SUMS" | cut -d' ' -f1 || true)
  fi
  if [ -z "$WANT" ]; then
    echo "NAMED FAILURE: $pkg has no pin in $t ($mode)" >&2
    exit 1
  fi
  echo "$WANT  $WORK/tool/$pkg" | sha256sum -c -
  chmod +x "$WORK/tool/$pkg"
  probe_dir="$ABS_WORK/probe"
  rm -rf "$probe_dir"
  mkdir -p "$probe_dir"
  printf 'tebako signer probe\n' > "$probe_dir/probe.txt"
  if ( cd "$probe_dir" && "$ABS_WORK/tool/$pkg" sign \
      --key-file "$ABS_WORK/release-key.asc" --no-sums probe.txt ) >"$probe_dir/probe.log" 2>&1; then
    PREV_TAG=$t; PREV_PKG=$pkg; PREV_PIN_MODE=$mode; break
  fi
  echo "skipping release $t: $pkg failed the signer probe — $(tail -n 1 "$probe_dir/probe.log")"
done < <(gh release list --json tagName --limit 50 --jq '.[].tagName')
if [ -z "$PREV_TAG" ]; then
  echo "NAMED FAILURE: no complete release before $TAG carries a signer that can sign with the release key" >&2
  exit 1
fi
echo "signing tool: $PREV_PKG from $PREV_TAG ($PREV_PIN_MODE pin)"
PKG="$WORK/tool/$PREV_PKG"

# ---- the objects to sign -------------------------------------------------
# Every published object: the parts AND their per-asset .sha256 sidecars
# (tebako#1323 — the sidecar is the trust anchor and is signed exactly
# like the asset). Excluded: .asc files already on the release (a partial
# earlier signing pass — repair re-runs must be idempotent). The counts
# come from lib/release-counts.sh, the single owner of the release
# arithmetic, keyed on the same gate vars the installer legs ship on, so
# the count never drifts from the release's real content.
EXPECTED_SIGNED=$(release_expected_signed)
EXPECTED_SIGS=$(release_expected_sigs)
gh release download "$TAG" --dir "$WORK/assets" --clobber
mapfile -t OBJECTS < <(find "$WORK/assets" -maxdepth 1 -type f ! -name '*.asc' | sort)
if [ "${#OBJECTS[@]}" -ne "$EXPECTED_SIGNED" ]; then
  echo "NAMED FAILURE: expected $EXPECTED_SIGNED released objects (assets + sidecars) to sign, found ${#OBJECTS[@]}" >&2
  printf '  %s\n' "${OBJECTS[@]}" >&2
  exit 1
fi

# ---- sign: one detached .asc per object (asset and sidecar alike) --------
# --no-sums: tebako-pkg sign must not write an aggregate SHA256SUMS — the
# release carries none (tebako#1323); `--no-sums` only suppresses that
# local convenience file.
ROOT="$(pwd)"
SIGN_TOOL="$ROOT/$PKG"
CLASSICAL_KEY="$ROOT/$WORK/release-key.asc"
PQC_ARGS=()
if [ -n "$PQC_KEY_FILE" ]; then
  PQC_ARGS=(--pqc-key-file "$ROOT/$PQC_KEY_FILE")
fi
mapfile -t OBJECT_NAMES < <(for p in "${OBJECTS[@]}"; do basename "$p"; done)
( cd "$WORK/assets" && "$SIGN_TOOL" sign --key-file "$CLASSICAL_KEY" "${PQC_ARGS[@]}" --no-sums "${OBJECT_NAMES[@]}" )

# ---- self-verify: every declared arm must verify TRUSTED before upload ---
# The sign flow registers the signing keys in this job's TEBAKO_HOME, so
# verify proves each key's chain resolves and checks every arm declared
# beside the artifact (classical, plus the .pqc.asc arm when armed).
( cd "$WORK/assets" && "$SIGN_TOOL" verify "${OBJECT_NAMES[@]}" )

mv "$WORK"/assets/*.asc out/signatures/
COUNT=$(ls out/signatures/*.asc | wc -l)
if [ "$COUNT" -ne "$EXPECTED_SIGS" ]; then
  echo "NAMED FAILURE: expected $EXPECTED_SIGS signatures over $EXPECTED_SIGNED objects (assets + sidecars; classical, plus the .pqc.asc arm when armed), have $COUNT" >&2
  exit 1
fi
echo "signed: $COUNT signatures in out/signatures/"
