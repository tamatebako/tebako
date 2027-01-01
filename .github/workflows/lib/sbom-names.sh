#!/bin/bash
# sbom-names.sh — the release's per-asset SBOM naming grammar (spec 13
# §5a): one owner for the asset → SBOM asset spellings, sourced by
# lib/finalize.sh and lib/stack-sbom.sh; never executed directly.
#
# Caller env: VERSION (the tag minus v).

# The released asset's file name for a (tool, platform) pair: windows
# names carry .exe, the preload shim its library extension (.dylib on
# macOS, .so on linux), the link-unit tarballs are named by their own
# token (the windows-arm64 leg ships aarch64-windows-gnu).
asset_name() {  # <tool> <platform> → the released asset's file name
  local tool="$1" platform="$2" ext=""
  case "$platform" in windows-*) ext=".exe" ;; esac
  if [ "$tool" = libtfs_preload ]; then
    case "$platform" in
      macos-*) ext=".dylib" ;;
      linux-*) ext=".so" ;;
    esac
  fi
  if [ "$tool" = link-unit ]; then
    ext=".tar.gz"
  fi
  echo "${tool}-${VERSION}-${platform}${ext}"
}

# The SBOM asset's file name for a (tool, platform-token) pair: the
# staged asset's name minus its .exe/.dylib/.so/.tar.gz suffix, plus
# .cdx.json (spec 13 §5a's spelling). The link unit's name token is NOT
# always the leg's platform id (the windows-arm64 leg ships its tarball
# as aarch64-windows-gnu) — the caller passes the token it read back
# off the fragment's file name.
sbom_asset_name() {  # <tool> <platform-token> → the SBOM asset's file name
  local name
  name=$(asset_name "$1" "$2")
  name="${name%.exe}"
  name="${name%.dylib}"
  name="${name%.so}"
  name="${name%.tar.gz}"
  echo "${name}.cdx.json"
}

# The SBOM asset's file name for a `<stem>.cdx.sha256` fragment stem
# (`<tool>-<platform-token>`). The classification tries the longest tool
# ids first ("tebako" is a proper prefix of four sibling ids — a prefix
# glob would misfile their rows). Returns 1 on an unclassifiable stem so
# the caller fails NAMED (a silently dropped row would leave an asset
# uncovered).
sbom_asset_of_stem() {  # <stem> → the SBOM asset's file name, or exit 1
  local stem="$1" tool="" token=""
  local candidate
  for candidate in tebako-runtime-launcher tebako-bootstrap tebako-verify tebako-pkg tebako-shim libtfs_preload link-unit tfs tebako; do
    case "$stem" in
      "$candidate"-*)
        tool="$candidate"
        token="${stem#"$candidate"-}"
        break
        ;;
    esac
  done
  [ -n "$tool" ] || return 1
  sbom_asset_name "$tool" "$token"
}
