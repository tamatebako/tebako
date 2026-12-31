# Reproducibility — the public proof, and how a third party checks it

A reproducibility claim is only worth the bytes someone else can
regenerate. This page is the one-command third-party rebuild: hand tebako
a published reproducibility verdict and a checkout of its source, and it
rebuilds the artifact, compares the digests and tells you — in one line
and in JSON — whether your bytes are the published bytes, or the first
byte where they differ.

The normative text is [spec 51](spec/51-public-reproducibility.md); the
verdict record is [spec 47](spec/47-evidence-verdicts.md) and its schema
[`verdict.yaml`](spec/schemas/verdict.yaml); the report document is
[`reproducibility-report.yaml`](spec/schemas/reproducibility-report.yaml).

## What a reproducibility verdict carries

A `reproducibility` verdict is a signed JSON record (spec 47) with one
extra, additive block — the **reproducibility block** (spec 51 §2):

```json
"reproducibility": {
  "source_date_epoch": "1700000000",
  "toolchain": [{"name": "tfs", "version": "2.8.57"}],
  "rebuild": {"kind": "limnifs-image", "tree": "ci/fixtures/repro-payload"},
  "artifacts": [{"name": "repro-app.tfs", "sha256": "2416ccdb…", "size": 806}]
}
```

- `source_date_epoch` — the reproducible-builds timestamp pin the rebuild
  runs at.
- `sources` (optional) — `{name, sha256}` source pins (a factory source
  tarball, an input archive).
- `toolchain` — the pinned toolchain component(s) (`tfs`, `tebako`, …).
- `rebuild` (optional) — the recipe: `kind: limnifs-image` (the
  in-process LimniFS payload-image writer), the source-relative `tree`,
  and `artifact` when the verdict pins more than one artifact.
- `artifacts` — the digests the rebuild must reproduce.

A verdict without the block still verifies as before (the block is
additive). The command refuses one by name (`reproducibility-block-missing`,
exit 65) — there is nothing to reproduce against.

## The one-command rebuild

```console
$ tebako verify-reproduce repro.verdict.json --source ./tebako
```

`<verdict>` is a local verdict file, an `https://` URL, a `file://`
mirror path, or a release asset reference
(`tfs:github:tamatebako/tebako:v2.8.113#repro.verdict.json`). With it:

1. the verdict record is verified first — shape, every evidence digest,
   both signature arms against the trusted keyring, exactly as
   `tebako audit evidence verify` does;
2. the block's `rebuild` recipe runs **in process** at the block's
   `SOURCE_DATE_EPOCH` — the pin, never the ambient environment's value;
3. every rebuilt artifact is hashed and compared with its pinned digest;
4. the report is printed — the human diff summary, or the
   `reproducibility_report_schema: 1` JSON document with `--json`.

```console
$ tebako verify-reproduce repro.verdict.json --source ./tebako
OK: reproducibility verdict repro-2026-12-31-1234-a1 — 1 artifact(s), 1 matched, 0 mismatched
  verdict: reproducibility (result=pass, signature=signed) repro.verdict.json
  pins: SOURCE_DATE_EPOCH=1700000000, rebuild tree `ci/fixtures/repro-payload`
    toolchain tfs: version 2.8.57 differs from local 2.8.113 (recorded; the artifact digest below is the claim)
  repro-app.tfs  MATCH  sha256=2416ccdb… (806 B)
  result: pass (1 matched, 0 mismatched)
```

A mismatch names the artifact, both digests and sizes, and the FIRST
differing byte:

```console
$ tebako verify-reproduce repro.verdict.json --artifacts ./rebuilt
FAIL: reproducibility verdict repro-2026-12-31-1234-a1 — 1 artifact(s), 0 matched, 1 mismatched
  verdict: reproducibility (result=pass, signature=signed) repro.verdict.json
  pins: SOURCE_DATE_EPOCH=1700000000, rebuild tree `ci/fixtures/repro-payload`
  repro-app.tfs  MISMATCH  declared sha256=2416ccdb… (806 B), rebuilt sha256=9a0e…  (806 B)
    first differing byte at offset 12: declared 0x2a, rebuilt 0x2b
  result: fail (0 matched, 1 mismatched)
```

Exit 0 means every artifact reproduced its pin. Exit 83
(`EX_TEBAKO_EVIDENCE`) means a digest disagreed (`artifact-digest-mismatch`,
`source-pin-mismatch`).

### Without the source checkout (or without `tebako`)

`--artifacts <dir>` takes the outputs of the **documented external
rebuild**, named exactly as the block's `artifacts[].name`. For a
`limnifs-image` recipe that is one command with the pinned `tfs` release:

```console
$ git checkout <inputs.source_commit>
$ SOURCE_DATE_EPOCH=1700000000 tfs mkimage --format limnifs ci/fixtures/repro-payload --output repro-app.tfs
$ tebako verify-reproduce repro.verdict.json --artifacts .
```

The same comparison is available offline from the standalone verifier
(spec 49), with no store, no writer and no network:

```console
$ tebako-verify reproduce repro.verdict.json --artifacts .
```

`--source-tarball <file>` (repeatable) supplies a source archive for a
`sources[]` pin — its basename selects the pin by name, and a digest
disagreement is `source-pin-mismatch` (83).

### What is enforced, what is recorded

- **Enforced**: the verdict record (shape, evidence, signatures), the
  `SOURCE_DATE_EPOCH` pin (the rebuild runs at it), and every artifact
  digest.
- **Recorded**: the toolchain pin against the running tool's version (a
  differing version does not fail the report — byte identity is the
  claim, and a different tool reproducing the same bytes is a stronger
  result), and the source pins that were not supplied (`unchecked`).

## The report document

`--json` prints one `reproducibility_report_schema: 1` object (schema
[`reproducibility-report.yaml`](spec/schemas/reproducibility-report.yaml)):

```json
{
  "reproducibility_report_schema": 1,
  "verdict": {"id": "repro-…", "kind": "reproducibility", "result": "pass",
              "path": "repro.verdict.json", "signature": "signed"},
  "source_date_epoch": 1700000000,
  "rebuild_tree": "ci/fixtures/repro-payload",
  "sources": [],
  "toolchain": [{"name": "tfs", "expected_version": "2.8.57",
                 "actual_version": "2.8.113", "status": "mismatch"}],
  "artifacts": [
    {"name": "repro-app.tfs", "expected_sha256": "2416ccdb…", "actual_sha256": "2416ccdb…",
     "expected_size": 806, "actual_size": 806, "status": "match", "first_diff": null}
  ],
  "result": {"status": "pass", "matched": 1, "mismatched": 0}
}
```

On a mismatch `first_diff` is
`{"offset": 12, "expected_byte": "2a", "actual_byte": "2b", "expected_size": 806, "actual_size": 806}`
(bytes are 2-hex strings, `null` where one side ended at the offset).

## Continuous reproducibility

The product repo's nightly twin-run
(`.github/workflows/press-reproducibility.yml`, 04:43 UTC + manual
dispatch) images the committed `ci/fixtures/repro-payload` on two
runner classes with the same pinned `tfs` release and
`SOURCE_DATE_EPOCH`, and asserts the images are byte-identical.

- A **green** compare emits the spec 47 reproducibility verdict carrying
  the spec 51 block above — the pins and the image digest a third party
  reproduces against with `tebako verify-reproduce`. Durable publication
  (write-once release assets with the per-asset `.sha256` sidecar and the
  signature arms) requires dispatching the workflow with `evidence_tag:
  v<version>`; without it the verdict is a workflow artifact only.
- A **red** compare opens ONE drift issue whose title is the stable drift
  name `reproducibility drift: cross-host-image-identity
  (press-reproducibility)`; a later red run finds the open issue by that
  title and comments on it instead of opening another. A red verdict
  carries no `reproducibility` block.

The runtime factory's twin-run (the exe + env image, rebuilt on the
release tag's own pipeline) lives in `tamatebako/tebako-runtime-ruby`'s
`reproduce.yml` and `docs/reproducible.md`; its verdicts are spec 47
records like any other.
