#!/usr/bin/env bash
# ci/windows-gnu-cli.sh — the full-stack product crates on windows-gnu
# (ucrt64), end to end: tebako-cli, tfs-cli and tebako-pkg — the full
# dependency-stack build (the TEST build links tfs's legacy backends —
# dwarfs-t via dwarfs-t-sys's CMake/vcpkg build against the
# x64-mingw-static baseline — plus tebako-signer's vendored rnp/Botan; the
# default product build is LimniFS-first, tamatebako/tebako#1451),
# DLL-import forensics, then the serialized test run;
# plus tebako-driver's tests — the windows legs' only driver coverage
# (the spec 17 §7 materialize tier's windows-gated boot proof runs here).
#
# Everything the leg needs is HERE, not inline in the workflow YAML —
# run-blocks get string-edited and break silently; a script is reviewed
# and shellcheck-able. The workflow only exports the environment
# (DWARFS_RS_VCPKG_ROOT / VCPKG_ROOT for the vendored dwarfs build) and
# calls this file.
set -euo pipefail

# The proven closed PATH (ci/windows-gnu-bootstrap.sh): ucrt64 gcc +
# cmake + ninja first; Git's /usr/bin for coreutils (safe — the ABI clash
# is specifically setup-msys2's /usr/bin, which stays OFF); git.exe from
# Git's /cmd; cargo; System32. No choco mingw, no stray runner toolchains
# (first-DLL-wins resolution is STATUS_ENTRYPOINT_NOT_FOUND at process
# start).
export PATH="/d/a/_temp/msys64/ucrt64/bin:/c/Program Files/Git/usr/bin:/c/Program Files/Git/cmd:/c/Users/runneradmin/.cargo/bin:/c/Windows/System32"

# tebako-signer's vendored rnp builds Botan via botan-src, which spawns
# plain `make` (hardcoded upstream); MSYS2's ucrt64 ships only
# mingw32-make.exe. Give it a `make` on the closed PATH — a COPY (Git
# bash "symlinks" are text files to CreateProcess). Fails loudly here if
# the toolchain ever drops mingw32-make, instead of upstream's cryptic
# "program not found".
TOOLSHIM=/d/a/_temp/tebako-toolshim
mkdir -p "$TOOLSHIM"
cp "/d/a/_temp/msys64/ucrt64/bin/mingw32-make.exe" "$TOOLSHIM/make.exe"
# The nmake shim (randombit/botan-rs#218): botan-src 0.31300.1+ selects
# nmake on every Windows build by cfg(target_os = "windows"), but nmake
# only exists inside a Visual Studio developer environment — and under
# MSYS2/UCRT64 Botan's configure.py emits a GNU Makefile nmake could not
# parse anyway. When the rnp-src pin moves to =0.31401.0 (rnp-rs#128) the
# vendored build calls nmake; this shim translates its args to GNU make's
# args. Harmless no-op while botan-src is 0.31300.0's plain make.
gcc -O2 -o "$TOOLSHIM/nmake.exe" ci/nmake-shim.c
export PATH="$TOOLSHIM:$PATH"

# One linker, resolved from the closed PATH above (ucrt64's gcc) — behind
# the release-link wrapper (ci/windows-gnu-link-wrap.c): the MinGW C/C++
# runtime chain links STATICALLY into every shipped exe. A libstdc++-6.dll /
# libwinpthread-1.dll import is exit 127 before main on any stock Windows
# (the 0.1.1 windows-ucrt64 failure class; ucrt64/bin sits on THIS runner's
# PATH, never on a user's). The trailing RUSTFLAGS below cannot do it —
# rustc emits a build script's `-lstdc++`/`-lpthread` (rnp-rs's is an
# explicit `dylib=stdc++`) at its own position, BEFORE the `-C link-arg`
# tail — so the wrapper rewrites those references at the driver boundary,
# and the import gate (step 2) proves the result on the real binaries.
WRAP="$RUNNER_TEMP/tebako-link-wrap.exe"
gcc -O2 -o "$WRAP" ci/windows-gnu-link-wrap.c
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="$(cygpath -w "$WRAP")"

# Static-link the mingw C/C++ runtimes; the trailing -lmsvcrt restores
# the msvcrt-after-mingwex order invariant (rustc's -nodefaultlibs tail
# violates it; the factory probe proved libmingwex's compat _assert.o
# then dies on __imp___msvcrt_assert).
export RUSTFLAGS="-C link-arg=-static-libgcc -C link-arg=-static-libstdc++ -C link-arg=-lmsvcrt"

# tebako-signer's vendored rnp builds Botan via botan-src: configure.py
# defaults to MSVC on os=windows and there is no cl on the closed PATH —
# steer it to the ucrt64 gcc (probe-proven: with the default the
# configure dies on "Default compiler is msvc but could not find 'cl'").
export BOTAN_CONFIGURE_CC=gcc

# bindgen (rnp-rs's rnp bindings) drives the runner image's libclang in
# MSVC mode: with no mingw header dirs on its search path, rnp.h dies on
# <stdbool.h> (tebako-rs CI run 30714614829). Point clang at the ucrt64
# headers — the C library's and gcc's own (stdbool.h lives there) — and
# name the target explicitly. The paths must be WINDOWS-FORM (D:/...):
# libclang is a native Windows binary — the msys form (/d/a/...) does not
# resolve for it (openjdk feedstock run 30719756048 proved the msys form
# a no-op). Fail loudly if the toolchain layout moves.
UCRT64=/d/a/_temp/msys64/ucrt64
GCC_INCLUDE=$(echo "$UCRT64"/lib/gcc/x86_64-w64-mingw32/*/include)
if [ ! -d "$GCC_INCLUDE" ]; then
  echo "ucrt64 gcc include dir not found under $UCRT64/lib/gcc — toolchain layout changed"
  exit 1
fi
export BINDGEN_EXTRA_CLANG_ARGS="--target=x86_64-w64-mingw32 -isystem $(cygpath -m "$UCRT64/include") -isystem $(cygpath -m "$GCC_INCLUDE")"

# E2E presses stay off on this leg: they download a runtime and press
# side-by-side with the reference gem (a host ruby + thor) — the windows
# dogfood e2e rides the windows dogfood legs. Every other test runs.
export TEBAKO_CLI_SKIP_E2E=1

TARGET=x86_64-pc-windows-gnu

# The serialize note: a parallel harness hides which test crashes
# (windows-gnu legs died twice to a hidden segfault before this rule).
SERIAL="--test-threads=1"

# --- 1. build + test-compile ------------------------------------------------
cargo build -p tebako-cli -p tfs-cli -p tebako-pkg --target "$TARGET"
cargo test -p tebako-cli -p tfs-cli -p tebako-pkg --target "$TARGET" --no-run

# --- 2. DLL-import gate -----------------------------------------------------
# The informational forensics dump became a GATE (the 0.1.1 windows-ucrt64
# exes imported libstdc++-6.dll/libwinpthread-1.dll and nobody failed the
# build — they die before main on stock Windows). The gate audits the
# shipped-shape exes against the inbox-DLL allowlist; the link wrapper
# above is the mechanism it verifies. Unprefixed binutils: MSYS2's ucrt64
# package ships objdump.exe/strip.exe WITHOUT the x86_64-w64-mingw32- alias
# (run 30697405256 proved the prefixed names do not resolve); the closed
# PATH makes the one toolchain's tools unambiguous.
# Forensics on gate input (tebako#1188's CI diagnosis): show the build
# output dir before gating, so a missing exe names what's actually there.
echo "import-gate input dir: target/$TARGET/debug"
ls -la "target/$TARGET/debug/" || true
bash ci/windows-gnu-import-gate.sh \
  target/"$TARGET"/debug/tebako.exe \
  target/"$TARGET"/debug/tfs.exe \
  target/"$TARGET"/debug/tebako-pkg.exe

# --- 3. test (serialized) ---------------------------------------------------
cargo test -p tebako-cli -p tfs-cli -p tebako-pkg --target "$TARGET" -- "$SERIAL" --nocapture

# --- 4. tebako-driver (the spec-17 boot surfaces, windows-gated included) ---
# The runtime driver links the same LimniFS-first tfs this leg already
# builds (its tests ride the default set); its tests are the windows legs'
# coverage of the driver
# contract — the spec 17 §7 materialize tier's boot proof
# (tests/materialize_tier.rs) is windows-gated and runs ONLY here.
if ! cargo test -p tebako-driver --target "$TARGET" -- "$SERIAL" --nocapture; then
  # A driver test dying hard (an abort/access-violation kills the test
  # binary mid-line, and the step's log ends without a failure line)
  # localizes per test: re-run each test in its own process so the last
  # name printed IS the one that died. Green runs never pay for this.
  echo "tebako-driver tests failed — re-running per-test to localize" >&2
  cargo test -p tebako-driver --target "$TARGET" -- --list --format terse 2>/dev/null \
    | sed -n 's/: test$//p' | while read -r t; do
        echo "=== $t"
        cargo test -p tebako-driver --target "$TARGET" -- "$t" --exact "$SERIAL" --nocapture \
          || echo "=== FAILED: $t"
      done
  exit 1
fi
