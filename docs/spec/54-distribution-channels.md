# 54 — Distribution prominence: catalog search, the press GitHub Action, and channel templates

**Status: SHIPPED** (this PR; tebako#1428). Owner modules:
`crates/tebako-cli/src/search.rs` (`tebako search`), `action.yml` +
`ci/press-action/` (the composite action), `templates/github-actions/`
(reusable workflow + per-engine workflows), `packaging/` (nix, winget,
Scoop, deb, rpm templates) and `docs/distribution-channels.md` (the
operator guide). Site-side artifacts (`llms.txt`, the markdown
endpoints, JSON-LD, the catalog page) are owned by the site repository
and are out of scope here.

## 1. The property

Adoption in 2027 comes from being trivial to install in the places
developers already are, and from being findable. This spec fixes the
parts of that which the product repository owns:

- **Discovery is a client over published documents** — never a search
  service, never a default host (spec 04 §2's no-default-service law).
- **The CI step is one action** — press + sidecar + sign + provenance,
  bound to a published release, with reusable workflow templates for the
  three payload engines.
- **Every extra channel is a template over the SAME release artifacts**
  — no channel rebuilds, wraps or forks a binary; each channel's
  integrity is a digest the release already publishes.

## 2. `tebako search` (catalog reachability)

```
tebako search <term>... [--registry <path-or-ref>]... [--json]
```

- **Sources.** With no `--registry`, every registry registered in
  `~/.tebako/config.yaml` (the book, spec 37 §2); with `--registry`, the
  named documents only (a local path, a `file://` URL, or any spec 04 §2
  registry reference). There is no built-in source: a machine with an
  empty book is the named error (exit 69) naming `tebako setup` and
  `tebako add-registry`.
- **Read path.** Each source is read through the dispatch-time registry
  cache (`tebako-shim::regcache::registry_for`, spec 05 §4): fresh cache
  → no fetch, stale cache → fetch, `TEBAKO_OFFLINE=1` / air-gap →
  cache-or-named-error. The verb never links a second fetch path.
- **What is searched.** Every `payloads:` row of each document — name,
  kind, engine, implementation, entrypoint names, version strings — and
  every `packages:` row (the registry-of-registries axis, spec 04 §2a) —
  name, kind, summary.
- **Matching.** Case-insensitive substring; a term matches a row when it
  matches ANY field; a row matches when EVERY term matches (AND across
  terms, OR across fields). A term matching nothing excludes the row.
- **Ranking.** Exact name (100) > name prefix (80) > name substring
  (60) > exact entrypoint (50) > entrypoint substring (40) > kind /
  engine / implementation (30) > version (25) > catalog summary (20);
  ties break by name, then source. The output is deterministic.
- **No chase.** A `packages:` row is rendered as a catalog entry naming
  the registry reference it points at. `tebako install <name>` performs
  the one-hop chase (spec 04 §2a) itself; search never fetches a
  feedstock registry the book does not already read.
- **Soft hops, never silence.** A source that cannot be read is a
  warning (`warning: <source>: <reason>` in the human form; the
  `warnings` array in JSON) and the remaining sources still answer. When
  NO source could be read, the first failure's code is the named error.
- **Verdict.** Exit 0 for a completed search, with or without matches
  (`no payload matches '<terms>' in <n> catalog source(s)` says which).
  Usage errors are 64; the empty-book error is 69.
- **Human form.** One line per payload hit —
  `<name> (<kind>): [engine <e> [(<impl>)] ]versions <v,…> [default <v>]
  [entrypoints: <e,…>]  <- <source>` — then, when any `packages:` rows
  matched, a `catalog entries (each names the registry that serves it):`
  block, then the `next: tebako install <name>@<version>` steer. The
  human line caps its two long lists at six entries (`… (+N more)`): the
  versions list, and the entrypoint list — the latter is rendered only
  when the terms matched an entrypoint (a flagship app declares dozens of
  command names). The `--json` document always carries the full lists.
- **Machine form (`--json`, banner on stderr):**

```json
{
  "search_schema": 1,
  "terms": ["metanorma"],
  "sources": ["tfs:github:tebako-packages/registry"],
  "warnings": [{"source": "…", "reason": "…"}],
  "results": [{
    "name": "metanorma", "kind": "app", "engine": null,
    "implementation": null, "versions": ["1.16.9"], "default": "1.16.9",
    "entrypoints": ["metanorma"], "source": "…",
    "matched": ["name"], "score": 100
  }],
  "catalog": [{
    "name": "hello", "kind": "toolkit", "summary": "GNU hello",
    "registry": "tfs:github:tebako-packages/hello", "source": "…",
    "matched": ["summary"], "score": 20
  }]
}
```

`search` joins the completion grammar (`--registry`, `--json`).

## 3. The press GitHub Action

**`action.yml` at the product repository root** — a composite action
that turns a payload repository's build into release-ready, signed,
attested artifacts in one step.

- **Install.** The step runs `ci/press-action/install-cli.sh`: the five
  tool binaries plus the preload shim for the runner's platform from the
  named release, EVERY asset verified against its own `<asset>.sha256`
  sidecar before anything is installed. A missing sidecar, a digest
  mismatch, a missing asset or an unsupported host is a named failure and
  installs nothing; a release that predates the preload asset warns
  loudly and installs the binaries (spec 16 §3.2a). The version defaults
  to the action's own ref when that ref is a `v*` tag, else the latest
  release — so `uses: tamatebako/tebako@v2.8.113` pins the CLI to the
  same release.
- **Press.** `ci/press-action/press.sh` runs `tebako press` with the
  action's inputs (`recipe`, else `root`/`entry`/`engine`; plus
  `output`, `platform`, `mode`, `format`, `extra-args`). A recipe and
  `root`/`entry`/`engine` together is a named refusal (the CLI's own
  rule). The step captures the CLI's `Created tebako package at "<path>"`
  announcement, and writes the per-asset sidecar beside the artifact in
  the release's own grammar (`<digest>  <basename>`).
- **Sign.** With `signing-key-file`, `ci/press-action/sign.sh` runs
  `tebako sign --no-sums` over the artifact AND its sidecar: the
  classical `.asc` arm and the PQC arm the profile selects
  (`.pqc.asc` / `.ml-dsa87.asc`) for each. A passphrase-protected key
  reads its passphrase from the environment source `tebako sign`
  already honors (`TEBAKO_SIGNING_KEY_PASSPHRASE` /
  `TEBAKO_SIGNING_KEY_PASSPHRASE_FILE`).
- **Attest.** With `attest: true` (the default) the action records SLSA
  build provenance over the artifact and its sidecar
  (`actions/attest-build-provenance`). The calling job needs
  `id-token: write` and `attestations: write`; a composite action cannot
  grant them.
- **Outputs:** `artifact`, `sha256`, `sidecar`, `signature`,
  `pqc-signature`, `sidecar-signature`.
- **Reusable workflow templates** (`templates/github-actions/`):
  `press-payload.yml` (reusable `workflow_call` with a runner matrix and
  secret-driven signing keys) and one complete standalone workflow per
  engine — `ruby-payload.yml`, `python-payload.yml`, `node-payload.yml`.
  Third-party actions are pinned by commit SHA; the product action is
  pinned by release tag.
- **No publishing inside the action.** Uploading to a release, a
  registry, a tap or a system channel is the caller's step — the action's
  contract ends at the artifact and its trust anchors.

## 4. Channel templates

`packaging/` carries one template per channel, all bound from values the
release already publishes (the per-asset `.sha256` sidecars; the MSI's
`ProductCode` for winget). The placeholder grammar is the tap template's
(`@@NAME@@`, verbatim, never `{{ }}` or `${}`). `packaging/README.md` is
the placeholder table; `docs/distribution-channels.md` is the operator
guide.

| channel | template | binds |
|---|---|---|
| Nix | `packaging/nix/flake.nix.template` | version + per-system `fetchurl` sha256 pins (release `linux-gnu-*` with autoPatchelfHook on Linux, `macos-*` on Darwin) + the preload shim |
| winget | `packaging/winget/tamatebako.tebako{,.installer,.locale.en-US}.yaml.template` | version, tag, the release MSI's sha256 and ProductCode; `InstallerType: wix` |
| Scoop | `packaging/scoop/tebako.json.template` | version, tag, one hash per tool asset for x64 and arm64 |
| Debian | `packaging/deb/control.template` + `packaging/deb/build-deb.sh` | version, arch, installed size; the script renders the control file and builds with `dpkg-deb` |
| RPM | `packaging/rpm/tebako.spec.template` | version; the five tools and `libtfs_preload.so` under `%{_bindir}` |
| desktop payload (pkg / MSI / deb) | `packaging/desktop/templates/{macos,windows,deb}/` + `packaging/desktop/build-desktop-installers.sh` (spec 16 §9) | the pressed package itself: `/Applications/<Name>.app` (pkg), `%ProgramFiles%\<Name>\bin` (MSI), `/opt/<id>` + a `.desktop` entry (deb); `--dry-run` renders every template and the build plan without invoking pkgbuild / wix / dpkg-deb |

Laws the templates obey:

- **Same artifacts.** Every template installs the release's own binaries
  into the same flat `bin/` layout (five tools + the preload library
  beside `tfs`). No channel rebuilds, wraps or patches a binary.
- **No hand-computed digests.** Every `sha256` slot is the value the
  release's `<asset>.sha256` sidecar pins; a missing sidecar is a named
  refusal, never a placeholder digest. `packaging/README.md` shows the
  fetch loop.
- **Build-time tooling only.** `dpkg-deb`, `rpmbuild`, `rpmsign`,
  `apt-ftparchive`, `createrepo_c` are CI-side tools; nothing they
  produce ships inside tebako (spec 00 invariant 1).
- **Verification.** winget validates the manifest (`winget validate`) and
  checks `InstallerSha256`; Scoop checks every `hash`; Nix rejects a
  mismatched fixed-output hash; the deb/rpm repositories are signed at
  the index level (`InRelease` / signed `repomd.xml`). The operator guide
  carries each channel's publication steps and its verification gate.

**PLANNED** (recorded here so the gap is explicit, not silent): the
release CI wiring that runs `packaging/desktop/build-desktop-installers.sh`
for a desktop payload on the macOS / Windows / Linux runners (the
scripts and their dry-run rehearsal ship; no workflow leg invokes them
yet — spec 16 §9); a pure-Rust `tebako packaging apt|rpm index` verb generating the apt
`Packages`/`Release` and the dnf `repomd.xml` metadata in-process (the
no-shell-outs answer to the external metadata tools); the published
`deb`/`rpm` repositories; the `tamatebako/tebako-nix` flake repository;
the winget and Scoop upstream submissions; `snap`, `flatpak` and `choco`
manifest templates.

## 5. Relationship to the other specs

- **spec 04 §2/§2a** — the registry document and the
  registry-of-registries; §2's no-default-service law is what makes
  `tebako search` a client over published documents.
- **spec 05 §4** — the dispatch-time registry cache `search` reads
  through (TTL, stale-serve, `TEBAKO_OFFLINE`).
- **spec 09 §2/§5b/§5c** — per-asset `.sha256` sidecars, the detached
  signature arms, and the PQC-only policy the action's signing step
  honors.
- **spec 15 §4** — the info surface (`tebako info --remote`) search
  complements.
- **spec 16 §3** — the channel map, per-channel trust, and the
  preload-shim install-lane rule the templates obey.
- **spec 37 §6** — the official catalog seed (`tebako setup`) the empty
  book error names.
