# The composition calculus of tebako

*A draft for circulation. It describes the model as implemented, states the
tractable properties, and names the ones that are not tractable. Numbers are
measurements from this repository and its sibling factories, cited where they
appear.*

**Abstract.** Tebako packages a program and its runtime as mounted filesystem
images rather than as a container userland or an extracted tree, and that one
choice turns packaging into a composition problem. This paper gives the
composition a formal account: the three primitives (loader, runtime, payload),
the mount algebra with its three proven properties (order independence among
disjoint mounts, depth without special cases, duplicate points as named
errors), the resolution calculus that makes a composed package's content
deterministic and lockable, and the audience law, which states and stratifies
the system's central usability theorem — compilation flows inward and never
outward, so each audience's obligations are strictly weaker than its
predecessor's. Trust is a fetch-time property throughout: verification happens
when bytes move, never when they run. The paper closes with the properties the
model provably does not have, because a composition system that cannot state
its boundaries cannot be reasoned about.

## 1. The problem

A program written in a managed language is not runnable on a host that lacks
its runtime. The usual answers are a container image, which ships an operating
system with the program, or a bundled interpreter tree, which extracts a private
copy of the runtime beside it. Both answers work. Both make a choice the author
may not want: the first requires a container runtime on the host and a daemon to
supervise it, and the second makes every installation pay for a full extraction
and leaves the extracted files unverified after they land.

This paper describes a third shape. The program and its runtime are packaged as
filesystem images, the images are mounted without extraction, and the process
reads its standard library through the mount. The shape makes one question
central that the other two answer implicitly: how are the pieces *composed*?
A mounted model has an algebra where an extraction model has a directory, and
the algebra is what this paper is about.

## 2. The model

A package has up to three independently distributable parts, and the separation
is load-bearing rather than cosmetic.

**A loader** is a small native executable that reads the package's own trailer,
resolves the runtime, verifies what it fetched, and hands off. It is the process
entry point of every package, which is why it is size-gated: a loader that
carried the runtime would be a bundled tree again.

**A runtime** is two artifacts. One is the interpreter executable; the other is
an image of the runtime's files, which the interpreter reads as its root. The
two are published together, pinned together, and downloaded once per machine.

**A payload** is an image of the program and whatever else it brings: code, data,
fonts, other runtimes. A payload declares what it is and what it needs in a
manifest that lives inside the image, so a payload describes itself without a
side channel.

The trailer that ties them together is a fixed-width structure at the end of the
file, carrying slot records with offsets, sizes, formats and mount points, and a
header naming the runtime reference and the ABI the loader speaks. The format
version is fixed forever; extensions ride flags rather than version bumps, so a
reader from an earlier era never breaks on a package from a later one.

Well-formedness is decided syntactically before any trust question arises. Names
obey a grammar (payload names, versions and mount points are all checked by the
same component rule, and a malformed spelling is a named error, never a guess);
manifests carry a schema version and a reader rejects by name any schema it
predates; and versions move through *eras* — a tag era exists so that a
numbering scheme retired by an architecture change can never be reoccupied by
accident, which is what makes "the newest release" a well-defined phrase inside
a repository that has shipped two architectures. None of these rules is
cryptographic. They exist so that the trust machinery above them — digests,
signatures, transparency logs — operates on objects whose identities were never
ambiguous in the first place.

## 3. The algebra of mounts

Mounting is a partial function from paths to images. The table resolves a lookup
by taking the longest mount point that prefixes the requested path, so a mount at
`/a/b` shadows a mount at `/a` for every path beneath it, and a path that only
matches `/a` falls through to it. Three properties follow, and each is proven by
the product's own suites:

1. **Order independence among disjoint mounts.** Two mounts whose points are
   disjoint cannot shadow each other, so the order in which they were added does
   not affect any lookup. The property is what makes multi-mount composition
   predictable.
2. **Depth is not a special case.** A mount nested inside another behaves
   exactly as a top-level mount does; the table is recursive, not a two-level
   map. Five levels are proven at the table and through the driver's own argv
   path, and a standing fixture presses a five-level package and asserts that
   every level answers from its own mount.
3. **A duplicate mount point is an error, never a merge.** Two images claiming
   the same point would make the result depend on insertion order, which the
   first property forbids, so the operation fails with `EEXIST` and the package
   does not mount partially.

Unmounting removes one level and does not cascade into its ancestors or its
children, which is what allows a mount to be replaced without rebuilding the
table beneath it.

Runtime-on-runtime composition adds one level to the same algebra and keeps
an asymmetry the model states rather than hides. When a runtime payload names
an owner runtime, the owner provides the process and the depending runtime
contributes its environment image at its declared mount. A managed dispatch
composes that handoff (the shim has done so since v2.5.0): the owner's
environment image mounts first, the depending runtime's image mounts at its
declared point, payloads follow in triple order, and the entry resolves
against the first mount whose manifest is not the depending runtime's own
image (spec 33 §1). A standalone boot is owner-blind by construction: the
bootstrap hands the depending runtime's exe and image over with the app
payload, the owner resolves into the store off its expose-less spawned row,
and the driver refuses with the named exit code 65 because the depending
image's `layout.interpreter` names an owner exe that is not mounted — never a
silent owner-less boot. The falsifier is
`crates/tebako-bootstrap/tests/compose.rs::an_on_runtime_owner_row_resolves_into_the_store_but_is_never_composed_bootstrap_side`
(spec 33; shipped and pinned). The standalone owner-first form is a recorded
non-goal: the lean package plus the shared cache already delivers
download-once-run-forever, the form has no user ask, and it would add a
permanently tested branch to the trailer grammar, mount order and shim
resolution. It revives on a concrete ask for one self-contained file in a
network with no mirror path where the fat package does not suffice.

## 4. The resolution calculus

A payload's manifest declares requirements: a language runtime with a constraint,
a toolkit at a name, data at a version, or a spawned runtime with an engine and
an implementation axis. Resolving one requirement in isolation is a scan; resolving
a tree is a constraint problem, and the two are different enough to deserve
different machinery.

The solver takes three inputs: the seed edges, a closure map that supplies each
candidate payload's own requirements, and the registry documents. The closure map
exists because the layer model forbids the alternative: the registry mirrors
resolution fields only, while the dependency declarations belong to the payload's
own manifest, so a solver reading the registry alone would have to invent an
empty dependency set. A candidate absent from the map is a named error, never an
implicit leaf.

Among the assignments that satisfy every edge, the solver returns the maximal
one under a stated order: higher version first for the earliest name in canonical
order, then the next, with the artifact digest breaking ties. Because the order
is total and the search backtracks, the answer is a function of the inputs alone
and not of iteration order or of which mirror served the document. A conflict is
reported as a named structure — the edge as declared, the candidate versions, the
reason each was excluded, and the smallest change that would satisfy it — rather
than as a failed mount discovered after the package was built.

The solved assignment serialises to a lockfile whose entries carry content
anchors and each registry's canonical snapshot root, never a URL. That choice is
what makes the same tree lock identically from any mirror. A press under a locked
mode refuses a different assignment line by line; the mode exists because an
automated build that silently re-solves is a build whose green result no longer
means what it did yesterday.

## 5. The audience law

The model's hardest property is not technical but allocational: who must install
a compiler. Four audiences exist, and the system stratifies them deliberately.

1. **The runner** of a package downloads it and runs it. No compilation
   machinery, no libraries, no runtime installation — the package is
   self-describing and the loader fetches and verifies what it needs.
2. **The data packager** (fonts, datasets, documents) presses a payload of pure
   content. The toolchain arrives as binaries; nothing of tebako's own stack
   compiles on that machine.
3. **The application packager** compiles only their own code. The loader, the
   imager, the resolver and the signing machinery all arrive as published
   binaries, so the packager's build graph contains the application and nothing
   else.
4. **The ecosystem developer** — the only audience that compiles tebako itself —
   builds the factories and the product.

The theorem the architecture maintains is one directional law: *compilation
flows inward and never outward*. Formally, every artifact an outer audience
consumes is produced by an inner tier and verified by content digest at the
boundary, so the correctness obligations of audience *n* are independent of the
toolchain state of audience *n+1*. The law is checkable — the release chain publishes only through its own
audited pipeline, whose per-release gates (the loader's size limit, the
dynamic-dependency audit that proves the binaries need nothing beyond the
system loader, and the link-unit contract checks) exist precisely to keep
the boundary load-bearing — and it is the difference between a packaging
system and a build system that happens to distribute. A system that lets a
build dependency leak across the boundary (a header the runner must compile
against, a toolchain the packager must install) has made its outermost
audience into its innermost one, and the leak is always discovered by the
user least able to repair it.

The law has a measurable consequence the project guards in continuous
integration: the loader binary stays under three megabytes per platform, because
the runner's trust surface is exactly the loader plus the digest sidecars, and a
loader that grew a runtime's worth of machinery would violate the law by
construction.

## 6. Trust as a fetch-time property

Verification happens when bytes are fetched, not when they are run. The anchor is
a digest published beside the artifact, and the loader checks the served bytes
against it before the runtime starts. Runtimes are fetched once per machine,
verified once, and mounted thereafter, so the per-run cost of trust is zero and
the per-fetch cost is one hash.

Signing is an opt-in axis, independent of the shape: an unsigned package is
accepted with a loud notice and a journal entry, and a requirement for signed
packages fails closed. The separation matters because the integrity check and the
provenance claim answer different questions, and a model that conflated them
would either over-claim for unsigned packages or refuse them.

A registry may publish a transparency log, and a reader can then prove that a row
was present at a stated tree size from a single root, and that the log only grew.
Silence is the remaining attack — a registry that publishes no log cannot be held
to completeness — and the model names that limitation rather than papering over
it.

## 7. What was measured

The composition model is cheap to state and expensive to get right; the numbers
below are the ones this repository can defend, each tied to the artifact that
produced it.

- A five-level nested composition, pressed and executed, serves every level from
  its own mount.
- A re-press of an unchanged project takes 4.6 to 5.0 seconds on a release build
  once the deploy driver's image is cached by content, against 9.7 to 10.5
  seconds before that cache existed.
- A cold press, including a 28.4 MB runtime download, takes 31.7 seconds on the
  same machine, of which the download is 7.2 seconds.
- A delta between two consecutive runtime images moved 100 percent of the bytes,
  because the images shared no identical block group. The negative result is
  reported because it is the measurement that redirected the work: lazy seeding,
  not delta, is the optimisation that pays on the current image framing.

### 7.1 The performance covenant fleet

Every release now runs the benchmark suites and gates fourteen budgeted cells
(spec 27 §11.1; `benchmarks/covenant.yaml`): bootstrap latency, steady CPU and
I/O throughput, compile speedup against the frozen v1 package, filesystem and
stdlib ratios against the on-system interpreter, peak RSS, teardown latency and
materialisation-vs-extraction ratio, and the author loop. The public feed at
2026-12-24 covers 20 releases (20 of 20 retained verdicts `pass`), 1,703
per-triplet readings across the fourteen cells on seven runner triplets, in the
trend window 2026-11-27 to 2026-12-24 (`tebako.org/src/data/perf.json`,
generated 2026-12-24 from the `bench-history` branch's `latest/trend.json` and
`latest/covenant-verdict.json`). Each release is gated; the latest release
(run 51533945125) reads:

| cell | bound | latest | window range |
|---|---|---|---|
| first-response, cold (s) | $\leq$ 3 | 1.63 | 0.55–2.81 |
| first-response, warm (s) | $\leq$ 3 | 2.15 | 0.58–3.42 |
| boot-to-entry, cold (s) | $\leq$ 3 | 1.61 | 0.54–2.79 |
| boot-to-entry, warm (s) | $\leq$ 3 | 2.13 | 0.58–3.38 |
| steady CPU throughput (ratio to native) | $\geq$ 0.35 | 0.69 | 0.47–0.96 |
| steady I/O throughput (ratio to native) | $\geq$ 0.20 | 0.39 | 0.27–1.84 |
| warm compile speedup (ratio to v1) | $\geq$ 1.0 | 1.19 | 1.12–1.98 |
| stat tree walk (ratio to native) | $\leq$ 26 | 11.8 | 1.01–21.3 |
| stdlib load, mounted vs native (ratio) | $\leq$ 24 | 16.7 | 3.52–17.6 |
| peak RSS (MiB) | $\leq$ 640 | 476.6 | 200.7–479.0 |
| teardown exit (s) | $\leq$ 0.5 | 0.020 | 0.000–0.037 |
| materialize vs extract (ratio) | $\leq$ 3.7 | 3.05 | 0.36–3.15 |
| author-loop re-press (s) | $\leq$ 8.5 | 7.27 | 5.93–7.27 |
| author-loop first run (s) | $\leq$ 2.5 | 0.85 | 0.14–1.97 |

The compile, materialise-vs-extract and author-loop cells have fewer than 139
readings each because those workloads declare named platform gaps
(`benchmarks/platforms.yaml`); a missing arm is reported as a gap, never as an
invented ratio. One trip occurred in the window: on 2026-12-07 (run 47908920881)
first-response and boot-to-entry warm reached 3.42 s and 3.38 s, and the fleet
witness classified both as `fleet-move` (native drift ×1.80, pair delta ×1.03)
rather than a product regression.

### 7.2 Reproducibility of the runtime pair

The runtime factory compares two independent cold rebuilds of the same tree with
`twin-run.yml`; the experiments are E2 (two independent Linux runners across
providers), E3 (macOS twin), E4 (Windows twin) and E5 (a time- or pool-separated
twin). The per-leg table in `tamatebako/tebako-runtime-ruby` `docs/reproducible.md`,
as of commit `38babce` (table filled by factory PR #475, merged 2026-12-21),
reports all eight legs proven — the interpreter digest (pre-signing where
signing rewrites the published bytes) and the environment-image digest are
byte-identical across the two cold arms of the same commit, and the macos-arm64 E5 pair 31 minutes
apart reproduced the same exe (`877888e6...`) and image (`ecf7d7a5...`) digests.

| leg | experiment | proving runs | exe | image |
|---|---|---|---|---|
| linux-gnu × x86_64 | E2 | 44983654950 + 45000701327 | `4d858ae0...` | `206081a8...` |
| linux-gnu × arm64 | twin | 50822818677 | `27dc8bfe...` | `2d9a4de6...` |
| linux-musl × x86_64 | twin | 50828847963 | `02b32333...` | `8a910a81...` |
| linux-musl × arm64 | twin | 50822838165 | `d8ddfe2f...` | `36c34647...` |
| macos × x86_64 | E3 | 50819531105 | `304fcb61...` | `a420000a...` |
| macos × arm64 | E3 + E5 time pair | 50810276034, 50815842639 | `877888e6...` | `ecf7d7a5...` |
| windows × ucrt64 | E4 | 50778172108 | `e8be7b9b...` | `23877eed...` |
| windows × ucrt-arm64 | E4 | 50813837995 | `d62c3ffe...` | `ec010d2b...` |

Linux legs compare published bytes (unsigned); macOS and Windows legs compare
pre-signing digests because signing rewrites the published exe. Both Windows
legs are partial by construction: MSYS2 rides a rolling repository recorded in
the toolchain block rather than pinned, so byte-identity holds only while that
resolution stands; macOS legs record floating brew formulae the same way. The
proofs found and fixed real leaks — the rss gemspec writer fingerprint and
`mkmf.log` debris in shipped images (factory PR #385), the link-time mtime hash in
darwin extension bundles (`LC_UUID`/CDHash; pinned `-Wl,-S` and `-mcpu=apple-m1`),
and an Apple clang 16 loop-vectorizer nondeterminism on `bigdecimal.c`
(llvm/llvm-project#245566; retired by the owner's `-fno-vectorize` pin on
darwin-arm64). The stitched package is not cross-host reproducible by
construction — it embeds the host's bootstrap and runtime pair — while a
payload press is: identical content pressed on ubuntu-24.04 x86_64 and
macos-14 arm64 gave image digest `2416ccdb...` (806 bytes; run 39890850505). A
docs-alone reproduction against the released v2.8.60 binaries failed four times
before succeeding and found four defects (tebako #942, #943, #946, tebako.org
#151; plus #944 closed via #947), all fixed.

## 8. What the model does not do

It does not isolate. A package runs as the user who starts it, and the jail
policy governs which host paths it may reach, not whether it may reach the
network. Isolation is a container's job.

It does not resolve dependencies inside a payload's own ecosystem. A payload that
carries a language-level lockfile is authoritative for what it vendors; the
solver composes payloads, not gems.

It does not make a registry honest. A registry that publishes no transparency log
can withdraw a row silently, and no reader-side mechanism detects that.

It does not yet solve runtime edges with its own machinery: those are resolved by
the dispatcher, and the solver refuses them by name rather than duplicating the
dispatcher's matcher.

It does not make the owner-first form standalone. A managed dispatch composes
the owner-first handoff; a standalone boot is owner-blind by construction and
refuses with the named exit code 65 rather than booting an owner-less partial
composition (spec 33). The standalone owner-first form is a recorded non-goal:
the lean package plus the shared cache already delivers download-once-run-forever,
and the form would add a branch to the trailer grammar, mount order and shim
resolution that must be tested forever; it revives on a concrete sealed-network
ask where the fat package does not suffice.

## 9. Related work

Container images and their registries solved distribution at the granularity of a
userland, and the ecosystem's trust machinery — digests, signatures, and
transparency logs — is the model this paper borrows most from. Bundled
interpreters solved the "no runtime on the host" problem directly, at the cost of
extraction. Content-addressed stores, from Nix onward, made the case for
addressing bytes rather than names, which is why the lockfile in this model
records content and not locations. This paper's contribution is narrow: an
algebra for mounting composed images, and a resolution calculus that makes the
composition's answer deterministic and auditable.

## 10. Conclusion

Mounting rather than extracting turns packaging into a composition problem, and a
composition problem needs an algebra, a solver, and a lockfile before it can be
trusted. The model described here has all three, has them tested at the depth a
user can feel, and states plainly where it stops.

## Appendix A. The specification map

Every claim in this paper has a normative home in the product's specification
set (`docs/spec/`, versioned with the code); the paper is the account, the
specifications are the proof obligations.

- **The primitives (§2)** — the wire container and the trailer:
  spec 02; the payload manifest: spec 03; the launcher handoff: spec 06;
  the runtime-as-image contract: spec 17.
- **The mount algebra (§3)** — the virtual filesystem model and the
  longest-prefix rule: spec 11; the composition laws (nested mounts,
  duplicate points, rollback): spec 17 and spec 23.
- **The resolution calculus (§4)** — the reference grammar and registry
  mirror rules: spec 04; the store layout and the content anchor:
  spec 05; the solver and the tree order: spec 42.
- **The audience law (§5)** — the four audiences and the inward-flow
  rule: spec 00 (the locked invariants) and spec 19 (the bootstrap
  distribution chain the law constrains).
- **Trust (§6)** — signing and verification: spec 09; the transparency
  log and its named limitation: spec 41; the audit journal: spec 40.
- **The measurements (§7)** — the reference-suite fixtures and the
  performance covenant: spec 27; the reproducibility claim and its per-leg
  evidence: `tamatebako/tebako-runtime-ruby` `docs/reproducible.md`.
- **The boundaries (§8)** — the jail policy's scope: spec 08; the
  runtime-on-runtime composition and its standalone refusal: spec 33.

The specification set itself is versioned with the code it describes, and
its public rendering lives on the project site; the two are checked into
the same repository so a claim and its proof cannot drift apart.
