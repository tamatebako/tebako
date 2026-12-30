#!/usr/bin/env ruby
# frozen_string_literal: true

# check-ci-gating.rb — the tebako#1400 regression net.
#
# The docs-only gate lives in ci.yml's `changes` scanner: a PR whose diff
# touches no Rust/build/test path answers rust=false and the heavy legs
# skip their work. This guard proves:
#   1. the scanner's path regex still matches every Rust-affecting path
#      (crates/, ci/, tests/, include/, Cargo.*, rust-toolchain, ci.yml,
#      examples/, schema/, .cargo/) and still excludes docs/prose;
#   2. non-PR events still answer rust=true (main/nightly full matrix);
#   3. the heavy legs carry the gate at STEP level for the required check
#      names — those jobs must NOT carry a job-level `if` (a skipped job
#      of a matrix/required name risks the check never reporting, leaving
#      branch protection at "Expected") — while every non-notice step is
#      gated on `needs.changes.outputs.rust == 'true'`;
#   4. the required check NAMES are unchanged.

require "yaml"

ROOT = File.expand_path("../../..", __dir__)
CI = File.join(ROOT, ".github", "workflows", "ci.yml")

failures = []
fail_if = ->(cond, msg) { failures << msg if cond }

doc = YAML.unsafe_load_file(CI)
jobs = doc["jobs"] or (abort "ci.yml has no jobs")

# ---- 1. the scanner -----------------------------------------------------
scan = jobs.dig("changes", "steps")&.find { |s| s["id"] == "scan" }
fail_if.call(scan.nil?, "ci.yml: the `changes` job has no `scan` step")
scan_src = scan["run"].to_s

fail_if.call(
  scan_src !~ /if \[ "\$\{\{ github\.event_name \}\}" != pull_request \]/ ||
    scan_src !~ /echo "rust=true" >> "\$GITHUB_OUTPUT"/,
  "changes scanner: the non-PR early return (rust=true for main/nightly) is missing"
)

pattern_match = scan_src.match(/grep -qE '([^']+)'/)
fail_if.call(pattern_match.nil?, "changes scanner: cannot find the git-diff grep -qE pattern")
if pattern_match
  re = Regexp.new(pattern_match[1])
  must_match = %w[
    crates/tfs/src/lib.rs
    ci/musl-build.sh
    tests/freestanding/check.rs
    include/tebako.h
    schema/tpkg-manifest-v1.schema.json
    examples/agent-integrations/fixture-tool/Cargo.toml
    .cargo/config.toml
    .github/workflows/ci.yml
    Cargo.toml
    Cargo.lock
    rust-toolchain
    rust-toolchain.toml
  ]
  must_skip = %w[
    docs/container-jail.md
    README.md
    docs/spec/00-INDEX.md
    _site/index.html
  ]
  must_match.each do |path|
    fail_if.call(!re.match?(path), "changes scanner: Rust-affecting path does not trigger the matrix: #{path}")
  end
  must_skip.each do |path|
    fail_if.call(re.match?(path), "changes scanner: docs-only path triggers the matrix: #{path}")
  end
end

# ---- 2. required check names are stable --------------------------------
expected_names = {
  "test" => "test (${{ matrix.os }})",
  "test-pure-cargo" => "test (--no-default-features, ubuntu)",
  "test-musl-preload" => "test (alpine:3.21 musl, libtfs-preload)",
}
expected_names.each do |job_id, name|
  actual = jobs.dig(job_id, "name")
  fail_if.call(actual != name, "ci.yml: job #{job_id} name changed (#{actual.inspect} != #{name.inspect}) — the required check name must stay stable")
end

# ---- 3. step-level gating on the heavy legs -----------------------------
needs_list = ->(job) {
  n = job["needs"]
  n.is_a?(Array) ? n : [n].compact
}
gated_jobs = %w[test test-pure-cargo test-musl-preload test-windows]
gated_jobs.each do |job_id|
  job = jobs[job_id]
  fail_if.call(job.nil?, "ci.yml: heavy job #{job_id} is missing")
  next if job.nil?

  unless needs_list.call(job).include?("changes")
    failures << "ci.yml: #{job_id} does not need `changes` (cannot read the scanner output)"
  end
  if job.key?("if")
    failures << "ci.yml: #{job_id} carries a job-level `if` (#{job['if'].inspect}) — required check names must still report; gate its steps instead"
  end
  steps = job["steps"].to_a
  notice = steps.select { |s| s["if"].to_s.include?("needs.changes.outputs.rust != 'true'") }
  fail_if.call(notice.empty?, "ci.yml: #{job_id} has no docs-only notice step")
  steps.each do |step|
    label = step["name"] || step["uses"] || step["id"] || "<unnamed>"
    cond = step["if"].to_s
    if cond.include?("needs.changes.outputs.rust != 'true'")
      next
    end
    unless cond.include?("needs.changes.outputs.rust == 'true'")
      failures << "ci.yml: #{job_id} step '#{label}' is not gated on needs.changes.outputs.rust == 'true'"
    end
  end
end

# The windows-gnu legs keep their job-level gate (non-required checks;
# tebako#869): still on the scanner and still off for docs-only PRs.
%w[test-windows-gnu-bootstrap test-windows-gnu-shim test-windows-gnu-cli].each do |job_id|
  job = jobs[job_id]
  fail_if.call(job.nil?, "ci.yml: job #{job_id} is missing")
  next if job.nil?

  unless needs_list.call(job).include?("changes")
    failures << "ci.yml: #{job_id} does not need `changes`"
  end
  unless job["if"].to_s.include?("needs.changes.outputs.rust == 'true'")
    failures << "ci.yml: #{job_id} lost its changes gate (#{job['if'].inspect})"
  end
end

if failures.empty?
  puts "ci-gating: scanner + step-level gating contract OK"
else
  failures.each { |f| warn "::error::#{f}" }
  exit 1
end
