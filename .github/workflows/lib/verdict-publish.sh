#!/bin/bash
# verdict-publish.sh — sign (when the signing plane is armed) and publish a
# staged spec 47 verdict directory.
#
# Inputs:
#   VERDICT_DIR           the staged directory (one *.verdict.json or
#                         verdict.json, its .sha256 sidecar, the evidence
#                         files the verdict lists)
#   VERDICT_RELEASE_TAG   the release to publish the verdict assets to; when
#                         empty the verdict stays a workflow artifact and the
#                         script prints a loud non-durable warning
#   GITHUB_REPOSITORY     defaults to tamatebako/tebako
#   GH_TOKEN              gh auth (release view/download/upload)
#
# Signing gate env (spec 09 §3 / spec 47 §5 — unsigned stays first-class):
#   TEBAKO_RELEASE_SIGNING_ENABLED=true arms signing; anything else requires
#     the verdict to declare signature.signed=false and prints the disarmed
#     notice
#   TEBAKO_RELEASE_SIGNING_KEY        base64 armored classical key (required
#                                     when armed — a fast NAMED failure)
#   TEBAKO_PQC_RELEASE_SIGNING_KEY    base64 armored PQC key (optional; when
#                                     set the verdict carries .pqc.asc too)
#   TEBAKO_SIGNER_BIN                 override for local rehearsal; default is
#                                     a previous COMPLETE release's pinned
#                                     tebako-pkg for this host platform
#                                     (sha256 against its sidecar, exactly
#                                     like lib/sign-release.sh)
#
# The signer writes <verdict>.asc (and <verdict>.pqc.asc when the PQC arm is
# armed); the generated arms must match the arms the verdict declares. The
# verdict, its sidecar, the arms and every evidence file are uploaded
# write-once (an existing asset name on the tag is a named failure), then the
# immutable citation line (URL + sha256) is printed and appended to
# $GITHUB_STEP_SUMMARY when set.
set -euo pipefail

: "${VERDICT_DIR:?VERDICT_DIR is required}"
if [ ! -d "$VERDICT_DIR" ]; then
  echo "NAMED FAILURE: verdict-dir-missing: VERDICT_DIR '$VERDICT_DIR' is not a directory" >&2
  exit 1
fi
REPO="${GITHUB_REPOSITORY:-tamatebako/tebako}"

PYTHON_BIN="${PYTHON:-python3}"
if ! command -v "$PYTHON_BIN" >/dev/null 2>&1; then
  PYTHON_BIN=python
fi
if ! command -v "$PYTHON_BIN" >/dev/null 2>&1; then
  echo "NAMED FAILURE: python-missing: python3 (or python) is required" >&2
  exit 1
fi

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  else
    "$PYTHON_BIN" - "$1" <<'PY'
import hashlib, sys
digest = hashlib.sha256()
with open(sys.argv[1], "rb") as handle:
    for chunk in iter(lambda: handle.read(1 << 20), b""):
        digest.update(chunk)
print(digest.hexdigest())
PY
  fi
}

decode_b64() {
  local dest="$1"
  local payload="$2"
  if printf '%s' "$payload" | base64 -d > "$dest" 2>/dev/null; then
    return 0
  fi
  printf '%s' "$payload" | base64 -D > "$dest"
}

# ---- locate the single verdict file --------------------------------------
verdicts=()
for candidate in "$VERDICT_DIR"/verdict.json "$VERDICT_DIR"/*.verdict.json; do
  [ -f "$candidate" ] || continue
  verdicts+=("$candidate")
done
if [ "${#verdicts[@]}" -ne 1 ]; then
  echo "NAMED FAILURE: verdict-count: expected exactly one verdict file (verdict.json or *.verdict.json) in $VERDICT_DIR, found ${#verdicts[@]}" >&2
  exit 1
fi
VERDICT="${verdicts[0]}"
VERDICT_NAME="$(basename "$VERDICT")"

# ---- re-verify the per-asset sidecar (spec 47 §3.2) ----------------------
SIDECAR="$VERDICT.sha256"
if [ ! -f "$SIDECAR" ]; then
  echo "NAMED FAILURE: sidecar-missing: $SIDECAR is not beside the verdict (spec 47 §4)" >&2
  exit 1
fi
want=$(awk 'NR == 1 { print $1 }' "$SIDECAR")
want_name=$(awk 'NR == 1 { print $2 }' "$SIDECAR" | sed 's/^\*//')
case "$want" in
  "" | *[!0-9a-fA-F]*)
    echo "NAMED FAILURE: sidecar-malformed: $SIDECAR does not carry a 64-hex digest" >&2
    exit 1
    ;;
esac
if [ "${#want}" -ne 64 ] || [ "$want_name" != "$VERDICT_NAME" ]; then
  echo "NAMED FAILURE: sidecar-malformed: $SIDECAR must be '<64hex>  $VERDICT_NAME'" >&2
  exit 1
fi
VERDICT_SHA=$(sha256_of "$VERDICT" | tr 'A-F' 'a-f')
want_lc=$(printf '%s' "$want" | tr 'A-F' 'a-f')
if [ "$VERDICT_SHA" != "$want_lc" ]; then
  echo "NAMED FAILURE: sidecar-mismatch: $VERDICT_NAME hashes to $VERDICT_SHA but $SIDECAR declares $want_lc" >&2
  exit 1
fi

work="$(mktemp -d)"
work="$(cd "$work" && pwd)"
trap 'rm -rf "$work"' EXIT

# ---- read the verdict's claims, re-verify its evidence digests ------------
"$PYTHON_BIN" - "$VERDICT" "$VERDICT_DIR" "$work" <<'PY'
import hashlib
import json
import pathlib
import sys

verdict_path = pathlib.Path(sys.argv[1])
verdict_dir = pathlib.Path(sys.argv[2])
work = pathlib.Path(sys.argv[3])
try:
    doc = json.loads(verdict_path.read_text(encoding="utf-8"))
except Exception as exc:
    sys.exit(f"NAMED FAILURE: verdict-parse: cannot parse {verdict_path}: {exc}")
if not isinstance(doc, dict):
    sys.exit(f"NAMED FAILURE: verdict-parse: {verdict_path} is not a JSON object")
sig = doc.get("signature")
if not isinstance(sig, dict) or not isinstance(sig.get("signed"), bool):
    sys.exit(f"NAMED FAILURE: verdict-parse: {verdict_path} has no signature.signed boolean")
arms = []
classical_asc = ""
pqc_asc = ""
for arm in ("classical", "pqc"):
    value = sig.get(arm)
    if value is None:
        continue
    if not isinstance(value, dict) or not isinstance(value.get("asc"), str) or not value["asc"]:
        sys.exit(f"NAMED FAILURE: verdict-parse: signature.{arm}.asc is missing or malformed in {verdict_path}")
    asc = value["asc"]
    if "/" in asc or "\\" in asc or asc in (".", ".."):
        sys.exit(f"NAMED FAILURE: evidence-path-unsafe: signature.{arm}.asc '{asc}' is not a bare file name")
    arms.append(asc)
    if arm == "classical":
        classical_asc = asc
    else:
        pqc_asc = asc
if len(set(arms)) != len(arms):
    sys.exit("NAMED FAILURE: verdict-parse: the verdict declares duplicate signature arm names")
rows = doc.get("evidence")
if not isinstance(rows, list):
    sys.exit(f"NAMED FAILURE: verdict-parse: {verdict_path} has no evidence list")
evidence = []
for row in rows:
    if not isinstance(row, dict) or not isinstance(row.get("name"), str) or not isinstance(row.get("sha256"), str):
        sys.exit(f"NAMED FAILURE: verdict-parse: an evidence row is malformed in {verdict_path}")
    name = row["name"]
    if not name or "/" in name or "\\" in name or name in (".", ".."):
        sys.exit(f"NAMED FAILURE: evidence-path-unsafe: '{name}' is not a bare file name")
    path = verdict_dir / name
    if not path.is_file():
        sys.exit(f"NAMED FAILURE: evidence-missing: {name} is not staged in {verdict_dir}")
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    actual = digest.hexdigest()
    if actual != row["sha256"].lower():
        sys.exit(
            f"NAMED FAILURE: evidence-digest-mismatch: {name} hashes to {actual}, "
            f"the verdict declares {row['sha256']}"
        )
    evidence.append(name)
result = doc.get("result") if isinstance(doc.get("result"), dict) else {}
def write_text(name, text):
    # newline="\n" on every platform: the shell reads these files line-wise
    # and a Windows Python text-mode CRLF would leave a trailing \r in every
    # token (the jail-conformance windows-latest staged-file-missing).
    with open(work / name, "w", encoding="utf-8", newline="\n") as handle:
        handle.write(text)

def write_lines(name, items):
    text = "\n".join(items)
    if text:
        text += "\n"
    write_text(name, text)

write_text("signed", "true" if sig["signed"] else "false")
write_lines("arms", arms)
write_lines("evidence", evidence)
write_text("classical_asc", classical_asc)
write_text("pqc_asc", pqc_asc)
write_text(
    "meta",
    "\n".join([str(doc.get("kind", "")), str(doc.get("id", "")), str(result.get("status", ""))]) + "\n",
)
PY

SIGNED_CLAIM="$(cat "$work/signed")"
CLASSICAL_ASC="$(cat "$work/classical_asc")"
PQC_ASC="$(cat "$work/pqc_asc")"
VERDICT_KIND=$(sed -n '1p' "$work/meta")
VERDICT_ID=$(sed -n '2p' "$work/meta")
VERDICT_STATUS=$(sed -n '3p' "$work/meta")

ARMS=()
while IFS= read -r line || [ -n "$line" ]; do
  if [ -n "$line" ]; then
    ARMS+=("$line")
  fi
done < "$work/arms"

EVIDENCE=()
while IFS= read -r line || [ -n "$line" ]; do
  if [ -n "$line" ]; then
    EVIDENCE+=("$line")
  fi
done < "$work/evidence"
EVIDENCE_COUNT="${#EVIDENCE[@]}"

abs_dir="$(cd "$VERDICT_DIR" && pwd)"

# ---- sign + self-verify when armed; require the unsigned claim otherwise --
if [ "${TEBAKO_RELEASE_SIGNING_ENABLED:-}" = "true" ]; then
  if [ -z "${TEBAKO_RELEASE_SIGNING_KEY:-}" ]; then
    echo "NAMED FAILURE: signing-key-missing: TEBAKO_RELEASE_SIGNING_ENABLED=true but TEBAKO_RELEASE_SIGNING_KEY is not set" >&2
    exit 1
  fi
  if [ "$SIGNED_CLAIM" != "true" ]; then
    echo "NAMED FAILURE: signature-claim-mismatch: signing is armed but $VERDICT_NAME declares signature.signed=false — emit the verdict with signed=true" >&2
    exit 1
  fi
  if ! decode_b64 "$work/release-key.asc" "$TEBAKO_RELEASE_SIGNING_KEY"; then
    echo "NAMED FAILURE: signing-key-invalid: TEBAKO_RELEASE_SIGNING_KEY is not valid base64" >&2
    exit 1
  fi
  chmod 600 "$work/release-key.asc"
  sign_args=(--key-file "$work/release-key.asc")
  if [ -n "${TEBAKO_PQC_RELEASE_SIGNING_KEY:-}" ]; then
    if ! decode_b64 "$work/pqc-release-key.asc" "$TEBAKO_PQC_RELEASE_SIGNING_KEY"; then
      echo "NAMED FAILURE: signing-key-invalid: TEBAKO_PQC_RELEASE_SIGNING_KEY is not valid base64" >&2
      exit 1
    fi
    chmod 600 "$work/pqc-release-key.asc"
    sign_args+=(--pqc-key-file "$work/pqc-release-key.asc")
    echo "pqc arm armed: the verdict carries a .pqc.asc beside its .asc"
  else
    echo "pqc arm not armed (TEBAKO_PQC_RELEASE_SIGNING_KEY is unset) — signing classical-only"
  fi

  if [ -n "${TEBAKO_SIGNER_BIN:-}" ]; then
    if [ ! -x "$TEBAKO_SIGNER_BIN" ]; then
      echo "NAMED FAILURE: signer-missing: TEBAKO_SIGNER_BIN '$TEBAKO_SIGNER_BIN' is not executable" >&2
      exit 1
    fi
    signer_bin="$TEBAKO_SIGNER_BIN"
    echo "signing tool: $signer_bin (TEBAKO_SIGNER_BIN override)"
  else
    # The pinned signer must execute on this runner: sign-release.sh
    # (ubuntu finalize) pins linux-gnu-x86_64, but the jail-conformance
    # legs publish from macos-15 and windows-latest — pick the host
    # platform's tebako-pkg asset (same naming finalize.sh publishes).
    host_os=$(uname -s)
    host_arch=$(uname -m)
    host_platform=""
    case "$host_os:$host_arch" in
      Linux:x86_64) host_platform=linux-gnu-x86_64 ;;
      Linux:aarch64 | Linux:arm64) host_platform=linux-gnu-arm64 ;;
      Darwin:arm64) host_platform=macos-arm64 ;;
      Darwin:x86_64) host_platform=macos-x86_64 ;;
      MINGW*:x86_64 | MSYS*:x86_64 | CYGWIN*:x86_64) host_platform=windows-ucrt64 ;;
    esac
    if [ -z "$host_platform" ]; then
      echo "NAMED FAILURE: signer-platform-unknown: no tebako-pkg asset for this host ($host_os/$host_arch)" >&2
      exit 1
    fi
    pkg_re="^tebako-pkg-[0-9][^-]*-${host_platform}(\.exe)?$"
    prev_tag=""
    prev_pkg=""
    prev_mode=""
    while IFS= read -r t; do
      [ -n "$t" ] || continue
      if [ -n "${VERDICT_RELEASE_TAG:-}" ] && [ "$t" = "$VERDICT_RELEASE_TAG" ]; then
        continue
      fi
      names=$(gh release view "$t" --repo "$REPO" --json assets --jq '.assets[].name' 2>/dev/null || true)
      pkg=$(printf '%s\n' "$names" | grep -E "$pkg_re" | head -1 || true)
      if [ -n "$pkg" ] && printf '%s\n' "$names" | grep -qx "$pkg.sha256"; then
        prev_tag="$t"; prev_pkg="$pkg"; prev_mode=sidecar; break
      fi
      if [ -n "$pkg" ] && printf '%s\n' "$names" | grep -qx "SHA256SUMS"; then
        prev_tag="$t"; prev_pkg="$pkg"; prev_mode=legacy; break
      fi
      echo "skipping partial release $t (no $host_platform tebako-pkg sidecar or SHA256SUMS — its finalize never completed)"
    done < <(gh release list --repo "$REPO" --json tagName --limit 50 --jq '.[].tagName')
    if [ -z "$prev_tag" ]; then
      echo "NAMED FAILURE: signer-missing: no complete release before ${VERDICT_RELEASE_TAG:-<newest>} to source the signing tool from" >&2
      exit 1
    fi
    echo "signing tool: $prev_pkg from $prev_tag ($prev_mode pin)"
    mkdir -p "$work/tool"
    if [ "$prev_mode" = "sidecar" ]; then
      gh release download "$prev_tag" --repo "$REPO" --dir "$work/tool" \
        --pattern "$prev_pkg" --pattern "$prev_pkg.sha256" --clobber
      want_pin=$(awk 'NR == 1 { print $1 }' "$work/tool/$prev_pkg.sha256")
    else
      gh release download "$prev_tag" --repo "$REPO" --dir "$work/tool" \
        --pattern "$prev_pkg" --pattern 'SHA256SUMS' --clobber
      want_pin=$(grep "  $prev_pkg\$" "$work/tool/SHA256SUMS" | head -1 | cut -d' ' -f1 || true)
    fi
    if [ -z "$want_pin" ]; then
      echo "NAMED FAILURE: signer-unpinned: $prev_pkg has no pin in $prev_tag ($prev_mode)" >&2
      exit 1
    fi
    actual_pin=$(sha256_of "$work/tool/$prev_pkg" | tr 'A-F' 'a-f')
    want_pin_lc=$(printf '%s' "$want_pin" | tr 'A-F' 'a-f')
    if [ "$actual_pin" != "$want_pin_lc" ]; then
      echo "NAMED FAILURE: signer-digest-mismatch: $prev_pkg hashes to $actual_pin but $prev_tag pins $want_pin_lc" >&2
      exit 1
    fi
    chmod +x "$work/tool/$prev_pkg"
    signer_bin="$work/tool/$prev_pkg"
  fi
  signer_dir="$(cd "$(dirname "$signer_bin")" && pwd)"
  signer_abs="$signer_dir/$(basename "$signer_bin")"
  ( cd "$abs_dir" && "$signer_abs" sign "${sign_args[@]}" --no-sums "$VERDICT_NAME" )
  ( cd "$abs_dir" && "$signer_abs" verify "$VERDICT_NAME" )
else
  if [ "$SIGNED_CLAIM" = "true" ]; then
    echo "NAMED FAILURE: signature-claim-mismatch: signing is disarmed (TEBAKO_RELEASE_SIGNING_ENABLED != 'true') but $VERDICT_NAME declares signature.signed=true — arm signing or re-emit the verdict unsigned" >&2
    exit 1
  fi
  echo "verdict signing disarmed (TEBAKO_RELEASE_SIGNING_ENABLED != 'true') — unsigned stays first-class (spec 00 invariant 7)"
fi

# ---- the generated arms must match the arms the verdict declares ----------
"$PYTHON_BIN" - "$work/arms" "$abs_dir" "$VERDICT_NAME" <<'PY'
import pathlib
import sys

arms_file = pathlib.Path(sys.argv[1])
verdict_dir = pathlib.Path(sys.argv[2])
verdict_name = sys.argv[3]
declared = sorted(line for line in arms_file.read_text(encoding="utf-8").splitlines() if line)
generated = sorted(
    name
    for name in (f"{verdict_name}.asc", f"{verdict_name}.pqc.asc")
    if (verdict_dir / name).is_file()
)
if declared != generated:
    sys.exit(
        f"NAMED FAILURE: signature-arm-mismatch: the verdict declares arms {declared} "
        f"but the signer produced {generated}"
    )
for name in declared:
    if not (verdict_dir / name).is_file():
        sys.exit(f"NAMED FAILURE: signature-missing: declared arm '{name}' is not staged in {verdict_dir}")
PY

# ---- the publish set: verdict, sidecar, arms, evidence --------------------
UPLOAD=("$VERDICT_NAME" "$VERDICT_NAME.sha256")
if [ "${#ARMS[@]}" -gt 0 ]; then
  for arm in "${ARMS[@]}"; do
    UPLOAD+=("$arm")
  done
fi
if [ "${#EVIDENCE[@]}" -gt 0 ]; then
  for item in "${EVIDENCE[@]}"; do
    UPLOAD+=("$item")
  done
fi
for name in "${UPLOAD[@]}"; do
  if [ ! -f "$abs_dir/$name" ]; then
    echo "NAMED FAILURE: staged-file-missing: $name is not staged in $VERDICT_DIR" >&2
    exit 1
  fi
done

if [ -n "${VERDICT_RELEASE_TAG:-}" ]; then
  err_file="$work/gh-release.err"
  if ! existing=$(gh release view "$VERDICT_RELEASE_TAG" --repo "$REPO" --json assets --jq '.assets[].name' 2>"$err_file"); then
    echo "NAMED FAILURE: release-unreadable: cannot read release '$VERDICT_RELEASE_TAG' in $REPO: $(cat "$err_file")" >&2
    exit 1
  fi
  collisions=()
  for name in "${UPLOAD[@]}"; do
    if printf '%s\n' "$existing" | grep -Fxq "$name"; then
      collisions+=("$name")
    fi
  done
  if [ "${#collisions[@]}" -gt 0 ]; then
    echo "NAMED FAILURE: release-asset-exists: $VERDICT_RELEASE_TAG already carries ${collisions[*]} (verdict assets are write-once; a re-run produces a new verdict id)" >&2
    exit 1
  fi
  upload_paths=()
  for name in "${UPLOAD[@]}"; do
    upload_paths+=("$abs_dir/$name")
  done
  if ! gh release upload "$VERDICT_RELEASE_TAG" "${upload_paths[@]}" --repo "$REPO"; then
    echo "NAMED FAILURE: release-upload-failed: gh release upload to $VERDICT_RELEASE_TAG failed" >&2
    exit 1
  fi
  URL="https://github.com/${REPO}/releases/download/${VERDICT_RELEASE_TAG}/${VERDICT_NAME}"
  echo "citation: ${URL} sha256=${VERDICT_SHA}"
  if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    {
      echo "### Verification verdict published"
      echo ""
      echo "- kind: \`${VERDICT_KIND}\` · id: \`${VERDICT_ID}\` · result: \`${VERDICT_STATUS}\`"
      echo "- verdict: \`${VERDICT_NAME}\` (sha256 \`${VERDICT_SHA}\`)"
      echo "- citation: ${URL}"
      if [ "$SIGNED_CLAIM" = "true" ]; then
        if [ -n "$PQC_ASC" ]; then
          echo "- signature: signed (classical, pqc)"
        else
          echo "- signature: signed (classical)"
        fi
      else
        echo "- signature: unsigned (signing disarmed)"
      fi
      echo "- evidence: ${EVIDENCE_COUNT} file(s)"
    } >> "$GITHUB_STEP_SUMMARY"
  fi
else
  echo "::warning::verdict NOT durably published — VERDICT_RELEASE_TAG is empty; the staged verdict in $VERDICT_DIR is only a workflow artifact that expires (spec 47 §1). Set the publish tag to make it durable."
fi
