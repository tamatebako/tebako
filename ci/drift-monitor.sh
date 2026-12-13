#!/usr/bin/env bash
# drift-monitor.sh — the CI environment drift monitor (tebako#1191's open
# half), driven weekly by .github/workflows/drift-monitor.yml.
#
# The classes it guards against have each already cost a red build with no
# warning: a dependency deprecating an API the workspace compiles against
# (rustls ring::default_provider — a plain warning until ci.yml's clippy
# `-D warnings` promoted it), a GitHub-hosted runner image retiring, and
# the vcpkg binary-cache provider drifting (the x-gha removal left
# run-vcpkg's injected spec meaning "no cache"). The monitor REPORTS: every
# finding is a ::warning annotation plus a section in the standing
# "CI environment drift report" issue, and a finding NEVER fails the job —
# the job goes red only when the monitor itself breaks.
#
# Subcommands (one workflow job runs them in order):
#
#   rust [--write-baseline]
#     cargo check --workspace --all-targets --message-format=short, collect
#     every `use of deprecated` diagnostic, normalize each to a stable key
#     "<workspace-relative path> :: <deprecated item>" (no line numbers —
#     they drift on every edit), then diff against the committed baseline
#     ci/drift-monitor.deprecations.txt: keys appearing since the baseline
#     are the NEW-deprecation finding, baseline keys no longer seen are
#     STALE (the fix or the dep moved — the baseline needs a refresh).
#     RUSTFLAGS gains --cap-lints=warn so an in-source deny(deprecated)
#     can never turn the probe red. A compile failure of the workspace
#     itself is a finding (a floated dependency broke the build — exactly
#     this monitor's class), not a job failure.
#     --write-baseline regenerates the baseline from the current run; that
#     is the refresh path after a human reviews the NEW entries:
#       bash ci/drift-monitor.sh rust --write-baseline
#       git add ci/drift-monitor.deprecations.txt
#
#   images
#     Every GitHub-hosted runner label this repo's workflows select, diffed
#     against the supported-image table in actions/runner-images' README.
#     Label extraction rules (all positions that can feed runs-on:):
#       - `runs-on: <label>` scalars and `runs-on: [a, b]` lists
#       - matrix entries: `- os: <l>`, `os: [a, b]`, `os: <l>` and the
#         tiers generator's `"os":"<l>"` JSON fragments
#       - `runner: <l>` keys in benchmarks/platforms.yaml (benchmark.yml's
#         matrix is generated from that document)
#     Candidates must match ^(ubuntu|windows|macos|xcode)-[0-9a-z][0-9a-z.-]*$
#     so comment prose mentioning a label never registers. A label no
#     longer listed upstream is a finding per label (with the files that
#     select it). The README's Announcements + Image Deprecation Policy
#     sections and the open `Announcement`-label issues land verbatim in
#     the report so upcoming brownouts are visible ahead of time.
#
#   vcpkg
#     Runs after ci/vcpkg-nuget-cache.sh. Asserts the effective
#     VCPKG_BINARY_SOURCES names the NuGet provider and not the removed
#     x-gha one, then performs the same sqfs-sys manifest install ci.yml
#     does and requires >= 1 package RESTORED from the NuGet feed — a feed
#     or provider that stopped restoring is found here, not by the next
#     from-source cold build. The two buildtree helpers (vcpkg-cmake,
#     vcpkg-cmake-config) legitimately report NotFound (the first-push
#     token quirk documented in ci/vcpkg-nuget-cache.sh); they are
#     informational only. Needs VCPKG_ROOT_DIR (the run-vcpkg install dir).
#
#   report
#     Assembles the per-check fragments into the job summary and maintains
#     the ONE tracking issue (title "CI environment drift report", label
#     "CI" when that label exists): created when absent with findings,
#     otherwise a dated comment per run whose findings fingerprint changed
#     — identical findings two runs in a row produce no comment. Needs
#     GH_TOKEN + GITHUB_REPOSITORY (skipped locally).
#
# Local use: every subcommand works off-CI (rust needs the workspace's
# usual vcpkg env; images/report need gh auth). Scratch state lands in
# ${RUNNER_TEMP:-<repo>/target-drift}/drift-monitor — target-drift is on
# the local exclude list, never committed.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

ISSUE_TITLE="CI environment drift report"
BASELINE="ci/drift-monitor.deprecations.txt"
WORK="${DRIFT_WORK:-${RUNNER_TEMP:-$REPO_ROOT/target-drift}/drift-monitor}"
REPORT_DIR="$WORK/report"
mkdir -p "$REPORT_DIR"

warn_gh() {
  # Single-line ::warning; %, CR and LF are workflow-command protocol
  # characters — flatten them out of the message.
  printf '::warning title=drift-monitor::%s\n' "$(printf '%s' "$1" | tr '%\n\r' '%%   ')"
}

status_write() { printf '%s\n' "$2" > "$REPORT_DIR/$1.status"; }
fragment() { cat > "$REPORT_DIR/$1.md"; }
finding_add() { printf '%s\n' "$2" >> "$REPORT_DIR/$1.findings"; }
join_csv() { paste -sd',' - | sed 's/,/, /g'; }

# --- rust ------------------------------------------------------------------

emit_baseline_header() {
  cat <<'EOF'
# ci/drift-monitor.deprecations.txt — baseline for ci/drift-monitor.sh's
# rust probe (the drift-monitor workflow, tebako#1191).
#
# One key per line:  <workspace-relative path> :: <deprecated item>
# No line numbers — they drift on every edit. # and blank lines are ignored.
#
# Refresh after reviewing the monitor's NEW-deprecation report:
#   bash ci/drift-monitor.sh rust --write-baseline
#   git add ci/drift-monitor.deprecations.txt
#
# Seeded empty (2026-12-13): main carries no known unreviewed deprecations,
# so the first run that finds any reports them all as NEW — review, fix or
# allow, then refresh this file.
EOF
}

cmd_rust() {
  local write_baseline=0
  [ "${1:-}" = "--write-baseline" ] && write_baseline=1
  local log="$WORK/rust-check.log" current="$WORK/rust-current.txt"
  local rc=0
  # --cap-lints=warn: deprecations stay visible but can never be errors,
  # whatever any crate's in-source lint attributes say. --message-format=
  # short keeps one diagnostic per line:
  #   path:line:col: warning: use of deprecated <kind> `<item>`
  local rflags="${RUSTFLAGS:-} --cap-lints=warn"
  echo "::group::cargo check --workspace --all-targets (deprecation probe)"
  if command -v timeout >/dev/null 2>&1; then
    RUSTFLAGS="$rflags" timeout 5400 cargo check --workspace --all-targets --message-format=short > "$log" 2>&1 || rc=$?
  else
    RUSTFLAGS="$rflags" cargo check --workspace --all-targets --message-format=short > "$log" 2>&1 || rc=$?
  fi
  echo "::endgroup::"
  tail -3 "$log" || true

  # shellcheck disable=SC2016  # the backticks are literal sed pattern text
  sed -nE 's/^([^:]+\.rs):[0-9]+:[0-9]+: warning: use of deprecated [^`]*`([^`]+)`.*/\1 :: \2/p' "$log" \
    | sed 's|^\./||' | sort -u > "$current"

  if [ "$write_baseline" -eq 1 ]; then
    { emit_baseline_header; echo; cat "$current"; } > "$BASELINE"
    echo "baseline refreshed: $BASELINE ($(grep -c . "$current" || true) keys)"
    exit 0
  fi

  local base="$WORK/rust-baseline.txt"
  if [ -f "$BASELINE" ]; then
    grep -vE '^[[:space:]]*(#|$)' "$BASELINE" | sort -u > "$base" || true
  else
    : > "$base"
  fi
  local new stale n_cur n_base n_new n_stale
  new="$(grep -Fxv -f "$base" "$current" || true)"
  stale="$(grep -Fxv -f "$current" "$base" || true)"
  n_cur=$(grep -c . "$current" || true)
  n_base=$(grep -c . "$base" || true)
  n_new=$(printf '%s\n' "$new" | grep -c . || true)
  n_stale=$(printf '%s\n' "$stale" | grep -c . || true)

  {
    echo "## Rust deprecations"
    echo
    echo "\`cargo check --workspace --all-targets\`; keys are \`<path> :: <item>\`, baselined in \`$BASELINE\`."
    echo
    echo "- current unique deprecation keys: **$n_cur** · baseline entries: **$n_base**"
    if [ "$rc" -ne 0 ]; then
      echo
      echo "- ❌ **the workspace check itself failed (rc=$rc)** — a floated dependency likely broke the build; the deprecation signal is unavailable this run. Log tail:"
      echo
      echo '```'
      tail -30 "$log"
      echo '```'
    fi
    echo
    if [ "$n_new" -gt 0 ]; then
      echo "### ⚠️ NEW since baseline ($n_new)"
      echo
      printf '%s\n' "$new" | sed 's/^/- `/' | sed 's/$/`/'
      echo
    else
      echo "No new deprecations since the baseline."
      echo
    fi
    if [ "$n_stale" -gt 0 ]; then
      echo "### STALE baseline entries ($n_stale) — gone from the current build; refresh the baseline"
      echo
      printf '%s\n' "$stale" | sed 's/^/- `/' | sed 's/$/`/'
      echo
    fi
    if [ "$rc" -eq 0 ] && [ "$n_new" -eq 0 ] && [ "$n_stale" -eq 0 ]; then
      echo "✅ green — the workspace compiles with exactly the baselined deprecations."
    fi
  } | fragment rust

  : > "$REPORT_DIR/rust.findings"
  if [ "$rc" -ne 0 ]; then
    warn_gh "rust probe: cargo check --workspace --all-targets failed (rc=$rc) — see the drift report"
    finding_add rust "rust: workspace check failed to compile (rc=$rc)"
    status_write rust finding
  elif [ "$n_new" -gt 0 ] || [ "$n_stale" -gt 0 ]; then
    printf '%s\n' "$new" | while IFS= read -r line; do
      if [ -n "$line" ]; then warn_gh "NEW deprecation: $line"; fi
    done
    printf '%s\n' "$stale" | while IFS= read -r line; do
      if [ -n "$line" ]; then warn_gh "STALE baseline entry: $line"; fi
    done
    if [ "$n_new" -gt 0 ]; then printf '%s\n' "$new" | sed 's/^/rust-new: /' >> "$REPORT_DIR/rust.findings"; fi
    if [ "$n_stale" -gt 0 ]; then printf '%s\n' "$stale" | sed 's/^/rust-stale: /' >> "$REPORT_DIR/rust.findings"; fi
    status_write rust finding
  else
    status_write rust ok
  fi
}

# --- images ----------------------------------------------------------------

cmd_images() {
  local readme="$WORK/runner-images-README.md"
  if ! gh api repos/actions/runner-images/contents/README.md --jq .content 2> "$WORK/images-err.log" | base64 -d > "$readme"; then
    warn_gh "images probe: could not fetch the actions/runner-images README — probe inconclusive"
    { echo "## Runner images"; echo
      echo "- ❌ probe error: the runner-images README fetch failed:"
      echo; echo '```'; cat "$WORK/images-err.log"; echo '```'
    } | fragment images
    finding_add images "images: runner-images README fetch failed"
    status_write images error
    return 0
  fi

  # shellcheck disable=SC2016  # the backticks are literal grep pattern text
  awk '/^## Available Images/{f=1} /^## Announcements/{exit} f{print}' "$readme" \
    | grep -oE '`[a-z0-9.-]+`' | tr -d '`' \
    | grep -E '^(ubuntu|windows|macos|xcode)-[0-9a-z][0-9a-z.-]*$' | sort -u > "$WORK/images-supported.txt"

  if [ ! -s "$WORK/images-supported.txt" ]; then
    warn_gh "images probe: no image labels parsed from the runner-images README — upstream restructured it; probe inconclusive"
    { echo "## Runner images"; echo
      echo "- ❌ probe error: the README's Available Images table yielded zero labels — the upstream format moved; the parser needs a follow-up."
    } | fragment images
    finding_add images "images: zero labels parsed from the upstream README"
    status_write images error
    return 0
  fi

  {
    # runs-on: <label> scalars (the shape skips ${{ expressions and [ lists)
    grep -rhoE '^[[:space:]]*runs-on:[[:space:]]*"?[A-Za-z0-9._-]+' .github/workflows --include='*.yml' \
      | sed -E 's/^[[:space:]]*runs-on:[[:space:]]*//; s/"//g' || true
    # runs-on: [a, b]
    grep -rhoE '^[[:space:]]*runs-on:[[:space:]]*\[[^]]*\]' .github/workflows --include='*.yml' \
      | sed -E 's/.*\[//; s/\]//' | tr ',' '\n' | sed -E 's/[ "'\'']//g' || true
    # os: [a, b] matrix inline lists
    grep -rhoE 'os:[[:space:]]*\[[^]]*\]' .github/workflows --include='*.yml' \
      | sed -E 's/.*\[//; s/\]//' | tr ',' '\n' | sed -E 's/[ "'\'']//g' || true
    # - os: x / os: x matrix entries
    grep -rhoE '(^|[[:space:]])-?[[:space:]]*os:[[:space:]]+"?[A-Za-z0-9._-]+' .github/workflows --include='*.yml' \
      | sed -E 's/.*os:[[:space:]]+//; s/"//g' || true
    # "os":"x" — the ci.yml tiers generator's JSON fragments
    grep -rhoE '"os":"[A-Za-z0-9._-]+"' .github/workflows --include='*.yml' \
      | sed -E 's/"os":"//; s/"$//' || true
    # runner: x — benchmark.yml's matrix source document
    if [ -f benchmarks/platforms.yaml ]; then
      grep -hoE '^[[:space:]]*runner:[[:space:]]*[A-Za-z0-9._-]+' benchmarks/platforms.yaml \
        | sed -E 's/.*runner:[[:space:]]*//' || true
    fi
  } | grep -E '^(ubuntu|windows|macos|xcode)-[0-9a-z][0-9a-z.-]*$' | sort -u > "$WORK/images-used.txt"

  local missing n_missing
  missing="$(grep -Fxv -f "$WORK/images-supported.txt" "$WORK/images-used.txt" || true)"
  n_missing=$(printf '%s\n' "$missing" | grep -c . || true)

  {
    echo "## Runner images"
    echo
    echo "Labels this repo selects vs the Available Images table of [actions/runner-images](https://github.com/actions/runner-images)."
    echo
    echo "- labels in use: $(join_csv < "$WORK/images-used.txt")"
    echo
    if [ "$n_missing" -gt 0 ]; then
      echo "### ⚠️ No longer listed upstream ($n_missing)"
      echo
      printf '%s\n' "$missing" | while IFS= read -r label; do
        if [ -z "$label" ]; then continue; fi
        users=$(
          { grep -rlF "$label" .github/workflows --include='*.yml' 2>/dev/null || true
            if [ -f benchmarks/platforms.yaml ]; then grep -lF "$label" benchmarks/platforms.yaml || true; fi
          } | sort -u | join_csv
        )
        echo "- \`$label\` — selected by: $users"
      done
      echo
    else
      echo "✅ every label in use is a listed image."
      echo
    fi
    echo "<details><summary>Upstream announcements + deprecation policy (verbatim) + open Announcement issues</summary>"
    echo
    echo "### README — Announcements"
    echo
    awk '/^## Announcements/{f=1} /^## Image Definitions/{exit} f{print}' "$readme"
    echo "### README — Image Deprecation Policy"
    echo
    awk '/^### Image Deprecation Policy/{f=1} /^### Preinstallation Policy/{exit} f{print}' "$readme"
    echo "### Open \`Announcement\`-label issues (actions/runner-images)"
    echo
    gh issue list --repo actions/runner-images --label Announcement --state open --limit 20 \
      --json number,title,url --jq '.[] | "- [#\(.number) \(.title)](\(.url))"' 2>/dev/null \
      || echo "(could not list the Announcement issues)"
    echo
    echo "</details>"
  } | fragment images

  : > "$REPORT_DIR/images.findings"
  if [ "$n_missing" -gt 0 ]; then
    printf '%s\n' "$missing" | while IFS= read -r label; do
      if [ -n "$label" ]; then warn_gh "runner image label no longer listed upstream: $label"; fi
    done
    printf '%s\n' "$missing" | sed 's/^/images-removed: /' >> "$REPORT_DIR/images.findings"
    status_write images finding
  else
    status_write images ok
  fi
}

# --- vcpkg -----------------------------------------------------------------

cmd_vcpkg() {
  : "${VCPKG_ROOT_DIR:?set VCPKG_ROOT_DIR to the run-vcpkg install dir}"
  local triplet="x64-linux-static" # the monitor leg is ubuntu-24.04 x86_64
  local log="$WORK/vcpkg-probe.log" iroot="$WORK/vcpkg-installed"
  local vbs="${VCPKG_BINARY_SOURCES:-}"
  local findings=0

  {
    echo "## vcpkg binary cache"
    echo
    echo "- effective \`VCPKG_BINARY_SOURCES\`: \`${vbs:-<unset>}\`"
    echo
    if [ -z "$vbs" ]; then
      echo "- ❌ **VCPKG_BINARY_SOURCES is unset** — ci/vcpkg-nuget-cache.sh did not land its override; legs run with no binary cache."
    elif printf '%s' "$vbs" | grep -q 'x-gha'; then
      echo "- ❌ **it names the removed \`x-gha\` provider** — vcpkg dropped x-gha in 2025.06; that spec degrades to a warning plus NO cache."
    elif ! printf '%s' "$vbs" | grep -q 'nuget,GitHub'; then
      echo "- ❌ **it does not name the NuGet provider** (\`nuget,GitHub\`) — the org feed override is missing."
    else
      echo "- ✅ the provider override names \`nuget,GitHub\` (not the removed \`x-gha\`)."
    fi
  } | fragment vcpkg

  echo "::group::vcpkg probe install (sqfs-sys manifest, $triplet)"
  local rc=0
  "$VCPKG_ROOT_DIR/vcpkg" install \
    --vcpkg-root "$VCPKG_ROOT_DIR" \
    --x-wait-for-lock \
    --x-manifest-root crates/sqfs-sys \
    --x-install-root "$iroot" \
    --triplet "$triplet" \
    --overlay-triplets crates/sqfs-sys/vcpkg_triplets \
    --overlay-ports crates/sqfs-sys/vcpkg_ports > "$log" 2>&1 || rc=$?
  echo "::endgroup::"
  tail -5 "$log" || true

  # Feed the later cargo check, exactly as ci.yml's serialized pre-install.
  if [ "$rc" -eq 0 ] && [ -n "${GITHUB_ENV:-}" ]; then
    echo "SQFS_SYS_VCPKG_INSTALLED_DIR=$iroot/$triplet" >> "$GITHUB_ENV"
  fi

  local restored notfound
  restored=$(grep -oE 'Restored [0-9]+ package\(s\) from NuGet' "$log" | grep -oE '[0-9]+' | head -1 || true)
  notfound=$(grep -ic 'notfound' "$log" || true)

  {
    echo
    if [ "$rc" -ne 0 ]; then
      echo "- ❌ **the probe install failed (rc=$rc)** — log tail:"
      echo
      echo '```'
      tail -30 "$log"
      echo '```'
    elif [ -n "$restored" ] && [ "$restored" -ge 1 ] 2>/dev/null; then
      echo "- ✅ **$restored package(s) restored from the NuGet feed** — the binary cache round-trips."
    else
      echo "- ❌ **0 packages restored from the NuGet feed** — the provider responds but nothing restored (auth drift, feed loss, or a provider behavior change); ports fell back to from-source builds."
    fi
    echo
    echo "- \`NotFound\` lines in the probe log: $notfound — the two buildtree helpers \`vcpkg-cmake\`/\`vcpkg-cmake-config\` report NotFound by design (the first-push token quirk documented in ci/vcpkg-nuget-cache.sh)."
    if [ "$notfound" -gt 0 ]; then
      echo
      echo '```'
      grep -i 'notfound' "$log" | head -10 || true
      echo '```'
    fi
  } > "$REPORT_DIR/vcpkg.detail.md"

  cat "$REPORT_DIR/vcpkg.detail.md" >> "$REPORT_DIR/vcpkg.md"
  rm -f "$REPORT_DIR/vcpkg.detail.md"

  : > "$REPORT_DIR/vcpkg.findings"
  if [ -z "$vbs" ]; then
    warn_gh "VCPKG_BINARY_SOURCES is unset — the NuGet override did not land"
    finding_add vcpkg "vcpkg: VCPKG_BINARY_SOURCES unset"
    findings=1
  elif printf '%s' "$vbs" | grep -q 'x-gha'; then
    warn_gh "VCPKG_BINARY_SOURCES still names the removed x-gha provider"
    finding_add vcpkg "vcpkg: VCPKG_BINARY_SOURCES names x-gha"
    findings=1
  elif ! printf '%s' "$vbs" | grep -q 'nuget,GitHub'; then
    warn_gh "VCPKG_BINARY_SOURCES does not name the NuGet provider"
    finding_add vcpkg "vcpkg: VCPKG_BINARY_SOURCES lacks nuget,GitHub"
    findings=1
  fi
  if [ "$rc" -ne 0 ]; then
    warn_gh "vcpkg probe install failed (rc=$rc) — see the drift report"
    finding_add vcpkg "vcpkg: probe install failed (rc=$rc)"
    findings=1
  elif [ -z "$restored" ] || ! [ "$restored" -ge 1 ] 2>/dev/null; then
    warn_gh "vcpkg NuGet cache: 0 packages restored from the feed in the probe install"
    finding_add vcpkg "vcpkg: 0 NuGet restores in the probe install"
    findings=1
  fi
  if [ "$findings" -gt 0 ]; then status_write vcpkg finding; else status_write vcpkg ok; fi
}

# --- report ----------------------------------------------------------------

verdict_of() {
  local s="did-not-run"
  if [ -f "$REPORT_DIR/$1.status" ]; then s=$(cat "$REPORT_DIR/$1.status"); fi
  case "$s" in
    ok) echo "✅ green" ;;
    finding) echo "⚠️ findings" ;;
    error) echo "❌ probe error" ;;
    *) echo "❌ did not run (monitor breakage)" ;;
  esac
}

cmd_report() {
  local date_utc now_utc run_url fingerprint
  date_utc=$(date -u +%Y-%m-%d)
  now_utc=$(date -u +%Y-%m-%dT%H:%MZ)
  run_url="${GITHUB_SERVER_URL:-https://github.com}/${GITHUB_REPOSITORY:-local}${GITHUB_RUN_ID:+/actions/runs/$GITHUB_RUN_ID}"
  fingerprint=$(cat "$REPORT_DIR"/*.findings 2>/dev/null | sha256sum | cut -c1-16)

  local summary="$REPORT_DIR/summary.md"
  {
    echo "# CI environment drift report"
    echo
    echo "_${now_utc} — [run]($run_url) — findings never fail the job; the signal is this report plus the tracking issue._"
    echo
    echo "| check | verdict |"
    echo "|---|---|"
    echo "| rust deprecations | $(verdict_of rust) |"
    echo "| runner images | $(verdict_of images) |"
    echo "| vcpkg binary cache | $(verdict_of vcpkg) |"
    echo
    for c in rust images vcpkg; do
      if [ -f "$REPORT_DIR/$c.md" ]; then
        cat "$REPORT_DIR/$c.md"
      else
        echo "## $c"
        echo
        echo "❌ the probe produced no report — the monitor itself broke upstream of this step."
      fi
      echo
    done
  } > "$summary"

  if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    cat "$summary" >> "$GITHUB_STEP_SUMMARY"
  fi
  cat "$summary"

  # Issue management needs the Actions context; a local run stops here.
  if [ -z "${GH_TOKEN:-}" ] || [ -z "${GITHUB_REPOSITORY:-}" ]; then
    echo "(local run — GH_TOKEN/GITHUB_REPOSITORY unset; skipping the tracking issue)"
    return 0
  fi

  local marker="<!-- drift-monitor-fingerprint:$fingerprint -->"
  local body="$REPORT_DIR/issue-body.md"
  { cat "$summary"; echo; echo "$marker"; } > "$body"

  local existing prev
  existing=$(gh issue list --repo "$GITHUB_REPOSITORY" --state open --limit 50 \
    --search "\"$ISSUE_TITLE\" in:title" --json number,title \
    --jq ".[] | select(.title == \"$ISSUE_TITLE\") | .number" 2>/dev/null | head -1 || true)

  if [ -z "$existing" ]; then
    if [ "$fingerprint" = "e3b0c44298fc1c14" ]; then
      echo "all green, no standing issue — nothing to file."
      return 0
    fi
    local label_args=()
    if gh label list --repo "$GITHUB_REPOSITORY" --json name --jq '.[].name' 2>/dev/null | grep -qx 'CI'; then
      label_args=(--label CI)
    fi
    gh issue create --repo "$GITHUB_REPOSITORY" --title "$ISSUE_TITLE" \
      ${label_args[@]+"${label_args[@]}"} --body-file "$body" \
      | sed 's/^/opened: /'
    return 0
  fi

  prev=$(gh issue view "$existing" --repo "$GITHUB_REPOSITORY" --json body,comments \
    --jq '(.body),(.comments[].body)' 2>/dev/null \
    | grep -oE 'drift-monitor-fingerprint:[0-9a-f]+' | tail -1 | cut -d: -f2 || true)

  if [ "$prev" = "$fingerprint" ]; then
    echo "issue #$existing: findings unchanged since the last report — no comment."
    return 0
  fi

  local comment="$REPORT_DIR/issue-comment.md"
  { echo "## $date_utc report ([run]($run_url))"; echo; cat "$summary"; echo; echo "$marker"; } > "$comment"
  gh issue edit "$existing" --repo "$GITHUB_REPOSITORY" --body-file "$body" > /dev/null
  gh issue comment "$existing" --repo "$GITHUB_REPOSITORY" --body-file "$comment" \
    | sed 's/^/commented: /'
}

case "${1:-}" in
  rust) shift; cmd_rust "${@:-}" ;;
  images) cmd_images ;;
  vcpkg) cmd_vcpkg ;;
  report) cmd_report ;;
  *)
    echo "usage: $0 {rust [--write-baseline]|images|vcpkg|report}" >&2
    exit 64
    ;;
esac
