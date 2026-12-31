#!/bin/bash
# sign.sh — the press GitHub Action's signing step: the detached OpenPGP
# signature lane (`tebako sign`, spec 09 §5b) over the pressed artifact
# AND its `.sha256` sidecar — the same object set the release pipeline
# signs (an asset and its per-asset sidecar).
#
# Env:
#   TEBAKO_ARTIFACT       the pressed package path (the press step's output)
#   TEBAKO_SIDECAR        its `.sha256` sidecar path
#   TEBAKO_SIGNING_KEY_FILE  armored OpenPGP secret key file
#   TEBAKO_PQC_KEY_FILE      armored PQC secret key file (optional)
#   TEBAKO_PQC_PROFILE       hybrid | cnsa2 (optional)
# A passphrase-protected key reads its passphrase from the non-argv
# environment source `tebako sign` already honors:
# TEBAKO_SIGNING_KEY_PASSPHRASE or TEBAKO_SIGNING_KEY_PASSPHRASE_FILE.
# Step outputs: signature, pqc-signature, sidecar-signature.
set -euo pipefail

die() {
    echo "sign.sh: $*" >&2
    exit 1
}

artifact="${TEBAKO_ARTIFACT:-}"
sidecar="${TEBAKO_SIDECAR:-}"
key_file="${TEBAKO_SIGNING_KEY_FILE:-}"
pqc_key_file="${TEBAKO_PQC_KEY_FILE:-}"
pqc_profile="${TEBAKO_PQC_PROFILE:-}"

[ -n "$artifact" ] && [ -f "$artifact" ] || die "no pressed artifact to sign (TEBAKO_ARTIFACT='$artifact')"
[ -n "$sidecar" ] && [ -f "$sidecar" ] || die "no sidecar to sign (TEBAKO_SIDECAR='$sidecar')"
[ -n "$key_file" ] || die "no signing key file given (signing-key-file)"
[ -f "$key_file" ] || die "signing key file not found: $key_file"
if [ -n "$pqc_key_file" ] && [ ! -f "$pqc_key_file" ]; then
    die "pqc key file not found: $pqc_key_file"
fi

args=(--no-sums --key-file "$key_file")
if [ -n "$pqc_key_file" ]; then
    args+=(--pqc-key-file "$pqc_key_file")
fi
if [ -n "$pqc_profile" ]; then
    args+=(--pqc-profile "$pqc_profile")
fi
args+=("$artifact" "$sidecar")

tebako sign "${args[@]}"

signature="$artifact.asc"
sidecar_signature="$sidecar.asc"
pqc_signature=""
for candidate in "$artifact.pqc.asc" "$artifact.ml-dsa87.asc"; do
    if [ -f "$candidate" ]; then
        pqc_signature="$candidate"
    fi
done
[ -f "$signature" ] || die "tebako sign reported success but $signature is absent"
[ -f "$sidecar_signature" ] || die "tebako sign reported success but $sidecar_signature is absent"

echo "sign.sh: signed $artifact ($signature${pqc_signature:+, $pqc_signature}) and its sidecar ($sidecar_signature)"
if [ -n "${GITHUB_OUTPUT:-}" ]; then
    {
        echo "signature=$signature"
        echo "pqc-signature=$pqc_signature"
        echo "sidecar-signature=$sidecar_signature"
    } >>"$GITHUB_OUTPUT"
fi
