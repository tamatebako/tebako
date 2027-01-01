#!/usr/bin/env bash
# The shim on/off + lazy differential (spec 25 §9.5, spec 27 §11.2,
# tebako#1446).
#
# Runs the SAME workload through `tebako trace run --timing` three times:
#
#   on     — the default boot (preload shim armed)
#   off    — TEBAKO_TRACE_NO_PRELOAD=1 (the preload pair skipped; a
#            workload that NEEDS interposition is the "where applicable"
#            exclusion and will fail under `off` by design)
#   eager  — TEBAKO_RUNTIME_LAZY=0 (the spec 39 §7 store setting; it
#            takes effect at resolution/install time, so run the install
#            step with this env before the timing run to compare the
#            seeding path)
#
# Each run writes <out>/<case>.waterfall.json + <out>/<case>.chrome-trace.json
# and its human `trace explain --timing` report to <out>/<case>.txt.
# The reading is the per-phase delta of shim / interpreter-init /
# mount-open plus the counter deltas (spec 25 §9.3's waterfall schema).
#
# usage:
#   benchmarks/waterfall/differential.sh --tebako-bin <tebako> --pkg <package> \
#       --out <dir> [-- args...]
#
# This is benchmark tooling (spec 27 §0): never a shipped artifact.
set -euo pipefail

tebako_bin="${TEBAKO_BIN:-}"
pkg=""
out=""
payload_args=()

usage() {
  cat <<'EOF'
usage: differential.sh --tebako-bin <tebako> --pkg <package> --out <dir> [-- <args>...]
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --tebako-bin)
      tebako_bin="$2"
      shift 2
      ;;
    --pkg)
      pkg="$2"
      shift 2
      ;;
    --out)
      out="$2"
      shift 2
      ;;
    --)
      shift
      payload_args=("$@")
      break
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "differential.sh: unknown argument '$1'" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [ -z "$tebako_bin" ] || [ -z "$pkg" ] || [ -z "$out" ]; then
  usage >&2
  exit 2
fi

mkdir -p "$out"

run_case() {
  local name="$1"
  shift
  local capture="$out/$name.capture.jsonl"
  local waterfall="$out/$name.waterfall.json"
  local chrome="$out/$name.chrome-trace.json"
  local report="$out/$name.txt"
  rm -f "$capture" "$waterfall" "$chrome"
  echo "== waterfall differential: $name =="
  env "$@" "$tebako_bin" trace run "$pkg" \
    --capture "$capture" \
    --timeline "$waterfall" \
    --chrome-trace "$chrome" \
    --out /dev/null \
    --timing -- ${payload_args[@]+"${payload_args[@]}"} >/dev/null
  "$tebako_bin" trace explain --timing "$capture" >"$report"
  cat "$report"
}

run_case on
run_case off TEBAKO_TRACE_NO_PRELOAD=1
run_case eager TEBAKO_RUNTIME_LAZY=0

echo
echo "artifacts in $out:"
ls -1 "$out"/*.waterfall.json "$out"/*.chrome-trace.json "$out"/*.txt
