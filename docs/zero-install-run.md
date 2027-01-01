# Zero-install runs — `tebako x`

Run a published tool once, without installing it: no shim on PATH, no
installed payload record, no cleanup step. The shape is the `uvx` / `npx`
one — name a payload, hand it arguments — on tebako's verified payload
images and shared runtime cache.

Normative text: spec 16 §3.7 (the verb), spec 04 §3b (the resolution).

## The one-liner

```console
$ tebako setup                          # once per machine: seed the official catalog
$ tebako x metanorma@1.20.0 doc.adoc    # resolve, place, run — that is all
```

`tebako x <name>[@<version>] [--json] [--] [<args>...]`:

- **Resolution** is `tebako install`'s resolver over the registries you
  registered (`tebako add-registry …`; `tebako setup` seeds the official
  one). Version omitted → the registry's `default:`; `@<version>` names
  exactly that version; `<alias>/<name>` scopes to one registry.
- **The placement is ephemeral.** The verified image lands in
  `~/.tebako/ephemeral/payloads/<name>/<version>.tfs` with its trust
  anchor, its manifest mirror and a **7-day TTL** record. Nothing is
  attached to PATH, nothing appears in `tebako info payloads`, and
  `tebako uninstall` never needs to clean it up.
- **The run is the normal dispatch.** The runtime resolves through the
  shared machine cache (fetched once, reused by every tebako package on
  the machine), the launcher ABI v1 argv is composed by the same shim
  code a registered shim uses, and the jail profile applies as usual.
- **Everything after the target is the payload's.** `tebako x
  metanorma@1.20.0 --jail open doc.adoc` hands `--jail open doc.adoc`
  to metanorma verbatim. Use `--` if the first argument starts with a
  flag: `tebako x metanorma@1.20.0 -- --version`.

## Scripting with `--json`

`--json` (before the target) resolves and places the payload and prints
one `x_schema: 1` document on stdout — without executing the payload.
That makes it the probe for tooling and CI:

```console
$ tebako x --json metanorma@1.20.0 | jq '{name, version, status, entry_path, ephemeral: .ephemeral.image}'
{
  "name": "metanorma",
  "version": "1.20.0",
  "status": "fetched",
  "entry_path": "/metanorma",
  "ephemeral": "/home/you/.tebako/ephemeral/payloads/metanorma/1.20.0.tfs"
}
```

The same call again reports `"status": "hit"` — the entry is reused
until its TTL runs out. The document carries the full plan the run would
execute (`argv`, `mounts`, `runtime.program`, `runtime.image`).

## What is on disk, and how it goes away

```console
$ tebako x --list
Ephemeral entries (/home/you/.tebako/ephemeral/payloads):
  metanorma@1.20.0                        41.2 MB  expires in 6d  (tfs:github:tebako-packages/registry)
Total (1 ephemeral entry(ies))  41.2 MB
`tebako cache prune` removes the expired entries

$ tebako cache prune
Removed ephemeral metanorma@1.20.0
1 ephemeral entry(ies) removed
```

- Every `tebako cache prune` removes the **expired** ephemeral entries
  (no selector needed) along with their TTL records; `tebako cache prune
  --all` drops the live ones too. The installed runtime/payload arms keep
  their own selectors and pin protection.
- `tebako x --list --json` is a machine document (`x_schema: 1`) with
  `name`, `version`, `path`, `sha256`, `size_bytes`, `registry`,
  `created_at_unix`, `expires_at_unix` and `expired` per entry.
- An expired entry is simply a miss: the next online `tebako x` resolves
  again and renews the record.

## Offline (and air-gap) behaviour

`TEBAKO_OFFLINE=1` (and the enforced air-gap mode) makes `tebako x`
cache-only:

- an unexpired ephemeral entry **runs** — the explicit `name@version`
  always, and a bare `name` when the same target ran within the TTL
  (`~/.tebako/ephemeral/targets.yaml` records the resolved payload);
- a miss is a **named refusal** (exit 69) naming the ephemeral area,
  never a silent fallback and never a registry read.

That is the air-gapped workflow: run the tool once while connected (or
place it with `tebako x --json …` on a connected staging host), then the
same command keeps working offline until the TTL expires.

## `tebako x` vs `tebako install`

| | `tebako x name@ver` | `tebako install name@ver` |
|---|---|---|
| resolution | registered registries (same resolver) | registered registries (same resolver) |
| placement | `ephemeral/payloads/<name>/<ver>.tfs`, 7-day TTL | `payloads/<name>/<ver>.tfs`, permanent |
| PATH / shims | none | the manifest's declared commands |
| default version | the registry `default:` | the registry `default:` |
| offline miss | named 69 refusal | named 69 refusal |
| cleanup | `tebako cache prune` (TTL) | `tebako uninstall <name>` |

Choose `tebako install` when the tool is a standing dependency (a shim on
PATH, a project pin, `tebako which`); choose `tebako x` when you just
need the tool right now — a document conversion in CI, a one-off
generator, a colleague's script.

## Naming: no `tbx` by default

`tbx` is taken on RubyGems (`glossarist/tbx-ruby`), npm and PyPI, and a
tebako-shipped `tbx` would collide on PATH. tebako never installs or
claims it: the verb is `tebako x`, and `tebako x <name>` installs no
alias.

If you want an argv0 shortcut anyway, ask for one explicitly — it is
**user-local** (a link under `~/.tebako/bin/`, plus a record in
`~/.tebako/ephemeral/aliases.yaml`), and tebako installs no PATH entry
for it:

```console
$ tebako x --install-alias tbx
installed the `tebako x` alias "tbx" -> /usr/local/bin/tebako
  user-local: add /home/you/.tebako/bin to PATH yourself …; remove with `tebako x --uninstall-alias tbx`
$ export PATH="$HOME/.tebako/bin:$PATH"
$ tbx metanorma@1.20.0 doc.adoc
$ tebako x --uninstall-alias tbx
```

The alias resolves to `tebako x …` through the binary's argv0 rewrite;
`tebako`, `tebako-shim`, `tebako-pkg`, `tfs` and `tebako-bootstrap` are
reserved and refused, and an existing foreign file at the link path is
never overwritten.

## How the trust works

The ephemeral placement is not a weaker one: the bytes verify exactly as
`tebako install` verifies them — the declared OpenPGP signature arms
before the sha256 pin, the embedded-manifest identity gate before
placement, flock + tmp/rename into the cache (`tebako_resolve::
PayloadCache`), the `.sha256` sidecar as the standing trust anchor. The
runtime the payload boots is verified by the dispatcher's runtime
resolution (spec 05 §4). Verification happens at placement, never per
run — a cache hit is trusted per its anchor, the same rule the installed
store follows.

## See also

- the CLI reference card: the `tebako x` rows in the `tebako --help`
  usage text and the Commands table of the [README](../README.md)
- [distribution-channels.md](distribution-channels.md) — installing the
  CLI itself
- [docs/spec/16-distribution-and-installation.md](spec/16-distribution-and-installation.md)
  §3.7 — the normative verb
- [docs/spec/04-references-and-registry.md](spec/04-references-and-registry.md)
  §3b — the ephemeral resolution
