#!/usr/bin/env ruby
# frozen_string_literal: true

# check-release-monoliths.rb — the tebako#1323 regression net.
#
# The product release's index IS the published asset set plus each
# asset's write-once `<asset>.sha256` sidecar (signed like the asset).
# Aggregate `SHA256SUMS` / `manifest.json` monoliths are never release
# assets. This PR-time gate proves the producer scripts never reintroduce
# one, and exercises lib/release-guard.sh (the release-time gate) against
# synthetic asset listings so the guard's refusals stay real.

require "open3"
require "tmpdir"

ROOT = File.expand_path("../../..", __dir__)
WORKFLOWS = File.join(ROOT, ".github", "workflows")
LIB = File.join(WORKFLOWS, "lib")
GUARD = File.join(LIB, "release-guard.sh")

failures = []

# ---- 1. static producer check -------------------------------------------
def non_comment_lines(path)
  File.readlines(path, chomp: true).reject { |l| l.lstrip.start_with?("#") }
end

{
  File.join(WORKFLOWS, "release.yml") => [
    /release-upload\.sh[^\n]*\b(?:SHA256SUMS|manifest\.json)\b/,
    %r{out/(?:SHA256SUMS|manifest\.json)},
  ],
  File.join(WORKFLOWS, "repair-sign.yml") => [
    /release-upload\.sh[^\n]*\b(?:SHA256SUMS|manifest\.json)\b/,
  ],
  File.join(LIB, "finalize.sh") => [
    %r{(?:^|[\s>])out/(?:SHA256SUMS|manifest\.json)\b},
    %r{>\s*"?out/(?:SHA256SUMS|manifest\.json)"?},
  ],
  File.join(LIB, "sign-release.sh") => [
    %r{out/(?:SHA256SUMS|manifest\.json)\b},
    /\bfor f in SHA256SUMS manifest\.json\b/,
  ],
}.each do |path, patterns|
  non_comment_lines(path).each_with_index do |line, i|
    patterns.each do |pat|
      next unless line.match?(pat)

      failures << "#{File.basename(path)}:#{i + 1}: release producer still touches an aggregate monolith: #{line.strip}"
    end
  end
end

# Both release-time gates must call the structural guard.
{
  File.join(WORKFLOWS, "release.yml") => "release.yml",
  File.join(WORKFLOWS, "repair-sign.yml") => "repair-sign.yml",
}.each do |path, label|
  unless File.read(path).include?("release-guard.sh")
    failures << "#{label}: the completeness gate does not call lib/release-guard.sh"
  end
end
failures << "lib/release-guard.sh is missing" unless File.file?(GUARD)

# finalize.sh must emit sidecars for every asset class, SBOMs and
# link-unit tarballs included.
finalize_src = File.read(File.join(LIB, "finalize.sh"))
%w[link-unit- .cdx.json out/sidecars emit_sidecar].each do |token|
  failures << "finalize.sh: sidecar emission for #{token} is missing" unless finalize_src.include?(token)
end

# ---- 2. behavioural check of release-guard.sh ----------------------------
def run_guard(names, env = {})
  Dir.mktmpdir("release-guard") do |dir|
    list = File.join(dir, "assets.txt")
    File.write(list, names.join("\n") + "\n")
    env = env.merge("RELEASE_GUARD_ASSETS_FILE" => list)
    out, status = Open3.capture2e(env, "bash", GUARD, "v1.0")
    [status.exitstatus, out]
  end
end

base_ok = %w[
  tebako-1.0-macos-arm64
  tebako-1.0-macos-arm64.sha256
]
classical = base_ok + %w[
  tebako-1.0-macos-arm64.asc
  tebako-1.0-macos-arm64.sha256.asc
]
hybrid = classical + %w[
  tebako-1.0-macos-arm64.pqc.asc
  tebako-1.0-macos-arm64.sha256.pqc.asc
]
signed_env = { "TEBAKO_RELEASE_SIGNING_ENABLED" => "true" }
pqc_env = signed_env.merge("TEBAKO_PQC_RELEASE_SIGNING_KEY" => "test-key")

cases = [
  ["sidecar-only release passes", base_ok, {}, 0, nil],
  ["aggregate SHA256SUMS is refused", base_ok + %w[SHA256SUMS SHA256SUMS.asc], {}, 1, "monolith"],
  ["aggregate manifest.json is refused", base_ok + %w[manifest.json], {}, 1, "monolith"],
  ["missing sidecar is refused", ["tebako-1.0-macos-arm64"], {}, 1, "sidecar"],
  ["signed release without classical arms is refused", base_ok, signed_env, 1, "no '.*\\.asc'"],
  ["signed release with classical arms passes", classical, signed_env, 0, nil],
  ["pqc-armed release without pqc arms is refused", classical, pqc_env, 1, "pqc"],
  ["hybrid release with both arms passes", hybrid, pqc_env, 0, nil],
  [
    "large listing (past a pipe buffer) passes",
    (1..1200).flat_map do |i|
      name = format("tebako-1.0-asset-%04d-linux-gnu-x86_64", i)
      [name, "#{name}.sha256"]
    end,
    {},
    0,
    nil
  ],
]

cases.each do |label, names, env, want, needle|
  code, out = run_guard(names, env)
  if code != want
    failures << "guard case '#{label}': expected exit #{want}, got #{code} (#{out.strip})"
  elsif needle && !out.match?(Regexp.new(needle))
    failures << "guard case '#{label}': output did not name the refusal (#{needle}): #{out.strip}"
  end
end

if failures.empty?
  puts "release-monoliths: producer scripts clean; guard exercised (#{cases.size} cases)"
else
  failures.each { |f| warn "::error::#{f}" }
  exit 1
end
