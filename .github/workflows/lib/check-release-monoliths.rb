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
  File.join(LIB, "compliance-bundle.sh") => [
    %r{out/(?:SHA256SUMS|manifest\.json)\b},
  ],
  File.join(LIB, "compliance-verify.sh") => [
    %r{out/(?:SHA256SUMS|manifest\.json)\b},
  ],
  File.join(LIB, "stack-sbom.sh") => [
    %r{out/(?:SHA256SUMS|manifest\.json)\b},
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

# ---- 1a. the release compliance bundle wiring (spec 45 §10, tebako#1390) ----
# Every product release carries a compliance bundle built in finalize,
# uploaded write-once before the signing pass, verified offline before the
# completeness gate, counted by release-counts.sh, and named by
# release-guard.sh. The gate expectations live in lib/, the pipeline
# wiring in release.yml — this net proves every link is present (a
# missing or reordered link silently ships a release with no bundle).
COMPLIANCE_BUNDLE = File.join(LIB, "compliance-bundle.sh")
COMPLIANCE_VERIFY = File.join(LIB, "compliance-verify.sh")
COMPLIANCE_CLI = File.join(LIB, "compliance-cli.sh")
COUNT_LIB = File.join(LIB, "release-counts.sh")
{
  "lib/compliance-bundle.sh" => COMPLIANCE_BUNDLE,
  "lib/compliance-verify.sh" => COMPLIANCE_VERIFY,
  "lib/compliance-cli.sh" => COMPLIANCE_CLI,
}.each do |label, path|
  failures << "#{label} is missing" unless File.file?(path)
end

release_src = File.read(File.join(WORKFLOWS, "release.yml"))
# the finalize job's own step block — the header comments above the jobs
# name the same scripts, so the ordering net reads the job body only.
finalize_start = release_src.index("\n  finalize:\n")
finalize_end = release_src.index("\n  covenant-gate:\n")
if finalize_start.nil? || finalize_end.nil? || finalize_end < finalize_start
  failures << "release.yml: cannot locate the finalize job block"
  finalize_src = release_src
else
  finalize_src = release_src[finalize_start...finalize_end]
end
{
  "lib/compliance-bundle.sh" => "--release-assets",
  "lib/compliance-verify.sh" => "compliance verify",
}.each do |script, token|
  failures << "release.yml: the finalize job does not run #{script}" unless finalize_src.include?(script)
  path = File.join(LIB, File.basename(script))
  if File.file?(path) && !File.read(path).include?(token)
    failures << "#{script}: expected it to carry '#{token}'"
  end
end
# ordering inside finalize: build -> upload -> sign -> verify -> guard
order_tokens = [
  "lib/finalize.sh",
  "lib/compliance-bundle.sh",
  "lib/release-upload.sh --metadata \"${{ needs.prepare.outputs.tag_name }}\" out/sidecars/*.sha256",
  "release_compliance_asset",
  "lib/sign-release.sh",
  "lib/compliance-verify.sh",
  "lib/release-guard.sh",
]
positions = order_tokens.map { |t| finalize_src.index(t) }
if positions.any?(&:nil?)
  failures << "release.yml: a finalize compliance-pipeline step is missing (#{order_tokens.each_with_index.select { |_, i| positions[i].nil? }.map(&:first).join(', ')})"
elsif positions != positions.sort
  failures << "release.yml: the finalize compliance pipeline is out of order — the bundle must be built and uploaded before signing, verified after signing, and guarded last (got #{order_tokens.each_with_index.sort_by { |_, i| positions[i] }.map(&:first).join(' -> ')})"
end
# the guard names the compliance asset; the counts owner owns the spelling
guard_src = File.read(GUARD)
unless guard_src.include?("release_compliance_asset")
  failures << "release-guard.sh: does not name the release compliance asset (release_compliance_asset)"
end
counts_src = File.read(COUNT_LIB)
%w[release_compliance_stem release_compliance_asset release_stack_platforms release_stack_count release_stack_asset].each do |token|
  failures << "release-counts.sh: #{token} is missing" unless counts_src.include?("#{token}()")
end

# ---- 1b. the stack SBOM wiring (spec 15 §8c.6, tebako#1476) --------------
# One stack SBOM per shipped triplet, composed in finalize from the
# release's own per-asset SBOMs by the pinned CLI, uploaded + signed like
# every other object, and counted by release-counts.sh.
STACK_SBOM = File.join(LIB, "stack-sbom.sh")
failures << "lib/stack-sbom.sh is missing" unless File.file?(STACK_SBOM)
if File.file?(STACK_SBOM)
  src = File.read(STACK_SBOM)
  {
    "sbom --stack" => "the stack aggregate verb",
    "release_stack_platforms" => "the shipped-triplet list owner",
    "release_stack_asset" => "the stack asset name owner",
    "out/sidecars/" => "the per-asset sidecar staging dir",
    "SOURCE_DATE_EPOCH" => "the determinism pin",
  }.each do |token, what|
    failures << "stack-sbom.sh: #{what} (#{token}) is missing" unless src.include?(token)
  end
end
sbom_names = File.join(LIB, "sbom-names.sh")
failures << "lib/sbom-names.sh is missing" unless File.file?(sbom_names)
if File.file?(sbom_names)
  %w[sbom_asset_name sbom_asset_of_stem].each do |token|
    failures << "sbom-names.sh: #{token}() is missing" unless File.read(sbom_names).include?("#{token}()")
  end
end
%w[finalize.sh stack-sbom.sh].each do |script|
  path = File.join(LIB, script)
  next unless File.file?(path)

  failures << "#{script}: does not read the SBOM naming grammar from lib/sbom-names.sh" unless File.read(path).include?("sbom-names.sh")
end
unless finalize_src.include?("lib/stack-sbom.sh")
  failures << "release.yml: the finalize job does not run lib/stack-sbom.sh"
end
unless finalize_src.include?("Upload the stack SBOMs")
  failures << "release.yml: the finalize job does not upload the stack SBOMs"
end
unless finalize_src.include?("out/tebako-*-stack-*.cdx.json")
  failures << "release.yml: the finalize job does not attest the stack SBOMs (out/tebako-*-stack-*.cdx.json)"
end
stack_pos = finalize_src.index("bash .github/workflows/lib/stack-sbom.sh")
sign_pos = finalize_src.index("bash .github/workflows/lib/sign-release.sh")
compliance_pos = finalize_src.index("bash .github/workflows/lib/compliance-bundle.sh")
finalize_pos = finalize_src.index("bash .github/workflows/lib/finalize.sh")
upload_stack_pos = finalize_src.index("Upload the stack SBOMs")
if [stack_pos, sign_pos, compliance_pos, upload_stack_pos, finalize_pos].any?(&:nil?)
  failures << "release.yml: the stack SBOM pipeline is incomplete (compose / compliance / upload / sign)"
else
  failures << "release.yml: lib/stack-sbom.sh must run after lib/finalize.sh's sidecars" if stack_pos < finalize_pos
  failures << "release.yml: the stack SBOMs must be composed BEFORE the compliance bundle (its release-asset lane describes assets, not the stack aggregate)" if stack_pos > compliance_pos
  failures << "release.yml: the stack SBOMs must be uploaded BEFORE lib/sign-release.sh signs the release" if upload_stack_pos > sign_pos
end
# the bundle composer and the verifier read the name from release-counts.sh
{
  "compliance-bundle.sh" => COMPLIANCE_BUNDLE,
  "compliance-verify.sh" => COMPLIANCE_VERIFY,
}.each do |label, path|
  next unless File.file?(path)

  src = File.read(path)
  failures << "#{label}: does not read the compliance asset name from lib/release-counts.sh" unless src.include?("release_compliance_asset")
end
if File.file?(COMPLIANCE_BUNDLE)
  src = File.read(COMPLIANCE_BUNDLE)
  {
    "--release-assets" => "the release-asset lane flag",
    "out/sidecars/" => "the per-asset sidecar staging dir",
    "--key-file" => "the classical signing arm",
    "--pqc-key-file" => "the PQC arm",
    "TEBAKO_RELEASE_SIGNING_KEY" => "the release signing secret",
  }.each do |token, what|
    failures << "compliance-bundle.sh: #{what} (#{token}) is missing" unless src.include?(token)
  end
end
if File.file?(COMPLIANCE_VERIFY)
  src = File.read(COMPLIANCE_VERIFY)
  {
    "compliance verify" => "the offline verify verb",
    "signed: yes" => "the armed signed-claim check",
    "signed: no" => "the disarmed signed-claim check",
  }.each do |token, what|
    failures << "compliance-verify.sh: #{what} (#{token}) is missing" unless src.include?(token)
  end
end

# the counts arithmetic includes the compliance bundle (1 part + 1 sidecar
# + its arms), read through the one owner in bash.
def release_counts(fragment, env = {})
  Dir.mktmpdir("release-counts") do |dir|
    script = File.join(dir, "counts.sh")
    File.write(script, "source #{File.join(LIB, 'release-counts.sh').inspect}\n#{fragment}\n")
    out, status = Open3.capture2e(env, "bash", script)
    status.success? ? out.strip : nil
  end
end

[
  ["release_compliance_asset v1.2.3", {}, "tebako-compliance-1.2.3.tar.gz"],
  ["release_compliance_stem v1.2.3", {}, "tebako-compliance-1.2.3"],
  ["release_stack_count", {}, "8"],
  ["release_stack_asset v1.2.3 macos-arm64", {}, "tebako-1.2.3-stack-macos-arm64.cdx.json"],
  ["release_stack_asset v1.2.3 windows-ucrt-arm64", {}, "tebako-1.2.3-stack-windows-ucrt-arm64.cdx.json"],
  ["release_expected_parts", {}, "143"],
  ["release_expected_sidecars", {}, "143"],
  ["release_expected_signed", {}, "286"],
  ["release_expected_assets", {}, "286"],
  ["release_expected_assets", { "TEBAKO_RELEASE_SIGNING_ENABLED" => "true" }, "572"],
  ["release_expected_assets", { "TEBAKO_RELEASE_SIGNING_ENABLED" => "true", "TEBAKO_PQC_RELEASE_SIGNING_KEY" => "test-key" }, "858"],
  ["release_expected_parts", { "WINDOWS_SIGNING_ENABLED" => "true" }, "144"],
].each do |fragment, env, want|
  got = release_counts(fragment, env)
  if got != want
    failures << "release-counts.sh: `#{fragment}` (#{env}) returned #{got.inspect}, expected #{want.inspect} — the compliance bundle (1 part), the 8 stack SBOMs, the wasi-wasm32 bootstrap module (+ its SBOM) and their sidecar/arms must be in the arithmetic"
  end
end
# the shipped-triplet list and the stack asset name are the one owner:
# the platform list release.yml builds, the name the CLI fetches.
stack_platforms = release_counts("release_stack_platforms").to_s.split
want_platforms = %w[macos-arm64 macos-x86_64 linux-gnu-x86_64 linux-gnu-arm64 linux-musl-x86_64 linux-musl-arm64 windows-ucrt64 windows-ucrt-arm64]
if stack_platforms != want_platforms
  failures << "release-counts.sh: release_stack_platforms returned #{stack_platforms.inspect}, expected #{want_platforms.inspect}"
end

# ---- 1b. the wasi-wasm32 bootstrap asset wiring (spec 17 §1a, tebako#1466) ----
# `tebako press --platform wasm32-wasi` resolves the release-asset
# spelling `wasi-wasm32`: the release must build, stage, gate, SBOM,
# publish and COUNT the portable bootstrap module
# (`tebako-bootstrap-<ver>-wasi-wasm32` + sidecar + arms + SBOM). Every
# link of that chain is asserted here so a dropped step fails PR CI by
# name instead of surfacing as the press's named 141 refusal.
wasi_leg = release_src[/
  wasi-wasm32:
.*?(?=
  [a-zA-Z])/m]
if wasi_leg.nil?
  failures << "release.yml: the wasi-wasm32 build leg is missing (tebako#1466 — press --platform wasm32-wasi has no bootstrap asset to resolve)"
else
  {
    "wasm32-wasip1" => "the wasm target",
    "wasi-wasm32" => "the platform id (release-asset spelling)",
    "tebako-wasm-bootstrap" => "the portable bootstrap module crate",
    "lib/stage.sh" => "the stage/size-gate step",
    "ci/wasi-bootstrap-gate.py" => "the module gate",
    "lib/sbom-stage.sh" => "the SBOM step",
    ".leg-complete" => "the leg marker",
  }.each do |token, what|
    failures << "release.yml: the wasi-wasm32 leg does not carry #{what} (#{token})" unless wasi_leg.include?(token)
  end
end
unless release_src.include?("
  publish-wasi-wasm32:
")
  failures << "release.yml: no publish-wasi-wasm32 job — the staged wasi-wasm32 bootstrap module is never uploaded"
end
finalize_needs = release_src[/
    needs: \[prepare, publish-macos[^\]]*\]/].to_s
unless finalize_needs.include?("publish-wasi-wasm32")
  failures << "release.yml: finalize does not wait on publish-wasi-wasm32 — the completeness gate could run before the wasi asset lands"
end
stage_src = File.join(LIB, "stage.sh")
if File.file?(stage_src)
  s = File.read(stage_src)
  unless s.include?("wasi-wasm32") && s.include?("tebako-wasm-bootstrap") &&
         s.include?("BOOTSTRAP_SRC_SUFFIX")
    failures << "stage.sh: the wasi-wasm32 branch must stage tebako-wasm-bootstrap(.wasm) as the bootstrap asset (tebako#1466)"
  end
else
  failures << "stage.sh is missing"
end
sbom_src = File.join(LIB, "sbom-stage.sh")
if File.file?(sbom_src)
  s = File.read(sbom_src)
  unless s.include?("tebako-wasm-bootstrap") && s.include?("SBOM_CARGO_TARGET")
    failures << "sbom-stage.sh: the wasi-wasm32 bootstrap SBOM must walk the tebako-wasm-bootstrap crate and build its generator for the host (tebako#1466)"
  end
else
  failures << "sbom-stage.sh is missing"
end
unless File.file?(File.join(ROOT, "ci", "wasi-bootstrap-gate.py"))
  failures << "ci/wasi-bootstrap-gate.py is missing (the wasi-wasm32 leg module gate)"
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
  tebako-1.0-stack-macos-arm64.cdx.json
  tebako-1.0-stack-macos-arm64.cdx.json.sha256
  tebako-compliance-1.0.tar.gz
  tebako-compliance-1.0.tar.gz.sha256
]
classical = base_ok + %w[
  tebako-1.0-macos-arm64.asc
  tebako-1.0-macos-arm64.sha256.asc
  tebako-1.0-stack-macos-arm64.cdx.json.asc
  tebako-1.0-stack-macos-arm64.cdx.json.sha256.asc
  tebako-compliance-1.0.tar.gz.asc
  tebako-compliance-1.0.tar.gz.sha256.asc
]
hybrid = classical + %w[
  tebako-1.0-macos-arm64.pqc.asc
  tebako-1.0-macos-arm64.sha256.pqc.asc
  tebako-1.0-stack-macos-arm64.cdx.json.pqc.asc
  tebako-1.0-stack-macos-arm64.cdx.json.sha256.pqc.asc
  tebako-compliance-1.0.tar.gz.pqc.asc
  tebako-compliance-1.0.tar.gz.sha256.pqc.asc
]
no_compliance = %w[
  tebako-1.0-macos-arm64
  tebako-1.0-macos-arm64.sha256
]
signed_env = { "TEBAKO_RELEASE_SIGNING_ENABLED" => "true" }
pqc_env = signed_env.merge("TEBAKO_PQC_RELEASE_SIGNING_KEY" => "test-key")

cases = [
  ["sidecar-only release passes", base_ok, {}, 0, nil],
  ["aggregate SHA256SUMS is refused", base_ok + %w[SHA256SUMS SHA256SUMS.asc], {}, 1, "monolith"],
  ["aggregate manifest.json is refused", base_ok + %w[manifest.json], {}, 1, "monolith"],
  ["missing sidecar is refused", ["tebako-1.0-macos-arm64", "tebako-compliance-1.0.tar.gz", "tebako-compliance-1.0.tar.gz.sha256"], {}, 1, "sidecar"],
  ["stack SBOM without its sidecar is refused", base_ok - ["tebako-1.0-stack-macos-arm64.cdx.json.sha256"], {}, 1, "tebako-1\\.0-stack-macos-arm64\\.cdx\\.json"],
  ["release without the compliance bundle is refused by name", no_compliance, {}, 1, "tebako-compliance-1\\.0\\.tar\\.gz"],
  ["compliance bundle without its sidecar is refused by name", no_compliance + %w[tebako-compliance-1.0.tar.gz], {}, 1, "tebako-compliance-1\\.0\\.tar\\.gz"],
  ["signed release without classical arms is refused", base_ok, signed_env, 1, "no '.*\\.asc'"],
  ["signed release with classical arms passes", classical, signed_env, 0, nil],
  ["pqc-armed release without pqc arms is refused", classical, pqc_env, 1, "pqc"],
  ["hybrid release with both arms passes", hybrid, pqc_env, 0, nil],
  [
    "large listing (past a pipe buffer) passes",
    (1..1200).flat_map do |i|
      name = format("tebako-1.0-asset-%04d-linux-gnu-x86_64", i)
      [name, "#{name}.sha256"]
    end + %w[tebako-compliance-1.0.tar.gz tebako-compliance-1.0.tar.gz.sha256],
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
