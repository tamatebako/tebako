#!/bin/bash
# sealed-gate.sh — the release-side read of the sealed-network proof's
# verdict (tebako#1166). finalize dispatched sealed-network.yml for this
# release's own tag (SEALED_RUN_ID); this script waits on that run and
# fails the release pipeline when the air-gap audit tripped there.
#
# Verdict reading: the dispatched workflow's single job IS the audit, so
# the run's conclusion is the verdict. A run that never completes is NOT
# a pass — a proof that did not run cannot vouch. The release assets are
# already published when this resolves (the proof consumes them): the
# red is the alarm and the record, not a recall.
set -euo pipefail

: "${SEALED_RUN_ID:?the dispatched sealed-network run id is required}"
: "${GH_TOKEN:?}"

echo "sealed gate: release ${TAG:-<no tag>} reads sealed-network run $SEALED_RUN_ID"

deadline=$(( $(date +%s) + 4500 ))  # 75 min — under the job's 90 min timeout
while true; do
  st=$(gh run view "$SEALED_RUN_ID" --json status --jq .status)
  echo "  run $SEALED_RUN_ID: $st"
  [ "$st" = "completed" ] && break
  if [ "$(date +%s)" -gt "$deadline" ]; then
    echo "::error::sealed-network run $SEALED_RUN_ID did not complete within 75 min — the air-gap verdict never landed"
    exit 1
  fi
  sleep 60
done

conclusion=$(gh run view "$SEALED_RUN_ID" --json conclusion --jq .conclusion)
case "$conclusion" in
  success)
    echo "sealed-network verdict: PROOF GREEN (run $SEALED_RUN_ID)"
    ;;
  *)
    echo "::error::sealed-network verdict: $conclusion — the air-gap proof tripped for ${TAG:-this release} (sealed-network run $SEALED_RUN_ID). The release assets are published and immutable; the breach is recorded against the tag and in the run above. Investigate before the next release."
    exit 1
    ;;
esac
