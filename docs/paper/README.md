# The tebako papers

This directory holds the citable writing for the tebako deployment
calculus, its composition companion, and the venue submission. Every number
in the papers is tied to a data source that a reader can regenerate; the
inventory is below.

## Files

| file | role |
|---|---|
| `calculus.md` | The full formal paper: primitives, well-formedness, eight propositions each with its falsifier, the audience law as a complexity theorem, trust, measured results (§8), exclusions, and the normative map. |
| `composition-calculus.md` | The companion model paper: the mount algebra, the resolution calculus, the audience law, and the measured results (§7). |
| `joss/paper.md` | The Journal of Open Source Software (JOSS) submission paper, 750–1750 words with the JOSS metadata block and required sections. |
| `joss/paper.bib` | BibLaTeX bibliography for the JOSS paper. |
| `joss/joss-meta.lua` | Build-time pandoc filter for the local PDF preview: derives pandoc's `author` from the JOSS `authors`/`affiliations` metadata. The official JOSS build uses its own template and reads the JOSS keys directly. |
| `build.sh` | Builds all three PDFs into `docs/paper/build/` with `pandoc` + `lualatex`; emits `SHA256SUMS` and `build-info.txt`. |

## Venue decision (2026-12-25)

**Target venue: the Journal of Open Source Software (JOSS)** — the honest
floor — with the full calculus paper and the Tebako Volume as the companion
specification record. The short submission artifact is
`docs/paper/joss/paper.md`.

The systems-venue path (USENIX ATC / OSDI-adjacent) is deferred. The
results folded into §8 of `calculus.md` are real but do not yet meet a
systems venue's evaluation bar:

- The measured evidence is one system's CI-runner fleet: 20 releases,
  14 budgeted covenant cells, 1,703 per-triplet readings (2026-11-27 to
  2026-12-24), 20 of 20 retained verdicts passing, one trip classified as a
  fleet move by the witness. There is no controlled head-to-head evaluation
  against containers, Nix/Guix, conda or single-file bundlers on the same
  fixtures and hardware; the comparison chapter
  (`docs/spec/12-comparisons.md`) is qualitative.
- Reproducibility is proven for the runtime pair (eight of eight factory
  legs by twin runs; two Windows legs partial by construction because MSYS2
  floats) and for a payload press across two hosts. The stitched package is
  not cross-host reproducible by construction, and the proofs are
  single-factory experiments rather than a general build-reproducibility
  result.
- The formal contribution is a set of design invariants with falsifying
  tests, not machine-checked proofs; the paper says so explicitly.

Reopen the systems-venue path when all three exist: a controlled
cross-system benchmark on shared fixtures and hardware; a deployment or
adoption record with users outside the project; and a reproducibility
table that covers the claim beyond the runtime-pair legs.

### JOSS requirements and how the draft meets them

Checked against the JOSS documentation on 2026-12-25
(<https://joss.readthedocs.io/en/latest/submitting.html> and
<https://joss.readthedocs.io/en/latest/paper.html>):

- **Paper**: Markdown `paper.md` plus `paper.bib` in the software repository,
  750–1750 words (the draft renders to about 1,500 words of body text and
  1,625 with references, under the limit), YAML
  metadata (title, authors, affiliations, date in `%e %B %Y` form), and the
  required sections: Summary, Statement of need, State of the field,
  Software design, Research impact statement, AI usage disclosure,
  Acknowledgements, References. The draft carries every section; the
  author/affiliation/date, AI-disclosure and acknowledgement fields are
  marked `[OWNER: …]` placeholders.
- **Compilation**: JOSS compiles papers from Markdown with pandoc. The
  official preview is the `openjournals/inara` container; this repository's
  `build.sh` gives an offline pandoc preview of the same source (see
  below). The submitted artifact is the Markdown, not the local PDF.
- **Pre-review gates**: the repository has more than six months of public
  development history, an OSI-approved license, a public issue tracker and
  public CI. The gate to assess before submitting is **demonstrated
  research impact**: the current evidence is the project's own use (the
  specification volume and documentation are built by a metanorma payload
  installed and dispatched through tebako) and the measured results above;
  adoption outside the project is early. The owner should judge this
  against the gate and add external-use evidence if available.
- **Submission and archive**: submission is the JOSS submission form
  (<https://joss.theoj.org/>), which creates a public review issue in
  `openjournals/joss-reviews`; after acceptance, a tagged release is
  archived (Zenodo/figshare) to obtain the DOI.

## Evidence inventory

| claim in the papers | data source | snapshot / citation |
|---|---|---|
| Performance covenant fleet (14 cells, 20 releases, 20/20 pass, 1,703 readings, one `fleet-move` trip) | `benchmarks/covenant.yaml`, `benchmarks/README.md`, `docs/spec/27-benchmarks.md`; `bench-history` branch (`latest/trend.json`, `latest/covenant-verdict.json`, `latest/report*.md`); `tebako.org/src/data/perf.json` | `perf.json` generated 2026-12-24T10:58:50Z at tebako.org commit `66b3085`; latest release run 51533945125; trend window 2026-11-27 to 2026-12-24 |
| Runtime reproducibility E2/E3/E4/E5 (all eight legs proven; two Windows legs partial by construction) | `tamatebako/tebako-runtime-ruby` `docs/reproducible.md`, `.github/workflows/twin-run.yml` | factory commit `38babce` (table filled by factory PR #475, merged 2026-12-21); E2 runs 44983654950 + 45000701327; E3/E4/E5 runs listed in `calculus.md` §8.2 |
| Reproducibility findings and fixes | factory PRs #385, #475; `tamatebako/tebako-runtime-ruby` issues #383, #384, #390; upstream `llvm/llvm-project#245566` | closed 2026-12-21 |
| Press cross-host identity and docs-alone reproduction | `tebako.org/_docs/architecture/build-reproducibility.adoc`; runs 39890850505; tebako issues #916, #942, #943, #946, #947 and tebako.org #151 | 806-byte payload image digest `2416ccdb…` |
| Owner-first asymmetry (managed composition vs standalone named 65; standalone form a recorded non-goal) | `docs/spec/33-runtime-on-runtime.md`; `crates/tebako-bootstrap/tests/compose.rs`; PR #994 | spec shipped; standalone refusal pinned |
| Falsifiers of Propositions 1–5 and 8 | `crates/tfs/tests/nested_mounts.rs`, `crates/tfs/tests/jails.rs`, `crates/tebako-driver/tests/boot.rs`, the solver suite, `crates/tebako-bootstrap/tests/compose.rs`, store/signing suites | named per proposition in `calculus.md` |

Two snapshot discrepancies are known and deliberately called out:

- `tebako.org/src/data/reproducibility.json` (generated 2026-12-05) still
  shows 3 proven / 5 pending legs. The factory's per-leg table at commit
  `38babce` (table filled by factory PR #475, merged 2026-12-21) is the
  live source and reports all eight proven.
  The site data is stale and needs regeneration in the tebako.org repository.
- `tebako.org/_docs/architecture/composition-calculus.adoc` is the site's
  copy of the companion paper and predates the results folded here; it should
  be synced from this directory in the tebako.org repository.

## Building the PDFs

Prerequisites:

- `pandoc` 3.x
- a TeX Live installation with `lualatex` (and `booktabs`, `longtable`,
  `hyperref`, `fontspec`)

From the repository root:

```console
$ ./docs/paper/build.sh
```

The script writes `docs/paper/build/{calculus.pdf,composition-calculus.pdf,joss/paper.pdf}`,
`docs/paper/build/SHA256SUMS`, and `docs/paper/build/build-info.txt` (tool
versions, source hashes, output hashes). `docs/paper/build/` is ignored by
git.

The build fixes `SOURCE_DATE_EPOCH=1798156800` (2026-12-25T00:00:00Z) and
`FORCE_SOURCE_DATE=1`, so two builds of the same sources produce
byte-identical PDFs. `lualatex` is used instead of `xelatex` precisely
because `xelatex` font subsetting is not byte-stable. Override
`SOURCE_DATE_EPOCH` for a release archive if a different PDF date is
wanted.

### Recorded build (2026-12-25)

`./docs/paper/build.sh` on this tree, with pandoc 3.11 and LuaHBTeX 1.24.0
(TeX Live 2026), exits 0 with no warnings and writes:

| artifact | bytes | SHA-256 |
|---|---|---|
| `calculus.pdf` | 82835 | `1fe698ff3140484c8d172e8f707c33bb2775baf8f3acc88d33b60f1319b375c4` |
| `composition-calculus.pdf` | 61659 | `c52d64af44ecf00de96e4b74c30b2b8a9d1aac3e4c5f25b9d2bbeacee565250e` |
| `joss/paper.pdf` | 57150 | `3e971839ac43aca75e4e8822ee5727b04de5fa09cecafccd681e7372e0c8675d` |

A second build from the same sources produces the same three hashes, and
`(cd docs/paper/build && sha256sum -c SHA256SUMS)` passes.

For the JOSS paper, the official preview path is the `openjournals/inara`
container (network access and Docker required):

```console
$ docker run --rm \
    --volume "$PWD/docs/paper/joss":/data \
    --user "$(id -u):$(id -g)" \
    --env JOURNAL=joss \
    openjournals/inara
```

## Cold-reader reproduction

A reader with only this repository, `pandoc` and `lualatex` can reproduce
the PDFs:

```console
$ git clone https://github.com/tamatebako/tebako.git /tmp/tebako-paper
$ cd /tmp/tebako-paper
$ git checkout <commit-or-branch>
$ ./docs/paper/build.sh
$ (cd docs/paper/build && sha256sum -c SHA256SUMS)
```

The recorded cold build of this branch was run in a fresh checkout on
2026-12-25; the output and the three PDF hashes are recorded in the pull
request and in tebako issue #1310. If the paper sources change, the hashes
change; re-run `build.sh` and update the recorded values.

## Owner actions required for actual submission

Nothing has been submitted yet. The submission needs the owner's account
and decisions:

1. Replace the placeholders in `docs/paper/joss/paper.md`: author name(s),
   affiliations, author order, and submission date (`%e %B %Y`).
2. Complete and confirm the **AI usage disclosure** with the tool/model
   list and scope that JOSS requires, and the **Acknowledgements/funding**
   statement.
3. Assess the JOSS pre-review gate on demonstrated research impact (see
   above) and add external-use evidence if available.
4. Submit through <https://joss.theoj.org/> with the repository URL and the
   commit/tag to be reviewed, then record the receipt in tebako issue #1310
   (venue, date, submission id/link) and attach the reviews verbatim when
   they arrive. After acceptance, tag the reviewed release and archive it
   (Zenodo/figshare) for the DOI.
5. In the tebako.org repository: regenerate `src/data/reproducibility.json`
   from the factory's current per-leg table and sync
   `_docs/architecture/composition-calculus.adoc` from
   `docs/paper/composition-calculus.md`.
