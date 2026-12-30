#!/usr/bin/env bash
# prepare-gate.sh — the release Prepare job's green-commit gate
# (tebako#911, tebako#960, tebako#1402).
#
# A release is cut from a commit ci.yml has PASSED, or not at all: a
# failure, a cancellation, a run that never appears, and a run still
# going after the budget are each a named refusal, never a guess. This
# is the owner-locked "no production until everything works" made
# executable.
#
# tebako#1402: the poll must not decide from `gh run list` alone. During
# an in-flight rerun the list row can report the PREVIOUS attempt's
# conclusion (v2.8.112: run 52681340684 refused at 05:58:44Z on a stale
# `completed/failure` while ci.yml run 52681270919 attempt 2 was still
# running `test (macos-15)`). Every poll therefore reads the
# authoritative run detail (`/actions/runs/<id>`: status, conclusion,
# run_attempt) and the latest attempt's job listing: a poll whose latest
# attempt still has unfinished jobs is IN PROGRESS whatever the list row
# says, and a refusal is issued only when the latest attempt is
# genuinely completed with a non-success, non-cancelled conclusion and
# every job completed. Each poll logs run_attempt and the unfinished-job
# count so the decision is auditable in the Prepare log.
#
# Usage:
#   prepare-gate.sh [<commit-sha>]     # default: git rev-parse HEAD
#   prepare-gate.sh --self-test        # stubbed-gh scenarios, no network
#
# Env:
#   GH_TOKEN / GITHUB_REPOSITORY  gh auth + API repo path
#   PREPARE_GATE_POLL_INTERVAL    seconds between polls (default 30)
#   PREPARE_GATE_RERUN_INTERVAL   seconds after a cancelled re-fire (default 60)
#   PREPARE_GATE_BUDGET           seconds before a timeout refusal (default 10800)
#   PREPARE_GATE_MAX_RERUNS       cancelled-run re-fire cap (default 2)
#
# Exit: 0 = the commit's ci.yml push run passed; 1 = a named refusal.

set -euo pipefail

POLL_INTERVAL="${PREPARE_GATE_POLL_INTERVAL:-30}"
RERUN_INTERVAL="${PREPARE_GATE_RERUN_INTERVAL:-60}"
BUDGET="${PREPARE_GATE_BUDGET:-10800}"
MAX_RERUNS="${PREPARE_GATE_MAX_RERUNS:-2}"
REPO="${GITHUB_REPOSITORY:-{owner}/{repo}}"

fetch_list_row() {  # <sha>
  gh run list --workflow ci.yml --commit "$1" --limit 20 \
    --json databaseId,status,conclusion,event \
    | jq -c '[.[] | select(.event == "push")][0] // empty'
}

# count_unfinished_jobs <run_id> <attempt>
# Prints the number of jobs in that attempt whose status is not
# `completed` (paginated). Returns nonzero when the listing cannot be
# read — the caller treats that as "not proven terminal" and keeps
# polling rather than acting on a possibly stale list row.
count_unfinished_jobs() {
  local run_id="$1" attempt="$2"
  local page=1 unfinished_total=0 unfinished count total page_json
  while :; do
    page_json="$(gh api "repos/$REPO/actions/runs/$run_id/attempts/$attempt/jobs?per_page=100&page=$page")" || return 1
    unfinished="$(printf '%s' "$page_json" | jq -r '[.jobs[]? | select(.status != "completed")] | length')" || return 1
    count="$(printf '%s' "$page_json" | jq -r '.jobs | length')" || return 1
    total="$(printf '%s' "$page_json" | jq -r '.total_count // (.jobs | length)')" || return 1
    unfinished_total=$((unfinished_total + unfinished))
    [ "$count" -eq 0 ] && break
    [ $((page * 100)) -ge "$total" ] && break
    page=$((page + 1))
  done
  printf '%s\n' "$unfinished_total"
}

timeout_refusal() {  # <sha> <status> <conclusion> <attempt>
  echo "::error::ci.yml on $1: no confirmed green conclusion after $((BUDGET / 60)) minutes (last: $2/$3, attempt $4) — refusing to release"
}

run_gate() {
  local sha="${1:-}"
  if [ -z "$sha" ]; then
    sha="$(git rev-parse HEAD)"
  fi
  local deadline=$((SECONDS + BUDGET))
  local cancels=0
  local row status conclusion run_id detail
  local status_eff conclusion_eff attempt unfinished
  while :; do
    row="$(fetch_list_row "$sha")"
    if [ -z "$row" ]; then
      echo "::error::no ci.yml run on $sha — a release is cut only from a commit the full matrix has seen (the aarch64 tier lives there)"
      return 1
    fi
    status="$(printf '%s' "$row" | jq -r .status)"
    conclusion="$(printf '%s' "$row" | jq -r '.conclusion // ""')"
    run_id="$(printf '%s' "$row" | jq -r .databaseId)"

    # The run detail + latest attempt's jobs are authoritative: the list
    # row can carry a previous attempt's conclusion during a rerun
    # (tebako#1402).
    status_eff="$status"
    conclusion_eff="$conclusion"
    attempt="?"
    unfinished="?"
    if detail="$(gh api "repos/$REPO/actions/runs/$run_id" 2>/dev/null)" && [ -n "$detail" ]; then
      local d_status d_conclusion d_attempt
      d_status="$(printf '%s' "$detail" | jq -r '.status // empty')"
      d_conclusion="$(printf '%s' "$detail" | jq -r '.conclusion // ""')"
      d_attempt="$(printf '%s' "$detail" | jq -r '.run_attempt // empty')"
      if [ -n "$d_status" ]; then
        status_eff="$d_status"
        conclusion_eff="$d_conclusion"
      fi
      if [ -n "$d_attempt" ]; then
        attempt="$d_attempt"
        if unfinished="$(count_unfinished_jobs "$run_id" "$d_attempt" 2>/dev/null)"; then :; else unfinished="?"; fi
      fi
    fi

    if [ "$status_eff" != "completed" ]; then
      echo "ci.yml on $sha: $status_eff (attempt $attempt, $unfinished unfinished job(s)) — waiting"
      if [ "$SECONDS" -ge "$deadline" ]; then
        timeout_refusal "$sha" "$status_eff" "$conclusion_eff" "$attempt"
        return 1
      fi
      sleep "$POLL_INTERVAL"
      continue
    fi

    # completed per the authoritative detail: a non-zero unfinished count
    # means a rerun attempt is still progressing behind a stale
    # conclusion — keep waiting.
    if [ "$unfinished" != "?" ] && [ "$unfinished" -gt 0 ]; then
      echo "ci.yml on $sha: reports '$conclusion_eff' but $unfinished job(s) of attempt $attempt are still unfinished — treating as in progress (stale conclusion); waiting"
      if [ "$SECONDS" -ge "$deadline" ]; then
        timeout_refusal "$sha" "$status_eff" "$conclusion_eff" "$attempt"
        return 1
      fi
      sleep "$POLL_INTERVAL"
      continue
    fi

    if [ "$conclusion_eff" = "success" ]; then
      echo "ci.yml on $sha: success (attempt $attempt, $unfinished unfinished job(s))"
      return 0
    fi

    # A failure/cancel whose latest-attempt job listing could not be read
    # is not proven terminal — never refuse on an unconfirmed list row.
    if [ "$unfinished" = "?" ]; then
      echo "ci.yml on $sha: $status_eff/$conclusion_eff (attempt $attempt) — job listing unreadable this poll, conclusion unconfirmed; waiting"
      if [ "$SECONDS" -ge "$deadline" ]; then
        timeout_refusal "$sha" "$status_eff" "$conclusion_eff" "$attempt"
        return 1
      fi
      sleep "$POLL_INTERVAL"
      continue
    fi

    if [ "$conclusion_eff" = "cancelled" ]; then
      if [ "$cancels" -lt "$MAX_RERUNS" ]; then
        # tebako#960: the shared CI-main concurrency group cancels a
        # same-sha run when a LATER main push lands — the cancel says
        # nothing about THIS commit's health. Re-fire it and keep
        # waiting; the final cancel fails named (a live churn, not a
        # flake — someone is pushing faster than the matrix settles).
        cancels=$((cancels + 1))
        echo "ci.yml on $sha: cancelled (attempt $attempt) — re-firing run $run_id (re-fire $cancels of $MAX_RERUNS)"
        gh run rerun "$run_id" || {
          echo "::error::the re-fire of cancelled run $run_id was refused"
          return 1
        }
        # The re-fired run is a full matrix — the budget restarts.
        deadline=$((SECONDS + BUDGET))
        sleep "$RERUN_INTERVAL"
        continue
      fi
      echo "::error::ci.yml on $sha concluded 'cancelled' after $MAX_RERUNS re-fires (attempt $attempt, all jobs completed) — a release is cut only from a green commit"
      return 1
    fi

    echo "::error::ci.yml on $sha concluded '$conclusion_eff' (attempt $attempt, all jobs completed) — a release is cut only from a green commit"
    return 1
  done
}

self_test() {
  local tmp
  tmp="$(mktemp -d "${TMPDIR:-/tmp}/tebako-prepare-gate-selftest.XXXXXX")" || exit 2
  mkdir -p "$tmp/bin" "$tmp/fake"

  cat > "$tmp/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -uo pipefail
FAKE="${FAKE_GH_DIR:?}"
printf '%s\n' "$*" >> "$FAKE/calls.log"
next_file() {
  local key="$1" nfile n
  nfile="$FAKE/.count-$key"
  n=0
  [ -f "$nfile" ] && n="$(cat "$nfile")"
  n=$((n + 1))
  printf '%s' "$n" > "$nfile"
  if [ -f "$FAKE/$key-seq-$n.json" ]; then
    printf '%s\n' "$FAKE/$key-seq-$n.json"
  else
    printf '%s\n' "$FAKE/$key.json"
  fi
}
case "${1:-}" in
  run)
    case "${2:-}" in
      list) cat "$(next_file list)" ;;
      rerun) printf '%s\n' "$*" >> "$FAKE/reruns.log" ;;
      *) printf 'UNEXPECTED %s\n' "$*" >> "$FAKE/calls.log"; exit 1 ;;
    esac
    ;;
  api)
    url="${2:-}"
    case "$url" in
      */actions/runs/[0-9]*/attempts/*/jobs*) cat "$(next_file jobs)" ;;
      */actions/runs/[0-9]*) cat "$(next_file run)" ;;
      *) printf 'UNEXPECTED %s\n' "$*" >> "$FAKE/calls.log"; exit 1 ;;
    esac
    ;;
  *)
    printf 'UNEXPECTED %s\n' "$*" >> "$FAKE/calls.log"
    exit 1
    ;;
esac
STUB
  chmod +x "$tmp/bin/gh"
  cat > "$tmp/bin/sleep" <<'STUB'
#!/usr/bin/env bash
exit 0
STUB
  chmod +x "$tmp/bin/sleep"

  local FAIL=0
  fail() { echo "FAIL: $*" >&2; FAIL=1; }
  pass() { echo "ok: $*"; }

  local SHA=2d3b3c1800000000000000000000000000000000
  local RUN=52681270919
  : > "$tmp/out.log"

  reset_fake() {
    rm -f "$tmp/fake"/* "$tmp/fake"/.count-*
    : > "$tmp/out.log"
  }

  invoke() {  # [budget]
    local budget="${1:-10800}" rc=0
    FAKE_GH_DIR="$tmp/fake" \
      PATH="$tmp/bin:$PATH" \
      GITHUB_REPOSITORY=o/r \
      PREPARE_GATE_POLL_INTERVAL=0 \
      PREPARE_GATE_RERUN_INTERVAL=0 \
      PREPARE_GATE_BUDGET="$budget" \
      bash "$0" "$SHA" > "$tmp/out.log" 2>&1 || rc=$?
    return "$rc"
  }

  out_has() { grep -Fq -- "$1" "$tmp/out.log" || { fail "output missing: $1"; sed 's/^/    /' "$tmp/out.log" >&2; }; }
  out_lacks() { grep -Fq -- "$1" "$tmp/out.log" && { fail "output unexpectedly contains: $1"; sed 's/^/    /' "$tmp/out.log" >&2; }; return 0; }
  rerun_count() { if [ -f "$tmp/fake/reruns.log" ]; then wc -l < "$tmp/fake/reruns.log" | tr -d ' '; else echo 0; fi; }

  local row_in_progress='[{"databaseId":'$RUN',"status":"in_progress","conclusion":null,"event":"push"}]'
  local row_failure='[{"databaseId":'$RUN',"status":"completed","conclusion":"failure","event":"push"}]'
  local row_cancelled='[{"databaseId":'$RUN',"status":"completed","conclusion":"cancelled","event":"push"}]'
  local jobs_one_unfinished='{"total_count":2,"jobs":[{"status":"in_progress"},{"status":"completed"}]}'
  local jobs_all_done='{"total_count":2,"jobs":[{"status":"completed"},{"status":"completed"}]}'

  # 1. Stale list `completed/failure` while the authoritative detail says
  #    the latest attempt is still in progress: keep waiting, then succeed.
  reset_fake
  printf '%s\n' "$row_failure" > "$tmp/fake/list.json"
  printf '{"status":"in_progress","conclusion":null,"run_attempt":2}\n' > "$tmp/fake/run-seq-1.json"
  printf '{"status":"completed","conclusion":"success","run_attempt":2}\n' > "$tmp/fake/run-seq-2.json"
  printf '%s\n' "$jobs_one_unfinished" > "$tmp/fake/jobs-seq-1.json"
  printf '%s\n' "$jobs_all_done" > "$tmp/fake/jobs-seq-2.json"
  if invoke; then :; else fail "case 1: gate did not pass after attempt 2 succeeded (rc=$?)"; fi
  out_has "in_progress (attempt 2, 1 unfinished job(s)) — waiting"
  out_has "success (attempt 2, 0 unfinished job(s))"
  out_lacks "::error::"
  if ! grep -Fq "/actions/runs/$RUN/attempts/2/jobs" "$tmp/fake/calls.log"; then
    fail "case 1: the latest attempt's job listing was not consulted"
  fi
  pass "1: stale list failure + in-progress attempt 2 keeps waiting, then succeeds"

  # 2. tebako#1402's exact fixture: list AND detail both say
  #    completed/failure, but a job of the latest attempt is in_progress:
  #    keep waiting, never refuse.
  reset_fake
  printf '%s\n' "$row_failure" > "$tmp/fake/list.json"
  printf '{"status":"completed","conclusion":"failure","run_attempt":2}\n' > "$tmp/fake/run-seq-1.json"
  printf '{"status":"completed","conclusion":"success","run_attempt":2}\n' > "$tmp/fake/run-seq-2.json"
  printf '%s\n' "$jobs_one_unfinished" > "$tmp/fake/jobs-seq-1.json"
  printf '%s\n' "$jobs_all_done" > "$tmp/fake/jobs-seq-2.json"
  if invoke; then :; else fail "case 2: gate refused on an unfinished-job attempt (rc=$?)"; fi
  out_has "reports 'failure' but 1 job(s) of attempt 2 are still unfinished"
  out_lacks "::error::"
  pass "2: completed/failure with one in_progress job keeps waiting (the #1402 fixture)"

  # 3. A genuinely failed latest attempt (all jobs completed, non-success
  #    conclusion) still refuses by name.
  reset_fake
  printf '%s\n' "$row_failure" > "$tmp/fake/list.json"
  printf '{"status":"completed","conclusion":"failure","run_attempt":1}\n' > "$tmp/fake/run.json"
  printf '%s\n' "$jobs_all_done" > "$tmp/fake/jobs.json"
  rc=0
  invoke || rc=$?
  [ "$rc" = 1 ] || fail "case 3: expected exit 1, got $rc"
  out_has "concluded 'failure' (attempt 1, all jobs completed)"
  out_has "a release is cut only from a green commit"
  pass "3: a genuinely failed latest attempt refuses by name"

  # 4. Ordinary in_progress poll logs attempt + unfinished count, then
  #    succeeds.
  reset_fake
  printf '%s\n' "$row_in_progress" > "$tmp/fake/list.json"
  printf '{"status":"in_progress","conclusion":null,"run_attempt":1}\n' > "$tmp/fake/run-seq-1.json"
  printf '{"status":"completed","conclusion":"success","run_attempt":1}\n' > "$tmp/fake/run-seq-2.json"
  printf '%s\n' "$jobs_one_unfinished" > "$tmp/fake/jobs-seq-1.json"
  printf '%s\n' "$jobs_all_done" > "$tmp/fake/jobs-seq-2.json"
  if invoke; then :; else fail "case 4: gate did not pass after success (rc=$?)"; fi
  out_has "in_progress (attempt 1, 1 unfinished job(s)) — waiting"
  out_has "success (attempt 1, 0 unfinished job(s))"
  pass "4: in_progress polls log run_attempt and unfinished-job count"

  # 5. Cancelled latest attempt re-fires once, then the rerun succeeds.
  reset_fake
  printf '%s\n' "$row_cancelled" > "$tmp/fake/list.json"
  printf '{"status":"completed","conclusion":"cancelled","run_attempt":1}\n' > "$tmp/fake/run-seq-1.json"
  printf '{"status":"in_progress","conclusion":null,"run_attempt":2}\n' > "$tmp/fake/run-seq-2.json"
  printf '{"status":"completed","conclusion":"success","run_attempt":2}\n' > "$tmp/fake/run-seq-3.json"
  printf '%s\n' "$jobs_all_done" > "$tmp/fake/jobs-seq-1.json"
  printf '%s\n' "$jobs_one_unfinished" > "$tmp/fake/jobs-seq-2.json"
  printf '%s\n' "$jobs_all_done" > "$tmp/fake/jobs-seq-3.json"
  if invoke; then :; else fail "case 5: gate did not pass after the re-fire succeeded (rc=$?)"; fi
  [ "$(rerun_count)" = 1 ] || fail "case 5: expected 1 re-fire, got $(rerun_count)"
  out_has "re-firing run $RUN (re-fire 1 of 2)"
  out_has "success (attempt 2, 0 unfinished job(s))"
  pass "5: cancelled run re-fires once and proceeds on the green rerun"

  # 6. Cancelled twice hits the re-fire cap and refuses by name.
  reset_fake
  printf '%s\n' "$row_cancelled" > "$tmp/fake/list.json"
  printf '{"status":"completed","conclusion":"cancelled","run_attempt":1}\n' > "$tmp/fake/run.json"
  printf '%s\n' "$jobs_all_done" > "$tmp/fake/jobs.json"
  rc=0
  invoke || rc=$?
  [ "$rc" = 1 ] || fail "case 6: expected exit 1, got $rc"
  [ "$(rerun_count)" = 2 ] || fail "case 6: expected 2 re-fires, got $(rerun_count)"
  out_has "concluded 'cancelled' after 2 re-fires"
  pass "6: the cancelled re-fire cap still refuses by name"

  # 7. No push run on the commit refuses by name.
  reset_fake
  printf '[]\n' > "$tmp/fake/list.json"
  rc=0
  invoke || rc=$?
  [ "$rc" = 1 ] || fail "case 7: expected exit 1, got $rc"
  out_has "no ci.yml run on $SHA"
  pass "7: a commit with no ci.yml push run refuses by name"

  # 8. The budget still bounds the wait.
  reset_fake
  printf '%s\n' "$row_in_progress" > "$tmp/fake/list.json"
  printf '{"status":"in_progress","conclusion":null,"run_attempt":1}\n' > "$tmp/fake/run.json"
  printf '%s\n' "$jobs_one_unfinished" > "$tmp/fake/jobs.json"
  rc=0
  invoke 0 || rc=$?
  [ "$rc" = 1 ] || fail "case 8: expected exit 1, got $rc"
  out_has "no confirmed green conclusion after 0 minutes"
  pass "8: the budget still bounds the wait with a named refusal"

  # 9. A failure whose jobs listing cannot be read is unconfirmed: wait
  #    (bounded by the budget), never refuse on the list row alone.
  reset_fake
  printf '%s\n' "$row_failure" > "$tmp/fake/list.json"
  rc=0
  invoke 0 || rc=$?
  [ "$rc" = 1 ] || fail "case 9: expected exit 1, got $rc"
  out_has "job listing unreadable this poll, conclusion unconfirmed"
  out_lacks "concluded 'failure'"
  pass "9: an unreadable job listing never refuses on the list row alone"

  if [ -s "$tmp/fake/calls.log" ] && grep -q '^UNEXPECTED ' "$tmp/fake/calls.log"; then
    fail "the gate issued an unexpected gh call: $(grep '^UNEXPECTED ' "$tmp/fake/calls.log")"
  fi

  rm -rf "$tmp"
  if [ "$FAIL" = 0 ]; then
    echo "prepare-gate self-test: CONFORMANT (9 cases)"
    return 0
  fi
  echo "prepare-gate self-test: FAILED" >&2
  return 1
}

case "${1:-}" in
  --self-test) self_test ;;
  *) run_gate "${1:-}" ;;
esac
