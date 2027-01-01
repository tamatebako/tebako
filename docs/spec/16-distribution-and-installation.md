# Spec 16 — Distribution and installation UX

Normative specification of how end users install tebako itself and
tebako-packaged applications. Status: SHIPPED — the persona channels,
the install verbs, and §6's `tebako bundle` (the pre-seeded store
archive) are all in tebako-cli; decisions LOCKED 2026-07-26.

## 1. Personas (MECE — every install path serves exactly one)

- **A — the app user** ("I just want metanorma"): zero tebako awareness
  required. Channels: Homebrew formula from the app's own tap, or direct
  binary download.
- **B — the tebako user**: installs the tebako CLI once, then manages all
  apps/runtimes/shims through it. Channels: our Homebrew tap, or the
  curl|sh installer.
- **C — the app developer**: ships apps via `tebako press` (+ sign +
  publish) in their own CI.

## 2. The artifacts an app ships (per release)

Both forms are produced by `tebako press` in the app's CI:

1. **Standalone binaries** `app-<ver>-<triplet>` — bootstrap + payload,
   runtime resolved at run time. **Slim is the primary** (small download;
   the runtime fetches once per machine into `~/.tebako` and is SHARED by
   every tebako app on that machine — even persona A gets one-runtime-
   per-machine, never per-app). **Fat is the optional form** for
   air-gapped/offline use.
2. **Registry payload(s)** `app-<ver>[-<triplet>].tfs` +
   `tpkg-registry.yaml` in the app's repo.

**Platform binding (locked):** an app with native extensions (metanorma
is the canonical case — many native extensions, platform-specific) ships
PER-TRIPLET payloads — built in a matrix where each leg is ONE mechanical
press step; per-platform handling is a first-class manifest feature, not
a hack. Pure-language apps ship ONE universal payload. The registry
declares the axis honestly per spec 03 §3.

## 3. Channels (locked)

### 3.1 Homebrew

- **`tamatebako/homebrew-tap`** hosts the `tebako` formula: the five
  binaries (tebako, tfs, tebako-pkg, tebako-shim, tebako-bootstrap) +
  the preload shim library (§3.2a) + shell completions, per-platform
  `url` + `sha256` blocks (the standard binary-formula pattern — no
  build, no bottles-to-build).
- **Each app project hosts its own tap with our template** (e.g.
  `metanorma/homebrew-tap` with a `metanorma` formula pointing at the
  app's standalone binaries). We provide the template + the `tebako
  publish` helper that bumps it.
- Brew covers macOS + Linux (linuxbrew) for personas A and B alike.

### 3.2 curl|sh installer (tebako CLI only)

`install.sh`: detects platform → downloads the binaries + the preload
shim library (§3.2a) + each asset's own `<asset>.sha256` sidecar from
the tebako-rs release → **verifies sha256 before installing anything**
→ installs to `~/.local/bin` (NEVER sudo) → offers the managed PATH
block. Pre-tebako#1323 releases that serve only a legacy `SHA256SUMS`
resolve through that fallback (immutable history, invariant 7). After
the root-key ceremony it also verifies the detached `.asc`. This is the
Linux-without-brew path and the CI path.

### 3.2a The preload shim is install-lane cargo (locked, tebako#1099)

`tfs exec` (spec 07 §8 tier 1) injects the VFS through the preload shim
library `libtfs_preload.{dylib,so}`, located as the **sibling of the
`tfs` binary** (the `TEBAKO_TFS_PRELOAD` env override wins). The
audience law therefore makes the library **release cargo, not a build
product**: the release ships `libtfs_preload-<v>-<platform>.{dylib,so}`
for every POSIX triplet (windows has no LD_PRELOAD/DYLD_INSERT_LIBRARIES
delivery — `tfs exec` there answers its own not-supported named error),
and every tebako-tool install lane (this chapter's formula, install.sh,
and the `tamatebako/setup-tebako` action) places it beside the CLI it
installs, verified against the same per-asset sidecar mechanism as the
binaries (legacy `SHA256SUMS` fallback only on pre-1323 releases). A lane
that predates the asset warns loudly and installs the binaries anyway;
the absent-shim error names the lanes, never a build command.

### 3.3 tebako-native install

```
tebako install tfs:github:metanorma/metanorma:1.2.3
tebako install tfs+https://cdn.example.com/app.tfs?sha256=<hex>
```

- Resolves via spec 04: download → verify (sha256 pin and/or OpenPGP
  signature when present) → content-addressed cache → register every
  shim the payload's PROVIDES declares (spec 07).
- Warms the payload's own entrypoint runtimes (spec 07 §2's
  `runtime_requirement` axis): each distinct requirement resolves
  through the dispatch resolver against the store (cache → pins →
  mirror → registries → default, spec 05 §2) and a LAZY_SEEDING pick is
  sealed synchronously (spec 39 §4). A store that installs and goes
  dark therefore dispatches without a network read; an unresolvable
  runtime fails the install by name (`TEBAKO_OFFLINE=1` is
  cache-or-named-error), never a silent half-ready store. The journal
  carries `event=runtime-warm` per resolved runtime.
- **Registry nicknames are EXPLICIT ONLY (locked):**
  `tebako add-registry tfs:github:metanorma/metanorma` binds the name
  once; thereafter `tebako install metanorma@1.2.3` resolves within
  user-registered registries. The shipped config has ZERO registries —
  no default of any kind (the binary itself never seeds one; the
  INSTALLER's written config and `tebako setup` may seed the official
  entry as authored, user-removable config — spec 37 §6).
- Lifecycle: `tebako use app@ver` (switch/rollback, side-by-side
  versions), `.tebako-tools.yaml` per-project pins, `tebako uninstall`,
  `tebako cache list|prune`.

### 3.4 Windows

winget/scoop manifests ride the system MSI (§7) — the same template
approach as brew taps, one container, no channel forks the binaries.
The winget triple and the Scoop manifest are `packaging/winget/` and
`packaging/scoop/` (spec 54 §4), bound from the release's per-asset
`.sha256` sidecars; the Nix flake and the deb/rpm templates sit beside
them in `packaging/`, and `tebako search` (spec 54 §2) is the catalog
query verb over the same published documents.

### 3.5 Daily UX: completions, shell init, which, self-update, clean uninstall (SHIPPED, issue #1351)

The shell installer script and website pages live in other repos; this
is the CLI contract they rely on.

- **`tebako completions <bash|zsh|fish|powershell>`** — prints the
  completion script on stdout (banner on stderr) generated from the
  CLI's one grammar table (`completions.rs`): verbs, subcommands and
  flags. Any other shell is the named usage error (exit 64) listing
  the four supported shells.
- **`tebako init-shell [--shell <sh>] [--position prepend|append]
  [--print] [--uninstall]`** — installs the idempotent one-line managed
  block (`# >>> tebako shell >>>` … `# <<< tebako shell <<<`) into the
  shell's startup file (bash `.bashrc`, zsh `.zshrc`, fish
  `.config/fish/config.fish`, PowerShell `Microsoft.PowerShell_profile.ps1`).
  The block orders `~/.tebako/shims` on PATH (prepend default, append
  optional) and activates completions. `--print` emits the single hook
  line alone for `eval "$(tebako init-shell --print)"`; `--uninstall`
  removes exactly the block. Unsupported shells (`csh`/`tcsh`/others)
  are a named refusal; `tebako shim install-shell` remains the
  PATH-only block for bash/zsh/fish/csh.
- **`tebako which <command> [--json]`** — the cache-only resolution
  explanation with `which_schema: 1` (§4.1 of spec 15).
- **`tebako self-update [--version <v>] [--from <file:///dir|https://...>]
  [--prefix <dir>]`** — the explicit, never-automatic signed update of
  the installed tool set (`tebako`, `tebako-shim`, `tfs`, `tebako-pkg`).
  The release source is the GitHub release (`tamatebako/tebako`) or a
  `--from` mirror directory/base URL whose assets follow the release
  grammar `<tool>-<version>-<platform>[.exe]`. Each asset requires its
  `.sha256` sidecar (mismatch/missing = exit 70, nothing installed) and
  verifies the present signature arms (`.asc`, `.pqc.asc`;
  sidecar signatures when present too) through the verification
  keyring; an invalid signature is exit 71, an untrusted signer 72, and
  `TEBAKO_REQUIRE_SIGNED=1` refuses unsigned assets (71). Assets stage
  under the prefix, swap atomically with a backup kept until each new
  binary passes `--version`, roll back on any validation failure, and
  journal `event=self-update`. `TEBAKO_OFFLINE=1` is a named refusal
  (69). The target root is `--prefix` (else
  `TEBAKO_SELF_UPDATE_PREFIX`, else the running exe's directory).
- **`tebako uninstall <name> [--yes] [--keep-cache]`** and
  **`tebako uninstall --all [--yes] [--keep-cache]`** — destructive
  removal confirms interactively (y/yes) and refuses non-interactively
  without `--yes` (exit 64, naming the exact `--yes` command);
  `--keep-cache` keeps `payloads/` and `runtimes/` (per-payload mode
  keeps that payload's cached image) and prints exactly what was
  removed and kept. `uninstall --all` also strips the managed
  `init-shell` hook (and the PATH-only `install-shell` block when
  present) from the shell startup files it owns. Per-payload semantics
  and journals are unchanged.
- **Error UX** — common failures add the exact next command while
  keeping named error codes stable (missing runtime in `which`,
  unsafe uninstall without `--yes`, unknown top-level command pointing
  at `tebako --help`, offline refusals, doctor `fix:` hints).

### 3.6 Author-tier: lockfile-first press and shim routing (SHIPPED, issue #1346)

- **`tebako init [dir] [-e <entry>] [-o <path>] [--force] [--print]`** —
  detects the project (ruby: `Gemfile`/`Gemfile.lock`; node:
  `package.json` + `package-lock.json`; python: `pyproject.toml` +
  `requirements.txt`) and writes a commented editable `Tebakofile` that
  `tebako press --recipe Tebakofile` re-runs unchanged (spec 13 §9a).
  Other recognized lockfiles (`pnpm-lock.yaml`, `yarn.lock`, `bun.lock`,
  `uv.lock`, `poetry.lock`, `Pipfile.lock`, `pdm.lock`) and ecosystems
  (rust, maven, gradle, dotnet, r, julia) are NAMED refusals naming the
  candidate list and the remedy; ambiguous entry points and competing
  lockfiles are NAMED refusals listing the candidates, and no file is
  written on a guess.
- **`tebako press --accept`** — one-step onboarding: when no
  `Tebakofile` exists at the project root it generates one, shows the
  engine, entry, runtime requirement and lockfile it chose, and presses
  it. An existing `Tebakofile` is respected and validated (never
  rewritten; `-e`/`--engine` are refused while it owns those fields).
  It conflicts by name with `--recipe`, `--suite` and `--emit-recipe`.
  The lockfile stays authoritative for dependency resolution; the
  Tebakofile owns the runtime requirement, entry point, exposed
  command/shim name, jail and signing.
- **Shim routing** (spec 07 §1a) — `tebako install` registers a payload's
  primary command bare and its secondary commands namespaced
  `<primary>.<secondary>`; bare secondary exposure is only the explicit
  `tebako shim enable <secondary> --from <payload>` opt-in. Collisions
  are named conflicts resolved by `--keep`/`--replace`/`--as <name>` or
  the alias tier (`tebako shim alias <name> <target>`, `--list`,
  `--unset`); a host PATH binary with the same name warns at install
  (`tebako shim hide <name>` is the opt-out); `tebako shim
  disable|enable` gate either name form (disabling the primary gates
  its secondaries too). `tebako shim --help` and `tebako-shim --help`
  state the grammar and the opt-in.

### 3.7 Zero-install ephemeral runner (`tebako x`, SHIPPED, issue #1453)

The uvx/npx-shaped "run this published tool now" path — no install
ceremony, no PATH claim. `tebako x <name>[@<version>] [--json] [--]
[<args>...]`:

- **Resolution is `tebako install`'s own resolver** — the registered
  registries ONLY (`install::find_in_registries` +
  `install::plan_from_registry_entry`: the `packages:` chase, the
  row-status rules, the signed-row policy, the signed index mirror).
  Version omitted → the registry default; `@<version>` → exactly that;
  `<alias>/<name>[@<version>]` scopes the registry (spec 37 §3). A name
  no registry carries is the named resolver miss (65) listing the
  registered registries; several carriers are `AmbiguousRegistries` (65)
  naming the alias remedy. There is no default registry, no search chain,
  no reference form (`tfs:…` / `https://…` targets are the `tebako
  install <ref>` / `tebako run <pkg>` surfaces).
- **The placement is an EPHEMERAL cache entry, never an install**:
  `<TEBAKO_HOME>/ephemeral/payloads/<name>/<version>.tfs` (+ its
  `.tfs.sha256` trust anchor, `.manifest.yaml` mirror and
  `.ephemeral.yaml` TTL record), written through the same fetch pipeline
  and trust discipline as `tebako install` — the declared signature arms
  verify before the sha pin (spec 09 §4), the identity gate runs before
  placement (tebako#872), placement is flock + tmp/rename
  (`PayloadCache::install_staged`). No shim is linked, no `payloads/`
  record is written, no link-owner or alias entry is created: `tebako
  uninstall` / `tebako info payloads` never see the entry.
- **TTL**: the record carries `created_at` / `expires_at` / `ttl_days`
  (default **7 days**). An unexpired entry answers the same target
  without a registry read; an expired one is a miss (re-resolution;
  the bytes already in the ephemeral cache are reused and the TTL record
  renewed). `<TEBAKO_HOME>/ephemeral/targets.yaml` records the resolved
  payload per target spelling (within the entry's TTL), so an offline
  re-run of the same target is a cache hit.
- **The run is the shim/driver dispatch path**: the entry's manifest
  mirror loads as the dispatcher's `Manifest`; the primary entry of its
  exposure set is the command; the plan is `tebako_shim::dispatch::plan`
  (the runtime resolved lazily through the cache — the existing runtime
  resolution — or downloaded on a miss; the mount set; launcher ABI v1
  argv; `TEBAKO_RUNTIME_IMAGE`), composed with the dispatch-time jail
  env (the payload's host request ∩ the profile's jail) and the trust
  bridge (`tebako_shim::trust::apply`). Everything after the target
  token is the payload's argv VERBATIM (`--` is the explicit separator;
  no flag of this verb is consumed past the target — a payload argument
  spelled `--json`/`--jail` rides to the payload).
- **Offline** (`TEBAKO_OFFLINE=1`; the air-gap mode counts as offline):
  an unexpired entry runs; a miss is the named refusal (exit 69, naming
  the ephemeral area and the `--list` remedy) BEFORE any registry read.
- **`--json`** (before the target): resolve, place and print the
  `x_schema: 1` document on stdout (banner on stderr) WITHOUT executing
  the payload — `target`, `name`, `version`, `status` (`hit`|`fetched`),
  `registry`, `entrypoint`, `entry_path`, `ephemeral{image, manifest,
  sha256, ttl_days, created_at_unix, expires_at_unix}`, `runtime{program,
  image}`, `argv`, `args`, `mounts`.
- **`tebako x --list [--json]`** — the ephemeral entries on disk (expired
  ones included, marked until pruned); the `--json` document is
  `x_schema: 1`.
- **`tebako cache prune`** removes the expired ephemeral entries on
  every invocation (no selector needed; `--all` drops the live ones too)
  and their TTL records and resolved-target rows; the installed
  runtime/payload arms keep their selector and pin-protection rules.
  `--older-than` does not apply to the ephemeral arm (the TTL is the
  record's).
- **Naming (`tbx` is NOT claimed)**: `tbx` is taken on RubyGems
  (`glossarist/tbx-ruby`), npm and PyPI, and a shipped `tbx` would
  collide on PATH. The verb is `tebako x`; no alias is installed by
  default, and `tebako x <name>` never creates one. An argv0 alias
  (user-chosen — `tbx` allowed) is installed ONLY on the explicit
  `tebako x --install-alias <name>`: a link to the `tebako` binary under
  `<TEBAKO_HOME>/bin/` (user-local; tebako installs no PATH entry for
  it) plus its record in `<TEBAKO_HOME>/ephemeral/aliases.yaml`. The
  binary's argv0 rewrite maps a recorded alias name to `tebako x …`;
  the toolchain's own binary names are reserved refusals, and an
  existing foreign file at the link path is never overwritten
  (`--uninstall-alias <name>` removes both).
- **Errors** (named, spec 06 §4 classes): 65 unresolvable name /
  ambiguous carriers / no entrypoint; 69 offline miss, withdrawn-yanked
  row, fetch failure; 70 sha mismatch / unsigned on a signed registry;
  71/72 signature/trust; 64 usage.

### 3.8 Author inner loop: dev, repl, debug, schema support, explain (SHIPPED, issue #1462)

The author-tier loop around the press, the runtime-own plan and the
exit-code registry. The guide is `docs/dev-loop.md`.

- **`tebako dev [dir] [--once] [--no-run] [--poll-interval <ms>]
  [--watch-timeout <ms>] [-- <payload args>...]`** — watch the project
  directory (a std-only polling scan of file mtime + length; default
  200 ms), re-press on change through the SAME `tebako press --accept`
  (one press pipeline), run the pressed package in place through the
  SAME `tebako run` plan (`run::plan_run`: package jail request ∩ user
  tightening, the handoff env), restart the child on change, and
  terminate the child on SIGINT/SIGTERM (exit 130). The loop's work
  area (package + press prefix) is `$TEBAKO_HOME/dev/<project>-<hash>/`
  — outside the watched tree, so the loop never re-triggers on its own
  output and never trips the press's in-root warning. Human output
  rides stderr (`dev: …`), the child's stdout stays the payload's alone,
  and every cycle prints its measured timings: `dev: press <n> ms, run
  <m> ms` (`--no-run` prints `run skipped`). `--once` presses and runs
  once and exits with the child's code; `--watch-timeout` bounds a watch
  run (child terminated, exit 0) and is refused together with `--once`.
  The loop re-presses with the plain press as it stands — the
  incremental CDC/delta press (tebako#1445) is the follow-up that can
  reach the ≤ 2 s warm-cycle target, and the timing print makes the
  current cycle cost visible.
- **`tebako repl <engine> [-- <args>...]`** — start the engine's REPL
  through the runtime-own plan (`engine::run_engine_plan`, the
  `tebako run <engine>` wire). The REPL command per engine is a closed
  table: ruby/jruby/truffleruby `-rirb -e IRB.start`, python and node
  the bare interpreter, bun `repl`. An engine outside the table is a
  named refusal (exit 64) — no REPL is invented. The REPL loads the
  runtime's env image (stdlib + runtime gems); mounting a project
  payload's gems beside the REPL is a gap (see §8).
- **`tebako debug [--print] [--debugger lldb|gdb|<path>] <package>
  [-- <args>...]`** and **`tebako debug --attach <pid> [--print]
  [--debugger …]`** — run (or attach) a debugger to the package. The
  debugger is spawned directly (never through a shell) with the run
  plan's env: `lldb -- <package> [args...]` (macOS default),
  `gdb --args <package> [args...]` (Linux default), `lldb -p <pid>` /
  `gdb -p <pid>` to attach. `--print` prints the exact command line
  without spawning. A missing debugger is the named exit 69. The
  documented lldb/gdb breakpoint lines (in-VFS payload paths) live in
  `docs/dev-loop.md`.
- **Manifest JSON-Schema language support** — `tebako schema [<name>]
  [--list] [--path] [--vscode] [--write <path>]` serves the shipped
  JSON Schemas (`schema/*.schema.json`, compiled into the CLI): the
  document itself (default: the payload manifest), its canonical path
  (`$id`, `--path`), and the `.vscode/settings.json` `yaml.schemas`
  association for yaml-language-server (`--vscode`). The guide documents
  the association for VS Code and the per-file
  `# yaml-language-server: $schema=…` directive.
- **`tebako explain <code | EX_NAME> | --list`** — resolve a named exit
  code: the name, the meaning, the spec reference, the docs link
  (`https://tebako.org/docs/reference/exit-codes/`) and the constant
  aliases. The table covers the loader block 65–76, the tool-side
  classes 64 and 77–84 (rows built from the owning constants — tpkg,
  tebako-bootstrap, tebako-shim, `solve::EX_TEBAKO_SOLVE`), and the gem
  packaging-table rows 101–144 / 201 from `packaging_message`. An
  unknown code is the named usage error (exit 64). The registry test
  parses spec 06 §4 and scans the crate sources for every numeric
  `EX_*` constant, asserting each is resolvable, and that the table has
  no row the registry does not declare.
### 3.9 Ecosystem hooks: `tebako exec` and the ecosystem alias verbs (SHIPPED, issue #1463)

A user with an existing Ruby/Python/Node lockfile runs the payload in
their ecosystem's own command form. One engine, two spellings:

```text
tebako exec (--bundle|--uv|--pip|--npm|--npx) <payload> [--project <dir>]
            [--jail <spec>] [--mount <host:mount:ro|rw>]... [--no-host]
            [--plan] [--] [<args>...]
tebako bundle exec <payload> […]   # aliases: the manager word implied
tebako uv [run] <payload> […]      #   uv    (python)
tebako pip <payload> […]           #   pip   (python)
tebako npm <payload> […]           #   npm   (node)
tebako npx <payload> […]           #   npx   (node)
```

- **What it composes** — the payload's OWN dispatch plan (the shim's
  plan: runtime pair, payload mounts, spawn lock, jail, interp env —
  spec 07 §2) with one delegation overlay:
  - `bundle` (ruby): the payload's primary entrypoint runs with the
    payload's own lockfile bound — `BUNDLE_GEMFILE=<mount>/local/Gemfile`
    and `BUNDLE_PATH=<mount>/local/vendor/bundle` (the press stages a
    Gemfile project at `<mount>/local`), never the host's. A leading
    `exec` word is consumed: `bundle exec <cmd> <args…>` is the payload
    entrypoint with `<cmd> <args…>` as its args.
  - `uv` / `pip` / `npm` / `npx`: the runtime env image's own tool runs
    by its bare runtime-own entry token (`uv`, `pip`, `npm`, `npx` —
    spec 17 §1's bare-name rule) with the payload mounted: the payload's
    own tool inside its own runtime, never the host's. Args ride
    verbatim. A payload that declares an entrypoint of the same name
    wins (spec 07 §10's collision rule).
- **The project gate** — `--project <dir>` (default: cwd) must be the
  manager's ecosystem and carry the manager's own lockfile (`bundle`:
  `Gemfile.lock`; `pip`: `requirements.txt`; `uv`: `uv.lock`; `npm`/
  `npx`: `package-lock.json`), checked with the press's own detector
  (`crate::detect`). A missing lockfile or a lockfile/manager this
  release does not consume is a NAMED refusal naming the file, the
  manager and the remedy (`EX_TEBAKO_HOOK`, 86; spec 06 §4) — `uv.lock`
  stays refused with the `uv export …` remedy because the python press
  consumes the `requirements.txt` spelling. A payload with no
  entrypoint or no runtime requirement is refused the same way; the
  payload/runtime resolution keeps the loader's named codes (a missing
  runtime is 69, `EX_TEBAKO_UNAVAILABLE`).
- **`--plan`** — print the composed plan (`hook=`, `entry=`, `program=`,
  `arg=` per argv element, `env=KEY=VALUE`) cache-only without
  executing (the `tebako which` rule); a hook execution journals
  `event=ecosystem-hook manager=… payload=…@… entry=…`.
- **No new machinery** — the hooks reuse `tebako press` (the lockfile
  is the press input, unchanged), `tebako install` (the payload's
  declared commands register their shims per §3.6) and `tebako-shim`'s
  dispatch plan; the host's `bundle`/`uv`/`pip`/`npm`/`npx` binaries
  are never spawned (spec 00 §11 invariant 1). Each ecosystem keeps its
  press workflow template under `templates/github-actions/`; the
  end-to-end examples per ecosystem are `docs/ecosystem-hooks.md`.

## 4. Trust per channel (locked)

- Brew/direct: sha256 in the formula/manifest (transport integrity). If
  the package is signed, the bootstrap still enforces v2 verification at
  run time — the channel need not know.
- tebako channel: sha256 + optional OpenPGP signature verified AT
  INSTALL, trust anchors in the cache, `TEBAKO_REQUIRE_SIGNED=1` for
  hardened setups.
- curl|sh: sha256-verified before install; `.asc` after the ceremony.
- Nothing anywhere installs as root, writes outside `~/.tebako` +
  `~/.local/bin` + the managed shell block, or phones home to a central
  service — registries are plain git-host releases.

## 5. The metanorma walkthrough (canonical example)

Developer side (metanorma CI): matrix over triplets — one `tebako press`
per triplet (native extensions compiled against the target runtime via
the mounted SDK) → standalones + per-triplet `.tfs` payloads → sign →
upload to `metanorma/metanorma` releases → commit `tpkg-registry.yaml`
→ bump `metanorma/homebrew-tap` formula.

User side:

```
# persona A (mac):
brew install metanorma/tap/metanorma && metanorma --version

# persona A (any OS, direct):
curl -LO .../metanorma-1.2.3-macos-arm64 && chmod +x ... && ./...

# persona B:
brew install tamatebako/tap/tebako        # or: curl -fsSL .../install.sh | sh
tebako add-registry tfs:github:metanorma/metanorma
tebako install metanorma@1.2.3            # payload + runtime resolved + shim
metanorma --version
tebako use metanorma@1.2.2                # instant rollback
```

## 6. Offline application bundles (`tebako bundle`)

Persona B's airgapped half (roadmap 82/83 — BSH's SCCM class): an
installer-facing tree composed ENTIRELY from the canonical published
artifacts, pre-positioned so the target machine may never see the
network.

The declarative configuration profile baked into the bundle
(`--profile`, spec 48 §1) and the signed package completion certificate
(`tebako bundle attest` / `tebako completion verify`, spec 48 §2) are
specified in spec 48; this section owns the bundle wire format.

```
tebako bundle <name[@ver]> --output <dir> [--also <name[@ver]>]... [--config <org.yaml>] [--archive tar.gz]
```

The two hard rules:

1. **Canonical bytes, never rebuilt.** Payloads and runtimes stage
   through the store's own machinery (registry resolution, sha256 +
   signature verification per the trust rules of §4) — the bundle is a
   PRE-SEEDED store, byte-identical with what the registries published.
2. **Configurability lives in the rendered `config.yaml`, never in
   rebuilt bytes.** The `--config` org overlay layers the spec 04
   `network:` block (proxy / tls_roots / extra_ca), per-engine runtime
   preferences, per-tool defaults, and extra registries over the
   builder's own config.

Layout (`<out>` is created by the verb; an occupied path is a named
usage error, exit 65 — a bundle never overwrites):

```
<out>/bin/          the platform's CLI tool set (tebako, tebako-shim,
                    tfs, tebako-pkg — copied from beside the running
                    exe; a partial set is a named error, exit 65)
<out>/home/         the staged TEBAKO_HOME, verbatim store grammar:
                    payloads/, runtimes/, registries/ caches, shims/,
                    config.yaml, journal.log
<out>/BUNDLE.yaml   the descriptor (schema_version 1): payload identity,
                    platform, tebako version, the staged runtimes, the
                    command list an installer materializes onto PATH, and
                    the additive `manifest:` pointer (`BUNDLE.files.yaml`)
<out>/BUNDLE.files.yaml
                    the per-file integrity manifest (schema_version 1):
                    every regular file with relative path + sha256 + size,
                    every symlink with its link target (see below)
```

Staging semantics:

- The payload installs through `tebako install`'s own path — the eager
  closure (dependencies, spawned-edge runtimes, spec 30/32) included.
- `--also <name[@ver]>` (repeatable) stages an EXTENSION SLICE (spec 03
  §2.8) into the same staging home through that same install path —
  registry resolution, verification, the closure; an unresolvable slice
  is a named error, never skipped — and pins the target in the shipped
  `config.yaml` in spec 07 §4's map form: `defaults: {<name>: {version:
  <resolved>, slices: [<slice>@<resolved>, …]}}`, one entry per `--also`
  IN CLI ORDER (the pin order is the dispatch mount order). The pin
  carries resolved versions, never bare names; the slices attach from
  the bundle's own store at dispatch — no day-1 fetch.
- The PRIMARY runtime is **warmed** through the same rule `tebako
  install` itself runs (§3.3): the payload's own `kind: language` edge
  resolves at stage time through the dispatch resolver (cache → pins →
  mirror → registries → default, spec 05 §2) against the bundle's
  injected environment, and a LAZY_SEEDING resolution is **sealed
  synchronously** (spec 39 §4's explicit-pre-stage rule — the same
  seal `tebako install <engine>` runs): a bundle that packed the seed
  descriptor with no image bytes would mount nothing on the sealed
  machine (the sealed-network proof caught exactly this).
- After staging, `runtimes:` in the shipped config is **re-pinned from
  the staged reality** (one pin per staged engine, newest line): the
  bundle's config never names a runtime it does not carry. An operator
  pin for an engine the bundle did not stage survives verbatim.
- Unix shims are rewritten to the bundle-relative
  `../../bin/tebako-shim` — the tree relocates as one piece; windows
  shims are byte copies and self-contained already.
- The whole tree stages under `<parent>/.bundle-staging-<pid>` and
  renames into place: a failed bundle never leaves a half-tree. The
  staging home is layout-stamped explicitly (`layout-version`) so the
  stamp is present regardless of process memoization.
- **Integrity manifest.** Bundle creation writes `BUNDLE.files.yaml`
  over the FINAL tree bytes (the descriptor is written first so it is
  hashed), excluding the manifest itself:

  ```yaml
  schema_version: 1
  files:
    - path: BUNDLE.yaml
      sha256: <64-hex>
      size: 123
    - path: home/shims/app
      symlink: ../../bin/tebako-shim
  ```

  Entries are sorted by relative path (forward slashes). Regular files
  carry `sha256` + `size`; symlinks carry `symlink` (the link target,
  never followed). The descriptor keeps `schema_version: 1` and adds
  the `manifest: BUNDLE.files.yaml` pointer.
- `--archive tar.gz` packs the tree next to itself under the stable
  top-level directory `<payload>-<version>/` with **deterministic
  bytes**: entries in sorted path order, mtime 0, uid/gid 0, gzip mtime
  0, files 0644 except the four `bin/` tools at 0755, symlinks preserved
  (they ARE the dispatch surface). The staged journal's build-time stamps
  are normalized to 0, and the wall-clock `created:` stamp of a
  SYNTHESIZED manifest mirror (producer `tebako-cli`) is normalized to
  the Unix epoch — canonical (embedded) manifests are never rewritten —
  so two bundles built from identical inputs pack byte-identically. The
  zip form is PLANNED (it lands with the windows installer templates);
  requesting it is a named error.

### 6.1 Offline verbs (`verify`, `install`, `diff`, `delta`, `upgrade`, `rollback`)

The air-gap guarantee (LOCKED): these verbs never construct a transport
or call a fetch path — they link no fetcher and perform no network-config
lookup (`TEBAKO_OFFLINE` is not required). They read only the bundle
source (a bundle directory or a `.tar.gz` archive) and the local
filesystem.

```
tebako bundle verify <dir-or-archive.tar.gz>
tebako bundle install <dir-or-archive.tar.gz> [--prefix <dir>] [--home <dir>] [--shim-bin <path>]
tebako bundle diff <old-bundle> <new-bundle> [--json]
tebako bundle delta <old-bundle> <new-bundle> --output <dir|archive> [--key <keyid> | --key-file <path>] [--pqc-key <keyid> | --pqc-key-file <path>] [--json]
tebako bundle upgrade <installed-prefix-or-home> <delta|bundle>
tebako bundle rollback <installed-prefix-or-home> [--json]
```

- **verify** — extracts a `.tar.gz` to a temp dir safely (rejects path
  traversal, absolute/prefixed entries, symlink escapes, and writes
  through a symlink), validates `BUNDLE.yaml` (schema 1 + manifest
  pointer) and `BUNDLE.files.yaml` (schema 1; every path safe, unique,
  not the manifest itself), checks every listed file (missing, extra,
  size mismatch, sha256 mismatch, symlink target mismatch → named
  errors), then verifies the staged store's own trust anchors: every
  `home/payloads/<name>/<ver>.tfs` against its `.tfs.sha256` sidecar
  and every runtime artifact (exe against the entry `sha256` marker,
  and every `.tfs`/`.dwarfs`/`.dll`/`.msi`/`.pkg` present against its
  `<file>.sha256` sidecar beside it). A runtime entry with no executable
  is a named integrity error. Success prints:
  `tebako bundle verify: OK — <n> files, payload <name> <version>, runtimes <k>`.
- **install** — verifies the bundle FIRST and installs only after verify
  passes; a failed verify touches nothing. `--prefix <dir>` lays down the
  full bundle tree (`bin/`, `home/`, `BUNDLE.yaml`, `BUNDLE.files.yaml`)
  via a sibling staging dir + rename; the relative shims resolve inside
  the installed prefix. An existing target is refused (no overwrite, no
  `--force`). `--home <dir>` populates a TEBAKO_HOME (new or existing):
  copies `home/` contents over the existing tree, atomically via
  staging + swap; shims are rewritten to point at `<prefix>/bin/tebako-shim`
  when `--prefix` is given, or at `--shim-bin <path>` when given; with
  neither, shims are skipped (existing shims preserved) and the outcome
  reports that shims need `--shim-bin`. With neither `--prefix` nor
  `--home`, `$TEBAKO_HOME` is the default `--home`; otherwise it is a
  named usage error. Every installed home's `journal.log` receives
  `event=bundle-installed name=… version=… mode=prefix|home files=… source=…`.
- **diff** — verifies both bundles (dir or archive) and reports per-file
  `added` / `removed` / `changed` by integrity-manifest sha256 (plus
  symlink target changes), and descriptor identity changes (payload
  name/version, platform, tebako version, per-engine runtime triples).
  `--json` emits the stable machine-readable document (banner on stderr):
  `schema_version: 1`, `old`/`new` identities, `added`/`removed`/`changed`
  path arrays, and an `identity` object with `payload_changed`,
  `platform_changed`, `tebako_changed`, `runtimes_added`,
  `runtimes_removed`, `runtimes_changed`.
- **delta** (spec 50) — a content-addressed, dual-signed delta between
  two verified bundles: only added/changed files travel (under
  `blobs/sha256/<sha>`), untouched entries are counted and never copied,
  `DELTA.yaml` binds the old and new bundle digests, and BOTH signature
  arms (classical + PQC) are mandatory. `--output` is a directory or a
  `.tar.gz` file.
- **upgrade** — takes a full bundle OR a delta (spec 50). It verifies
  the source, detects the target layout (an installed prefix carrying
  `BUNDLE.yaml` + manifest, or a TEBAKO_HOME store carrying `config.yaml`
  / `payloads/` / `runtimes/` / `shims/`), and fails with a named usage
  error for anything else. A delta first verifies both signature arms
  and its blobs, then requires the installed bundle digest to equal the
  delta's `base` digest (a named **base digest mismatch**, 70, else);
  the installed digest is the prefix's integrity-manifest digest or the
  home's `bundle-state.yaml`. It compares content-addressed against the
  installed files, stages all new bytes beside the target, snapshots
  every replaced/removed file for rollback, and swaps by rename
  (unchanged files are preserved untouched; `journal.log` is
  append-only — never replaced). The upgrade appends
  `event=bundle-upgrade name=… version=… mode=prefix|home
  via=delta|bundle added=… changed=… unchanged=… removed=… source=…`.
  For an installed prefix, files in the old manifest absent from the
  new one are removed and `BUNDLE.files.yaml` is updated. For a home
  layout, shims are preserved as-is (missing shims are noted, not
  guessed), removal is not attempted (no old manifest), and
  `bundle-state.yaml` records the installed bundle digest.
- **rollback** (spec 50) — restores the previous snapshot the last
  upgrade recorded
  (`<parent>/.tebako-bundle-rollback-<name>/state.yaml` + content-
  addressed blobs), journaling `event=bundle-rollback name=… version=…
  mode=prefix|home restored=… removed=…`. No recorded snapshot is a
  named error (65); a snapshot recorded for a different installed bundle
  is refused (70); the snapshot is consumed once.

Exit codes / named errors (bundle surface):

| Condition | Code | Named error class |
|---|---|---|
| Malformed bundle descriptor / manifest schema, unsafe path, unsupported archive form, occupied install target, missing target flags, unknown upgrade layout | 65 | usage/authoring error |
| Tampered or incomplete bundle: missing/extra file, size or sha256 mismatch, symlink mismatch, trust-anchor missing/malformed/mismatch, runtime entry without executable, extraction traversal/absolute/symlink escape | 70 | integrity error |
| Filesystem I/O failure during verify/install/upgrade (unreadable source, rename/copy failure) | 74 | I/O error |
| Fetch/resolution failure during bundle creation | install/resolve code | existing install surface |
| Delta base digest mismatch, delta/rollback blob or digest mismatch | 70 | integrity error |
| Unsigned delta, missing/tampered/untrusted arm, classical-only key for a delta | 71 | signature error |
| No recorded rollback snapshot; malformed delta/rollback state | 65 | usage/authoring error |

Bundles build for the HOST platform only — a cross-target bundle is the
per-platform CI leg's output, not a flag. The installer's side: drop the
tree, point `TEBAKO_HOME` at `home/` (or relocate its contents into the
user store), put `bin/` + `home/shims/` on PATH. Trust verification
happened at stage time; the target machine can additionally re-verify the
carried bundle offline with `tebako bundle verify` (integrity manifest +
staged-store trust anchors) and install it with `tebako bundle install`.

### 6.2 Air-gap updates: delta, rollback and offline advisory refresh (spec 50)

The normative contract lives in spec 50; this is the operator's walk.

**Ship a minimal signed update.** On a connected builder, produce the
v1 and v2 bundles, then the delta between them with a dual-mode signing
key (classical + PQC arms are both mandatory):

```
tebako bundle delta app-1.0/ app-2.0/ --output app-1.0-to-2.0/ \
       --key <dual-mode-keyid>
# or --output app-1.0-to-2.0.tar.gz for one carry-in file
```

The delta carries only the changed files (content-addressed under
`blobs/sha256/`) and the target's integrity manifest; `DELTA.yaml` binds
the old and new bundle digests and records both signature arms.

**Carry it across the air gap.** Copy the delta directory (or its
`.tar.gz`) onto removable media beside the provenance/VEX refresh
bundle: `tebako advisory bundle --max-age 30 --out advisory-YYYYMMDD/
--key <keyid>` (see below). No network is used by any of these verbs;
`TEBAKO_OFFLINE=1` is always safe.

**Apply it on the isolated host** (the bundle or TEBAKO_HOME installed
for v1):

```
tebako bundle upgrade /opt/app app-1.0-to-2.0/      # or the .tar.gz
```

The upgrade verifies both arms and every blob, refuses by name if the
installed bundle's digest is not the delta's base (70, `base digest
mismatch`), then stages and swaps the changed files atomically and
journals `event=bundle-upgrade … via=delta`. Untouched files are never
rewritten. Every upgrade records a rollback snapshot beside the
installed target (`<parent>/.tebako-bundle-rollback-<name>/`).

**Undo it** if the update must be reversed:

```
tebako bundle rollback /opt/app
```

The previous snapshot is restored (every file verified against its
recorded digest, swapped by rename), the journal records
`event=bundle-rollback`, and the snapshot is consumed. A host with no
recorded snapshot refuses by name (65).

**Refresh advisories offline.** Compose a portable advisory snapshot
bundle on the connected side — the ledger snapshot, OpenVEX for the
installed set, the inventory it was derived against, signed, with a
freshness window — then apply it on the isolated host:

```
tebako advisory bundle --ledger seen-cve-ledger.yaml --max-age 30 \
       --out advisory-YYYYMMDD/ --key <keyid>
# carry across ...
tebako advisory apply advisory-YYYYMMDD/ --offline
tebako advisory verify --max-age 30      # OK, or exit 84 when stale
tebako audit --max-age 30                # the audit gate: exit 84 when stale
```

`advisory bundle` reads the installed payloads from `$TEBAKO_HOME` (or a
supplied `--sbom`) and derives `vex.json` with the compliance bundle's
one mechanical derivation; `apply` re-verifies digests, signatures and
the derivation, refuses a bundle past its window by name (84), and
replaces `$TEBAKO_HOME/advisories/` atomically (journaling
`event=advisory-applied`). Freshness is measured from the snapshot's
`generated_at`, so courier delay eats into the window. An absent
snapshot where a freshness gate requires it is the same named 84
refusal.

## 7. Installer packages (MSI / pkg) — roadmap 83

The OS-native installer is a CONTAINER over already-published bytes, for
the audience a curl|sh or a brew tap does not reach (managed fleets,
MDM/SCCM/Jamf, first-run-warn-free downloads). Two orthogonal axes:

**WHO ships (identity).** The same parameterized templates
(`templates/installers/`) serve the tebako system installer (Case A — the
tamatebako identity) and a client product (Case B — packed-mn class — the
client's own Azure Trusted Signing account, Apple Developer ID
certificates, and OpenPGP key; no tamatebako identity leaks into a client
product). Every installer carries THREE independently verified signature
surfaces: the container (Authenticode / Developer ID Installer), the
binaries inside (the release's already-signed exes), and the tebako-plane
payload signatures for any staged content (spec 09).

**WHAT ships (content shape).**

| Shape | Content | Network at install | Network at first run | For |
|---|---|---|---|---|
| Tool-only | the 4 PATH tools (tebako, tebako-shim, tfs, tebako-pkg), signed | — | per-use (runtimes/payloads) | **tebako the system** |
| Fat exe | self-contained preset (runtime as a slot) | — | — | single-runtime apps only |
| Bundle | §6's pre-seeded store inside the container | — | — | **apps with spawned-runtime edges (metanorma)** |
| Web bootstrapper | container that runs `tebako install` post-install | required | — | online convenience |

A fat exe cannot carry spawned runtimes (metanorma spawns java + python
as SEPARATE runtimes; no exe slot carries them) — the bundle is the
installer content for serious apps. The system installer needs no
fat/lean decision at all: the tool ships no payloads by construction.

The **web bootstrapper** mechanism (one template hook, both containers):
the publisher binds `BOOTSTRAP_REGISTRY` + `BOOTSTRAP_PAYLOADS` at
container build; the installer then (1) lays down the `bin/` + `home/`
bundle layout with the `home/shims/` store-grammar marker (spec 05 §3.1 —
the machine-scope store resolves zero-config), (2) installs a
self-locating, idempotent, user-re-runnable `bootstrap-seed` script at the
install root, (3) runs it once, post-install, DETACHED from the install
hook — installer script budgets must never kill a network prefetch
(PackageKit kills a post-install script that overruns its budget); the
seed logs to `home/seed.log`, never inherits a working directory (the
install sandbox's cwd is torn down at completion), and an offline
machine's failed seed never rolls back the tools install — and (4) puts
`home/shims` on PATH beside `bin/`. The CI rehearsal POLLS for the seed's
effects (registry registered, payloads cached — detached effects land
asynchronously) AND for the seed's completion marker in `home/seed.log`:
the dependency closure's spawned runtimes land during the install step,
so the effects alone do not prove the warm finished — a dispatch that
races the warm hits the root-held runtime install locks. A broken seed
fails the leg, never a user machine. The timeout forensics name the
seed's state (tebako#1147): process alive/dead, the home's locks, and
the egress's anonymous api.github.com budget — a throttle-stalled seed
is named THROTTLE-STALLED, never a bare timeout.

The optional third knob `BOOTSTRAP_WARM` (a subset of
`BOOTSTRAP_PAYLOADS`, default empty) makes the seed dispatch each named
shim once at install time: the payload's RUNTIME downloads into the
shared home as the install user (root / SYSTEM). The shared home is
root-owned, so an un-warmed first user dispatch cannot write the runtime
download into it — warming is what makes the machine-scope home complete
(after a warm, a user's dispatch is read-only: payload + runtime cached,
the registry refresh degrades to spec 05 §4's loud stale-serve, the
journal write is best-effort). Warm only bounded, print-and-exit
entrypoints — the seed runs no timeout; with the seed detached a hung
warm can never stall the install itself, but it leaves the home
incomplete, so the bounded-entrypoint rule stands.

The locked rules:

1. **Containers ship signed-only.** The MSI ships exactly when spec 34's
   `WINDOWS_SIGNING_ENABLED` armed the pipeline (Azure Artifact Signing
   signs MSI natively); the pkg ships exactly when spec 31 §5a's
   `APPLE_INSTALLER_SIGNING_ENABLED` AND §5's `APPLE_SIGNING_ENABLED` are
   both armed (a signed-but-unnotarized pkg never ships). Unsigned-first
   (invariant 7) continues to cover the loose binaries; an unsigned
   installer CONTAINER is a trap for exactly the audience containers
   serve, so the legs build + rehearse it always (the template's CI
   signal) and ship it never-unarmed.
2. **Container content = the release's own bytes.** The legs download
   this release's tools back from the release and verify each against
   the platform leg's sign-then-hash fragments before wrapping — a
   corrupted or stale input fails the leg, named.
3. **Sign-then-hash extends to containers** (spec 34 §1.3): the
   installer fragments hash the FINAL signed container bytes; the leg's
   own publish invocation writes their `.sha256` sidecars and shards
   (the consumer-derived index carries them in `installers`)
   like any other released part, and spec 09's release signing
   covers them (one .asc per container).
4. **Install rehearsal is the ship gate, always**: msiexec install → the
   installed `tebako --version` runs → uninstall clean; `installer -pkg`
   → payload lands + `/etc/paths.d` entry written → the installed tool
   runs. A broken template fails the leg, never a user machine.
5. Per-machine install root only (`Program Files\<product>`,
   `/opt/<product>`); per-user state (the `~/.tebako` store, shims)
   stays per-user — the installers install NO user-scope files. PATH
   lands system-wide (MSI Environment row / `/etc/paths.d`), removed on
   uninstall.
6. winget/scoop (roadmap 28's §3.4) ride the MSI asset; brew and
   install.sh stay the developer paths. No channel forks the binaries —
   every channel ships the SAME signed bytes.

The bundle and tool-only shapes install the same on-disk layout:
`<root>\bin\<tools>` beside `<root>\home\` (the pre-seeded store, empty
for tool-only), with `<root>\home\shims` added to PATH. Home discovery is
spec 05 §3.1's: the installed tools resolve the bundle's `home` by the
bundle-sibling tier with zero configuration, and a read-only install root
(Program Files, /opt) still runs — the per-user `TEBAKO_HOME` override
remains the escape for writable-state needs.

## 8. Implementation gaps (roadmap 28)

- ~~`tpkg-registry.yaml` fetch/listing (the resolver tail of item 07)~~ —
  SHIPPED (28.1): the registry model + resolution in tebako-resolve and
  `tebako add-registry | list-registries | install | uninstall` in
  tebako-cli (ref + nickname forms, declarative triplet selection,
  registry sha256 pins, OpenPGP verification of signed entries, the
  v1-legacy unsigned warn, audit journal).
- ~~the dispatch-time registry cache~~ — SHIPPED (33): the shim resolves
  every registry form at dispatch behind
  `~/.tebako/registries/<sha>.yaml` (24 h TTL), `tebako
  update-registries`, `TEBAKO_OFFLINE` = cache-or-named-error; a stale
  cache + a failed refresh serves the stale bytes loud (stderr +
  journal — spec 05 §4, roadmap 86), never a hard error while a cache
  exists.
- ~~`tebako publish` helper~~ — SHIPPED (41): press-output payloads →
  optional sign (per-artifact `<artifact>.asc`, the `<keyid, asc>`
  registry pin) → upload to the referenced GitHub release (in-process
  HTTP; file:// mirrors for rehearsal/tests) → `tpkg-registry.yaml`
  upsert → tap formula render from the vendored template → built-in
  clean-cache `tebako install` proof. The proof home inherits the
  publisher's registered registries AND its `runtimes:` preferences
  (spec 30: the install pre-stages `kind: runtime` edges; a pref-less
  edge on a non-default engine line can never resolve). The
  GitLab/Bitbucket write legs are their adapters' milestone.
  **(Additive, 2026-10-07, tebako#711):** publish also uploads a
  per-artifact `.sha256` sidecar (the `"<sha256>  <name>"` line — the
  sidecar-era convention) beside every payload artifact, and closes
  with a per-row pin verification pass: every row the registry write
  just pinned is read back from the release's derived download URL (or
  the `--upload-mirror` directory) — the served `.sha256` sidecar must
  name the row's pin and a pinned blksum sidecar's served bytes must
  hash to the pin. The pass runs even under `--skip-verify` (tiny
  sidecar reads, never the artifacts); a desync fails the publish with
  a named error (exit 69) listing every desynced row, so a release ↔
  registry desync never ships silently.
- `tamatebako/homebrew-tap` formula + the app-tap template (the template
  is vendored and rendered by `tebako publish --tap`; the tap repos
  themselves stay manual).
- `install.sh` + its own CI verification.
- Docs pages (tebako.org, post-gate) mirroring §5 per audience.
- Inner-loop gaps (issue #1462, §3.8): the dev loop re-presses with the
  plain press (the incremental CDC/delta press, tebako#1445, is the
  follow-up that can reach the ≤ 2 s warm-cycle target — the per-cycle
  `dev: press <n> ms, run <m> ms` print makes the current cost visible);
  `tebako repl <engine>` loads the runtime's env image (stdlib +
  runtime gems) but does not mount a project payload's image beside the
  REPL, so a project's vendored gems are reachable by running the
  payload (`tebako run` / `tebako dev`), not from the REPL yet. The
  debugger plumbing (argv/env, `--print`, `--attach`) is exercised by
  the registry test; the interactive breakpoint walkthrough is a
  documented workflow (`docs/dev-loop.md`), not a CI-gated suite (a
  debugger is not a CI dependency).

## 9. Desktop applications: the update channel and in-place self-update (SHIPPED, issue #1456)

A pressed desktop package locates itself through `TEBAKO_PACKAGE_PATH`
(spec 17 §2.4) and is the target a self-updater replaces. This section
fixes the channel document, the delta, the update verb, and the
rollback; the owner module is `crates/tebako-cli/src/desktop_update.rs`
and the schema card is `docs/spec/schemas/desktop-channel.yaml`.
`docs/desktop-self-update.md` is the operator guide.

```
tebako self-update [--package <path>] --channel <path|file://|https://>
                   [--check] [--json]
tebako self-update [--package <path>] --rollback [--json]
```

- **The lane.** `--package` names the pressed package; it defaults to
  `TEBAKO_PACKAGE_PATH` (an empty or absent value is the named usage
  refusal 64). The desktop lane owns `--package`, `--channel`,
  `--check`, `--rollback`; the tool-set lane (§3.5) owns `--version`,
  `--from`, `--prefix`; the two never combine (64). There is no default
  channel: an update without `--channel` is the named usage refusal 64.

- **The channel document** (`channel.yaml`, `channel_schema: 1`) is a
  signed, content-addressed YAML document served beside its
  `.sha256` sidecar (the transport anchor) and its detached arms
  (`channel.yaml.asc`, `channel.yaml.pqc.asc`, spec 09 §5b — every
  present arm is verified through the trusted keyring;
  `TEBAKO_REQUIRE_SIGNED=1` or the channel's own `require_signed: true`
  refuses an unsigned document). It names the payload, the platform
  triplet, an optional `expires_at` (a channel consulted after it is
  the named 70 refusal) and an optional `min_version` (an install below
  it is the named 64 refusal naming the reinstall), and one row per
  release: `version`, the full package asset (`asset`, `sha256`,
  `size`), an optional delta row (`from`, `asset`, `sha256`, `size`),
  `yanked` (skipped by selection) and `signed` (the declared arms — a
  declared arm that is absent is the named 71 refusal).

- **Selection.** The installed `(name, version)` is read from the
  package's own type-2 manifest block. A channel serving another
  payload or another platform is refused by name (64) — a package is
  never updated from another application's channel. The newest
  non-yanked release strictly newer than the installed version is the
  candidate (`tebako scenario::version_cmp`: numeric segments, missing
  segment = 0); no candidate is exit 0 with `"current"`.

- **The delta.** When the candidate row carries a delta whose `from` is
  the installed version, the delta is fetched instead of the full
  package. The delta is a deterministic single-file container
  (`TEBAKO-PDELTA-1\n`, a u32le manifest length, the `PACKAGE-DELTA.yaml`
  manifest, then the carried blobs in manifest order) between two
  package files: a gear-hash content-defined chunking (`gear-1`, min
  8192, max 65536, mask_bits 14) over the base and target, where a
  target chunk whose digest already occurs in the base is referenced by
  content address and its bytes never travel — only the changed chunks
  are carried (`blobs`). The applier re-chunks the installed file, must
  find the base digest/size the manifest pins (a different base is the
  named 70 refusal), reconstructs the target chunk by chunk, and
  requires the result to hash to `target.sha256` at `target.size` (70
  otherwise). Any container shape violation (wrong magic, wrong
  `package_delta_schema`, a foreign chunker table, a truncated or
  trailing-bytes container) is the named 64 refusal; a blob whose bytes
  do not hash to its name is 70.

- **Verification (both lanes, the same code path).** Every asset —
  the delta container or the full package — is fetched with its
  `.sha256` sidecar (missing sidecar = 70, mismatch = 70), its digest
  and size must equal the digest and size the channel row pins (a
  channel/asset desync is 70), and every present signature arm is
  verified through `tebako keys`' trusted keyring: an invalid arm is
  71, an untrusted signer is 72, a declared arm that is absent is 71.
  The candidate bytes must additionally hash to the candidate row's
  `package.sha256`/`size` and carry a package manifest naming the
  channel's payload at the candidate version (65 otherwise). Every
  refusal leaves the installed package untouched.

- **Atomic replace.** The verified bytes stage beside the package
  (`<package>.tebako-new-<pid>`, mode 0755, read back and re-hashed),
  the installed file renames to `<package>.tebako-prev`, and the staged
  file renames over the package name. A failure at either rename
  restores the previous file and removes the staging file. The previous
  package's digest is recorded in `<package>.tebako-prev.sha256`.
  Journal: `event=self-update-package name=… version=… from=… via=delta|full
  package=… prev=… transferred=… full_size=… signer=… channel=…`; the
  `current` outcome journals `event=self-update-package … outcome=current`.

- **Rollback.** `--rollback` restores `<package>.tebako-prev` over the
  package by staging a copy and renaming (byte-identical), verifies the
  digest against the recorded `<package>.tebako-prev.sha256` (a changed
  snapshot is 70), and consumes the snapshot — a second rollback is the
  named 64 refusal `no recorded previous package`. It reads no channel
  and works under `TEBAKO_OFFLINE=1`. Journal:
  `event=self-update-rollback name=… version=… package=… restored=… sha256=…`.

- **`--check`** performs the channel fetch, the signature verification
  and the selection, reports the candidate (`available`, `via`) and
  mutates nothing: no asset fetch, no staging file, no snapshot, no
  journal line (the `transferred` bytes are the channel document and
  its sidecars alone).

- **`--json`** prints one `self_update_schema: 1` document —
  `action` (`update` | `check` | `rollback` | `tools`), `package`,
  `name`, `platform`, `installed`, `available`, `updated`, `via`,
  `transferred_bytes`, `full_size`, `previous`, `signer`, `channel`,
  `note`.

- **Publisher side.**

  ```
  tebako channel build <out-dir> --platform <triplet> --package <file>...
        [--key <keyid>|--key-file <path>] [--pqc-key <keyid>|--pqc-key-file <path>]
        [--expires <rfc3339>] [--min-version <v>] [--require-signed] [--json]
  ```

  copies each package asset into the channel directory, writes its
  `.sha256` sidecar, signs every asset with the one signing lane
  (`tebako-pkg::sign`, both arms on a dual-mode key), builds and signs
  a delta between consecutive releases, then writes, sidecars and signs
  `channel.yaml` (the document records the declared arms of every
  row). `--json` prints one `channel_build_schema: 1` document.

**PLANNED** (recorded so the gap is explicit): a delta chain across
skipped releases (a delta only applies from the exact installed version
— an older install takes the full package); multi-platform channels
(one platform per channel document today).

**Relationship to the other specs.** §3.5 owns the tool-set
`self-update` the same verb carries; spec 09 §5b/§5c owns the dual-arm
wire form the channel's assets and document use; spec 17 §2.4 owns
`TEBAKO_PACKAGE_PATH`; spec 50 §2 owns the air-gap bundle delta (a
different owner, a different document); spec 54 §4 owns the OS-native
installer containers desktop packages ship through.
