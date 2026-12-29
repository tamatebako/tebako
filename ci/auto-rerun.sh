#!/usr/bin/env bash
# auto-rerun.sh — bounded auto-rerun of hosted-runner cancelled-at-0-steps
# jobs on our pull_request runs (tebako#1383).
#
# A job the runner pool never assigned (hosted-runner starvation: the job
# controller cancels queued jobs once a runner cannot be assigned within
# the runner-pool window) dies with conclusion=cancelled and zero steps.
# That is infra, not a verdict. This script re-queues the run ONCE, under
# strict bounds, and writes a step summary with the queued-vs-cancelled
# split so starvation stays measurable.
#
# Eligible run (ALL must hold):
#   - event: pull_request (schedule/push runs are not this tool's scope);
#   - status: completed, conclusion: cancelled or failure;
#   - run_attempt == 1 (a rerun bumps it to 2 — never rerun a rerun);
#   - at least one job with conclusion=cancelled, steps=0, and the
#     never-assigned signature (no runner, started_at null or == created_at);
#   - NO job cancelled after starting (steps>0, or a runner assigned):
#     that is a user / preemption / concurrency cancellation — never rerun;
#   - at least one job reached a non-cancelled conclusion (a run cancelled
#     wholesale before any job completed is never auto-rerun; the API
#     exposes no cancel actor, so that class is left to a human);
#   - no newer run of the same workflow exists for the head SHA
#     (superseded / concurrency-cancelled runs are skipped);
#   - the sum of run_attempt over the workflow's runs for this head SHA is
#     below AUTO_RERUN_MAX_ATTEMPTS (default 2) — bounds the retries;
#   - same-repo PR: no extra gate. Fork PR: only when the PR carries the
#     maintainer label AUTO_RERUN_FORK_LABEL (default `ci-rerun`).
#
# One rerun per run is stricter than the 10-minute spacing floor: the
# attempt gate admits attempt 1 only, and a rerun is attempt 2 forever
# after. No loop is possible.
#
# Modes:
#   AUTO_RERUN_RUN_ID=<id>   inspect that one run (the workflow_run event);
#   (unset)                  sweep completed pull_request runs updated in
#                            the last AUTO_RERUN_SWEEP_WINDOW seconds
#                            (default 7200 — the schedule fallback).
#
# Env: GITHUB_REPOSITORY (required), GITHUB_STEP_SUMMARY (optional),
#      AUTO_RERUN_NOW (unix seconds; tests), AUTO_RERUN_DRY_RUN=1 (decide
#      only, no POST).
set -uo pipefail

REPO="${GITHUB_REPOSITORY:-}"
if [ -z "$REPO" ]; then
  echo "auto-rerun: GITHUB_REPOSITORY is not set" >&2
  exit 2
fi
command -v gh >/dev/null 2>&1 || { echo "auto-rerun: gh is not on PATH" >&2; exit 2; }
command -v jq >/dev/null 2>&1 || { echo "auto-rerun: jq is not on PATH" >&2; exit 2; }

SELF_WORKFLOW="${AUTO_RERUN_SELF_WORKFLOW:-auto-rerun}"
FORK_LABEL="${AUTO_RERUN_FORK_LABEL:-ci-rerun}"
MAX_ATTEMPTS="${AUTO_RERUN_MAX_ATTEMPTS:-2}"
SWEEP_WINDOW="${AUTO_RERUN_SWEEP_WINDOW:-7200}"
NOW="${AUTO_RERUN_NOW:-$(date -u +%s)}"
DRY_RUN="${AUTO_RERUN_DRY_RUN:-0}"
SUMMARY="${GITHUB_STEP_SUMMARY:-}"

INSPECTED=0
RERUNS=0
SKIPS=0
TOTAL_ZERO=0
TOTAL_STARTED=0
TOTAL_COMPLETED=0
ROWS=()

note() { echo "auto-rerun: $*"; }
warn() { echo "::warning::auto-rerun: $*"; }

# api <args...> — one gh api call; prints the body, returns gh's status.
api() { gh api "$@"; }

# process_run <run_id>
process_run() {
  local run_id="$1"
  INSPECTED=$((INSPECTED + 1))

  local run_json
  if ! run_json="$(api "repos/$REPO/actions/runs/$run_id" 2>/dev/null)" || [ -z "$run_json" ]; then
    warn "run $run_id: cannot read the run — skipped"
    SKIPS=$((SKIPS + 1))
    ROWS+=("| $run_id | ? | ? | ? | ? | 0 | 0 | skipped: run unreadable |")
    return 0
  fi

  local field
  field() { printf '%s' "$run_json" | jq -r "$1"; }
  local name event status conclusion attempt head_sha created_at head_repo pr
  name="$(field '.name // ""')"
  event="$(field '.event // ""')"
  status="$(field '.status // ""')"
  conclusion="$(field '.conclusion // ""')"
  attempt="$(field '.run_attempt // 0')"
  head_sha="$(field '.head_sha // ""')"
  created_at="$(field '.created_at // ""')"
  head_repo="$(field '(.head_repository.full_name // "")')"
  pr="$(field '((.pull_requests // [])[0].number // "")')"

  local decision="" reason=""
  local cancelled_zero=0 cancelled_started=0 completed=0

  # --- run-level gates (no extra API call) --------------------------------
  if [ "$name" = "$SELF_WORKFLOW" ]; then
    reason="skip: this workflow"
  elif [ "$event" != "pull_request" ]; then
    reason="skip: not a pull_request run (event=$event)"
  elif [ "$status" != "completed" ]; then
    reason="skip: run not completed (status=$status)"
  elif [ "$conclusion" != "cancelled" ] && [ "$conclusion" != "failure" ]; then
    reason="skip: conclusion=$conclusion is not cancelled/failure"
  elif [ "$attempt" != "1" ]; then
    reason="skip: already re-run (run_attempt=$attempt)"
  fi

  # --- fork gate: never an external fork PR without the maintainer label ---
  if [ -z "$reason" ] && [ "$head_repo" != "$REPO" ]; then
    local labelled="false"
    if [ -n "$pr" ]; then
      local labels_json
      labels_json="$(api "repos/$REPO/issues/$pr/labels?per_page=100" 2>/dev/null || true)"
      if [ -n "$labels_json" ]; then
        labelled="$(printf '%s' "$labels_json" | jq -r --arg l "$FORK_LABEL" \
          'if any(.[]; .name == $l) then "true" else "false" end')"
      fi
    fi
    if [ "$labelled" != "true" ]; then
      reason="skip: fork PR without maintainer label '$FORK_LABEL'"
    fi
  fi

  # --- jobs: the cancelled-at-0-steps signature --------------------------
  if [ -z "$reason" ]; then
    local jobs_json
    jobs_json="$(api "repos/$REPO/actions/runs/$run_id/jobs?per_page=100" 2>/dev/null || true)"
    if [ -z "$jobs_json" ]; then
      reason="skip: cannot read the run's jobs"
    else
      # A never-assigned cancellation: conclusion=cancelled, zero steps, no
      # runner, started_at null or equal to created_at. A cancellation after
      # start (steps>0 or runner assigned) is a user/preemption/concurrency
      # cancel and vetoes the whole run.
      local split
      split="$(printf '%s' "$jobs_json" | jq -r '
        def never_assigned:
          (.conclusion == "cancelled")
          and (((.steps // []) | length) == 0)
          and (((.runner_name // "") == ""))
          and ((.started_at == null) or (.started_at == .created_at));
        def completed_job:
          ((.conclusion // "") as $c
           | (["success","failure","skipped","neutral","timed_out"] | index($c)) != null);
        [
          ([(.jobs // [])[] | select(never_assigned)] | length),
          ([(.jobs // [])[] | select((.conclusion == "cancelled") and (never_assigned | not))] | length),
          ([(.jobs // [])[] | select(completed_job)] | length)
        ] | @tsv')"
      IFS=$'\t' read -r cancelled_zero cancelled_started completed <<< "$split"
      cancelled_zero="${cancelled_zero:-0}"
      cancelled_started="${cancelled_started:-0}"
      completed="${completed:-0}"
      TOTAL_ZERO=$((TOTAL_ZERO + cancelled_zero))
      TOTAL_STARTED=$((TOTAL_STARTED + cancelled_started))
      TOTAL_COMPLETED=$((TOTAL_COMPLETED + completed))
      if [ "$cancelled_zero" -eq 0 ]; then
        reason="skip: no cancelled-at-0-steps job"
      elif [ "$cancelled_started" -gt 0 ]; then
        reason="skip: a job was cancelled after starting (user/preemption/concurrency cancel)"
      elif [ "$completed" -eq 0 ]; then
        reason="skip: no job completed (whole-run cancel is not auto-rerun)"
      fi
    fi
  fi

  # --- head-SHA gates: supersession + the attempt cap ---------------------
  if [ -z "$reason" ]; then
    local workflow_id runs_json
    workflow_id="$(field '.workflow_id // 0')"
    runs_json="$(api "repos/$REPO/actions/runs?head_sha=$head_sha&per_page=100" 2>/dev/null || true)"
    if [ -z "$runs_json" ]; then
      reason="skip: cannot read the runs for head $head_sha"
    else
      local newer
      newer="$(printf '%s' "$runs_json" | jq -r --argjson wf "$workflow_id" --arg created "$created_at" '
        [.workflow_runs[]
         | select((.workflow_id // 0) == $wf)
         | select((.created_at // "") > $created)
         | .id] | first // empty')"
      local attempts
      attempts="$(printf '%s' "$runs_json" | jq -r --argjson wf "$workflow_id" '
        [.workflow_runs[]
         | select((.workflow_id // 0) == $wf)
         | (.run_attempt // 1)] | add // 0')"
      if [ -n "$newer" ]; then
        reason="skip: superseded by newer run $newer (concurrency cancel)"
      elif [ "${attempts:-0}" -ge "$MAX_ATTEMPTS" ]; then
        reason="skip: attempt cap reached for head ${head_sha:0:12} (${attempts}/$MAX_ATTEMPTS)"
      fi
    fi
  fi

  # --- the action ---------------------------------------------------------
  if [ -z "$reason" ]; then
    if [ "$DRY_RUN" = "1" ]; then
      decision="rerun (dry run)"
      RERUNS=$((RERUNS + 1))
      note "run $run_id: would rerun ($cancelled_zero cancelled-at-0-steps job(s), PR #$pr)"
    elif api -X POST "repos/$REPO/actions/runs/$run_id/rerun" >/dev/null 2>&1; then
      decision="rerun"
      RERUNS=$((RERUNS + 1))
      note "run $run_id: rerun queued ($cancelled_zero cancelled-at-0-steps job(s), PR #$pr)"
    else
      decision="rerun failed: POST refused"
      warn "run $run_id: rerun POST refused — the run's own checks stand"
    fi
  else
    decision="$reason"
    SKIPS=$((SKIPS + 1))
    note "run $run_id: $reason"
  fi

  local short
  short="${head_sha:0:12}"
  ROWS+=("| $run_id | $name | #$pr | $short | $conclusion | $cancelled_zero | $cancelled_started | $decision |")
}

# --- mode dispatch ---------------------------------------------------------
if [ -n "${AUTO_RERUN_RUN_ID:-}" ]; then
  process_run "$AUTO_RERUN_RUN_ID"
else
  sweep_json="$(api "repos/$REPO/actions/runs?status=completed&per_page=100" 2>/dev/null || true)"
  if [ -z "$sweep_json" ]; then
    warn "cannot list completed runs — nothing swept"
  else
    ids="$(printf '%s' "$sweep_json" | jq -r --argjson now "$NOW" --argjson window "$SWEEP_WINDOW" '
      .workflow_runs[]
      | select(.event == "pull_request")
      | select((.updated_at // "") != "")
      | select((.updated_at | fromdateiso8601) as $t | ($now - $t) <= $window)
      | .id')"
    while IFS= read -r id; do
      [ -n "$id" ] || continue
      process_run "$id"
    done <<< "$ids"
  fi
fi

# --- the step summary (visibility: the queued-vs-cancelled split) ---------
if [ "${#ROWS[@]}" -gt 0 ]; then
  table="$(printf '%s\n' "${ROWS[@]}")"
else
  table="| — | — | — | — | — | 0 | 0 | nothing to inspect |"
fi
summary_text="### Auto-rerun — cancelled-at-0-steps jobs

Inspected $INSPECTED run(s): $RERUNS rerun(s), $SKIPS skipped.
Jobs across inspected runs: $TOTAL_ZERO cancelled-at-0-steps, $TOTAL_STARTED cancelled-after-start, $TOTAL_COMPLETED completed.

| run | workflow | PR | head | conclusion | cancelled@0 | cancelled>0 | decision |
|---|---|---|---|---|---|---|---|
$table"
printf '%s\n' "$summary_text"
if [ -n "$SUMMARY" ]; then
  printf '%s\n' "$summary_text" >> "$SUMMARY"
fi
exit 0
