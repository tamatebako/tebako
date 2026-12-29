#!/usr/bin/env bash
# auto-rerun-selftest.sh — the synthetic acceptance for ci/auto-rerun.sh
# (tebako#1383): a cancelled-at-0-steps job is auto-rerun exactly once (no
# loop), a user-cancelled / concurrency-cancelled / whole-run-cancelled /
# fork-unlabelled / over-cap run is never rerun, and the step summary
# records the queued-vs-cancelled split. Uses a stubbed `gh` on PATH —
# no network, no GitHub API. Runs in the CI fmt job.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SCRIPT="$ROOT/ci/auto-rerun.sh"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/tebako-auto-rerun-selftest.XXXXXX")" || exit 2
trap 'rm -rf "$TMP"' EXIT
mkdir -p "$TMP/bin" "$TMP/fake"

cat > "$TMP/bin/gh" <<'STUB'
#!/usr/bin/env bash
FAKE="${FAKE_GH_DIR:?}"
printf '%s\n' "$*" >> "$FAKE/calls.log"
args="$*"
case "$args" in
  *"-X POST"*"/rerun"*)
    printf '%s\n' "$args" >> "$FAKE/reruns.log"
    printf '{}\n'
    ;;
  *"/jobs"*)
    id="$(printf '%s' "$args" | sed -n 's#.*/actions/runs/\([0-9][0-9]*\)/jobs.*#\1#p')"
    if [ -n "$id" ] && [ -f "$FAKE/jobs-$id.json" ]; then cat "$FAKE/jobs-$id.json"; else cat "$FAKE/jobs.json"; fi
    ;;
  *"/labels"*)
    cat "$FAKE/labels.json"
    ;;
  *"head_sha="*)
    cat "$FAKE/runs-by-sha.json"
    ;;
  *"/actions/runs?"*)
    cat "$FAKE/runs-sweep.json"
    ;;
  *"/actions/runs/"*)
    id="$(printf '%s' "$args" | sed -n 's#.*/actions/runs/\([0-9][0-9]*\)$#\1#p')"
    if [ -n "$id" ] && [ -f "$FAKE/run-$id.json" ]; then cat "$FAKE/run-$id.json"; else cat "$FAKE/run.json"; fi
    ;;
  *)
    printf 'UNEXPECTED %s\n' "$args" >> "$FAKE/calls.log"
    exit 1
    ;;
esac
STUB
chmod +x "$TMP/bin/gh"

export PATH="$TMP/bin:$PATH"
export FAKE_GH_DIR="$TMP/fake"
export GITHUB_REPOSITORY="o/r"
export AUTO_RERUN_NOW="2000000000"
export AUTO_RERUN_SWEEP_WINDOW="999999999"

FAIL=0
fail() { echo "FAIL: $*" >&2; FAIL=1; }
pass() { echo "ok: $*"; }

JOB_OK='{"name":"test (ubuntu-24.04)","conclusion":"success","steps":[{"name":"checkout"}],"runner_name":"GitHub Actions 1","started_at":"2026-12-29T10:00:05Z","created_at":"2026-12-29T10:00:00Z"}'
JOB_C0='{"name":"test (macos-15)","conclusion":"cancelled","steps":[],"runner_name":"","started_at":null,"created_at":"2026-12-29T10:00:00Z"}'
JOB_C0B='{"name":"test (macos-15-intel)","conclusion":"cancelled","steps":[],"runner_name":"","started_at":null,"created_at":"2026-12-29T10:00:00Z"}'
JOB_CSTARTED='{"name":"test (macos-15)","conclusion":"cancelled","steps":[{"name":"checkout"}],"runner_name":"GitHub Actions 2","started_at":"2026-12-29T10:00:05Z","created_at":"2026-12-29T10:00:00Z"}'

# run_json <id> <attempt> <event> <conclusion> <head-repo>
run_json() {
  cat <<EOF
{"id":$1,"name":"CI","workflow_id":42,"event":"$3","status":"completed","conclusion":"$4","head_sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","head_branch":"feat/x","run_attempt":$2,"created_at":"2026-12-29T10:00:00Z","updated_at":"2026-12-29T10:15:00Z","head_repository":{"full_name":"$5"},"pull_requests":[{"number":7}]}
EOF
}

# jobs_json <job...>
jobs_json() {
  local out='{"total_count":0,"jobs":['
  local first=1 j
  for j in "$@"; do
    [ "$first" = 1 ] || out="$out,"
    out="$out$j"
    first=0
  done
  printf '%s]}\n' "$out"
}

reset_fake() {
  rm -f "$FAKE_GH_DIR"/*
  : > "$TMP/summary.md"
}

# write_run <id> <attempt> <event> <conclusion> <head-repo>
write_run() {
  run_json "$1" "$2" "$3" "$4" "$5" > "$FAKE_GH_DIR/run-$1.json"
}

# write_jobs <id> <job...>
write_jobs() {
  local id="$1"; shift
  jobs_json "$@" > "$FAKE_GH_DIR/jobs-$id.json"
}

# write_runs_by_sha <run-id...>  — the run JSONs already on disk
write_runs_by_sha() {
  local out='{"total_count":0,"workflow_runs":['
  local first=1 id
  for id in "$@"; do
    [ "$first" = 1 ] || out="$out,"
    out="$out$(cat "$FAKE_GH_DIR/run-$id.json")"
    first=0
  done
  printf '%s]}\n' "$out" > "$FAKE_GH_DIR/runs-by-sha.json"
}

reruns() {
  if [ -f "$FAKE_GH_DIR/reruns.log" ]; then wc -l < "$FAKE_GH_DIR/reruns.log" | tr -d ' '; else echo 0; fi
}

# invoke <run_id or empty>
invoke() {
  : > "$TMP/summary.md"
  if [ -n "${1:-}" ]; then
    GITHUB_STEP_SUMMARY="$TMP/summary.md" AUTO_RERUN_RUN_ID="$1" bash "$SCRIPT" > "$TMP/out.log" 2>&1
  else
    GITHUB_STEP_SUMMARY="$TMP/summary.md" env -u AUTO_RERUN_RUN_ID bash "$SCRIPT" > "$TMP/out.log" 2>&1
  fi
}

summary_has() {
  grep -Fq -- "$1" "$TMP/summary.md" || { fail "summary missing: $1"; sed 's/^/    /' "$TMP/summary.md" >&2; }
}

# 1. A cancelled-at-0-steps job on a PR run is auto-rerun ONCE.
reset_fake
write_run 1001 1 pull_request cancelled o/r
write_jobs 1001 "$JOB_OK" "$JOB_C0" "$JOB_C0B"
write_runs_by_sha 1001
invoke 1001
[ "$(reruns)" = 1 ] || fail "case 1: expected 1 rerun, got $(reruns)"
summary_has "2 cancelled-at-0-steps"
summary_has "| rerun |"
grep -q "| 1001 | CI | #7 | aaaaaaaaaaaa | cancelled | 2 | 0 | rerun |" "$TMP/summary.md" \
  || fail "case 1: summary row missing/malformed"
pass "cancelled-at-0-steps is rerun once"

# 2. No infinite loop: the rerun's own completion (run_attempt=2) is never
#    rerun again; the rerun count stays 1.
write_run 1001 2 pull_request cancelled o/r
write_jobs 1001 "$JOB_OK" "$JOB_C0" "$JOB_C0B"
write_runs_by_sha 1001
invoke 1001
[ "$(reruns)" = 1 ] || fail "case 2: a rerun was re-rerun ($(reruns) total)"
summary_has "already re-run"
pass "no loop: run_attempt=2 is skipped"

# 3. A user-cancelled run (a job cancelled after starting) is never rerun.
reset_fake
write_run 1001 1 pull_request cancelled o/r
write_jobs 1001 "$JOB_OK" "$JOB_C0" "$JOB_CSTARTED"
write_runs_by_sha 1001
invoke 1001
[ "$(reruns)" = 0 ] || fail "case 3: user-cancelled run was rerun"
summary_has "cancelled after starting"
pass "user-cancelled (job cancelled after start) is never rerun"

# 4. A whole-run cancel (no job ever completed) is never rerun.
reset_fake
write_run 1001 1 pull_request cancelled o/r
write_jobs 1001 "$JOB_C0" "$JOB_C0B"
write_runs_by_sha 1001
invoke 1001
[ "$(reruns)" = 0 ] || fail "case 4: whole-run cancel was rerun"
summary_has "no job completed"
pass "whole-run cancel is never rerun"

# 5. A concurrency-cancelled run (a newer run on the same head exists) is
#    never rerun.
reset_fake
write_run 1001 1 pull_request cancelled o/r
write_run 1002 1 pull_request cancelled o/r
python3 - "$FAKE_GH_DIR/run-1002.json" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read().replace('"created_at":"2026-12-29T10:00:00Z"', '"created_at":"2026-12-29T10:05:00Z"')
open(p, 'w').write(s)
PY
write_jobs 1001 "$JOB_OK" "$JOB_C0"
write_runs_by_sha 1001 1002
invoke 1001
[ "$(reruns)" = 0 ] || fail "case 5: superseded run was rerun"
summary_has "superseded by newer run 1002"
pass "concurrency-cancelled (newer run) is never rerun"

# 6. Fork PR without the maintainer label: never rerun.
reset_fake
write_run 1001 1 pull_request cancelled forker/r
write_jobs 1001 "$JOB_OK" "$JOB_C0"
write_runs_by_sha 1001
printf '[]\n' > "$FAKE_GH_DIR/labels.json"
invoke 1001
[ "$(reruns)" = 0 ] || fail "case 6: unlabelled fork PR was rerun"
summary_has "fork PR without maintainer label"
pass "fork PR without the maintainer label is never rerun"

# 7. Fork PR carrying the maintainer label: rerun.
reset_fake
write_run 1001 1 pull_request cancelled forker/r
write_jobs 1001 "$JOB_OK" "$JOB_C0"
write_runs_by_sha 1001
printf '[{"name":"ci-rerun"}]\n' > "$FAKE_GH_DIR/labels.json"
invoke 1001
[ "$(reruns)" = 1 ] || fail "case 7: labelled fork PR was not rerun"
pass "fork PR with the maintainer label is rerun"

# 8. Attempt cap per head SHA: two attempts already exist → skip.
reset_fake
write_run 1001 1 pull_request cancelled o/r
write_run 1003 1 pull_request cancelled o/r
write_jobs 1001 "$JOB_OK" "$JOB_C0"
write_runs_by_sha 1001 1003
invoke 1001
[ "$(reruns)" = 0 ] || fail "case 8: attempt cap did not bind"
summary_has "attempt cap reached"
pass "attempt cap per head SHA binds"

# 9. A non-PR run (push/schedule) is out of scope.
reset_fake
write_run 1001 1 push cancelled o/r
write_jobs 1001 "$JOB_OK" "$JOB_C0"
write_runs_by_sha 1001
invoke 1001
[ "$(reruns)" = 0 ] || fail "case 9: push run was rerun"
summary_has "not a pull_request run"
pass "non-PR runs are out of scope"

# 10. The schedule sweep inspects eligible PR runs and records the
#     queued-vs-cancelled split; a user-cancelled run in the same sweep is
#     skipped; a non-PR run is not even inspected.
reset_fake
write_run 2001 1 pull_request cancelled o/r
write_jobs 2001 "$JOB_OK" "$JOB_C0"
write_run 2002 1 pull_request cancelled o/r
write_jobs 2002 "$JOB_OK" "$JOB_C0" "$JOB_CSTARTED"
write_run 2003 1 push cancelled o/r
write_jobs 2003 "$JOB_OK" "$JOB_C0"
# Each sweep candidate queries head_sha=<its own>; the stub returns one
# per-head list (2002 is vetoed before the head-SHA query, 2003 is not a
# pull_request run).
write_runs_by_sha 2001
printf '{"total_count":3,"workflow_runs":[%s,%s,%s]}\n' \
  "$(cat "$FAKE_GH_DIR/run-2001.json")" "$(cat "$FAKE_GH_DIR/run-2002.json")" \
  "$(cat "$FAKE_GH_DIR/run-2003.json")" > "$FAKE_GH_DIR/runs-sweep.json"
invoke ""
[ "$(reruns)" = 1 ] || fail "case 10: sweep expected 1 rerun, got $(reruns)"
summary_has "| 2001 | CI | #7 | aaaaaaaaaaaa | cancelled | 1 | 0 | rerun |"
summary_has "| 2002 | CI | #7 | aaaaaaaaaaaa | cancelled | 1 | 1 | skip: a job was cancelled after starting"
grep -q "| 2003 |" "$TMP/summary.md" && fail "case 10: a push run was inspected in the sweep"
summary_has "2 cancelled-at-0-steps, 1 cancelled-after-start, 2 completed"
pass "sweep honours the window/event filter and records the split"

if [ -s "$FAKE_GH_DIR/calls.log" ] && grep -q '^UNEXPECTED ' "$FAKE_GH_DIR/calls.log"; then
  fail "the script issued an unexpected gh api call: $(grep '^UNEXPECTED ' "$FAKE_GH_DIR/calls.log")"
fi

if [ "$FAIL" = 0 ]; then
  echo "auto-rerun self-test: CONFORMANT (10 cases)"
  exit 0
fi
echo "auto-rerun self-test: FAILED" >&2
exit 1
