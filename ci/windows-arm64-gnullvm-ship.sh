#!/usr/bin/env bash
# ci/windows-arm64-gnullvm-ship.sh — the windows-arm64 release leg
# (roadmap 02 Gap 1 phase 2), end to end: the release-profile build of
# tfs.exe + tebako-pkg.exe + the tebako-driver/tfs staticlibs for
# aarch64-pc-windows-gnullvm on the native windows-11-arm runner under
# msys2 clangarm64, manual staging with the sha/size fragments finalize
# turns into per-asset .sha256 sidecars, then the ship gate on the
# STAGED bytes.
#
# Scope, by decision (phase 2):
#   * tfs + tebako-pkg of the six tools — the runtime factories consume
#     tfs + the link unit, and tebako-pkg makes windows-arm64 a
#     first-class AUTHORING platform (trailer surgery, sign/verify,
#     release-index). The other four tools are phase 3.
#   * tebako-runtime-launcher pulled AHEAD of the rest of phase 3: the
#     wrapper-exe runtime factories (node, bun — and the python/ruby
#     spikes' own arm64 legs) gate their windows-arm64 pairs on this
#     one artifact; it links the driver staticlib this leg already
#     builds and ships, so it rides the same invocation + stage loop +
#     ship gate.
#   * limnifs-only — the dwarfs arm64 closure is dwarfs-t #100's
#     milestone; the link unit carries NO mingw closure at all (the
#     stage_link_unit --limnifs-only branch). A dwarfs read/write on
#     arm64 answers the compiled-out backend's named error.
#   * unsigned Authenticode — unsigned stays first-class (spec 00
#     invariant 7); Azure-signing the arm64 PEs lands with phase 3.
#
# Everything the leg needs is HERE, not inline in the workflow YAML (the
# ci/windows-gnu-release.sh argument): run-blocks get string-edited and
# break silently; a script is reviewed and shellcheck-able. The workflow
# only exports VERSION and calls this file.
set -euo pipefail

# The windows-11-arm image is single-disk: the workspace is C:\a, there
# is no D: drive (the x64 leg's /d/a/... idiom died at this script's
# first mkdir — run 35500262780). Anchor on RUNNER_TEMP, unix-form for
# the bash-native uses below (cygpath is Git-bash's own /usr/bin,
# present before the closed-PATH export).
RT_UNIX=$(cygpath -u "$RUNNER_TEMP")
CLANGARM64="$RT_UNIX/msys64/clangarm64"
TARGET=aarch64-pc-windows-gnullvm
PLATFORM=windows-ucrt-arm64
[ -n "${VERSION:-}" ] || { echo "VERSION is required (the release tag minus v)"; exit 64; }

# HOST build-deps compile AND LINK for aarch64-pc-windows-msvc (the
# rustup host triple): rustc drives link.exe for them, and Git-bash's
# coreutils `link` must never win (run 35501759953: getrandom's build
# script died "linking with link.exe" — /usr/bin/link took it). The
# job's msvc-dev-cmd step (arch: arm64) armed the HostARM64/ARM64
# tools; pull that bin dir into the closed PATH AHEAD of Git's
# /usr/bin. INCLUDE/LIB ride the environment, untouched by the PATH
# replacement. (The phase-1 idiom, ci/windows-arm64-msvc-build.sh.)
[ -n "${VCToolsInstallDir:-}" ] || { echo "::error::windows-arm64-ship: VCToolsInstallDir unset — the msvc-dev-cmd step (arch: arm64) must run before this script"; exit 1; }
VSTOOLS="${VCToolsInstallDir%/}"
VSTOOLS="${VSTOOLS%\\}"
VSBIN="$(cygpath -u "$VSTOOLS")/bin/HostARM64/ARM64"
[ -d "$VSBIN" ] || { echo "::error::windows-arm64-ship: VS ARM64 native tools not found at $VSBIN (VCToolsInstallDir=$VCToolsInstallDir) — toolchain layout changed"; exit 1; }

# The proven closed PATH (ci/windows-gnu-release.sh): the VS tools
# first (link.exe), then clangarm64's clang/lld; Git's /usr/bin for
# coreutils (safe — the ABI clash is specifically setup-msys2's
# /usr/bin, which stays OFF); git.exe from Git's /cmd; cargo; System32.
# No choco mingw, no stray runner toolchains (first-DLL-wins resolution
# is STATUS_ENTRYPOINT_NOT_FOUND at process start).
export PATH="$VSBIN:$CLANGARM64/bin:/c/Program Files/Git/usr/bin:/c/Program Files/Git/cmd:/c/Users/runneradmin/.cargo/bin:/c/Windows/System32"

# The MSVC env must genuinely target ARM64 (the host machine): a
# misconfigured arch compiles the build-deps into the wrong machine and
# dies cryptically when the first build script runs. Named failure
# here, never a wrong-arch object.
CL_BANNER="$(cl 2>&1 | head -1 || true)"
echo "$CL_BANNER"
case "$CL_BANNER" in
  *"for ARM64"*) ;;
  *) echo "::error::windows-arm64-ship: cl does not target ARM64 (\"$CL_BANNER\") — the msvc-dev-cmd arch must be arm64"; exit 1 ;;
esac

# Plain-name shims for the tools upstream hardcodes (botan-src spawns
# bare `make`), the gates call (objdump, strip), or cmake's bin-utils
# probe needs for the vendored static-lib archives (ar, ranlib).
# clangarm64 is pure LLVM: no binutils, so objdump/strip/ar/ranlib come
# from llvm-objdump/llvm-strip/llvm-ar/llvm-ranlib when the unprefixed
# names are absent. Always resolved FROM the
# clangarm64 bin dir (never PATH roulette), always COPIES — Git-bash
# "symlinks" are text files to CreateProcess. Fails loudly here if the
# toolchain layout moves, instead of upstream's cryptic "program not
# found".
#
# gcc/g++ are deliberately NOT shimmed: clang resolves its sysroot and
# library search paths relative to the executable's own directory, so a
# copy at $TOOLSHIM/gcc.exe compiles but cannot link (-lkernel32 out of
# scope — cmake's try-compile died exactly so, run 35508412309 job
# 106072083361). librnp's cmake learns the compilers from the CC/CXX
# exports below instead (rnp-src >= 0.3.7, rnpgp/rnp-rs#120).
TOOLSHIM="$RT_UNIX/tebako-toolshim-arm64"
mkdir -p "$TOOLSHIM"
shim() {
  plain=$1; shift
  for cand in "$@"; do
    if [ -x "$CLANGARM64/bin/$cand" ]; then
      cp "$CLANGARM64/bin/$cand" "$TOOLSHIM/$plain.exe"
      return 0
    fi
  done
  echo "no $plain under $CLANGARM64/bin (tried: $*) — toolchain layout changed" >&2
  exit 1
}
shim make mingw32-make.exe
shim objdump objdump.exe aarch64-w64-mingw32-objdump.exe llvm-objdump.exe
shim strip strip.exe aarch64-w64-mingw32-strip.exe llvm-strip.exe
shim ar ar.exe aarch64-w64-mingw32-ar.exe llvm-ar.exe
shim ranlib ranlib.exe aarch64-w64-mingw32-ranlib.exe llvm-ranlib.exe
export PATH="$TOOLSHIM:$PATH"

# One linker, target-scoped — NOT a global RUSTFLAGS/LINKER: this leg's
# rust host triple is aarch64-pc-windows-msvc (the runner image's rust),
# and stage_link_unit's `cargo run -p tebako-arscope` is a HOST build; a
# global -static-libstdc++ would reach link.exe and choke. rustc
# auto-finds the MSVC link.exe for the host build.
#
# The linker is the release-link WRAPPER (ci/windows-gnu-link-wrap.c,
# compiled by clangarm64's clang): rnp-sys emits an explicit
# `dylib=stdc++` for every windows && !msvc target — rustc places that
# -lstdc++ BEFORE the trailing -C link-args, so no driver flag can
# govern it (the 0.1.1 lesson, the x64 leg's comment), and clangarm64
# carries no libstdc++ AT ALL (pure LLVM). The wrapper rewrites the
# reference to -l:libc++.a — clangarm64's one C++ runtime, statically;
# the import gate (ship-gate.sh below) proves no libc++.dll on the
# staged exe. TEBAKO_LINK_WRAP_EXEC names the prefixed clang (the triple
# prefix of argv[0] drives clang's --target).
WRAP="$RUNNER_TEMP/tebako-link-wrap-arm64.exe"
clang -O2 -o "$WRAP" ci/windows-gnu-link-wrap.c
WRAP_WIN=$(cygpath -w "$WRAP")
export CARGO_TARGET_AARCH64_PC_WINDOWS_GNULLVM_LINKER="$WRAP_WIN"
export TEBAKO_LINK_WRAP_EXEC=aarch64-w64-mingw32-clang
export TEBAKO_LINK_WRAP_STDCXX_A=libc++.a
# Driver-level belt for clang's OWN expansions (compiler-rt builtins,
# the -stdlib expansion on any future -lc++ path); the early-position
# build-script emissions are the wrapper's job above — including
# gnullvm's -lunwind (rustc emits it before any trailing -C flag; the
# link-wrap rewrites it to the static archive — tebako#830).
export CARGO_TARGET_AARCH64_PC_WINDOWS_GNULLVM_RUSTFLAGS="-C link-arg=-static-libstdc++ -C link-arg=-static-libgcc"

# botan-src's configure.py defaults to MSVC on os=windows and there is no
# cl on the closed PATH — steer it to clangarm64's clang (the ucrt64
# leg's gcc probe: "Default compiler is msvc but could not find 'cl'").
# BOTAN_CONFIGURE_CC is botan's compiler-FAMILY name; the actual binary is
# --cc-bin, which rnp-src defaults to g++ on windows (rnp-src
# src/config.rs:80) — clangarm64 has no g++, and make died
# CreateProcess(NULL, g++ ...) e=2 (run 35502239547). rnp-src honors the
# caller override (config.rs:87-89): use the prefixed clang++ driver.
export BOTAN_CONFIGURE_CC=clang
export BOTAN_CONFIGURE_CC_BIN=aarch64-w64-mingw32-clang++

# botan 3.13's os_utils.cpp:686 gates its windows thread-naming call on
#   defined(BOTAN_TARGET_OS_HAS_WIN32) && defined(_LIBCPP_HAS_THREAD_API_PTHREAD)
# — but libc++ >= 19 defines _LIBCPP_HAS_THREAD_API_PTHREAD as 0/1
# (#cmakedefine01, llvm libcxx __config_site.in:20), so defined() is true
# EITHER WAY. MSYS2's libc++ is built LIBCXX_HAS_WIN32_THREAD_API=ON
# (mingw-w64-libc++ PKGBUILD:97 — std::thread native_handle is void*),
# the pthread branch goes live, and the call dies: "cannot convert
# 'native_handle_type' (aka 'void *') to 'pthread_t'" (run 35503816333
# job 106060195357; ucrt64's libstdc++ never defines the macro, which is
# why only arm64 hits it). Upstream master still carries the bug.
# Patch the extracted source through botan-src's BOTAN_SRC_DIR escape
# hatch (botan-src src/lib.rs:186 — no sha256 gate on custom dirs): the
# value test kills the branch and set_thread_name falls through to the
# final no-op — exactly the ucrt64 leg's shipping behavior (thread naming
# is cosmetic). Extracts the crate's OWN vendored tarball, so the source
# stays version-locked to the cargo resolution; the grep gate drops the
# patch automatically the day a fixed botan-src ships.
cargo fetch --quiet
# cygpath -u — the glob and tar below are bash-native; handing them the
# Windows form (plain cygpath, $RUNNER_TEMP) puts backslashes into a
# glob pattern and a colon into tar's -C operand (run 35505421733:
# tar: C\:\a\\_temp/botan-src-patched: Cannot open).
CARGO_HOME_UNIX=$(cygpath -u "${CARGO_HOME:-$USERPROFILE/.cargo}")
# registry/src/<index>/botan-src-<ver>/vendor/Botan-<ver>.tar.xz — the
# glob keeps the LAST (newest) match if a warm cache carries several.
# Under the [patch.crates-io] pin (the nmake target-ABI fix,
# randombit/botan-rs#220) the source is a GIT checkout instead:
# git/checkouts/botan-rs-<sha>/<rev>/botan-src/vendor/Botan-*.tar.xz.
# Search both roots — the vendored tarball is byte-identical either way.
BOTAN_TARBALL=
for f in "$CARGO_HOME_UNIX"/registry/src/*/botan-src-*/vendor/Botan-*.tar.xz \
         "$CARGO_HOME_UNIX"/git/checkouts/botan-rs-*/*/botan-src/vendor/Botan-*.tar.xz; do
  [ -f "$f" ] && BOTAN_TARBALL=$f
done
[ -n "$BOTAN_TARBALL" ] && [ -f "$BOTAN_TARBALL" ] || { echo "vendored botan tarball not found under $CARGO_HOME_UNIX"; exit 1; }
BOTAN_PATCHED="$RT_UNIX/botan-src-patched"
rm -rf "$BOTAN_PATCHED" && mkdir -p "$BOTAN_PATCHED"
tar --force-local -xJf "$BOTAN_TARBALL" -C "$BOTAN_PATCHED"
BOTAN_ROOT=$(find "$BOTAN_PATCHED" -mindepth 1 -maxdepth 1 -type d | head -1)
OS_UTILS="$BOTAN_ROOT/src/lib/utils/os_utils/os_utils.cpp"
if grep -q 'defined(_LIBCPP_HAS_THREAD_API_PTHREAD)' "$OS_UTILS"; then
  sed -i 's/defined(_LIBCPP_HAS_THREAD_API_PTHREAD)/_LIBCPP_HAS_THREAD_API_PTHREAD/' "$OS_UTILS"
  ! grep -q 'defined(_LIBCPP_HAS_THREAD_API_PTHREAD)' "$OS_UTILS" || { echo "botan patch failed to apply"; exit 1; }
  BOTAN_SRC_DIR=$(cygpath -m "$BOTAN_ROOT")
  export BOTAN_SRC_DIR
  echo "patched botan (libc++ thread-api value test): $BOTAN_SRC_DIR"
else
  echo "NOTE: botan source lacks the defined() bug — building the vendored source unpatched"
fi

# bindgen (rnp-sys's rnp bindings) drives libclang: with no mingw header
# dirs on its search path, rnp.h dies on <stdbool.h> (tebako-rs CI run
# 30714614829). Point clang at the clangarm64 headers and name the
# target explicitly. The paths must be WINDOWS-FORM (C:/... on this
# runner): libclang is a native Windows binary — the msys form
# (/c/a/...) does not resolve
# for it (openjdk feedstock run 30719756048 proved the msys form a
# no-op). libclang.dll itself is found via the closed PATH
# (clangarm64/bin carries it).
CLANGARM64_INCLUDE=$(cygpath -m "$CLANGARM64/include")
export BINDGEN_EXTRA_CLANG_ARGS="--target=aarch64-w64-mingw32 -isystem $CLANGARM64_INCLUDE"

# cc-crate steering, both triples — cc otherwise grabs the bare clang
# off the closed PATH for every C compile: for the HOST triple
# (aarch64-pc-windows-msvc — ring & co. as build-deps) that emits
# --target=msvc with no MSVC headers on the search path (run
# 35501035272: ring's check.h found no assert.h); for the TARGET triple
# the bare driver spells it gnullvm, whose per-triple sysroot dirs
# clangarm64 does not carry. The job's msvc-dev-cmd step arms
# HostARM64/arm64's cl for host compiles; the prefixed clang driver
# pins the msys2 triple spelling for the target (the same spelling
# TEBAKO_LINK_WRAP_EXEC links with).
#
# The msvc pair is clang-cl, NOT cl: the windows-11-arm image's move to
# Visual Studio 18 broke VS18's cl on aws-lc-sys's armv8 feature probes
# (D9002 on -march=armv8.4-a+sha3 under -WX → the probes silently
# disable, and the link dies LNK1181 on the objects the skipped probes
# never produced — run 47518434110: '…-chacha-armv8.o' cannot open;
# aws-lc-sys normalizes the gnullvm target to its msvc platform spelling
# and reads THIS pair, so CC_PREFER_CLANG_CL_OVER_MSVC never reaches it).
# clang-cl honors the -march flags and finds the same VS headers/libs
# through the armed environment (it is clang's MSVC driver, not the bare
# gcc-mode driver that missed them in run 35501035272).
#
# clang-cl.exe is ABSENT from clangarm64's bin (cc's ToolNotFound, run
# 47524822692) — but clang-cl is the same binary as clang, the MSVC
# driver selected by argv[0]. The alias is a real copy INSIDE the bin:
# clang's sysroot and builtin-resource-dir resolution run relative to the
# executable's own directory, so an alias anywhere else compiles without
# the builtins headers (immintrin.h & co. — aws-lc needs them).
[ -f "$CLANGARM64/bin/clang-cl.exe" ] || cp "$CLANGARM64/bin/clang.exe" "$CLANGARM64/bin/clang-cl.exe"
export CC_aarch64_pc_windows_msvc=clang-cl
export CXX_aarch64_pc_windows_msvc=clang-cl
export CC_aarch64_pc_windows_gnullvm=aarch64-w64-mingw32-clang
export CXX_aarch64_pc_windows_gnullvm=aarch64-w64-mingw32-clang++

# rnp-sys's vendored cmake builds (json-c, zlib, librnp) invoke bare
# cmake with no compiler arguments: cmake's compiler probe honors the
# plain CC/CXX env, and without it the probe finds the VS cl on the
# closed PATH and configures an MSVC toolchain — the try-compile dies on
# the missing Windows SDK rc (run 35506218111), and even a passing cl
# build would produce MSVC-ABI objects the gnullvm link cannot accept.
# librnp is the same pair's charge since rnp-src 0.3.7 (rnpgp/rnp-rs#120)
# — before it, rnp-src passed bare gcc/g++ as -D overrides, unsatisfiable
# on clangarm64 (run 35507076981). The cc-crate exports above are
# target-scoped and never reach cmake; pin the plain pair to the prefixed
# clang. The x64 leg needs no such pin only because its closed PATH
# carries no cl.
export CC=aarch64-w64-mingw32-clang
export CXX=aarch64-w64-mingw32-clang++

# --- 1. release build -------------------------------------------------------
# The feature flags on `-p tfs` are MANDATORY: cargo unifies features
# within one invocation, and a bare `-p tfs` would pull tfs's default
# features (the dwarfs backend → dwarfs-t-sys's CMake/vcpkg build) into
# the graph — the arm64 closure that does not exist. The explicit
# selection matches the crates' windows-aarch64 target cfgs
# (backend-limnifs only), so the unified tfs is limnifs-only. The
# launcher rides the same unified graph: it links tebako-driver, which
# links the limnifs-only tfs — exactly this platform's backend set.
cargo build --release --target "$TARGET" \
  -p tfs --no-default-features --features backend-limnifs \
  -p tebako-driver -p tfs-cli -p tebako-pkg -p tebako-runtime-launcher

# --- 2. stage (strip, fragments) --------------------------------------------
# stage.sh demands all six tools — unusable for this leg. Same steps by
# hand: strip, the frag-<platform> sha/size fragments finalize merges
# into per-asset .sha256 sidecars, the size-table rows.
SUMMARY="${GITHUB_STEP_SUMMARY:-/dev/null}"
[ -d "$(dirname "$SUMMARY")" ] || SUMMARY=/dev/null

# tebako-pkg rides the same graph (tebako-signer/tebako-info/tebako-
# resolve are already arm64-clean for tfs-cli) — windows-arm64 is a
# first-class authoring platform, never x64-under-emulation. The
# launcher is the wrapper-exe runtime factories' pair half (node, bun):
# the exe booted by the spec-17 handoff, gating their windows-arm64
# legs on exactly this artifact. The stage loop's ${tool}.exe spelling
# fits it unchanged (target/$TARGET/release/tebako-runtime-launcher.exe),
# and ship-gate's bare-launch smoke covers a no-args wrapper run the
# same way it does on the seven platforms the launcher already ships.
TOOLS="tfs tebako-pkg tebako-runtime-launcher"
mkdir -p out "fragments/frag-$PLATFORM"
{
  echo "| platform | binary | size (bytes) |"
  echo "|---|---|---|"
} >> "$SUMMARY"
for tool in $TOOLS; do
  src="target/$TARGET/release/${tool}.exe"
  test -x "$src" || { echo "missing build output: $src"; exit 1; }
  dest="out/${tool}-${VERSION}-${PLATFORM}.exe"
  cp "$src" "$dest"
  strip "$dest" 2>/dev/null || true
  size=$(stat -c %s "$dest")
  sha256=$(sha256sum "$dest" | cut -d' ' -f1)
  echo "$sha256" > "fragments/frag-$PLATFORM/${tool}-${PLATFORM}.sha256"
  echo "$size" > "fragments/frag-$PLATFORM/${tool}-${PLATFORM}.size"
  echo "| $PLATFORM | $tool | $size |" >> "$SUMMARY"
done

# --- 3. the link unit (the factories' staticlib input) ----------------------
# --limnifs-only: the arm64 graph carries no native closure by target
# cfg — closure/ stays empty BY DESIGN (the dwarfs/sqfs/rnp harvest and
# the boost required-set check skip).
mkdir -p out/link-unit-aarch64-windows-gnu
ruby tools/stage_link_unit out/link-unit-aarch64-windows-gnu \
  --target "$TARGET" --skip-build --limnifs-only
# The build-time crate capture rides IN the tarball (spec 15 §8a,
# tebako#1121) — emitted before the tar so the shipped bytes carry the
# inventory of the crates they vendored.
TARGET="$TARGET" EXE_SUFFIX=.exe \
  bash .github/workflows/lib/link-unit-capture.sh out/link-unit-aarch64-windows-gnu
tar -czf "out/link-unit-${VERSION}-aarch64-windows-gnu.tar.gz" -C out link-unit-aarch64-windows-gnu
# The tarball's sha256 fragment — finalize emits its per-asset .sha256
# sidecar from it (tebako#1323).
mkdir -p "fragments/frag-$PLATFORM"
sha256sum "out/link-unit-${VERSION}-aarch64-windows-gnu.tar.gz" | cut -d' ' -f1 \
  > "fragments/frag-$PLATFORM/link-unit-aarch64-windows-gnu.sha256"

# --- 4. ship gate -----------------------------------------------------------
# The same gate every leg runs (ship-gate.sh): the bare-launch smoke with
# PATH scrubbed to System32+Windows — what a user machine actually looks
# like — then the PE import audit (inbox DLLs only; libc++.dll would be
# the arm64 failure class). This runner IS the target arch: the smoke is
# a real launch, no cross-compile proxy.
bash .github/workflows/lib/ship-gate.sh "$PLATFORM" out/*.exe

# --- 5. the SBOMs (spec 13 §5a, tebako#1120) --------------------------------
# One CycloneDX document per staged part, from this leg's real Cargo
# resolution — after the gate, so the digests the documents claim are the
# final staged bytes (the arm64 leg ships unsigned: sign-then-hash is
# trivially satisfied). The link unit's name token is NOT this leg's
# platform id — its tarball spells aarch64-windows-gnu (section 3) — so
# LINK_UNIT_PLATFORM carries the divergence and the frag stem keeps it
# for finalize's merge.
TARGET="$TARGET" PLATFORM="$PLATFORM" \
  TOOLS="$TOOLS" LINK_UNIT=1 LINK_UNIT_PLATFORM=aarch64-windows-gnu \
  EXE_SUFFIX=.exe \
  bash .github/workflows/lib/sbom-stage.sh

echo "staged for $PLATFORM:"
ls -la out/
