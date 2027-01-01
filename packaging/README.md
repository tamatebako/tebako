# distribution channel templates (spec 54 §4)

One parameterized template per channel, bound by the same release
artifacts every other consumer uses — no channel forks the binaries.
Like `templates/installers/` (spec 16 §7), TWO identities consume the
SAME files: this repo binds the tamatebako identity, a client product
binds its own name, release home and signing key.

| channel | template | bound by |
|---|---|---|
| Nix | `nix/flake.nix.template` | `@@VERSION@@` + 24 sha256 slots (4 systems × (5 tools + the preload shim)) |
| winget | `winget/tamatebako.tebako.yaml.template`, `winget/tamatebako.tebako.installer.yaml.template`, `winget/tamatebako.tebako.locale.en-US.yaml.template` | `@@VERSION@@`, `@@TAG@@`, the MSI's sha256 + ProductCode |
| Scoop | `scoop/tebako.json.template` | `@@VERSION@@`, `@@TAG@@` + 10 sha256 slots |
| Debian | `deb/control.template` + `deb/build-deb.sh` | `@@VERSION@@`, `@@ARCH@@`, `@@INSTALLED_KB@@` (the script renders them) |
| RPM | `rpm/tebako.spec.template` | `@@VERSION@@` |
| desktop payload (pkg / MSI / deb) | `desktop/templates/{macos,windows,deb}/` + `desktop/build-desktop-installers.sh` | `--package <pressed package> --name --version --platform --out` (the script renders every token) |

The placeholder grammar is the tap template's (`crates/tebako-cli/templates/app-formula.rb.template`):
`@@NAME@@`, replaced verbatim, never `{{ }}` or `${}` (which the target
formats own).

## Where every placeholder value comes from

Every digest is a `sha256` the release ALREADY publishes — the
per-asset `<asset>.sha256` sidecar beside the asset (spec 09 §2's trust
anchor; tebako#1323: no aggregate `SHA256SUMS` index is the source of
truth). Binding a template is a fetch of the sidecars, never a
hand-computed digest:

```sh
V=2.8.113; TAG="v$V"
base="https://github.com/tamatebako/tebako/releases/download/$TAG"
for asset in \
  tebako-$V-macos-arm64 tfs-$V-macos-arm64 tebako-pkg-$V-macos-arm64 \
  tebako-shim-$V-macos-arm64 tebako-bootstrap-$V-macos-arm64 \
  libtfs_preload-$V-macos-arm64.dylib; do
  curl -fsSL "$base/$asset.sha256"
done
```

A missing sidecar is a named refusal: a channel manifest never carries a
digest the release did not publish.

`@@PRODUCT_CODE_X64@@` (winget only) is the one value NOT on a sidecar:
it is the built MSI's `ProductCode` property, read from the release's
`tebako-setup-<version>-windows-ucrt64.msi` (the `wix` installer type
matches the installed product by it).

## Verification, per channel

Every channel's client verifies its own digest before installing, and
the installed tool set verifies artifacts at fetch time (spec 04 / spec
09). The channel that cannot carry a digest (a git-hosted flake ref)
still pins its inputs by `sha256` in the flake. Concretely:

- **Nix** — `nix run .# -- --version`; the flake pins every `fetchurl`
  by `sha256` (Nix rejects a mismatched fixed-output hash).
- **winget** — `winget validate --manifest <dir>` before submission;
  `winget install tamatebako.tebako` verifies the `InstallerSha256`
  against the MSI before running it.
- **Scoop** — `scoop install tebako.json` hashes every URL against its
  `hash` entry before extracting.
- **deb** — `sha256sum -c` against the release sidecar while building;
  the apt repository's `Release`/`InRelease` (signed) covers the
  `Packages` index and every `.deb`'s digest.
- **rpm** — `rpmsign --addsign` signs the package; the dnf repository's
  `repomd.xml` is signed and pins every package digest.

`docs/distribution-channels.md` walks the publication and verification
of each channel end to end; spec 54 is the normative text.

## Desktop payload installers (spec 16 §9)

`packaging/desktop/` carries the OS-native containers for a pressed
DESKTOP package — one executable (bootstrap + payload + tpkg trailer)
installed as a desktop application, with the update channel beside it.

```sh
packaging/desktop/build-desktop-installers.sh \
    --package dist/myapp-2.1.0 --name MyApp --version 2.1.0 \
    --platform macos-arm64 --out out/installers --dry-run
```

| platform | container | installs |
|---|---|---|
| `macos-arm64`, `macos-x86_64` | pkg (`pkgbuild` + `productbuild`) | `/Applications/<Name>.app/Contents/MacOS/<id>` + a `/usr/local/bin/<id>` symlink (postinstall) |
| `windows-ucrt64`, `windows-ucrt-arm64` | MSI (WiX v5) | `%ProgramFiles%\<Name>\bin\<id>.exe` + PATH |
| `linux-gnu-x86_64`, `linux-gnu-arm64` | deb (`dpkg-deb`) | `/opt/<id>/<id>` + a `/usr/bin/<id>` symlink + a `.desktop` entry |

- **Same bytes.** Each container installs the pressed package file
  as-is; no container rebuilds or patches it (spec 54 §4's same-artifacts
  law). The package is the same file the update channel serves — the
  installed app updates itself with `tebako self-update --channel <doc>`
  (spec 16 §9, `docs/desktop-self-update.md`).
- **Build-time tooling only.** `pkgbuild`, `productbuild`, `wix` and
  `dpkg-deb` are CI-side tools; a missing tool in a real build is a
  named failure (exit 69) and nothing they produce ships inside tebako.
- **`--dry-run`** renders every template and writes `<out>/plan.txt`
  (the exact build commands) without invoking any tool — the shape CI
  and `crates/tebako-cli/tests/desktop_update.rs` rehearse.
- **Signing** stays the pipeline's own: `productsign` with a Developer
  ID Installer identity + notarize (spec 31 §5a) for the pkg, Azure
  Trusted Signing (spec 34) for the MSI; the container's `.sha256`
  sidecar is written over the FINAL signed bytes (sign-then-hash).
- **CI wiring gap (explicit):** no release workflow builds or rehearses
  the desktop containers yet — the pkg/MSI legs in `.github/workflows/`
  cover the tebako tool-set installers (`templates/installers/`,
  spec 16 §7). A desktop payload's pipeline calls
  `packaging/desktop/build-desktop-installers.sh` without `--dry-run`
  on the matching runner.
