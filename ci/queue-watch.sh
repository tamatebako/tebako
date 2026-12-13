#!/usr/bin/env bash
# queue-watch.sh — tebako#1076: the queue-wait alarm and the once-per-run
# refire of legs the platform cancelled without ever assigning a runner.
#
# Ported from tebako-runtime-ruby's _build-platform.yml "verify" job (the
# 2026-12-09 refire), hardened per the issue's three-week dataset:
#
#   - strict signature: a refire candidate's conclusion is "cancelled"
#     AND it never ran — started_at null or exactly equal to created_at,
#     runner_name empty, zero steps executed, first attempt. A leg that
#     RAN and was cancelled (preemption, a human cancel) or FAILED (a
#     real verdict) is never re-fired.
#   - spaced: the refire sleeps REFIRE_DELAY_SECONDS before calling
#     jobs/rerun, because the degraded pool kills unassigned legs at the
#     platform's ~15-minute queue TTL and an immediate refire lands in
#     the same window (three back-to-back attempts of the #1229 merge's
#     legs all died at 15m01s).
#   - bounded: at most one refire per leg per run — the first-attempt
#     gate survives this job's own re-runs — plus one bounded wait
#     (REFIRE_BUDGET_SECONDS) and no unbounded loops.
#   - never masks: a refired leg that does not come back green fails
#     this job with a named ::error; the leg's own check remains the
#     branch-protection verdict either way.
#
# The alarm half is read-only: any leg whose queue wait passed
# ALARM_SECONDS, or that died with the never-assigned signature, gets a
# ::warning naming the leg, the wait, and the label, and a short table
# lands in the job summary. Healthy runs stay silent.
#
# The workflow gates this job to non-pull_request events; the refire
# re-checks the event before any write (defense in depth): a queued PR
# leg cancelled by the workflow's own concurrency group trips the
# unassigned signature by design.
set -euo pipefail

ALARM_SECONDS="${QUEUE_WATCH_ALARM_SECONDS:-600}"
REFIRE_DELAY_SECONDS="${QUEUE_WATCH_REFIRE_DELAY_SECONDS:-300}"
REFIRE_BUDGET_SECONDS="${QUEUE_WATCH_REFIRE_BUDGET_SECONDS:-7500}"
POLL_SECONDS="${QUEUE_WATCH_POLL_SECONDS:-60}"

epoch() { date -u -d "$1" +%s; }

# One record per leg, fields separated by U+001F (tab is IFS-whitespace
# and would collapse the empty runner_name field into its neighbor): id,
# name, conclusion, runner, attempt, created, started, completed, step
# count, labels. This job excludes itself.
rows="$(gh api "repos/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID/jobs?per_page=200" --jq '
  .jobs[] | select(.name != env.QUEUE_WATCH_SELF) |
  [ (.id | tostring), .name, (.conclusion // ""), (.runner_name // ""),
    (.run_attempt | tostring), .created_at, (.started_at // ""),
    (.completed_at // ""), ((.steps // []) | length | tostring),
    ((.labels // []) | join(", ")) ] | join("\u001f")')"

refire_ids=()
refire_names=()
table=""
while IFS=$'\x1f' read -r id name conclusion runner attempt created started completed steps labels; do
  [ -n "$id" ] || continue
  c_epoch="$(epoch "$created")"
  end=""
  if [ -n "$started" ] && [ "$started" != "$created" ]; then
    end="$started"
  elif [ -n "$completed" ]; then
    # Never started: the queue lifetime is created -> cancelled.
    end="$completed"
  fi
  wait_s=0
  if [ -n "$end" ]; then
    wait_s=$(( $(epoch "$end") - c_epoch ))
  fi
  verdict=""
  if [ "$conclusion" = "cancelled" ] && [ -z "$runner" ] && [ "$steps" = "0" ] \
    && { [ -z "$started" ] || [ "$started" = "$created" ]; }; then
    verdict="cancelled in queue — never assigned a runner"
    echo "::warning::tebako#1076: leg '$name' died in queue after ${wait_s}s on [${labels}] — cancelled without ever getting a runner"
    if [ "$attempt" = "1" ] && [ "$GITHUB_EVENT_NAME" != "pull_request" ]; then
      refire_ids+=("$id")
      refire_names+=("$name")
      verdict="$verdict — refire armed"
    fi
  elif [ "$wait_s" -gt "$ALARM_SECONDS" ]; then
    verdict="waited ${wait_s}s for a runner"
    echo "::warning::tebako#1076: leg '$name' waited ${wait_s}s in queue on [${labels}] (threshold ${ALARM_SECONDS}s)"
  fi
  [ -z "$verdict" ] || table="$table| $name | $labels | ${wait_s}s | $verdict |\n"
done <<< "$rows"

rc=0
if [ "${#refire_ids[@]}" -gt 0 ]; then
  echo "::notice::tebako#1076: re-firing ${#refire_ids[@]} never-assigned leg(s) once, spaced ${REFIRE_DELAY_SECONDS}s past the ~15-minute queue-TTL window: ${refire_names[*]}"
  sleep "$REFIRE_DELAY_SECONDS"
  for id in "${refire_ids[@]}"; do
    gh api -X POST "repos/$GITHUB_REPOSITORY/actions/jobs/$id/rerun" > /dev/null \
      || echo "::warning::tebako#1076: refire of job $id refused — the leg's own check stands"
  done
  deadline=$((SECONDS + REFIRE_BUDGET_SECONDS))
  pending=${#refire_ids[@]}
  while [ "$SECONDS" -lt "$deadline" ] && [ "$pending" -gt 0 ]; do
    sleep "$POLL_SECONDS"
    pending=0
    for id in "${refire_ids[@]}"; do
      [ "$(gh api "repos/$GITHUB_REPOSITORY/actions/jobs/$id" --jq .status)" = "completed" ] || pending=$((pending + 1))
    done
  done
  for i in "${!refire_ids[@]}"; do
    id="${refire_ids[$i]}"
    name="${refire_names[$i]}"
    conclusion="$(gh api "repos/$GITHUB_REPOSITORY/actions/jobs/$id" --jq '.conclusion // "pending"')"
    if [ "$conclusion" = "success" ]; then
      echo "tebako#1076: refired leg '$name' is green"
      table="$table| $name |  |  | refired — green |\n"
    elif [ "$conclusion" = "pending" ]; then
      echo "::warning::tebako#1076: refired leg '$name' still in flight after ${REFIRE_BUDGET_SECONDS}s — its own check decides the run"
      table="$table| $name |  |  | refired — still in flight at the budget |\n"
    else
      echo "::error::tebako#1076: refired leg '$name' came back '$conclusion' — a real result; the run stays red"
      table="$table| $name |  |  | refired — $conclusion |\n"
      rc=1
    fi
  done
fi

if [ -n "$table" ]; then
  {
    echo "## Queue watch (tebako#1076)"
    echo ""
    echo "| leg | label(s) | queue wait | verdict |"
    echo "|---|---|---|---|"
    printf '%b' "$table"
  } >> "$GITHUB_STEP_SUMMARY"
else
  echo "queue watch: every leg drew a runner inside ${ALARM_SECONDS}s — nothing to report"
fi
exit "$rc"
