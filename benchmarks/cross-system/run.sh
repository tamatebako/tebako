#!/usr/bin/env bash
# The documented one-command local reproduction for the controlled
# cross-system benchmark (tebako#1344, spec 27 §12).
#
#   benchmarks/cross-system/run.sh --row native:hello-runtime \
#     --out out/cross-native-hello-runtime
#
# Builds tebako-bench when no binary is found (TEBAKO_BENCH_BIN overrides),
# runs the selected row(s) (every target when --row is absent), then renders
# the verdict report + comparison page beside rows.json and methodology.json.
set -euo pipefail

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
repo=$(CDPATH= cd -- "$here/../.." && pwd)
suite="$here/systems.yaml"
out=""
rows=()
iterations=""
created_at=""
signature="none"
with_report=1

usage() {
  cat <<'EOF'
usage: benchmarks/cross-system/run.sh --out <dir> [--row <mechanism>:<workload>]...
                                      [--suite <systems.yaml>] [--iterations <n>]
                                      [--created-at <RFC3339Z>] [--signature none|classical|pqc|both]
                                      [--no-report]

Reproduces one or more rows locally. Without --row every target in the
suite runs. --no-report stops after rows.json + methodology.json.
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --row)
      [ $# -ge 2 ] || { usage >&2; exit 2; }
      rows+=(--row "$2")
      shift 2
      ;;
    --out)
      [ $# -ge 2 ] || { usage >&2; exit 2; }
      out="$2"
      shift 2
      ;;
    --suite)
      [ $# -ge 2 ] || { usage >&2; exit 2; }
      suite="$2"
      shift 2
      ;;
    --iterations)
      [ $# -ge 2 ] || { usage >&2; exit 2; }
      iterations="$2"
      shift 2
      ;;
    --created-at)
      [ $# -ge 2 ] || { usage >&2; exit 2; }
      created_at="$2"
      shift 2
      ;;
    --signature)
      [ $# -ge 2 ] || { usage >&2; exit 2; }
      signature="$2"
      shift 2
      ;;
    --no-report)
      with_report=0
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "run.sh: unknown argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

[ -n "$out" ] || { echo "run.sh: --out <dir> is required" >&2; exit 2; }

bin="${TEBAKO_BENCH_BIN:-}"
if [ -z "$bin" ]; then
  target_dir="${CARGO_TARGET_DIR:-$repo/target}"
  case "$target_dir" in
    /*) ;;
    *) target_dir="$repo/$target_dir" ;;
  esac
  bin="$target_dir/debug/tebako-bench"
  [ -f "$bin.exe" ] && bin="$bin.exe"
  if [ ! -x "$bin" ]; then
    (cd "$repo" && cargo build -p tebako-bench)
    bin="$target_dir/debug/tebako-bench"
    [ -f "$bin.exe" ] && bin="$bin.exe"
  fi
fi
[ -x "$bin" ] || { echo "run.sh: tebako-bench binary not found: $bin" >&2; exit 2; }

run_args=(cross run --suite "$suite" --out "$out")
run_args+=(${rows[@]+"${rows[@]}"})
[ -n "$iterations" ] && run_args+=(--iterations "$iterations")
[ -n "$created_at" ] && run_args+=(--created-at "$created_at")
"$bin" "${run_args[@]}"

if [ "$with_report" -eq 1 ]; then
  report_args=(cross report --suite "$suite" --rows "$out/rows.json"
               --md "$out/report.md" --json "$out/report.json"
               --signature "$signature")
  [ -n "$created_at" ] && report_args+=(--created-at "$created_at")
  "$bin" "${report_args[@]}"
fi
