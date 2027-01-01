# tebako

**One file. Any app. Every OS.**

tebako packs an application and everything it needs into a single
executable — or a small executable plus shared, machine-cached runtime
images — that runs with zero installation, zero system dependencies, and
zero knowledge that tebako exists. It is a packaging and loading
ecosystem: any runtime (ruby today, more languages later), any platform
(linux gnu/musl, macOS, Windows), any payload (apps, data, native tools),
any composition (payloads recursively mounting payloads at paths).

```
you write an app        →   tebako press       →   one file (or file + cache)
your users              →   run it             →   it just works
```

- **Stitch** N payload images + a tiny Rust bootstrap into one binary (fat),
  or a small binary that resolves its parts on first run (lean).
- **Share** runtimes machine-wide: a runtime downloads once into
  `~/.tebako` and every tebako app on the machine reuses it.
- **Shim** every executable a payload provides becomes a first-class
  command (per-version, per-project pins).
- **Jail** declaratively what host filesystem a payload can see or write
  (docker `-v` semantics, ro/rw, enforced by the VFS layer).
- **Trust** opt-in: OpenPGP signatures + per-slot SHA-256 + encrypted
  images (per-subtree, in-memory-only decryption). Unsigned stays
  first-class.

## Status: actively maintained (v2)

tebako v2 is the live line — the Rust product (this repo). The v1
Ruby/gem era is end-of-life: the archive lives at
[tamatebako/tebako-v1](https://github.com/tamatebako/tebako-v1), and the
[flag-by-flag migration guide](https://tebako.org/docs/architecture/migrate-v1-v2/)
takes a v1 project to v2 in one sitting.

## Install

```console
$ brew install tamatebako/tap/tebako          # macOS / Linux (brew)
$ curl -fsSL https://tebako.org/install.sh | sh   # anywhere else (sha256-verified)
```

Or download a binary for your platform from the
[releases](https://github.com/tamatebako/tebako/releases) page, or install
through a distribution channel: `winget install tamatebako.tebako`,
`scoop install tebako`, the Nix flake, the deb/rpm templates — see
[docs/distribution-channels.md](docs/distribution-channels.md) for each
channel and its verification.

Press in CI with the official action (`action.yml` at this repository's
root): it installs the CLI, presses, writes the `.sha256` sidecar, signs
the artifact and its sidecar, and records SLSA provenance in one step;
`templates/github-actions/` carries the reusable workflow and the Ruby,
Python and Node payload workflows.

## Quickstart

Package your app:

```console
$ tebako press -r ./myapp -e bin/myapp -o out/myapp
$ ./out/myapp                    # lean: runtime fetches once, then cached
```

(the output path must not collide with the project root — `-o out/myapp`,
not `-o myapp` when `-r ./myapp`)

Install an app someone else published (a `.tfs` payload in a registry):

```console
$ tebako setup                        # seeds the official registry (one time)
$ tebako search metanorma        # search the published catalogs you registered
$ tebako install metanorma
$ metanorma --version            # its runtime + deps resolved automatically
```

Run one without installing it (the ephemeral runner — no shim, 7-day
cache entry, `tebako cache prune` cleans up):

```console
$ tebako x metanorma@1.20.0 doc.adoc
```

Use a native tool from a payload without installing it (runs from its
image through the interposition shim — no extraction):

```console
$ tfs exec inkscape.tfs -- /bin/inkscape --version
```

`tfs exec` looks for the shim library (`libtfs_preload.{dylib,so}`)
beside the `tfs` binary — every install lane (brew, install.sh,
setup-tebako) places it there; a bare `tfs` download pairs with the
`libtfs_preload-<v>-<platform>` asset of the same release.

## Platforms and audiences

Everything tebako ships is built per platform triplet. The axis is eight
triplets: `aarch64-macos`, `x86_64-macos`, `x86_64-linux-gnu`,
`aarch64-linux-gnu`, `x86_64-linux-musl`, `aarch64-linux-musl`,
`x86_64-windows-ucrt`, and `aarch64-windows-ucrt` (the eighth joined in
v2.8.13). What each audience gets, per OS:

| audience | macOS / Linux | Windows |
|----------|---------------|---------|
| run packages | every triplet, x64 and arm64 alike | the full stack on x64 today; a windows-arm64 machine runs the same x64 artifacts under Windows 11 emulation until the arm64 bootstrap, shim, and factory runtimes land |
| author data images | `tfs` on every triplet | x64, and arm64 from v2.8.13 — a `universal` image needs no triplet at all |
| author applications | `tebako press` per target triplet; the prebuilt runtimes resolve for every target | full authoring on x64 today; arm64 gains `tebako-pkg` (trailer surgery, signing) natively in v2.8.13, with `tebako press` following in the bootstrap/shim phase — pressing *for* an arm64 target also awaits the arm64 runtimes from the factories |
| hack on tebako itself | the workspace and the contract suites build on every CI triplet | ucrt64 GCC on x64; clangarm64 clang/libc++ on arm64 (MSYS2 publishes no aarch64 GCC), and the aarch64 link unit ships from v2.8.13 as the factories' input |

No MSVC build ships on either Windows architecture; MSVC appears in the
pipeline only as the host compiler for build-time helpers.

## Architecture

A tebako package is **three parts** stitched into one executable:

```
┌──────────────────────────────────────────────────────────────┐
│ 1. BOOTSTRAP (Rust, < 3 MB) — the process entry point.       │
│    Parses the tpkg trailer, verifies signatures/digests,     │
│    resolves the runtime (cache / payload / download), and    │
│    hands off to it.                                          │
├──────────────────────────────────────────────────────────────┤
│ 2. RUNTIME — the interpreter payload (a runtime is just a    │
│    payload that provides one). Fat: embedded. Lean/image-era:│
│    resolved from the machine-wide cache or downloaded once.  │
├──────────────────────────────────────────────────────────────┤
│ 3. PAYLOADS — 1..8 TFS images (your app, data, native tools).│
│    Mounted read-only by the runtime through the TFS layer;   │
│    each carries a YAML manifest (IDENTITY/PROVIDES/DEPENDS). │
└──────────────────────────────────────────────────────────────┘
A tpkg trailer (166-byte header at EOF + slot table + optional signed
extension blocks) describes parts 2–3. Details: docs/spec/02.
```

Layers:

- **tpkg** — the wire container format (bootstrap + slots + trailer),
  byte-specified, versioned, optionally signed (`docs/spec/02`).
- **TFS** — the userland virtual filesystem (`tebako_fs_*` C ABI, Rust):
  multi-mount images with longest-prefix routing, backends (limnifs, the
  default image format AND the default feature set — the C/C++ and
  legacy backends dwarfs-t / zip / tar / squashfs are opt-in through the
  `legacy-backends` cargo feature, so a default build carries zero C/C++
  image code: `docs/spec/20` §5a), a Rust COW overlay, and the
  enforcement point for jails (`docs/spec/11`).
- **Manifests** — every payload is self-describing: `kind`
  (app/runtime/toolkit/data), `provides` (executables, libs, interpreter),
  `requires` (language/toolkit/data/executable deps with
  consumer-declared mounts), platforms, provenance, signing/encryption
  state (`docs/spec/03`).
- **Resolution** — MECE references (`tfs:github:`/`tfs:gitlab:`/`tfs:bb:`,
  `tfs+git://`, `tfs+https://`, `file://`, `?sha256=` pins — no default
  service) + a content-addressed, sha256-anchored machine cache
  (`docs/spec/04`, `docs/spec/05`).
- **Dispatch** — shims for every provided executable; version selection
  per env > project file > user default > registry default; runtime
  compatibility by manifest constraint (`docs/spec/07`).
- **Trust** — first-party slices verify offline against the embedded
  tamatebako root key; third-party authors verify against their own keys
  via the three-channel method (registry-carried `signing:` block +
  well-known URL confirmation + keyserver directory, TOFU-pin with
  continuity and successor-chain rotation) (`docs/spec/09` §9).
  Plus opt-in encryption (stacking
  EncBackend, DEK envelopes, HKDF subtree keys) (`docs/spec/09`,
  `docs/spec/10`).
- **Jails** — host-access policy at the TFS choke point (docker `-v`
  semantics: `open`/`deny` default, ro/rw mount grants, argument files):
  payloads declare `capabilities.host`, `tebako press --jail` presses the
  request into the package manifest, and the bootstrap/dispatch surfaces
  compose it with the user's tightening (`tebako run --jail/--mount/
  --no-host`, the same flags on `tebako-shim`) — user policy always wins,
  never loosens. Violations journal to the tebako audit journal
  (`docs/spec/08`).
- **Native exec** — the preload interposition shim (libtfs-preload)
  maps the libc file-IO family onto TFS for dynamic native binaries
  (the `*at` family, dir streams, dlopen, execve/posix_spawn of memfs
  paths materialized through the dlmap2file host cache; grandchildren
  stay in the VFS by env propagation, and their IO rides the same jail)
  (`docs/spec/07` §8). The load tier (spec 22 §6, `TEBAKO_NO_LOAD_TIER`
  opts out) serves a self-contained extension's `dlopen` from an
  anonymous memfd on Linux and delivers the macOS exec-cache copy by
  `clonefile` from the content-addressed blob store — the same verified
  bytes, every refusal falling back by name to the copy.

Repos are few and purpose-split: this one (`tamatebako/tebako`, the
Rust stack) plus three C/C++ **factories** that only build their own
releases: `tamatebako/ruby` (patched ruby sources),
`tebako-runtime-ruby` (compiled ruby runtimes), `tamatebako/dwarfs-t`
(the DwarFS-T image format library). Everything else is Rust. Tooling
payloads (inkscape & co.) are feedstocks in the
[`tebako-packages`](https://github.com/tebako-packages) org.

## Commands

| command | what it does |
|---------|--------------|
| `tebako press` | package an app (lean/fat; `--suite` for multi-command packages; `--jail` presses a host-access policy; `--engine ruby\|node\|python` names the backend for an explicit press; `--recipe <Tebakofile>` re-runs a committed press recipe) |
| `tebako run <pkg>` | run a pressed package with a user jail tightening (`--jail`/`--mount`/`--no-host`) |
| `tebako trace run <pkg>` | run under `record` with the trace bus armed; synthesize a suggested manifest (needs/materialize/notes — spec 25 §4) |
| `tebako trace cover` | the escapes report: correlate an inside capture against an outside retrace capture under `--prefix` (golden-parity with retrace-correlate — spec 25 §6) |
| `tebako trace import procmon <csv>` | convert a procmon CSV export into the retrace-shaped JSON outside stream `cover` consumes (byte-parity with procmon2retrace — spec 25 §6.2) |
| `tebako trace explain <capture>` | replay a capture into the hop chain and name the first red hop (the signature table lives in data — spec 25 §5) |
| `tebako check <target>` | run a payload's in-image acceptance checks — a name, a bare `.tfs` (with `--runtime`/`--runtime-image`), a pressed package, or a composition `tebako.yaml`; `--list`/`--check`/`--record`/`--keep-scratch` (spec 26 §2) |
| `tebako x <name>[@<ver>] [args...]` | zero-install ephemeral run: resolve from the registered registries, place the payload in the store's ephemeral area (7-day TTL, no shim, no installed entry) and run it through the shim/driver dispatch; `--json` prints the `x_schema: 1` plan document without executing; `--list` shows the ephemeral entries; `tebako cache prune` removes the expired ones; `--install-alias <name>` is the opt-in, user-local argv0 alias (`tbx` is never installed by default) — [docs/zero-install-run.md](docs/zero-install-run.md) |
| `tebako install <ref\|name@ver>` | install a payload from a registry + register its shims (`--only-shims a,b` narrows, `--no-shims` claims nothing — `tebako run` dispatches either way) |
| `tebako uninstall <name> \| --all` | remove a payload's shims + cache entry (or the whole store with `--all`); confirms interactively, `--yes` for scripts, `--keep-cache` keeps the cache |
| `tebako which <command> [--json]` | explain resolution end-to-end: payload version + provenance, entrypoint, runtime cache state, signature state (`which_schema: 1`, cache-only) |
| `tebako completions <shell>` | print bash/zsh/fish/powershell completions from the CLI grammar |
| `tebako init-shell` | install the one-line `~/.tebako/shims` PATH + completions hook (`--print` for eval, `--uninstall`) |
| `tebako self-update` | explicit signed update of the tool set with sidecar/signature checks and rollback (`--version`, `--from`, `--prefix`; refuses `TEBAKO_OFFLINE=1`) |
| `tebako info [topic]` | the store/system surface: system, runtimes, payloads, shims, registries, store (`--remote` adds what the world offers; `--json` everywhere) |
| `tebako inspect <artifact>` | payload/package introspection: manifest, provides, requires, platforms, verify (strict), JSON |
| `tebako doctor [--json]` | the diagnostics surface: store / dispatch / network / trust / registries — read-only, exit 0 healthy / 1 problems (spec 35) |
| `tebako audit` | the audit ledger: query what this host fetched, verified, mounted and ran (`--since`/`--until`/`--event`/`--artifact`/`--tail`, `--json`); `--seal`/`--verify` anchor it with a chained digest signed by the press-local key, exit 80 on a tamper finding (spec 40) |
| `tebako run --record <id>` / `tebako replay <id>` | deterministic replay from the ledger: record a hermetic run's pins + output digests, then re-execute it on a clean host to byte-identical stdout/stderr/exit; unpinned time/entropy/network is a named `stochastic-input` finding, exit 82 (spec 44) |
| `tebako mcp` | the agent-native tool gateway: stdio MCP JSON-RPC server (`initialize` / `tools/list` / `tools/call` / `shutdown`), `--list [--json]` discovery (`mcp_tools_schema: 1`), `--calls` JSON-lines mode; one call = one process through the loader (no shell), tighten-only policy composition, structured result with `tebako_error`, `effective_policy` and `journal_ref`, `event=mcp-call` audit record (spec 46) |
| `tebako registry log` | completeness for a registry: `snapshot` renders the canonical rows and root, `log verify` checks the signed head chain against the registry in hand, `log prove` gives one row's `log2(n)` inclusion proof; `log keygen` / `note` / `verify-note` / `cosign-note` publish and witness the C2SP signed-note checkpoint with Ed25519 (types 0x01/0x04) or ML-DSA-44 (type 0x06) signatures (spec 41) |
| `tebako use / list / doctor` | manage shims, versions, and health |
| `tebako publish` | press → sign → upload → registry → tap formula (developer flow) |
| `tebako-pkg` | tpkg trailer surgery: bundle/unbundle/reassemble/insert/remove/info/validate/sign/verify; `sign --keyless --authority <url> --audience <aud> --no-sums <name>` is the keyless/OIDC signing verb (spec 09 §11.8 — no key material; writes `<name>.asc` / `<name>.pqc.asc` + the attestation, journals `event=keyless-sign`); a passphrase-protected `--key-file` secret unlocks from `TEBAKO_SIGNING_KEY_PASSPHRASE` / `TEBAKO_SIGNING_KEY_PASSPHRASE_FILE` (spec 09 §11.7) |
| `tfs` | the TFS image tool: info/ls/tree/cat/stat/extract/find/mkimage/mount/exec |
| `tebako-shim` | the dispatcher binary behind every shim on PATH |
| `tebako-verify` | the standalone offline verifier for the receiving side (no store, no `TEBAKO_HOME`, no network, no shell-outs; < 3 MiB): `bundle`, `certificate`, `compliance`, `verdict` and `signature` subcommands, embedded roots + `--anchors` PGP keys / pinned fingerprints, classical (EdDSALegacy / Ed25519) + PQC (ML-DSA-65+Ed25519) verification, `--json` (`verify_schema: 1`) and named exit codes (spec 49; [docs/verify-on-the-receiving-side.md](docs/verify-on-the-receiving-side.md)) |
| `tebako-conformance` | the registry/factory/resolver conformance kit: clause-mapped checks and the certification report ([docs/conformance-kit.adoc](docs/conformance-kit.adoc)) |

Full reference: [`docs/spec/`](docs/spec/00-INDEX.md) (the normative spec
set — wire format, manifests, references, cache, launcher ABI, shims,
jails, trust, encryption, TFS, comparisons, factories, distribution).

Verifying a delivery on an air-gapped receiving host:
**[docs/verify-on-the-receiving-side.md](docs/verify-on-the-receiving-side.md)**
(the `tebako-verify` binary, the trust anchors, the subcommands and the
named exit codes — spec 49).

The model behind it, stated once as a formal system with a falsifier for
every claim: **[docs/paper/calculus.md](docs/paper/calculus.md)**.

Running untrusted tool calls from an agent:
**[docs/agent-substrate.md](docs/agent-substrate.md)** (what the jail
bounds alone, the limits table, and the bounded invocation profile) and
**[docs/agent-sandbox-reference.md](docs/agent-sandbox-reference.md)**
(the Aider reference integration and transcript).

Per-agent identity, scoped tool allowlists, the kill switch and SIEM
evidence (spec 51): **[docs/agent-security-runbook.md](docs/agent-security-runbook.md)**
— `TEBAKO_AGENT_ID` + a deny-by-default policy document per agent,
tighten-only capability bounds surfaced in `tebako mcp --list`, the
`tebako agent revoke|restore|halt|resume` emergency shutdown, the
`audit export --format cef` SIEM line and `tebako audit report --agent
<id>` mapped to the NCSC agentic-AI and EU AI Act checklist.

Running a published tool once without installing it:
**[docs/zero-install-run.md](docs/zero-install-run.md)** — `tebako x
<name>[@<version>]`, the ephemeral placement (TTL, `--list`,
`tebako cache prune`), the offline rules, `--json` for tooling, and the
opt-in user-local alias (`tbx` is never claimed by default).

Running a package inside a container jail (Docker or Podman): see
**[docs/container-jail.md](docs/container-jail.md)** — base images by
libc, the hardened run profile, and the air-gap wiring.

Tool recipes for agents: **[docs/agent-cookbook.md](docs/agent-cookbook.md)**
— the `tebako install` one-liners for the published CLI, runtime and
document-toolchain payloads, and how to wire them under the sandbox.
Runnable harness recipes (MCP stdio through `tebako mcp`, and an
Aider-style CLI/shim adapter) with transcripts and a CI smoke live in
**[examples/agent-integrations/](examples/agent-integrations/README.md)**.

The commons: **[docs/commons-governance.md](docs/commons-governance.md)**
— the community feedstock onboarding checklist, the abuse/malware review
process, the takedown/quarantine SLA with VEX propagation, the conduct
policy, and the executable takedown exercise.

## Maintainers

Releasing across the repos: **[docs/release-train.md](docs/release-train.md)**
— the stage graph, the ordering and rehearsal rules, and the failure
recovery playbook (finalize wedge, orphaned releases, mirror 404s,
toolchain-format skew, stale registry serve).

Keeping continuous integration schedulable:
**[docs/ci-storage-budget.md](docs/ci-storage-budget.md)** — the account's
artifact and cache allowance, the reusable job that holds it, and the
recovery procedure for an account that has already crossed it.

Holding the machine store to a budget and carrying it to CI:
**[docs/store-budget.md](docs/store-budget.md)** — `store.max_size` and
`tebako cache evict`, the `tebako cache verify` re-check, and the
`tebako cache export`/`import` carrier the `store-cache` action caches.

## Status

- **Shipped**: the full Rust stack — packager, loader (macOS, Linux, and
  Windows x64), runtime-as-image, opt-in signing + rotation, multi-mount
  TFS with limnifs (the default image format)/dwarfs-t/zip/tar/squashfs
  backends + COW overlay, host-access jails,
  the preload exec shim, payload manifests + registries + shims, suite
  packages, encryption (opt-in), the macOS pkg and Windows MSI installers,
  and the ruby runtime factory line (ruby 3.1–4.0, 7 platforms).
- **In flight**: Windows arm64 — v2.8.13 ships `tfs`, `tebako-pkg`, and the
  aarch64 link unit natively; the bootstrap, shim, and the arm64 factory
  runtimes land in the next phase. Also remote-registry niceties and the
  TFS-FUSE driver.

License: BSD-2-Clause. Note the DwarFS backend links dwarfs-t (GPL-3.0)
— see `docs/spec/11` §8 for what that means for binaries you ship. It is
an OPT-IN build (`--features legacy-backends`); the default build is
LimniFS-only and links no C/C++ image code (`docs/spec/20` §5a).
