#!/usr/bin/env ruby
# frozen_string_literal: true

# check-release-target-coverage.rb — the tebako#1403 regression net.
#
# Every target release.yml builds must be covered by at least a compile
# check in ci.yml's `release-target-check` job: a release-only target
# (aarch64-unknown-linux-musl, windows-arm64, macos-x86_64) whose compile
# error is invisible to PR/main CI can otherwise kill a release after
# publishing has begun (v2.8.112's libc SYS_kexec_file_load gap).
#
# The three lists held in parity:
#   - release.yml's targets (matrix `target:` values + rust-toolchain
#     `targets:` inputs);
#   - ci.yml `release-target-check` job's rustup `targets:` input;
#   - ci/release-target-compile-check.sh's `targets=(...)` array.
# Also proves the job is non-required (its name is not in branch
# protection's required set) and runs `cargo check`.

require "yaml"

ROOT = File.expand_path("../../..", __dir__)
WORKFLOWS = File.join(ROOT, ".github", "workflows")
RELEASE = File.join(WORKFLOWS, "release.yml")
CI = File.join(WORKFLOWS, "ci.yml")
SCRIPT = File.join(ROOT, "ci", "release-target-compile-check.sh")

# Branch protection's required check names (tebako#1400's list) — the
# compile-check job must never join this set.
REQUIRED = [
  "fmt",
  "CodeQL",
  "test (ubuntu-24.04)",
  "test (--no-default-features, ubuntu)",
  "test (alpine:3.21 musl, libtfs-preload)",
  "cla/ribose",
].freeze

TRIPLE = /\A[a-z0-9_]+(?:-[a-z0-9_]+){2,}\z/

failures = []

def walk(node, &blk)
  case node
  when Hash
    blk.call(node)
    node.each_value { |v| walk(v, &blk) }
  when Array
    node.each { |v| walk(v, &blk) }
  end
end

# ---- 1. the release target set ------------------------------------------
release_targets = []
walk(YAML.unsafe_load_file(RELEASE)) do |h|
  t = h["target"]
  release_targets << t if t.is_a?(String) && t.match?(TRIPLE)
  targets = h["targets"]
  next unless targets.is_a?(String)

  targets.split(/[,\s]+/).each do |tok|
    release_targets << tok if tok.match?(TRIPLE)
  end
end
release_targets = release_targets.uniq.sort
failures << "release.yml: no build targets found" if release_targets.empty?

# ---- 2. the ci.yml compile-check job ------------------------------------
ci = YAML.unsafe_load_file(CI)
ci_job_targets = []
job = ci.dig("jobs", "release-target-check")
if job.nil?
  failures << "ci.yml: the `release-target-check` job is missing"
else
  name = job["name"].to_s
  if REQUIRED.include?(name)
    failures << "ci.yml: release-target-check is named #{name.inspect}, a required check — it must stay non-required"
  end
  needs = job["needs"]
  needs = needs.is_a?(Array) ? needs : [needs].compact
  unless needs.include?("changes")
    failures << "ci.yml: release-target-check does not need `changes` (docs-only PRs cannot skip it)"
  end
  unless job["if"].to_s.include?("needs.changes.outputs.rust == 'true'")
    failures << "ci.yml: release-target-check is not gated on the changes scanner"
  end
  toolchain = job["steps"].to_a.find { |s| s["uses"].to_s.start_with?("dtolnay/rust-toolchain@") }
  if toolchain.nil?
    failures << "ci.yml: release-target-check has no dtolnay/rust-toolchain step"
  else
    raw = toolchain.dig("with", "targets").to_s
    ci_job_targets = raw.split(/[,\s]+/).reject(&:empty?).uniq.sort
  end
  run_src = job["steps"].to_a.map { |s| s["run"].to_s }.join("\n")
  unless run_src.include?("release-target-compile-check.sh") && File.file?(SCRIPT) && File.read(SCRIPT).include?("cargo check")
    failures << "ci.yml: release-target-check does not run the cargo check script"
  end
end

# ---- 3. the script's target list ----------------------------------------
unless File.file?(SCRIPT)
  failures << "ci/release-target-compile-check.sh is missing"
  script_targets = []
else
  src = File.read(SCRIPT)
  m = src.match(/^targets=\(\n(.*?)^\)/m)
  if m.nil?
    failures << "release-target-compile-check.sh: cannot find the targets=(...) array"
    script_targets = []
  else
    script_targets = m[1].split(/\s+/).reject(&:empty?).uniq.sort
  end
  unless src.include?("cargo check")
    failures << "release-target-compile-check.sh: does not run cargo check"
  end
end

# ---- 4. parity ----------------------------------------------------------
if !release_targets.empty? && !script_targets.empty?
  missing = release_targets - script_targets
  unless missing.empty?
    failures << "release-target-compile-check.sh misses release targets: #{missing.join(', ')}"
  end
  if ci_job_targets.empty?
    failures << "ci.yml release-target-check has an empty rustup targets list"
  else
    uninstalled = script_targets - ci_job_targets
    unless uninstalled.empty?
      failures << "ci.yml release-target-check does not install rustup targets the script checks: #{uninstalled.join(', ')}"
    end
    extra = ci_job_targets - script_targets
    unless extra.empty?
      failures << "ci.yml release-target-check installs targets the script does not check: #{extra.join(', ')}"
    end
  end
end

if failures.empty?
  puts "release-target-coverage: #{release_targets.length} release targets covered (compile check)"
else
  failures.each { |f| warn "::error::#{f}" }
  exit 1
end
