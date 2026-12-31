#!/bin/bash
# press.sh — the press GitHub Action's press step: assemble `tebako press`
# from the action inputs, run it, and write the pressed artifact's
# per-asset `.sha256` sidecar beside it (the release's own sidecar
# grammar, `.github/workflows/lib/finalize.sh`: `<digest>  <asset>`,
# spec 09 §2's trust anchor).
#
# Inputs arrive as environment (the action maps its inputs 1:1):
#   TEBAKO_RECIPE TEBAKO_ROOT TEBAKO_ENTRY TEBAKO_ENGINE TEBAKO_OUTPUT
#   TEBAKO_PLATFORM TEBAKO_MODE TEBAKO_FORMAT TEBAKO_EXTRA_ARGS
# Step outputs (written to $GITHUB_OUTPUT when set, printed otherwise):
#   artifact, sha256, sidecar
set -euo pipefail

die() {
    echo "press.sh: $*" >&2
    exit 1
}

command -v tebako >/dev/null 2>&1 || die "tebako is not on PATH — the install step did not run"

args=()
if [ -n "${TEBAKO_RECIPE:-}" ]; then
    if [ -n "${TEBAKO_ROOT:-}" ] || [ -n "${TEBAKO_ENTRY:-}" ] || [ -n "${TEBAKO_ENGINE:-}" ]; then
        die "--recipe carries the root, entry point and engine itself — leave root/entry/engine empty when a recipe is given"
    fi
    args+=(--recipe "$TEBAKO_RECIPE")
else
    if [ -n "${TEBAKO_ROOT:-}" ]; then args+=(-r "$TEBAKO_ROOT"); fi
    if [ -n "${TEBAKO_ENTRY:-}" ]; then args+=(-e "$TEBAKO_ENTRY"); fi
    if [ -n "${TEBAKO_ENGINE:-}" ]; then args+=(--engine "$TEBAKO_ENGINE"); fi
fi
if [ -n "${TEBAKO_OUTPUT:-}" ]; then args+=(-o "$TEBAKO_OUTPUT"); fi
if [ -n "${TEBAKO_PLATFORM:-}" ]; then args+=(--platform "$TEBAKO_PLATFORM"); fi
if [ -n "${TEBAKO_MODE:-}" ]; then args+=(-m "$TEBAKO_MODE"); fi
if [ -n "${TEBAKO_FORMAT:-}" ]; then args+=(--format "$TEBAKO_FORMAT"); fi
if [ -n "${TEBAKO_EXTRA_ARGS:-}" ]; then
    read -r -a extra <<<"$TEBAKO_EXTRA_ARGS"
    args+=("${extra[@]}")
fi

log="$(mktemp)"
trap 'rm -f "$log"' EXIT
set +e
tebako press "${args[@]}" 2>&1 | tee "$log"
status="${PIPESTATUS[0]}"
set -e
[ "$status" -eq 0 ] || die "tebako press failed (exit $status)"

# `tebako press` announces its output: Created tebako package at "<path>"
artifact="$(sed -n 's/^Created tebako package at "\(.*\)"$/\1/p' "$log" | tail -n 1)"
if [ -z "$artifact" ] && [ -n "${TEBAKO_OUTPUT:-}" ]; then
    artifact="$TEBAKO_OUTPUT"
fi
[ -n "$artifact" ] || die "tebako press succeeded but announced no package path — pass the output input explicitly"
[ -f "$artifact" ] || die "the pressed package is missing: $artifact"

if command -v sha256sum >/dev/null 2>&1; then
    digest="$(sha256sum "$artifact" | awk '{print $1}')"
else
    digest="$(shasum -a 256 "$artifact" | awk '{print $1}')"
fi
sidecar="$artifact.sha256"
printf '%s  %s\n' "$digest" "$(basename "$artifact")" >"$sidecar"
echo "press.sh: pressed $artifact ($digest)"
echo "press.sh: sidecar $sidecar"

if [ -n "${GITHUB_OUTPUT:-}" ]; then
    {
        echo "artifact=$artifact"
        echo "sha256=$digest"
        echo "sidecar=$sidecar"
    } >>"$GITHUB_OUTPUT"
fi
