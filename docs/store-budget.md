# The store budget, integrity re-check, and the CI store cache

`~/.tebako` is the machine store: shared runtimes, cached payloads, shims,
registries, keys and trust anchors (spec 05 §3). Three verbs keep it under
control — `tebako cache evict`, `tebako cache verify`, and the
`tebako cache export` / `import` pair a CI job uses so it never downloads
the same runtime twice.

## Setting a budget

The budget is authored in `~/.tebako/config.yaml` (YAML, never JSON):

```yaml
store:
  max_size: 5G     # integer bytes or a 1024-based K|M|G string; `off` = no budget
```

Absent or `off` means no budget. A malformed value is a named parse error
when the toolchain reads the config — never a silent skip. The budget
covers the whole store: `runtimes/` entry directories and `payloads/`
records.

```console
$ tebako cache list              # what the store holds, human form
$ tebako cache evict --dry-run   # print the plan, remove nothing
$ tebako cache evict             # enforce the budget now
```

Eviction is least-recently-used: an entry's age is its newest artifact
modification time (the store records no per-run access, so touching an
entry marks it used). The verb always prints what it evicts — the entry,
its bytes and its age — and stops with a note when the protected entries
alone exceed the budget.

### What is never evicted

- **Pinned versions.** The same protected set `tebako cache prune
  --payloads` applies: `defaults:` pins in `config.yaml` (the spec 07 §2
  toolpin grammar), exact `payload@version` selectors in
  `.disabled.yaml`, and a config `runtimes:` preference's runtime entry.
- **Each name's newest version.** The roll-forward floor: a payload
  name's newest cached version and each runtime engine's newest cached
  language version stay.
- **A seeding runtime.** A LAZY_SEEDING entry (spec 39) is mid-seed;
  evicting it would throw away work in flight.

Per-directory `.tebako-tools.yaml` pins are dispatch-time state the store
cannot see (the same caveat `cache prune` prints).

### Automatic pass and the journal

A successful store write — a runtime install during `tebako press`, a
registry payload install, a local package install — runs the budget pass
automatically, best-effort: a failed pass prints a warning and never
fails the install. Removals are journaled in `~/.tebako/journal.log`:

```text
event=store-evict-entry kind=payload name=tool@2.0 bytes=1048576 budget=5368709120 total=6442450944
event=store-evict budget=5368709120 total=6442450944 freed=1048576 victims=1
```

`--dry-run` touches nothing — no removal and no journal line.

## Checking the store

```console
$ tebako cache verify            # re-hash every entry against its anchor
$ tebako cache verify --quick    # anchors + stat only, no hashing
```

Every anchor the store already trusts is the yardstick: the runtime
entry's `sha256` marker for the interpreter, `<file>.sha256` beside each
facet (the env image, the Windows dll), `<version>.tfs.sha256` for a
payload. A finding is named — the entry, the file and what is wrong —
and the verb exits **70** (the integrity class `tebako cache seal`
already uses):

```text
FINDING payload:tool@1.0 corrupt: 1.0.tfs — sha256 mismatch: anchor 3f…, computed 9a…
FINDING runtime:ruby-3.3.6-0.20.0-aarch64-darwin missing-anchor: sha256 — no trust anchor for tebako-runtime-0.20.0-3.3.6-aarch64-darwin — the entry is unverifiable
verified 4 entries (re-hashed against their anchors), 6 file(s) — 1 finding(s)
```

`--quick` checks anchor presence and grammar plus the artifact's stat. It
catches a missing entry; it does not catch a flipped byte of the same
length. `cache verify` is offline and read-only: it reports, never
repairs. The repair is a re-install or a `tebako cache import`.

## Carrying the store to CI

`tebako cache export <tar>` writes one deterministic tar carrying the
cached store plus a `tebako-cache.yaml` manifest that pins every file's
sha256 and each entry's trust-anchor digest, and writes `<tar>.sha256`
beside it. `tebako cache import <tar>` verifies every digest against the
manifest before a byte lands in the store: a mismatch, a missing digest,
an absent file or a bad schema is a named refusal and nothing is
imported. An entry that is already present with the same anchor is kept;
a store entry holding different bytes is never overwritten.

```console
$ tebako cache export store.tar                       # whole cached store
$ tebako cache export store.tar --payload tool@1.0    # a subset
$ tebako cache import store.tar
$ tebako cache verify --quick
```

Derived local state (`layout/`, install locks) never travels; artifacts
land read-only.

### The composite action

`.github/actions/store-cache/action.yml` wraps the carrier in an
`actions/cache` round trip keyed by the declarations' content digest:

```yaml
steps:
  - uses: actions/checkout@v4
  - name: Install the tebako CLI
    # any install step; the action needs `tebako` on PATH
  - name: Restore the tebako store
    id: restore
    uses: tamatebako/tebako/.github/actions/store-cache@v2.8.114
    with:
      mode: restore
      key: tebako-store-${{ runner.os }}-${{ hashFiles('Tebakofile', '**/tpkg-registry.yaml') }}
      restore-keys: tebako-store-${{ runner.os }}-
      path: tebako-store.tar
  - run: tebako press         # the runtime is already in ~/.tebako
  - name: Save the tebako store when the cache was cold
    if: steps.restore.outputs.hit != 'true'
    uses: tamatebako/tebako/.github/actions/store-cache@v2.8.114
    with:
      mode: save
      key: tebako-store-${{ runner.os }}-${{ hashFiles('Tebakofile', '**/tpkg-registry.yaml') }}
      path: tebako-store.tar
```

`mode: restore` only restores and imports (the warm path); `mode: save`
only exports and saves; `mode: both` (the default) does both in one step,
which is the shape for a job whose store is already warm at that point.
The restore path runs `tebako cache verify --quick` after a successful
import (`verify: false` turns it off), and the save path records the
carrier's sha256 in the step summary and skips the cache save when the
store holds nothing (export exit 69).

A reusable workflow wrapper —
[templates/github-actions/store-cache.yml](../templates/github-actions/store-cache.yml)
— wires the CLI install, the content-digest key, the restore, the
caller's command and the conditional save in one `workflow_call`.

### Measuring the saving

The acceptance claim is that a warm job saves at least **90 %** of the
runtime download bytes. The measurement procedure:

1. In a cold run, record the runtime download size:
   `tebako install <ref>` (or the job's own download step) and then
   `tebako cache list` / `du -sb ~/.tebako/runtimes`. Let that be `D`
   bytes.
2. In the warm run, the same job restores the carrier and imports it.
   The bytes fetched from upstream are zero; the bytes moved are the
   carrier (roughly `D`, from the Actions cache, not from the upstream
   release host). Record the job's network volume or the
   `tebako cache import` summary line's byte count (`I`).
3. The saved fraction is `(D - upstream_bytes_warm) / D`. With the
   runtime restored rather than downloaded, `upstream_bytes_warm = 0`
   and the saving is 100 % of the runtime download bytes; the residual
   is the cache transfer itself, which does not hit the upstream host.

Two facts make the claim structural rather than incidental: `tebako
cache import` never touches the network (it verifies digests against the
tar it was handed), and a restored store satisfies the runtime lookup
locally — `TEBAKO_OFFLINE=1` succeeds after a restore and fails without
it.

## Related

- Spec 05 §3.2 (the store budget) and §4 (the integrity verbs and the
  carrier).
- `docs/ci-storage-budget.md` — the account-level artifact and cache
  allowance the carrier's cache entry is accounted against.
