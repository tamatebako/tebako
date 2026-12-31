# 52 — Public reproducibility proof: the reproducibility block, the report, and the third-party rebuild

**Status: SHIPPED** (the block grammar + report: `crates/tebako-reproduce`;
the comparison: `crates/tebako-verify/src/reproduce.rs`; the verb:
`crates/tebako-cli/src/reproduce.rs`; the emitter: `.github/workflows/lib/verdict-emit.py`
+ `press-reproducibility.yml`). Owner: `crates/tebako-reproduce/src/lib.rs`
(the block and report grammar); schemas
`docs/spec/schemas/verdict.yaml` (the block) and
`docs/spec/schemas/reproducibility-report.yaml` (the report).

## 1. The property

A reproducibility verdict (spec 47) records that a verification run
observed the property. The public proof is one step further: a third
party, from the published verdict alone, re-runs the rebuild and gets a
machine-checkable answer — the same digest, or the first byte where its
bytes differ.

Two pieces make that possible:

1. **The reproducibility block.** A verdict of kind `reproducibility`
   carries the rebuild inputs its run pinned — `SOURCE_DATE_EPOCH`, the
   source pin(s), the toolchain pin(s), an optional rebuild recipe — and
   the per-artifact digests a rebuild must reproduce (§2).
2. **The report.** One command compares rebuilt bytes against the block's
   pins and renders the `reproducibility_report_schema: 1` document
   (JSON) plus its human diff summary naming the first differing byte
   (§4).

The block is additive (spec 47 §2's evolution law: readers ignore keys
they do not know), so a verdict without one still verifies exactly as
before; the command refuses one by name (`reproducibility-block-missing`).

## 2. The reproducibility block

Top-level key `reproducibility` of a spec 47 verdict; a JSON object. The
grammar is owned by `crates/tebako-reproduce/src/lib.rs`; the schema view
is `docs/spec/schemas/verdict.yaml` (`record.fields.reproducibility`).

| field | required | meaning |
|---|---|---|
| `source_date_epoch` | yes | decimal integer (string or number) — the reproducible-builds timestamp pin the rebuild runs at |
| `sources` | no | list of `{name, sha256}` — the source pin(s) the rebuild consumes (a factory source tarball, an input archive); `name` is a bare file name, `sha256` 64 hex |
| `toolchain` | yes | non-empty list of `{name, version, sha256?}` — the pinned toolchain component(s) (e.g. `{name: tfs, version: 2.8.113}`); `sha256` optional |
| `rebuild` | no | the recipe: `{kind, tree, artifact?}`. `kind` is `limnifs-image` (the in-process LimniFS payload-image writer — the one kind this build knows; any other is `rebuild-kind-unknown`, exit 65). `tree` is a source-relative directory (no leading `/`, no `..`). `artifact` names which `artifacts[]` pin the recipe produces; it may be omitted when the block pins exactly one artifact and is required otherwise (`field-missing`, 65) |
| `artifacts` | yes | non-empty list of `{name, sha256, size?}` — the artifact digests the rebuild must reproduce; `name` is a bare file name, `sha256` 64 hex, `size` optional bytes |

Rules, all fail-closed (finding, exit 65):

- a missing required field is `field-missing`; a wrong type `field-type`;
  an empty string `field-empty`; a malformed digest, epoch or path
  `field-invalid`;
- duplicate source / toolchain / artifact names are `source-duplicate` /
  `toolchain-duplicate` / `artifact-duplicate`;
- unknown keys inside the block are ignored (spec 47's additive
  evolution law) — except an unknown `rebuild.kind`, which is named;
- a verdict of any other kind carrying the block is a writer error
  (`verdict-emit.py` refuses it; the reader ignores it).

Example (the press-reproducibility verdict's block):

```json
"reproducibility": {
  "source_date_epoch": "1700000000",
  "toolchain": [{"name": "tfs", "version": "2.8.57"}],
  "rebuild": {"kind": "limnifs-image", "tree": "ci/fixtures/repro-payload"},
  "artifacts": [{"name": "repro-app.tfs", "sha256": "<64 hex>", "size": 806}]
}
```

## 3. The one-command third-party rebuild

```
tebako verify-reproduce <verdict-file | tfs:github:<owner>/<repo>:<tag>#<asset> | https://… | file://…>
                        (--source <dir> | --artifacts <dir>)
                        [--source-tarball <file>]... [--json]
```

One target — a verdict file, a release asset reference, an `https://` URL
or a `file://` mirror path (the spec 47 §3.1 resolution, with the
per-asset `.sha256` sidecar and the signature siblings) — and one of two
rebuild forms:

- **`--source <dir>`** — a checkout at the verdict's
  `inputs.source_commit`. The block's `rebuild` recipe runs IN PROCESS:
  `<source>/<tree>` is imaged with the LimniFS writer at the block's
  `SOURCE_DATE_EPOCH` (the pin, never the ambient environment's value).
  The in-process image build is the same one the press path uses — the
  recipe's output is byte-compared against the `artifacts[]` pin it
  names. A missing recipe is `rebuild-recipe-missing` (65), a missing
  tree `rebuild-tree-missing` (74).
- **`--artifacts <dir>`** — the outputs of the documented external
  rebuild, named exactly as the block's `artifacts[].name`. The
  documented command for a `limnifs-image` recipe is:

  ```
  SOURCE_DATE_EPOCH=<source_date_epoch> tfs mkimage --format limnifs <tree> --output <artifact-name>
  ```

  run from the pinned `toolchain` release on a checkout of the source
  commit. A missing output is `rebuilt-artifact-missing` (74), never a
  silent skip.

`--source-tarball <file>` (repeatable) supplies a source archive for a
`sources[]` pin: the file's basename selects the pin by name
(`source-pin-unknown`, 65, when it names none) and a digest disagreement
is `source-pin-mismatch` (83). Pins without a supplied archive stay
`unchecked` in the report.

**What is checked and what is recorded.** The verdict record itself is
verified first — shape, every evidence digest, both signature arms
against the trusted keyring, exactly as `tebako audit evidence verify`
does (spec 47 §3.3; exit 71/72 for a bad or untrusted arm,
`TEBAKO_REQUIRE_SIGNED=1` refuses unsigned). The `SOURCE_DATE_EPOCH` pin
is enforced (the rebuild runs at it). Toolchain pins are compared with
the running tool's version under the same name (`tfs`, `tebako` both
resolve to the running release's version) and **recorded** — a pin that
differs does not fail the report: byte identity is the claim, and a
different tool reproducing the same bytes is a stronger result, not a
weaker one. Source pin digests are compared when supplied.

The offline form is `tebako-verify reproduce <verdict-file|dir>
--artifacts <dir> [--source-tarball <file>]... [--anchors <file|dir>]
[--json]` (spec 49): the same comparison with the pure-Rust OpenPGP
engine, no store, no writer (the rebuild is the documented external
command above).

## 4. The reproducibility report

The `--json` output of `tebako verify-reproduce` is one
`reproducibility_report_schema: 1` document (schema
`docs/spec/schemas/reproducibility-report.yaml`):

```json
{
  "reproducibility_report_schema": 1,
  "verdict": {"id": "repro-…", "kind": "reproducibility", "result": "pass",
              "path": "<target as given>", "signature": "signed|unsigned"},
  "source_date_epoch": 1700000000,
  "rebuild_tree": "ci/fixtures/repro-payload",
  "sources": [{"name": "…", "expected_sha256": "…", "actual_sha256": null,
               "status": "match|mismatch|unchecked"}],
  "toolchain": [{"name": "tfs", "expected_version": "2.8.57",
                 "actual_version": "2.8.113", "status": "match|mismatch|unchecked"}],
  "artifacts": [
    {"name": "repro-app.tfs", "expected_sha256": "…", "actual_sha256": "…",
     "expected_size": 806, "actual_size": 806, "status": "match",
     "first_diff": null}
  ],
  "result": {"status": "pass", "matched": 1, "mismatched": 0}
}
```

On a mismatch the artifact's `first_diff` names the FIRST differing byte
against the reference (published) bytes when they are available (the
verdict's own directory for a local target):

```json
"first_diff": {"offset": 12, "expected_byte": "2a", "actual_byte": "2b",
               "expected_size": 806, "actual_size": 806}
```

`expected_byte` / `actual_byte` are 2-hex strings, `null` when that side
ended at the offset (a pure length difference). Without the reference
bytes (a remote target, or no sibling artifact) the digest mismatch is
still reported and `first_diff` is `null`.

**Status.** `result.status` is `pass` iff at least one artifact was
compared, every compared artifact matched its pin, and no checked source
pin disagreed; otherwise `fail`. An unchecked pin is not a failure (the
report says `unchecked` beside it).

**Human form.** The non-`--json` output is the diff summary: an
`OK:`/`FAIL:` head line naming the verdict and the counts, one line per
source and toolchain pin, one line per artifact (`MATCH` with its digest
and size, or `MISMATCH` with the declared and rebuilt digests and sizes
and the `first differing byte at offset N: declared 0x.., rebuilt 0x..`
line), and the `result:` line.

## 5. Continuous reproducibility: the nightly twin-run and drift

The product repo's nightly twin-run is
`.github/workflows/press-reproducibility.yml` (cron `43 4 * * *` plus
`workflow_dispatch`): one `image` job per runner class images the
committed `ci/fixtures/repro-payload` with the SAME pinned `tfs` release
and `SOURCE_DATE_EPOCH`, and the `compare` job asserts the digests are
equal, naming the differing pair and its first differing offset on a
mismatch.

- **Green verdict.** The compare job emits the spec 47 verdict with the
  spec 52 `reproducibility` block (§2) — the pins above plus the image's
  digest and size. Durable publication (write-once release assets beside
  the per-asset sidecar and the signature arms) requires the
  `evidence_tag` dispatch input; without it the verdict is a workflow
  artifact only and the step summary says so (spec 47 §5).
- **Red compare → one drift issue by name.** A failed compare opens ONE
  issue whose title is the stable drift name
  `reproducibility drift: cross-host-image-identity (press-reproducibility)`;
  a later red run finds the OPEN issue by that title and adds a comment
  instead of opening a second one. The body cites the run, the commit
  and the check. A green run does not touch the issue — closing it is
  the maintainer's call after the read.
- A red verdict carries no `reproducibility` block: it claims nothing to
  reproduce.

## 6. Named errors and exit codes

| code | name | meaning |
|---:|---|---|
| 0 | — | every compared artifact reproduced its pin (report `pass`), `OK` summary |
| 64 | `EX_USAGE` | unknown option, missing/extra target, neither `--source` nor `--artifacts` (CLI), no `--artifacts` (`tebako-verify reproduce`), a directory target for the CLI verb |
| 65 | `EX_TEBAKO_MANIFEST` | the block is malformed (`field-missing`, `field-type`, `field-empty`, `field-invalid`, `rebuild-kind-unknown`, `artifact-duplicate`, …), `reproducibility-block-missing`, `verdict-kind-mismatch`, `rebuild-recipe-missing`, `source-pin-unknown` |
| 71 | `EX_TEBAKO_SIGNATURE` | the verdict's signature arms (spec 47 §6): invalid, missing when claimed, unsigned under `TEBAKO_REQUIRE_SIGNED=1` |
| 72 | `EX_TEBAKO_TRUST` | the signer is not in the trusted keyring |
| 74 | `EX_TEBAKO_IO` | a file the comparison needs is unreadable: `rebuilt-artifact-missing`, `rebuild-tree-missing`, `source-tarball-missing` |
| 83 | `EX_TEBAKO_EVIDENCE` | a digest disagreement: `artifact-digest-mismatch`, `source-pin-mismatch` (the report is `fail`) |

## 7. What this spec does not own

- The runtime factory's own rebuild (`tamatebako/tebako-runtime-ruby`'s
  `reproduce.yml` / `twin-run.yml` + `docs/reproducible.md`): its
  verdicts are spec 47 records like any other; a verdict whose rebuild is
  a factory pipeline (not an in-process `limnifs-image` recipe) is
  verified by digest comparison against `--artifacts` outputs, and the
  factory publishes its own block when it emits one.
- The site rendering of the report (`tebako.org`'s reproducibility page
  and its generator) — it consumes the verdict/block, never hand-written
  status.
- The signature mechanism and keyring (spec 09); the verdict record
  grammar outside the block (spec 47).

## 8. The auditor's walk

1. Fetch the reproducibility verdict asset, its `.sha256` sidecar, its
   `.asc` / `.pqc.asc` arms and its evidence files (or pass the release
   reference).
2. `tebako verify-reproduce <verdict> --source <checkout>` (or
   `--artifacts <dir>` with the documented rebuild outputs, or the
   offline `tebako-verify reproduce <verdict> --artifacts <dir>`).
3. Read `OK: … N artifact(s), N matched, 0 mismatched` and `result:
   pass`, or `FAIL` with the differing artifact and the first differing
   byte offset.
4. Cite the verdict's immutable URL + digest (spec 47 §4) and this run's
   report (`--json`) as the reproduction evidence.
