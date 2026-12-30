#!/usr/bin/env bash
# common.sh — shared helpers for the agent-integrations recipes
# (tebako#1391). Source it; never execute it.
#
# Everything the recipes use is hermetic: a temp TEBAKO_HOME, a local
# file:// registry, a press-local signing key, and a local fixture runtime
# pair (spec-29 launcher + preload shim + tar env image carrying the
# workspace-built `agent-check` fixture tool as its interpreter). No
# network, no registry download, no published runtime.
#
# Binaries are located under ${CARGO_TARGET_DIR:-<repo>/target}/debug, or
# whatever a caller pins via TEBAKO_BIN / TEBAKO_SHIM_BIN / LAUNCHER /
# SHIM / TFS_BIN / AGENT_CHECK_BIN.

ai_root() {
  (cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)
}

ai_bin_dir() {
  printf '%s/debug' "${CARGO_TARGET_DIR:-$(ai_root)/target}"
}

ai_tebako() { printf '%s' "${TEBAKO_BIN:-$(ai_bin_dir)/tebako}"; }
ai_shim_bin() { printf '%s' "${TEBAKO_SHIM_BIN:-$(ai_bin_dir)/tebako-shim}"; }
ai_launcher() { printf '%s' "${LAUNCHER:-$(ai_bin_dir)/tebako-runtime-launcher}"; }
ai_tfs() { printf '%s' "${TFS_BIN:-$(ai_bin_dir)/tfs}"; }
ai_fixture_tool() { printf '%s' "${AGENT_CHECK_BIN:-$(ai_bin_dir)/agent-check}"; }

ai_preload_ext() {
  case "$(uname -s)" in
    Darwin) printf dylib ;;
    Linux) printf so ;;
    *) printf 'unsupported-platform' ;;
  esac
}

ai_preload() {
  printf '%s' "${SHIM:-$(ai_bin_dir)/libtfs_preload.$(ai_preload_ext)}"
}

# The runtime-package platform string (spec 03 §3, tpkg::Platform):
# macos-arm64 | macos-x86_64 | linux-gnu-x86_64 | linux-gnu-arm64 | ...
ai_platform() {
  case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) printf macos-arm64 ;;
    Darwin-x86_64) printf macos-x86_64 ;;
    Linux-x86_64) printf linux-gnu-x86_64 ;;
    Linux-aarch64) printf linux-gnu-arm64 ;;
    *) printf 'unsupported-platform' ;;
  esac
}

ai_sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

ai_file_url() {
  printf 'file://%s' "$1"
}

# The tebako CLI prints its version banner on stdout for ordinary verbs;
# the recipes drop it when capturing a value.
ai_no_banner() {
  grep -v '^Tebako executable packager version ' || true
}

ai_die() {
  echo "agent-integrations: $*" >&2
  exit 2
}

# ai_normalize [root]: the deterministic-transcript filter — the minted
# signer keyids (and, when given, the run's temp workspace) are the only
# volatile tokens in a recipe's output.
ai_normalize() {
  if [ -n "${1:-}" ]; then
    sed -e "s|$1|<root>|g" -e 's#signer [0-9a-f]\{16\}#signer <keyid>#g'
  else
    sed -e 's#signer [0-9a-f]\{16\}#signer <keyid>#g'
  fi
}

ai_require_binaries() {
  local missing=0 bin
  for bin in "$(ai_tebako)" "$(ai_shim_bin)" "$(ai_launcher)" "$(ai_preload)" \
             "$(ai_tfs)" "$(ai_fixture_tool)"; do
    if [ ! -e "$bin" ]; then
      echo "agent-integrations: missing $bin" >&2
      missing=1
    fi
  done
  if [ "$missing" = 1 ]; then
    echo "  build them first:" >&2
    echo "    cargo build -p tebako-cli -p tebako-shim -p tebako-runtime-launcher -p libtfs-preload -p tfs-cli -p tebako-agent-fixture-tool" >&2
    exit 2
  fi
  command -v tar >/dev/null 2>&1 || ai_die "tar is required to stage the fixture images"
  command -v python3 >/dev/null 2>&1 || ai_die "python3 is required for the MCP stdio client"
}

# ai_new_root <tag>: a fresh temp workspace for one recipe run.
ai_new_root() {
  local tag="${1:-run}" dir
  dir="$(mktemp -d "${TMPDIR:-/tmp}/tebako-agent-${tag}.XXXXXX")" || ai_die "mktemp failed"
  (cd "$dir" && pwd -P)
}

# ai_cleanup <root>: remove the run workspace unless KEEP=1.
ai_cleanup() {
  local root="$1"
  if [ "${KEEP:-0}" = "1" ] || [ -n "${AI_FIXTURE_ROOT:-}" ]; then
    echo "agent-integrations: kept $root" >&2
  else
    chmod -R u+w "$root" 2>/dev/null || true
    rm -rf "$root" 2>/dev/null || true
  fi
}

# ai_keyid <sign-output-file>: the 16-hex keyid from `tebako sign` stdout.
ai_keyid() {
  ai_no_banner <"$1" | sed -n 's/^signed [0-9][0-9]* artifact(s) with key \([0-9a-f][0-9a-f]*\)$/\1/p' | tail -1
}

# ai_write_manifest <path> <name> <keyid> <entry-script-name> [runtime-requirement-yaml]
ai_write_manifest() {
  local path="$1" name="$2" keyid="$3" entry="$4" req="${5:-}"
  local zero="sha256:$(printf '0%.0s' $(seq 64))"
  local blob
  blob="$(printf 'b%.0s' $(seq 64))"
  {
    printf 'identity:\n'
    printf '  schema_version: 1\n'
    printf '  kind: app\n'
    printf '  name: %s\n' "$name"
    printf '  version: "1.0.0"\n'
    printf '  producer: {tool: tebako-agent-integrations, tool_version: "1"}\n'
    printf '  created: "2026-12-30T00:00:00Z"\n'
    printf '  digest:\n'
    printf '    tree_hash: "%s"\n' "$zero"
    printf '    blob_sha256: "%s"\n' "$blob"
    printf '  signing: {state: signed, keyid: "%s", mechanism: openpgp}\n' "$keyid"
    printf '  encryption: {state: none}\n'
    printf 'provides:\n'
    printf '  entrypoints:\n'
    printf '    - name: %s\n' "$name"
    printf '      path: /app/bin/%s\n' "$entry"
    if [ -n "$req" ]; then
      printf '      runtime_requirement: %s\n' "$req"
    fi
    printf '  platforms: universal\n'
    printf '  capabilities:\n'
    printf '    exec: true\n'
    printf '    read: true\n'
    printf '    host:\n'
    printf '      default: deny\n'
    printf '      argument_files: auto-allowed\n'
    printf '      resources:\n'
    printf '        cpu_seconds: 30\n'
    printf '        processes: 64\n'
    printf '        wall_seconds: 60\n'
  } >"$path"
}

# ai_build_image <stage-dir> <out-image>: the product's own writer —
# `tfs mkimage` (limnifs, the default format) stamps the manifest's
# tree_hash to the image's real merkle root before writing.
ai_build_image() {
  local stage="$1" image="$2"
  mkdir -p "$(dirname "$image")"
  "$(ai_tfs)" mkimage "$stage" --output "$image" >/dev/null || ai_die "tfs mkimage failed for $image"
}

# ai_stage_payload <stage-dir> <name> <keyid> [runtime-requirement-yaml]
# Builds the staged payload tree and its limnifs image.
ai_stage_payload() {
  local stage="$1" name="$2" keyid="$3" req="${4:-}"
  mkdir -p "$stage/__tpkg__" "$stage/app/bin"
  ai_write_manifest "$stage/__tpkg__/manifest.yaml" "$name" "$keyid" "$name" "$req"
  cat >"$stage/app/bin/$name" <<EOF
# $name 1.0.0 — the payload entry token
# The fixture runtime pair's interpreter (agent-check) reads the caller
# argv; the entry token is the in-VFS path the loader hands it.
EOF
  chmod 0644 "$stage/app/bin/$name"
  find "$stage" -exec touch -t 202601010000 {} + 2>/dev/null || true
}

# ai_fixture_build <root>: build the hermetic store, registry and runtime
# pair under <root>. Writes <root>/env.sh exporting the paths the recipes
# use (TEBAKO_HOME, WORK, SECRET, ...). Prints nothing on success.
ai_fixture_build() {
  local root="$1"
  ai_require_binaries

  local home="$root/home"
  local work="$root/work"
  local secret="$root/secret/host-secret.txt"
  local mirror="$root/mirror"
  mkdir -p "$home" "$root/home-untrusted" "$work" "$root/secret" "$mirror" \
    "$root/stage" "$root/stage-untrusted" "$root/env-src/bin" "$root/env-src/lib/tebako" \
    "$root/seeds"
  printf 'HOST-SECRET-1391\n' >"$secret"
  printf 'agent tool call input\n' >"$work/input.txt"

  local tebako plat ext
  tebako="$(ai_tebako)"
  plat="$(ai_platform)"
  ext="$(ai_preload_ext)"
  [ "$plat" != "unsupported-platform" ] || ai_die "unsupported platform $(uname -s)-$(uname -m)"

  # --- the trusted signing key and the untrusted one ---------------------
  printf 'key seed\n' >"$root/seeds/trusted.txt"
  TEBAKO_HOME="$home" "$tebako" sign --no-sums "$root/seeds/trusted.txt" >"$root/seeds/trusted.out" 2>/dev/null \
    || ai_die "cannot mint the trusted press key"
  local keyid
  keyid="$(ai_keyid "$root/seeds/trusted.out")"
  [ -n "$keyid" ] || ai_die "no keyid in the sign output"
  TEBAKO_HOME="$home" "$tebako" keys import "$home/keys/press-local.pub" >/dev/null 2>&1 \
    || ai_die "cannot trust the press key"

  printf 'key seed\n' >"$root/seeds/untrusted.txt"
  TEBAKO_HOME="$root/home-untrusted" "$tebako" sign --no-sums "$root/seeds/untrusted.txt" >"$root/seeds/untrusted.out" 2>/dev/null \
    || ai_die "cannot mint the untrusted press key"
  local untrusted_keyid
  untrusted_keyid="$(ai_keyid "$root/seeds/untrusted.out")"
  [ -n "$untrusted_keyid" ] || ai_die "no keyid in the untrusted sign output"

  # --- the fixture runtime pair (engine ruby, lv 3.4.2, tebako 0.18.0) ---
  local rtdir="$home/runtimes/ruby-3.4.2-0.18.0-$plat"
  local exe="tebako-runtime-0.18.0-3.4.2-$plat"
  mkdir -p "$rtdir"
  cp "$(ai_launcher)" "$rtdir/$exe" || ai_die "cannot stage the launcher"
  chmod 0755 "$rtdir/$exe"
  cp "$(ai_fixture_tool)" "$root/env-src/bin/agent-check" || ai_die "cannot stage the fixture tool"
  chmod 0755 "$root/env-src/bin/agent-check"
  cp "$(ai_preload)" "$root/env-src/lib/tebako/libtfs_preload.$ext" || ai_die "cannot stage the preload shim"
  cat >"$root/env-src/lib/tebako/layout.yaml" <<EOF
schema_version: 1
era: 2
image_layout: 1
mount_root: /__tfs__
interpreter_api_version: "21"
interpreter: /bin/agent-check
visibility: preload
preload_shim: lib/tebako/libtfs_preload.$ext
EOF
  # Fixed timestamps: the env image's bytes are then identical on every
  # recipe run, so the driver's image-keyed exec cache (spec 22 §6) stays
  # warm and the first call does not pay the materialization again.
  find "$root/env-src" -exec touch -t 202601010000 {} + 2>/dev/null || true
  tar --format ustar -cf "$rtdir/$exe.tfs" -C "$root/env-src" bin lib \
    || ai_die "cannot stage the fixture env image"
  printf '%s  %s.tfs\n' "$(ai_sha256 "$rtdir/$exe.tfs")" "$exe" >"$rtdir/$exe.tfs.sha256"

  # --- the signed payloads ----------------------------------------------
  local req='{engine: ruby, constraint: ">= 3.0, < 5.0"}'
  ai_stage_payload "$root/stage" agent-check "$keyid" "$req"
  local image="$mirror/agent-check-1.0.0.tfs"
  ai_build_image "$root/stage" "$image"
  TEBAKO_HOME="$home" "$tebako" sign --no-sums "$image" >/dev/null 2>&1 \
    || ai_die "cannot sign agent-check"

  ai_stage_payload "$root/stage-untrusted" untrusted-tool "$untrusted_keyid" ""
  local untrusted_image="$mirror/untrusted-tool-1.0.0.tfs"
  ai_build_image "$root/stage-untrusted" "$untrusted_image"
  TEBAKO_HOME="$root/home-untrusted" "$tebako" sign --no-sums "$untrusted_image" >/dev/null 2>&1 \
    || ai_die "cannot sign untrusted-tool"

  # --- the local registry (file:// — never the network) ------------------
  cat >"$mirror/tpkg-registry.yaml" <<EOF
schema_version: 1
payloads:
  - name: agent-check
    kind: app
    versions:
      - version: "1.0.0"
        platforms: universal
        release: {ref: $(ai_file_url "$image")}
        signature: {keyid: "$keyid", asc: $(ai_file_url "$image.asc")}
        runtime_requirement: {engine: ruby, constraint: ">= 3.0, < 5.0"}
        entrypoints: [agent-check]
    default: "1.0.0"
  - name: untrusted-tool
    kind: app
    versions:
      - version: "1.0.0"
        platforms: universal
        release: {ref: $(ai_file_url "$untrusted_image")}
        signature: {keyid: "$untrusted_keyid", asc: $(ai_file_url "$untrusted_image.asc")}
        entrypoints: [untrusted-tool]
    default: "1.0.0"
EOF
  TEBAKO_HOME="$home" "$tebako" add-registry "$(ai_file_url "$mirror/tpkg-registry.yaml")" --name local >/dev/null 2>&1 \
    || ai_die "cannot register the local registry"

  # The path manifest the recipes source (never hand-typed values).
  cat >"$root/env.sh" <<EOF
HOME_DIR='$home'
HOME_UNTRUSTED='$root/home-untrusted'
WORK='$work'
SECRET='$secret'
MIRROR='$mirror'
KEYID='$keyid'
UNTRUSTED_KEYID='$untrusted_keyid'
RUNTIME_DIR='$rtdir'
SHIMS='$home/shims'
JOURNAL='$home/journal.log'
EOF
}
