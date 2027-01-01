#!/usr/bin/env ruby
# frozen_string_literal: true

# check-openpgp-sole-rnp.rb — the tebako#1452 gate (spec 09 §12).
#
# RNP is the SOLE OpenPGP implementation in the product graph: rnp-rs ->
# rnp-sys -> rnp-src (librnp + json-c + zlib + bzip2) with botan-src as
# the crypto engine. No other OpenPGP crate, FFI or library may enter any
# Cargo manifest or lockfile of the workspace — not as a dependency, not
# as a dev-dependency, not renamed, not patched in.
#
# The one sanctioned exception is the verify-only pure-Rust subset inside
# `crates/tebako-verify` (spec 49 §3, spec 09 §12.2): it adds crypto
# primitives (ring, fips204, ed448-goldilocks), never an OpenPGP crate,
# so this gate needs no carve-out for it.
#
# What it scans (the whole tree under --root, target dirs and .git
# skipped):
#   1. every Cargo.toml — dependency keys (normal / dev / build /
#      workspace / target-specific), `package = "..."` renames, and
#      [patch.*] keys;
#   2. every Cargo.lock — `name = "<package>"` records;
#   3. Rust sources and build scripts — a link directive naming a
#      non-RNP OpenPGP library (`#[link(name = "...")]`,
#      `cargo:rustc-link-lib=...`);
#   4. the positive invariant: the crypto owner (`crates/tebako-signer`)
#      still depends on `rnp-rs` — the sole engine cannot silently vanish.
#
# Usage:
#   ruby .github/workflows/lib/check-openpgp-sole-rnp.rb [--root <dir>] [--self-test]
#
# --self-test plants a non-RNP crate in a scratch tree (manifest, lock,
# renamed dependency, dev-dependency, FFI link directive) and proves the
# gate rejects every one of them, while the allow-listed RNP stack and a
# crypto-primitive-only manifest pass.

require "tmpdir"
require "fileutils"

ROOT = File.expand_path("../../..", __dir__)

# The sanctioned OpenPGP stack — the only crate names this gate allows.
ALLOW = %w[rnp-rs rnp-sys rnp-src botan-src botan-rs].freeze

# Non-RNP OpenPGP crates and FFI bindings. A crate name matching any of
# these patterns is refused unless it is on ALLOW.
DENY_PATTERNS = [
  /openpgp/i,
  /\Asequoia(?:-|\z)/i,
  /\Arpgp(?:ie)?(?:-|\z)/i,
  /\Apgp(?:[0-9]|-|_|\z)/i,
  /\Apgp\z/i,
  /gpgme/i,
  /gpg-error/i,
  /\Agnupg/i,
  /\Anettle(?:-|\z)/i,
  /\Ahogweed(?:-|\z)/i,
].freeze

# Library names a link directive must never name (the C FFI entry points
# of the same alternatives).
DENY_LIBS = %w[sequoia sequoia_openpgp rpgp gpgme gpg-error gpg_error gnupg nettle hogweed pgp openpgp].freeze

SKIP_DIRS = [".git", "vendor", "node_modules", "dwarfs-rs"].freeze

def deny?(name)
  return false if ALLOW.include?(name)

  DENY_PATTERNS.any? { |p| name.match?(p) }
end

# A table header that introduces dependency entries: [dependencies],
# [dev-dependencies], [build-dependencies], [workspace.dependencies],
# [target.'cfg(...)'.dependencies], [patch.crates-io], ...
def dependency_table?(header)
  segments = header.split(".")
  return true if segments.last == "dependencies" ||
                 segments.last == "dev-dependencies" ||
                 segments.last == "build-dependencies"
  return true if segments[0] == "patch"

  segments.include?("dependencies")
end

# Extract the dependency names declared by one Cargo.toml: the table key,
# its `package = "..."` rename, and [dependencies.<name>] sub-table
# headers. Comments are stripped first so prose never trips the gate.
def manifest_dependency_names(text)
  names = []
  table = nil
  text.each_line do |raw|
    line = raw.sub(/(?<!\\)#.*\z/, "")
    stripped = line.strip
    next if stripped.empty?

    if stripped.start_with?("[") && stripped.end_with?("]")
      table = stripped.sub(/\A\[+/, "").sub(/\]+\z/, "").strip
      # [dependencies.foo] / [patch.crates-io.foo]
      if dependency_table?(table)
        heads = table.split(".")
        names << heads.last if heads.length > 1 && dependency_table?(heads[0..-2].join("."))
      end
      next
    end
    next unless table && dependency_table?(table)

    if (m = stripped.match(/\A([A-Za-z0-9_.-]+)\s*=\s*(.*)\z/))
      names << m[1]
      rest = m[2]
      if (pkg = rest.match(/\bpackage\s*=\s*"([^"]+)"/))
        names << pkg[1]
      end
    end
  end
  names.uniq
end

# Package names recorded in a Cargo.lock (`name = "<package>"`).
def lock_package_names(text)
  text.scan(/^name\s*=\s*"([^"]+)"/).flatten.uniq
end

# Link directives naming a library, as [line_number, lib_name] pairs
# (whole-text so a multi-line `#[link(\n name = "...")]` is still seen).
def rust_link_directives(text)
  dirs = []
  [
    /#\[link\s*\(\s*name\s*=\s*"([^"]+)"/,
    /rustc-link-lib(?:=[a-z_]+)?=([A-Za-z0-9_+-]+)/,
  ].each do |pattern|
    text.enum_for(:scan, pattern).each do
      dirs << [text[0...Regexp.last_match.begin(0)].count("\n") + 1, Regexp.last_match(1)]
    end
  end
  dirs.sort
end

def skip_dir?(name)
  SKIP_DIRS.include?(name) || name == "target" || name.start_with?("target-")
end

def walk_files(dir, root, manifests, locks, sources)
  Dir.children(dir).sort.each do |name|
    path = File.join(dir, name)
    if File.directory?(path)
      next if skip_dir?(name)

      walk_files(path, root, manifests, locks, sources)
    else
      rel = path.sub(/\A#{Regexp.escape(root)}\/?/, "")
      next if rel.split(File::SEPARATOR).any? { |seg| skip_dir?(seg) }

      case name
      when "Cargo.toml" then manifests << path
      when "Cargo.lock" then locks << path
      when /\.rs\z/ then sources << path
      end
    end
  end
end

# Scan a tree; returns a list of human-readable findings (empty = pass).
def scan_tree(root)
  findings = []
  manifests = []
  locks = []
  sources = []
  walk_files(root, root, manifests, locks, sources)

  manifests.each do |path|
    rel = path.sub(/\A#{Regexp.escape(root)}\/?/, "")
    manifest_dependency_names(File.read(path)).each do |name|
      findings << "#{rel}: non-RNP OpenPGP dependency `#{name}` — RNP is the sole OpenPGP implementation (spec 09 §12; allow list: #{ALLOW.join(', ')})" if deny?(name)
    end
  end

  locks.each do |path|
    rel = path.sub(/\A#{Regexp.escape(root)}\/?/, "")
    lock_package_names(File.read(path)).each do |name|
      findings << "#{rel}: non-RNP OpenPGP package `#{name}` in the lockfile — RNP is the sole OpenPGP implementation (spec 09 §12)" if deny?(name)
    end
  end

  sources.each do |path|
    rel = path.sub(/\A#{Regexp.escape(root)}\/?/, "")
    rust_link_directives(File.read(path)).each do |line_no, lib|
      next unless DENY_LIBS.include?(lib.downcase)

      findings << "#{rel}:#{line_no}: non-RNP OpenPGP link directive `-l #{lib}` — RNP is the sole OpenPGP implementation (spec 09 §12)"
    end
  end

  signer = File.join(root, "crates", "tebako-signer", "Cargo.toml")
  if File.file?(signer)
    unless manifest_dependency_names(File.read(signer)).include?("rnp-rs")
      findings << "crates/tebako-signer/Cargo.toml: the crypto owner no longer depends on `rnp-rs` — RNP is the sole OpenPGP implementation (spec 09 §12)"
    end
  end

  findings.uniq
end

# ---- self-test ----------------------------------------------------------
def self_test
  failures = []
  Dir.mktmpdir("openpgp-sole-rnp") do |dir|
    plant = lambda do |rel, body|
      path = File.join(dir, rel)
      FileUtils.mkdir_p(File.dirname(path))
      File.write(path, body)
    end

    # The allow-listed stack and crypto primitives pass.
    plant.call("crates/tebako-signer/Cargo.toml", <<~TOML)
      [package]
      name = "tebako-signer"
      [dependencies]
      rnp = { package = "rnp-rs", version = "0.1.22", features = ["vendored", "pqc"] }
      sha2 = "0.10"
      [build-dependencies]
      rnp-src = { version = ">=0.3.12" }
      [patch.crates-io]
      botan-src = { git = "https://example.invalid/botan-rs", rev = "0000000000000000000000000000000000000000" }
    TOML
    plant.call("crates/tebako-verify/Cargo.toml", <<~TOML)
      [package]
      name = "tebako-verify"
      [dependencies]
      ring = "0.17"
      fips204 = "0.5"
      ed448-goldilocks = "0.9"
      [target.'cfg(not(windows))'.dev-dependencies]
      rnp = { package = "rnp-rs", version = "0.1.22", features = ["vendored", "pqc"] }
    TOML
    plant.call("Cargo.lock", <<~LOCK)
      [[package]]
      name = "rnp-rs"
      version = "0.1.22"
      [[package]]
      name = "rnp-src"
      version = "0.3.13"
      [[package]]
      name = "botan-src"
      version = "0.31401.0"
    LOCK
    plant.call("crates/tebako-signer/build.rs", <<~RS)
      fn main() { println!("cargo:rustc-link-lib=static=squashfs"); }
    RS
    good = scan_tree(dir)
    failures << "self-test: an allow-listed RNP tree was rejected: #{good.join('; ')}" unless good.empty?

    cases = {
      "crates/planted-crate/Cargo.toml" => <<~TOML,
        [package]
        name = "planted-crate"
        [dependencies]
        sequoia-openpgp = "2"
      TOML
      "crates/planted-rpgp/Cargo.toml" => <<~TOML,
        [package]
        name = "planted-rpgp"
        [dependencies]
        rpgp = "0.15"
      TOML
      "crates/planted-pgp/Cargo.toml" => <<~TOML,
        [package]
        name = "planted-pgp"
        [dependencies]
        pgp = "0.15"
      TOML
      "crates/planted-renamed/Cargo.toml" => <<~TOML,
        [package]
        name = "planted-renamed"
        [dependencies]
        crypto = { package = "gpgme", version = "0.11" }
      TOML
      "crates/planted-dev/Cargo.toml" => <<~TOML,
        [package]
        name = "planted-dev"
        [dev-dependencies]
        openpgp-card = "0.4"
      TOML
      "crates/planted-target/Cargo.toml" => <<~TOML,
        [package]
        name = "planted-target"
        [target.'cfg(unix)'.dependencies]
        nettle = "7"
      TOML
      "planted-lock/Cargo.lock" => <<~LOCK,
        [[package]]
        name = "sequoia-openpgp"
        version = "2.0.0"
      LOCK
      "crates/planted-ffi/src/lib.rs" => <<~RS,
        #[link(name = "gpgme")]
        extern "C" {}
      RS
      "crates/planted-ffi-build/build.rs" => <<~RS,
        fn main() { println!("cargo:rustc-link-lib=dylib=nettle"); }
      RS
    }

    cases.each do |rel, body|
      Dir.mktmpdir("openpgp-sole-rnp-case") do |one|
        target = File.join(one, rel)
        FileUtils.mkdir_p(File.dirname(target))
        File.write(target, body)
        # the positive invariant lives in the real tree, not the fixture
        got = scan_tree(one)
        if got.empty?
          failures << "self-test: planted non-RNP OpenPGP input was ACCEPTED: #{rel}"
        elsif got.none? { |f| f.include?(rel) }
          failures << "self-test: planted #{rel} rejected, but without naming it: #{got.join('; ')}"
        end
      end
    end

    # the crypto owner must keep depending on rnp-rs
    Dir.mktmpdir("openpgp-sole-rnp-signer") do |one|
      target = File.join(one, "crates", "tebako-signer", "Cargo.toml")
      FileUtils.mkdir_p(File.dirname(target))
      File.write(target, "[package]\nname = \"tebako-signer\"\n[dependencies]\nsha2 = \"0.10\"\n")
      got = scan_tree(one)
      failures << "self-test: a tebako-signer that dropped rnp-rs was accepted" if got.empty?
    end
  end

  if failures.empty?
    puts "check-openpgp-sole-rnp.rb: self-test passed (allow-listed RNP tree accepted; planted sequoia-openpgp, rpgp, pgp, renamed gpgme, dev openpgp-card, target nettle, lock sequoia-openpgp, FFI link gpgme/nettle and a signer without rnp-rs all rejected)"
    return 0
  end
  failures.each { |f| warn "FAIL #{f}" }
  warn "check-openpgp-sole-rnp.rb: self-test FAILED"
  1
end

root = ROOT
self_test_mode = ARGV.delete("--self-test")
if (i = ARGV.index("--root"))
  root = File.expand_path(ARGV[i + 1].to_s)
  ARGV.slice!(i, 2)
end
abort "usage: check-openpgp-sole-rnp.rb [--root <dir>] [--self-test]" unless ARGV.empty?

exit(self_test) if self_test_mode

findings = scan_tree(root)
if findings.empty?
  puts "check-openpgp-sole-rnp.rb: OK — RNP is the sole OpenPGP implementation (#{ALLOW.join(', ')})"
  exit 0
end
findings.each { |f| warn "FAIL #{f}" }
warn "check-openpgp-sole-rnp.rb: #{findings.length} finding(s) — RNP is the sole OpenPGP implementation (spec 09 §12)"
exit 1
