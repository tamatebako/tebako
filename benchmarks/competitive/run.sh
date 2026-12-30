#!/usr/bin/env bash
# The documented one-command local reproduction for the competitive
# benchmark lane (tebako#1389, spec 27 §13).
#
#   benchmarks/competitive/run.sh --out out/competitive
#   benchmarks/competitive/run.sh --row tebako:python --tebako-bin target/debug/tebako \
#     --out out/competitive
#
# Builds tebako-bench when no binary is found (TEBAKO_BENCH_BIN overrides),
# runs the selected row(s) (every target when --row is absent), then renders
# the verdict (benchmark_verdict_schema: 1 + spec 47 verdict shape) and the
# page beside rows.json and methodology.json.
#
# A run on a loaded host is a correctness dry run: pass --runner to label it
# (the scheduled workflow runs on a quiet CI runner for publishable numbers).
set -euo pipefail

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
repo=$(CDPATH= cd -- "$here/../.." && pwd)
suite="$here/competitive.yaml"
out=""
rows=()
iterations=""
created_at=""
runner=""
tebako_bin=""
signature="none"
with_report=1

usage() {
  cat <<'EOF'
usage: benchmarks/competitive/run.sh --out <dir> [--row <mechanism>:<family>]...
                                     [--suite <competitive.yaml>] [--iterations <n>]
                                     [--created-at <RFC3339Z>] [--runner <label>]
                                     [--tebako-bin <path>]
                                     [--signature none|classical|pqc|both]
                                     [--no-report]

Reproduces one or more rows locally. Without --row every target in the
suite runs; absent competitors become present:false rows. --no-report
stops after rows.json + methodology.json.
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
    --runner)
      [ $# -ge 2 ] || { usage >&2; exit 2; }
      runner="$2"
      shift 2
      ;;
    --tebako-bin)
      [ $# -ge 2 ] || { usage >&2; exit 2; }
      tebako_bin="$2"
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

run_args=(competitive run --suite "$suite" --out "$out")
run_args+=(${rows[@]+"${rows[@]}"})
[ -n "$iterations" ] && run_args+=(--iterations "$iterations")
[ -n "$created_at" ] && run_args+=(--created-at "$created_at")
[ -n "$runner" ] && run_args+=(--runner "$runner")
[ -n "$tebako_bin" ] && run_args+=(--tebako-bin "$tebako_bin")
"$bin" "${run_args[@]}"

if [ "$with_report" -eq 1 ]; then
  report_args=(competitive report --suite "$suite" --rows "$out/rows.json"
               --md "$out/competitive-page.md" --json "$out/competitive-verdict.json"
               --signature "$signature")
  [ -n "$created_at" ] && report_args+=(--created-at "$created_at")
  [ -n "$runner" ] && report_args+=(--runner "$runner")
  "$bin" "${report_args[@]}"
fi
