# Distribution channels

How tebako — the CLI and the payloads it presses — reaches the places
developers already install software from, and how each channel's
integrity is verified. Normative text: spec 54 (§2 catalog search, §3
the press GitHub Action, §4 channel templates). Channel semantics for the
destination directories live in spec 16.

## The channel map

| channel | install | verified by |
|---|---|---|
| release assets | download `tebako-<v>-<platform>` from the release | per-asset `.sha256` sidecar; `.asc` / `.pqc.asc` when signed; `gh attestation verify` |
| curl \| sh | `curl -fsSL https://tebako.org/install.sh \| sh` | sha256 verified before anything is installed |
| Homebrew | `brew install tamatebako/tap/tebako` | sha256 in the formula |
| Nix | `nix profile install github:tamatebako/tebako-nix` (template: `packaging/nix/`) | `fetchurl` sha256 pins |
| winget | `winget install tamatebako.tebako` (template: `packaging/winget/`) | `InstallerSha256` against the release MSI |
| Scoop | `scoop install tebako` (template: `packaging/scoop/`) | `hash` per URL |
| deb (apt repo) | `apt-get install tebako` from the signed repo (template: `packaging/deb/`) | signed `Release`/`InRelease`, `.deb` digests |
| rpm (dnf repo) | `dnf install tebako` from the signed repo (template: `packaging/rpm/`) | signed `repomd.xml`, package digests |
| OCI | `tebako` OCI distribution (spec 38) | digest-pinned manifest + signature arms |
| GitHub Action | `uses: tamatebako/tebako@v2.x` in a payload repo | the action's own sha256-verified install; SLSA provenance over the pressed artifact |

Every channel installs the SAME five binaries (`tebako`, `tfs`,
`tebako-pkg`, `tebako-shim`, `tebako-bootstrap`) plus the preload shim
library beside `tfs` (spec 16 §3.2a). No channel forks the binaries.

## Install the CLI

```console
$ curl -fsSL https://tebako.org/install.sh | sh   # macOS + Linux, sha256-verified
$ brew install tamatebako/tap/tebako              # macOS + Linuxbrew
```

The remaining channels carry templates in `packaging/` and one
publishing step each (the winget and Scoop submissions, the flake
repository, the signed apt and dnf repositories — see "What is not
shipped yet"): `winget install tamatebako.tebako`,
`scoop install tebako`,
`nix profile install github:tamatebako/tebako-nix`,
`apt-get install tebako`, `dnf install tebako`.

Then, once per machine (per user):

```console
$ tebako setup                     # seed the official payload catalog (user-removable)
$ tebako search hello              # the catalog is a static document, never a service
$ tebako install hello             # payload + runtime resolved, shim registered
$ hello --version
```

`tebako setup` writes one authored, user-removable entry into
`~/.tebako/config.yaml`; a from-source `tebako` that never ran setup
ships zero registries (spec 37 §6). The store stays in `~/.tebako` on
every channel — no channel installs as root or writes outside
`~/.tebako`, `~/.local/bin` and the managed shell block (spec 16 §4).

## Verify before you install

Every release object carries a per-asset `.sha256` sidecar (the trust
anchor, spec 09 §2) and, for signed objects, detached `.asc` and
`.pqc.asc` arms. Verify a downloaded asset:

```console
$ shasum -a 256 -c tebako-2.8.113-macos-arm64.sha256      # or: sha256sum -c …
tebako-2.8.113-macos-arm64: OK

$ tebako-verify signature --keyring tamatebako.asc \
    tebako-2.8.113-macos-arm64 tebako-2.8.113-macos-arm64.asc

$ gh attestation verify tebako-2.8.113-macos-arm64.sha256 --repo tamatebako/tebako
```

`tebako-verify` is the standalone offline verifier (spec 49): no store,
no network, no shell-outs, exit 0 verified / 71 signature / 72 trust /
70 digest. The build-provenance attestation covers the asset and its
sidecar, so `gh attestation verify` on the sidecar trusts every digest
it pins.

A payload's own integrity (sha256 pin and optional signature) is
enforced by `tebako install` at fetch time — never per run. Add
`TEBAKO_REQUIRE_SIGNED=1` to fail closed on unsigned artifacts.

## The press GitHub Action

`action.yml` at the product repository root is a composite action that
does the whole release-prep step of a payload repository:

1. installs the tebako tool set from a published release, every asset
   sha256-verified against its own sidecar (a missing sidecar or a
   digest mismatch installs nothing);
2. runs `tebako press` over the project (or `--recipe Tebakofile`);
3. writes the pressed artifact's per-asset `<artifact>.sha256` sidecar;
4. with a signing key, runs `tebako sign` over the artifact AND its
   sidecar — `<artifact>.asc`, `<artifact>.pqc.asc`, and the same pair
   for the sidecar;
5. records SLSA build provenance over the artifact and its sidecar
   (`actions/attest-build-provenance`).

```yaml
name: press
on: { push: { tags: ["v*"] } }
permissions: { contents: read }
jobs:
  press:
    runs-on: ubuntu-24.04
    permissions:
      contents: read
      id-token: write        # provenance
      attestations: write    # provenance
    steps:
      - uses: actions/checkout@v7
      - id: press
        uses: tamatebako/tebako@v2.8.113   # installs the CLI from the same release tag
        with:
          engine: ruby                     # or node | python
          signing-key-file: ${{ steps.keys.outputs.signing_key_file }}
    outputs:
      artifact: ${{ steps.press.outputs.artifact }}
```

### Inputs

| input | default | meaning |
|---|---|---|
| `tebako-version` | the action ref's tag, else latest | the release to install the CLI from |
| `recipe` | — | path to a `Tebakofile` (`tebako press --recipe`); `root`/`entry`/`engine` must stay empty |
| `root` / `entry` / `engine` | detected | `--root` / `--entry` / `--engine ruby\|node\|python` |
| `output` | press default | `--output` (the artifact path) |
| `platform` | runner host | `--platform <triplet>` |
| `mode` | press default | `self-contained` \| `shared-runtime` |
| `format` | press default (limnifs) | `dwarfs` \| `limnifs` |
| `extra-args` | — | extra `tebako press` arguments, verbatim (word-split) |
| `signing-key-file` | — | armored OpenPGP secret key file (`tebako sign --key-file`) |
| `pqc-key-file` | — | armored PQC secret key file |
| `pqc-profile` | `hybrid` | `hybrid` \| `cnsa2` (spec 09 §5c) |
| `attest` | `true` | record SLSA provenance (needs `id-token: write`, `attestations: write`) |
| `working-directory` | workspace root | where `tebako press` runs |

### Outputs

`artifact` (the pressed package path), `sha256`, `sidecar`
(`<artifact>.sha256`), `signature` (`<artifact>.asc`), `pqc-signature`
(`<artifact>.pqc.asc` or `.ml-dsa87.asc`), `sidecar-signature`.

A passphrase-protected signing key reads its passphrase from the
environment source `tebako sign` already honors — set
`TEBAKO_SIGNING_KEY_PASSPHRASE` (or a `_FILE`) on the step:

```yaml
        env:
          TEBAKO_SIGNING_KEY_PASSPHRASE: ${{ secrets.TEBAKO_SIGNING_KEY_PASSPHRASE }}
```

### Reusable workflow templates

`templates/github-actions/` carries four workflows, copy-paste ready:

| template | shape |
|---|---|
| `press-payload.yml` | reusable `workflow_call`: a runner matrix (`platforms`, default ubuntu-24.04 + macos-15 + windows-2022), secret-driven signing keys, uploads the payload and its trust anchors as workflow artifacts |
| `ruby-payload.yml` | complete standalone workflow for a Ruby payload (`Gemfile` + `Gemfile.lock`, `bin/`/`exe/` entry) |
| `python-payload.yml` | complete standalone workflow for a Python payload (`pyproject.toml` + `requirements.txt`) |
| `node-payload.yml` | complete standalone workflow for a Node payload (`package.json` + `package-lock.json`) |

All four pin third-party actions by commit SHA and the product action by
release tag (so the CLI version matches the action version). None of
them publishes: attach the uploaded payload + sidecars to your GitHub
release with your own release job, then mirror the row into the
feedstock's `tpkg-registry.yaml` and, if you ship one, bump your
Homebrew tap (`tebako publish --tap`).

### GitLab CI

The same two commands work on any runner — install the CLI from the
release (or use the tebako image), then press and sign:

```yaml
press:
  stage: build
  script:
    - curl -fsSL https://tebako.org/install.sh | sh
    - export PATH="$HOME/.local/bin:$PATH"
    - tebako press --recipe Tebakofile          # prints: Created tebako package at "<path>"
    - ARTIFACT=app                              # the -o path (or the recipe's executable name)
    - printf '%s  %s\n' "$(sha256sum "$ARTIFACT" | cut -d' ' -f1)" "$(basename "$ARTIFACT")" > "$ARTIFACT.sha256"
    - tebako sign --no-sums --key-file "$TEBAKO_SIGNING_KEY_FILE" "$ARTIFACT" "$ARTIFACT.sha256"
  artifacts:
    paths:
      - app
      - app.sha256
      - app.asc
```

## Payload channels

`tebako press` is the producer; every channel below consumes what it
emits, never a rebuild:

- **Registry** — commit the feedstock's `tpkg-registry.yaml` beside the
  release (spec 04 §2); `tebako registry validate` gates the change, and
  `tebako publish` renders the tap formula from the same press
  (`--tap <org/homebrew-tap>`).
- **GitHub releases** — the payload, its per-asset `.sha256` sidecars
  and the `.asc` arms; `gh attestation verify` proves provenance.
- **Homebrew** — the app's own tap, fed by `tebako publish --tap`.
- **winget / Scoop** — `packaging/winget/` and `packaging/scoop/`
  templates, bound from the release's sidecars (`packaging/README.md`).
- **deb / rpm** — `packaging/deb/` and `packaging/rpm/` templates.
- **Nix** — `packaging/nix/flake.nix.template`.
- **OCI** — spec 38's digest-addressed distribution.

## Catalog search

The registry has no default search service (spec 04 §2). The aggregate
catalog is a static document — a registry-of-registries whose `payloads:`
rows carry every feedstock's rows and whose `packages:` rows name each
feedstock's registry (spec 04 §2a). The site renders it and the CLI reads
it:

```console
$ tebako search metanorma
$ tebako search ruby pdf            # every term must match
$ tebako search toolkit --json      # search_schema: 1 document on stdout
$ tebako search hello --registry ./tpkg-registry.yaml
```

Search reads the registered registries through the dispatch-time
registry cache (24 h TTL; `TEBAKO_OFFLINE=1` / `TEBAKO_AIRGAP=1` =
cache-or-named-error), matching payload names, kinds, engines,
implementations, entrypoints, versions and catalog summaries. A source
that cannot be read is a printed warning; a machine with no registries
at all is a named error naming `tebako setup`. Nothing is chased: a
`packages:` row is shown with the registry it names, and
`tebako install <name>` performs the one-hop chase.

## deb and rpm repositories (tooling plan)

The packages themselves build from the release's own `linux-gnu`
binaries: `packaging/deb/build-deb.sh` (needs `dpkg-deb`) and
`packaging/rpm/tebako.spec.template` (needs `rpmbuild` / `rpmsign`).
Neither binary set is rebuilt — the deb and the rpm install the release
assets unchanged into `/usr/bin`, exactly like the Homebrew formula and
the MSI.

What a repository needs, per channel, and what runs where:

1. **Build** — the release legs assemble `tebako_<v>_amd64.deb`,
   `tebako_<v>_arm64.deb` and `tebako-<v>-1.<arch>.rpm` for the gnu
   legs. Sign the rpm with `rpmsign --addsign`; the deb is covered by
   the repository signature.
2. **apt metadata** — a `dists/stable/main/binary-<arch>/Packages`
   (deb822 stanzas, one per .deb, with `SHA256`), compressed to
   `Packages.gz`, plus `dists/stable/Release` carrying the `MD5Sum`,
   `SHA256` and `SHA512` lists for every index, signed to
   `InRelease` / `Release.gpg`. On the standard path that is
   `dpkg-scanpackages` + `apt-ftparchive release` + `gpg --clearsign`
   or the in-process signer (a signed `Release` over the same digest
   lists is what the client verifies).
3. **dnf metadata** — `repodata/repomd.xml` (signed) listing
   `primary.xml.gz` with each package's checksum, location and
   dependency flags — the standard path is `createrepo_c` + `gpg
   --detach-sign`.
4. **Hosting** — a static tree (GitHub Pages / any bucket) published
   per release; the client side is
   `deb [signed-by=/usr/share/keyrings/tebako.gpg] https://<host>/apt stable main`
   and `/etc/yum.repos.d/tebako.repo` with `gpgcheck=1`.
5. **Verification gate** — before publication, the CI leg must prove:
   `dpkg-deb --info`/`--contents` on each .deb names the five tools and
   `libtfs_preload.so`; `sha256sum -c` against the release sidecars;
   `rpm -qp --requires` / `rpm -qp --provides` show only glibc; a
   container rehearsal installs from the repo with `apt-get update` and
   `apt-get install -y tebako` (and the dnf twin), runs
   `tebako --version` and `tebako run hello --version`.

The metadata generators are NOT implemented in this repository yet: a
pure-Rust `tebako packaging apt|rpm index` verb (no external tooling, in
the spirit of the no-shell-outs rule) is the follow-up that retires step
2 and 3's external tools. Until then the plan above is the operator
path, and the templates carry the package shape only.

## What is not shipped yet

- The apt and dnf repository generators (see above) and any published
  deb/rpm repository: the templates and the plan are here; hosting is an
  owner action.
- The Nix flake lives as a template under `packaging/nix/`; a
  `tamatebako/tebako-nix` flake repository fed per release is the
  publishing step.
- winget and Scoop need their upstream submission (one PR to
  `microsoft/winget-pkgs`, one bucket repository); the templates are
  bound per release from the sidecars.
- `snap` / `flatpak` / `choco` manifest templates are not authored.
- The `curl | sh` one-liner is served by the site and the tap repo
  (`install.sh`); the action and the deb/rpm lanes install the same
  release assets directly.
