#!/bin/bash
# compliance-cli.sh — the pinned tebako CLI that composes and verifies the
# product release's compliance bundle (spec 45 §10, tebako#1390). Sourced
# by lib/compliance-bundle.sh and lib/compliance-verify.sh; never executed
# directly.
#
# Resolution order (the lib/sign-release.sh idiom — a release is never the
# first execution of its own bits where a published pin exists):
#   1. TEBAKO_COMPLIANCE_CLI — an explicit local-rehearsal override.
#   2. A previous COMPLETE release's tebako-<ver>-linux-gnu-x86_64,
#      sha256-verified against that release's own <asset>.sha256 sidecar
#      (legacy pre-sidecar releases: its SHA256SUMS), whose `compliance
#      bundle` usage advertises the --release-assets lane.
#   3. Bootstrap: while no published CLI serves the lane yet (the lane's
#      first release), this release's own tebako-<VERSION>-linux-gnu-x86_64
#      asset, verified against the release sidecar finalize.sh wrote from
#      the build leg's sha fragment. Said out loud; every later release
#      pins the previous release's CLI.
#
# The resolved binary path is cached in <work>/cli-path so the job's
# later verify step reuses the same tool.
#
# Caller env: TAG, VERSION, GH_TOKEN, WORK (an absolute or relative dir).

compliance_sha256_of() {  # <file> → lowercase sha256 hex
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d' ' -f1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | cut -d' ' -f1
  else
    openssl dgst -sha256 -r "$1" | cut -d' ' -f1
  fi
}

# True when the CLI's `compliance bundle` usage advertises the lane the
# caller needs. Default: the --release-assets lane (added by
# tebako#1390); lib/stack-sbom.sh sets TEBAKO_CLI_NEED="sbom --stack"
# (added by tebako#1476) so a previous release's CLI only pins when it
# serves the verb it is being pinned for.
compliance_cli_serves_release_lane() {  # <cli>
  local usage need
  need="${TEBAKO_CLI_NEED:---release-assets}"
  case "$need" in
    "sbom --stack") usage=$("$1" sbom --stack 2>&1 || true) ;;
    *) usage=$("$1" compliance bundle 2>&1 || true) ;;
  esac
  case "$usage" in
    *"$need"*) return 0 ;;
    *) return 1 ;;
  esac
}

compliance_cli_pin_previous() {
  local t prev name names mode want pkg
  while read -r t; do
    [ -n "$t" ] || continue
    [ "$t" = "$TAG" ] && continue
    prev="${t#v}"
    name="tebako-${prev}-linux-gnu-x86_64"
    names=$(gh release view "$t" --json assets --jq '.assets[].name' 2>/dev/null || true)
    if ! printf '%s\n' "$names" | grep -qx "$name"; then
      continue
    fi
    if printf '%s\n' "$names" | grep -qx "$name.sha256"; then
      mode=sidecar
    elif printf '%s\n' "$names" | grep -qx "SHA256SUMS"; then
      mode=legacy
    else
      echo "skipping partial release $t (no $name sidecar or SHA256SUMS — its finalize never completed)" >&2
      continue
    fi
    rm -rf "$WORK/tool"
    mkdir -p "$WORK/tool"
    if [ "$mode" = sidecar ]; then
      gh release download "$t" --dir "$WORK/tool" \
        --pattern "$name" --pattern "$name.sha256" --clobber >&2 \
        || { echo "NAMED FAILURE: cannot download $name from $t ($mode pin)" >&2; exit 1; }
      want=$(awk 'NR == 1 { print $1 }' "$WORK/tool/$name.sha256")
    else
      gh release download "$t" --dir "$WORK/tool" \
        --pattern "$name" --pattern 'SHA256SUMS' --clobber >&2 \
        || { echo "NAMED FAILURE: cannot download $name from $t ($mode pin)" >&2; exit 1; }
      want=$(grep "  $name\$" "$WORK/tool/SHA256SUMS" | cut -d' ' -f1 || true)
    fi
    pkg="$WORK/tool/$name"
    if [ -z "$want" ]; then
      echo "NAMED FAILURE: $name has no pin in $t ($mode)" >&2
      exit 1
    fi
    actual=$(compliance_sha256_of "$pkg")
    if [ "$actual" != "$want" ]; then
      echo "NAMED FAILURE: $name from $t hashes to $actual but its $mode pin declares $want" >&2
      exit 1
    fi
    chmod +x "$pkg"
    if compliance_cli_serves_release_lane "$pkg"; then
      echo "compliance tool: $name from $t ($mode pin) — serves the ${TEBAKO_CLI_NEED:---release-assets} lane" >&2
      echo "$pkg" > "$WORK/cli-path"
      echo "previous:$t" > "$WORK/cli-origin"
      return 0
    fi
    echo "release $t's $name does not serve the ${TEBAKO_CLI_NEED:---release-assets} lane — looking further back" >&2
  done < <(gh release list --json tagName --limit 50 --jq '.[].tagName')
  return 1
}

compliance_cli_bootstrap_self() {
  local name="tebako-${VERSION}-linux-gnu-x86_64" pkg want actual
  if [ ! -f "out/sidecars/$name.sha256" ]; then
    echo "NAMED FAILURE: bootstrap compliance tool: out/sidecars/$name.sha256 is missing — finalize.sh must run before the compliance bundle (it anchors the staged release bytes)" >&2
    exit 1
  fi
  rm -rf "$WORK/self"
  mkdir -p "$WORK/self"
  gh release download "$TAG" --dir "$WORK/self" --pattern "$name" --clobber >&2 \
    || { echo "NAMED FAILURE: bootstrap compliance tool: cannot download this release's $name from $TAG" >&2; exit 1; }
  pkg="$WORK/self/$name"
  want=$(awk 'NR == 1 { print $1 }' "out/sidecars/$name.sha256")
  actual=$(compliance_sha256_of "$pkg")
  if [ "$actual" != "$want" ]; then
    echo "NAMED FAILURE: this release's $name hashes to $actual but the release sidecar finalize staged declares $want" >&2
    exit 1
  fi
  chmod +x "$pkg"
  if ! compliance_cli_serves_release_lane "$pkg"; then
    echo "NAMED FAILURE: this release's $name does not serve the ${TEBAKO_CLI_NEED:---release-assets} lane" >&2
    exit 1
  fi
  echo "compliance tool: $name from this release $TAG (bootstrap — no published release's tebako CLI serves the --release-assets lane yet; pinned to the sidecar finalize.sh wrote from the build leg's sha fragment)" >&2
  echo "$pkg" > "$WORK/cli-path"
  echo "bootstrap:$TAG" > "$WORK/cli-origin"
}

# Echo the resolved CLI path on stdout; progress lines go to stderr.
resolve_compliance_cli() {
  if [ -s "$WORK/cli-path" ] && [ -x "$(cat "$WORK/cli-path")" ]; then
    cat "$WORK/cli-path"
    return 0
  fi
  if [ -n "${TEBAKO_COMPLIANCE_CLI:-}" ]; then
    if [ ! -x "$TEBAKO_COMPLIANCE_CLI" ]; then
      echo "NAMED FAILURE: TEBAKO_COMPLIANCE_CLI '$TEBAKO_COMPLIANCE_CLI' is not executable" >&2
      return 1
    fi
    echo "compliance tool: $TEBAKO_COMPLIANCE_CLI (TEBAKO_COMPLIANCE_CLI override)" >&2
    echo "$TEBAKO_COMPLIANCE_CLI" > "$WORK/cli-path"
    echo "override" > "$WORK/cli-origin"
    echo "$TEBAKO_COMPLIANCE_CLI"
    return 0
  fi
  if compliance_cli_pin_previous; then
    cat "$WORK/cli-path"
    return 0
  fi
  compliance_cli_bootstrap_self
  cat "$WORK/cli-path"
}
