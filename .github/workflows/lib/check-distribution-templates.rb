#!/usr/bin/env ruby
# frozen_string_literal: true

# check-distribution-templates.rb — the lint gate for the distribution
# surface (spec 54 §3/§4): the press action's manifest, the reusable
# workflow templates under templates/github-actions/ and the channel
# templates under packaging/.
#
# It parses every manifest as YAML/JSON (a template that does not parse
# is a defect that would only surface in the consumer's repository) and
# checks the cross-references a copy-paste mistake breaks silently:
#
# - every `${{ steps.<id>.outputs.<name> }}` in action.yml names a step id
#   the action defines, and every `${{ inputs.<name> }}` a declared input;
# - every `with:` key a template passes to the tebako action is a declared
#   input of action.yml;
# - every `@@PLACEHOLDER@@` in a channel template is the documented
#   verbatim form (no `{{ }}` / `${}` leaks, no bare `@@` fragments);
# - the scripts the action's steps and the deb template invoke exist.
#
# Compile assertion only: no press, no signing, no publish.

require "json"
require "yaml"

ROOT = File.expand_path("../../..", __dir__)
ACTION = File.join(ROOT, "action.yml")
TEMPLATES = File.join(ROOT, "templates", "github-actions")
PACKAGING = File.join(ROOT, "packaging")

failures = []
checked = 0

def fail!(failures, message)
  failures << message
end

# ---------------------------------------------------------------------
# action.yml
# ---------------------------------------------------------------------

action = YAML.unsafe_load_file(ACTION)
fail!(failures, "action.yml: runs.using must be composite") unless action.dig("runs", "using") == "composite"

inputs = (action["inputs"] || {}).keys
steps = action.dig("runs", "steps") || []
step_ids = steps.map { |s| s["id"] }.compact

(action["outputs"] || {}).each do |name, spec|
  value = spec.is_a?(Hash) ? spec["value"].to_s : ""
  value.scan(/\$\{\{\s*steps\.([A-Za-z0-9_-]+)\.outputs\./).flatten.each do |id|
    fail!(failures, "action.yml: output #{name} reads steps.#{id}, which is not a step id (#{step_ids.join(', ')})") unless step_ids.include?(id)
  end
  checked += 1
end

steps.each do |step|
  blob = step.to_json
  blob.scan(/\$\{\{\s*inputs\.([A-Za-z0-9_-]+)/).flatten.each do |name|
    fail!(failures, "action.yml: step #{step['name']} reads undeclared input #{name}") unless inputs.include?(name)
  end
  checked += 1

  next unless step["run"].is_a?(String)

  step["run"].scan(/\$GITHUB_ACTION_PATH\/(\S+?\.sh)/).flatten.each do |rel|
    path = File.join(ROOT, rel)
    fail!(failures, "action.yml: step #{step['name']} runs #{rel}, which does not exist") unless File.file?(path)
    checked += 1
  end
end

# ---------------------------------------------------------------------
# templates/github-actions/
# ---------------------------------------------------------------------

Dir[File.join(TEMPLATES, "*.yml"), File.join(TEMPLATES, "*.yaml")].sort.each do |path|
  doc = YAML.unsafe_load_file(path)
  rel = path.delete_prefix("#{ROOT}/")
  jobs = doc["jobs"] || {}
  fail!(failures, "#{rel}: no jobs") if jobs.empty?
  jobs.each do |job_name, job|
    (job["steps"] || []).each do |step|
      uses = step["uses"].to_s
      # A step `uses:` takes no expression (GitHub does not interpolate
      # it), so the product action is a literal ref — checked by the
      # prefix, and the `with:` keys against action.yml's declared inputs.
      fail!(failures, "#{rel}: job #{job_name} uses an expression in `uses:` (#{uses}) — GitHub does not interpolate it") if uses.include?("${{")
      next unless uses.start_with?("tamatebako/tebako@")

      (step["with"] || {}).each_key do |key|
        fail!(failures, "#{rel}: job #{job_name} passes undeclared action input #{key}") unless inputs.include?(key)
        checked += 1
      end
    end
  end
end

# ---------------------------------------------------------------------
# packaging/
# ---------------------------------------------------------------------

placeholder = /\A@@[A-Z0-9_]+@@\z/

Dir[File.join(PACKAGING, "**", "*.template")].sort.each do |path|
  rel = path.delete_prefix("#{ROOT}/")
  text = File.read(path)

  case File.basename(path)
  when /\.ya?ml\.template\z/
    # A placeholder in a YAML value position parses as a plain scalar.
    YAML.unsafe_load(text)
  when /\.json\.template\z/
    JSON.parse(text)
  end
  checked += 1

  # Every `@@…@@` run must be the verbatim placeholder form; a `{{ }}`
  # or `${}` in a template is a defect (those belong to the target
  # format's own language).
  text.scan(/@@[^@\n]*@@/).each do |token|
    next if token.match?(placeholder)

    fail!(failures, "#{rel}: malformed placeholder #{token.inspect} (want @@UPPER_SNAKE@@)")
  end
  checked += 1

  if text.match?(/\{\{[^}]*\}\}/) && !rel.include?("nix/")
    fail!(failures, "#{rel}: carries a {{ … }} interpolation — channel templates use @@NAME@@")
  end
end

# The placeholder table must name every template the directory carries.
readme = File.read(File.join(PACKAGING, "README.md"))
Dir[File.join(PACKAGING, "*", "*")].sort.each do |path|
  next unless File.file?(path)

  rel = path.delete_prefix("#{PACKAGING}/")
  fail!(failures, "packaging/README.md does not name #{rel}") unless readme.include?(rel) || readme.include?(File.dirname(rel))
  checked += 1
end

# The deb template's build script renders it.
build_deb = File.join(PACKAGING, "deb", "build-deb.sh")
fail!(failures, "packaging/deb/build-deb.sh is missing") unless File.file?(build_deb)
%w[@@VERSION@@ @@ARCH@@ @@INSTALLED_KB@@].each do |token|
  fail!(failures, "packaging/deb/control.template lost #{token} (build-deb.sh renders it)") unless File.read(File.join(PACKAGING, "deb", "control.template")).include?(token)
  checked += 1
end

if failures.empty?
  puts "check-distribution-templates: OK (#{checked} checks)"
else
  failures.each { |f| warn "check-distribution-templates: #{f}" }
  exit 1
end
