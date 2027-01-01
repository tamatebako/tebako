# AGENTS.md — Working rules for tebako-rs (and all tamatebako repos)

These rules are owner-locked (2026-07-27). They apply to humans and agents alike.

## Pull requests

- **One PR per repository at a time.** Never queue several open PRs per repo.
- **Merge immediately when checks pass.** No sitting PRs — a green check
  means merge now, not later. Work intended for main lands through one
  branch at a time; rebase, verify, merge.
- Fix forward on main when instructed ("merge now, fix after") — the
  follow-up fix is its own immediate item.

## Work decomposition

- **Stack work into big coherent items** — no many little tasks. An item
  covers a subsystem end-to-end (model + CLI + tests + docs), not a file
  or a function. If two tasks touch the same crates, they are one item.

## Agent worktree discipline

- Parallel work happens in `git worktree`s, one per agent
  (`git worktree add <path> -b <branch> origin/main`). **Never share the
  main checkout** — agents checking out branches in it clobber each
  other (this caused real bugs: commits landing on the wrong branch).
- **Never grep/patch against the main checkout assuming it is the
  head** — it may be arbitrarily behind `origin/main`. Investigate in a
  fresh worktree. A stale-tree grep once "proved" a load-bearing
  dependency unused.
- `GIT_EDITOR=true` for every git operation (no interactive editors).
- Before pushing in a shared repo, check `git branch --show-current` and
  `git fetch origin`; push the intended ref (`git push origin <sha>:refs/heads/main`
  when the checkout is elsewhere).

## Hard technical rules (owner-locked)

- **RNP is the sole OpenPGP implementation** (owner-locked 2027-01-01,
  tebako#1452; spec 09 §12). OpenPGP lives in the RNP stack only —
  `rnp-rs` / `rnp-sys` / `rnp-src` (librnp + json-c + zlib + bzip2) with
  `botan-src` (Botan). Never propose or add another OpenPGP library —
  no Sequoia, no rpgp, no `pgp`, no gpgme/gnupg/nettle binding, no
  hand-rolled OpenPGP crypto. The CI gate
  `.github/workflows/lib/check-openpgp-sole-rnp.rb` (fmt job, with a
  planted-crate self-test) refuses any non-RNP OpenPGP crate in any
  `Cargo.toml`/`Cargo.lock` and any non-RNP OpenPGP link directive. The
  ONE exemption is the verify-only pure-Rust subset inside
  `crates/tebako-verify` (spec 09 §12.2, spec 49 §3): parsing and
  signature verification over `ring` / `fips204` / `ed448-goldilocks`,
  never signing, key generation or encryption. The pinned librnp +
  Botan revisions are the trust anchor (`security/vendored-crypto.yaml`,
  docs/vulnerability-process.md §6).
- **C/C++ only in libdwarfs-t, squashfs (legacy) and vendored RNP/Botan
  — the sanctioned OpenPGP engine; upstream ruby's own C is vendored
  upstream** (spec 00 invariant 3; spec 09 §12.1). In this repo that is
  the `dwarfs-rs` path dependency, `crates/sqfs-sys` (the sqfs C shim),
  the `rnp-src`/`botan-src` vendored builds, the driver's macOS loader
  interposition shell (`crates/tebako-driver/loader_interpose.c`) and
  test-only C probes. Everything else is Rust, pure Ruby, or Docker; no
  CMake we author (rnp-src's build script is upstream's).
- **Zero-C default (tamatebako/tebako#1451).** `tfs`'s default features
  are LimniFS-only (`backend-limnifs`, `backend-remote`, `enc`): the
  C/C++ image stack (`dwarfs-t`, `sqfs-sys` — CMake + vcpkg) and the
  legacy zip/tar readers are opt-in behind `legacy-backends` /
  `backend-squashfs`. No default product build (tebako-cli, tfs-cli,
  tebako-pkg, tebako-info, the driver, libtfs-preload, the shim) may
  depend on dwarfs-rs/dwarfs-t, CMake or vcpkg; `ci/zero-c-audit.sh` (a
  CI gate) fails when a C/C++ image backend — or any `-sys` crate
  outside the recorded RNP/Botan exception (tamatebako/tebako#1452) —
  appears in a default dependency graph. Compiled-out formats and the
  DwarFS writer answer the named `ENOTSUP`. The DwarFS WRITER lives in
  `tfs::write_dwarfs_image`, never in a consumer crate; a consumer's
  TEST build opts the legacy backends in through a dev-dependency, so a
  plain `cargo build` stays LimniFS-first while the fixtures still run.
- **No shell-outs, no system dependencies in shipped artifacts.** In-process
  HTTP (ureq+rustls+webpki-roots bundled), in-process imaging (dwarfs-t
  Writer), in-process crypto (rnp-rs vendored). No curl/git/mkdwarfs/PATH
  lookups at runtime.
- **Optional capability = cargo feature on the owning crate** — default ON
  for the toolchain, OFF for the size-gated `tebako-bootstrap`, OFF for
  every legacy image backend (tamatebako/tebako#1451), and a NAMED error
  when compiled out (first instance: tebako-resolve's `git` →
  `GitAdapterDisabled`). Consequence: **the bootstrap always builds in its
  own `cargo build` invocation** — cargo unifies features within one
  invocation, and building the bootstrap beside tebako-cli/tebako-shim
  silently re-enables opted-out features in it (v0.2.7 release run
  32940980101 failed the 3 MiB gate on every leg for this reason).
- **The workspace `Cargo.lock` is gitignored — resolutions float.**
  Dependencies that evolve incompatibly inside one semver line get an
  explicit upper bound on stable branches; the bump branch raises the
  floor and drops the bound in the same change. `.cargo/config.toml`
  sets `[resolver] incompatible-rust-versions = "fallback"` so a fresh
  resolution stays inside the toolchain's declared MSRV.
- **YAML for all authored config/manifests**, with versioned JSON Schemas.
- **MECE reference syntax, no default service**: `tfs:github:/tfs:gitlab:/
  tfs:bb:` / `tfs+git://` / `tfs+https://` / `file://`, `?sha256=` pins.
  Unparseable = named error, never a guess.
- **Signing/encryption opt-in**; verification of signed artifacts always
  strict; v1 readers never break on v2 packages.
- **COW/ENC transforms live ONLY in the Rust TFS.** dwarfs-t is read-only
  + creation-time Writer; no backend learns to write.
- **Golden parity**: anything ported from a C++/gem predecessor is
  byte-compared or the deviation is documented in the README.

## Ruby rules (tamatebako/ruby, tebako-runtime-ruby tooling)

Autoload only (defined in the immediate parent namespace file) — no
`require_relative`/in-library `require`; no `send`; no
`instance_variable_get/set`; no `respond_to?`; model-driven, MECE,
open/closed, DRY; specs for public behavior.

## Build/test invocation rule (the libtfs.rlib collision)

- **Never run `cargo test --release` locally.** The workspace release
  profile sets `panic = "abort"`; cargo builds test-harness units with
  `panic=unwind`, so every lib reachable from a test target compiles
  TWICE, and both tfs units stamp the shared unhashed `libtfs.rlib`
  (crate-type `["cdylib","staticlib","rlib"]` + cargo issue 6313). The
  result is a rotating cast of E0308/E0460/E0463 that looks like a code
  bug and is not. Test in debug (CI's shape) — the durable fix is
  roadmap 71 (tfs-capi split).
- **Never put CARGO_TARGET_DIR under /tmp on macOS.** `/tmp` is a
  symlink to `/private/tmp`, and botan-src's configure generates its
  header symlinks with one `..` too few when the two spellings mix
  (make dies on `'botan/asn1_obj.h' file not found` with the header
  visibly present — a dangling symlink to `/private/private/tmp/…`).
  Keep target dirs under the workspace root (e.g.
  `target-<worktree-name>`).

## Verification culture

- No item is "done" without its acceptance executed and green — cite run
  ids, byte counts, nm dumps. Evidence over assertions.
- Verify the MERGED content, not just the branch (diff merged trees).
- A failing assertion maps to exactly one CI tier; tiers never repeat
  each other.
- Patches in tamatebako/ruby must compile before they release
  (compile-smoke gate; the v0.2.8 lesson).

## Releases and tag eras (owner-locked 2026-08-29)

- **Tag eras.** `legacy-v1/*` — the v1 archive (2022–2025 tags plus the
  July-2026 v2-bootstrap dev tags v0.15.x), preserved for archaeology;
  the v1 release records live in tamatebako/tebako-v1. `v0.1.0`–`v0.3.4`
  — the v2 development line: published releases with assets, pinned by
  name downstream (factory `contract.yml`, feedstock `versions.yaml`) —
  **never move or rename a published tag**. `v2.0.0` and up — the v2 era
  line; the tag major matches the architecture era. Tags move forward
  only; the v2 line never reuses a number the v1 era already occupied
  (the v0.3.5–v0.15.9 wraparound is why the era tag exists).
- **The release event is a tag push** matching `v*` (release.yml). A
  tag under any other prefix fires nothing — that is exactly why the
  archive namespace is `legacy-v1/` and not `v1-legacy/`. Check every
  workflow's tag triggers before inventing a tag prefix.
- **A boundary-crossing version bump must move the intra-workspace
  caret pins in the same commit** (63 pins across 12 Cargo.tomls);
  `^0.x.y` rejects the next boundary, red-ing every release leg at
  dependency resolution (two strikes: v0.3.0 run 32973403836, v2.0.0
  run 33227365834).
- **Never delete a remote tag without deleting its release object** —
  the orphaned release becomes an invisible draft, the next run's
  `get-release` then 404s (run 33228299426). Recovery: delete the draft,
  re-push the tag; prepare creates a fresh published release.

## The spec set

Normative behavior lives in `docs/spec/00-INDEX.md` (00–17). Contract
changes land there FIRST (with wire diagrams and named errors), then
code. Unshipped behavior is marked PLANNED.
