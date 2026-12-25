---
title: "Tebako: hermetic software distribution by mounted images and a deployment calculus"
authors:
  - name: "[OWNER: author name]"
    affiliation: "1"
affiliations:
  - index: 1
    name: "[OWNER: affiliation]"
date: "[OWNER: submission date, e.g. 25 December 2026]"
bibliography: paper.bib
---

# Summary

Tebako is an open-source packaging and loading system that makes a
program's runtime hermetic without a container. A program, its language
runtime, and any accompanying data are distributed as filesystem images,
mounted read-only inside one process, and never extracted to disk. A
package is an ordinary executable: it reads a fixed-width trailer at the
end of its own file, resolves a separately distributed runtime, verifies
every fetched artifact by SHA-256, mounts the images, applies a
declarative jail policy, and starts the program. The project also ships
the model behind that machinery as a small formal system — a deployment
calculus with primitives, well-formedness conditions, and propositions
each paired with the test that falsifies it — and a normative
specification set versioned with the code.

# Statement of need

Deploying software is not a function of its source alone. The host's
package mirror at install time, the order libraries were installed, the
user's `PATH` and the kernel all enter the result, so two installations
of the same program can differ invisibly. The established escapes each
pay a different price. Static linking makes the program closed over its
libraries by changing how it is built, at the cost of plugins and
dynamically loaded extensions [@drepper2003static]. Container images
reproduce an operating-system userland and require a container runtime
or daemon [@oci2024]. Single-file bundlers embed an interpreter and
extract it beside the executable, leaving host state and fixing the
runtime to the bundler's own [@bun]. Content-addressed package managers
make *builds* reproducible derivations over declared inputs, and still
depend on a host-maintained store at run time [@dolstra2008nixos;
@courtes2013guix].

Research software in managed languages feels this directly: a group
distributing a tool needs a reader to have no compiler, no container
daemon, and no writable installation tree. Tebako takes a fourth
position: the artifact is closed over a runtime and a set of payloads by
*mounting* images rather than extracting them, so the closure is real
while the program remains an ordinary process. The design makes one
question central that extraction answers implicitly — how the pieces
compose — and answers it with an algebra and a resolution calculus. The
scholarly contribution is that model and its evidence discipline, not a
new image format alone: an audience law stated as a complexity theorem
over who must compile, a mount algebra with proven dispatch properties,
and a trust model in which verification is a fetch-time property.

# State of the field

Containers [@oci2024] and their registries solved distribution at the
granularity of a userland; the ecosystem's digest, signature and
transparency-log machinery is the model Tebako borrows most from.
Nix [@dolstra2008nixos] and Guix [@courtes2013guix] made
content-addressing the basis of reproducible builds; their guarantee is
enforced at build time and assumes a store at run time, whereas Tebako
enforces closure of a single run and keeps the store as a cache.
Conda distributes prebuilt native binaries across platforms [@conda] and
has broader binary breadth, at the cost of environments that are
directories rather than images. AppImage packages a desktop application
as one file [@appimage], typically extracted or FUSE-mounted without a
composition algebra or a runtime store. Single-file bundlers such as
Bun's compile mode [@bun] address the same "no runtime on the host"
problem by embedding and extracting an interpreter, fixing the runtime
and preventing one package from composing another. The comparison
chapter in the project's specification set (`docs/spec/12-comparisons.md`)
carries the axis-by-axis matrix, including where each alternative wins.
Tebako complements containers rather than replacing them: a container
answers isolation, Tebako answers hermeticity and composition of a
single process. Its separation of dispatch from resolution
follows the build-system taxonomy of [@mokhov2018build]. The systems it builds on are cited because the
comparison is only credible when the systems are named.

# Software design

A package has three independently distributable parts. A **loader** is a
small native executable (size-gated below three megabytes per platform)
that reads the trailer, resolves the runtime, verifies fetched bytes and
hands off. A **runtime** is two artifacts: the interpreter executable
and an environment image of its files, published together, pinned
together and downloaded once per machine into a shared content-addressed
store. **Payloads** are images carrying code, data, fonts or other
runtimes, each self-describing through a manifest at
`/__tpkg__/manifest.yaml` inside the image. The trailer is a fixed-width
structure at end of file recording slot offsets, sizes, format
identifiers, mount points, a runtime reference, a launcher ABI version
and a flag word; its version is fixed forever and extensions ride flags
rather than version bumps.

Several design choices carry the system. The default image format is
LimniFS, a pure-Rust, content-addressed writer (`tfs mkimage`), so the
imager builds everywhere Rust builds with no system dependencies. The
runtime composes mounts by longest-prefix dispatch over normalized path
components: disjoint mounts are order-independent, nesting is not a
special case (five levels are proven at the table and through the
driver), duplicate mount points fail with `EEXIST`, and any failure
unmounts everything rather than leaving a partial composition. The
dependency solver takes a closure map because the registry mirrors
resolution fields only while dependency declarations live in the
payload's own manifest; it returns the maximal assignment under a
stated total order and reports a conflict as a named structure. A solved
assignment serializes to a lockfile whose entries carry content anchors
and canonical snapshot roots, never URLs, so the same tree locks
identically from any mirror. Trust is fetch-time: a `.sha256` sidecar is
the anchor, signing is opt-in with strict verification, and the audit
journal records unsigned runs; verification is never repeated per run.
That is distribution integrity; attestation of how an artifact was built
is complementary, and the project's reproducible-release evidence is
aligned with the Reproducible Builds [@reproduciblebuilds] and in-toto
[@intoto2019] models.

The formal companion states five primitives, four well-formedness
conditions and eight propositions, each with its falsifier; the paper
does not claim machine-checked proofs, only design invariants with an
enforcement path. One asymmetry is deliberate: when a runtime payload
names an owner runtime, managed dispatch composes the owner-first
handoff, while a standalone boot is owner-blind by construction and
refuses with the named exit code 65 rather than booting an owner-less
composition. The standalone owner-first form is a recorded non-goal
because the lean package plus the shared cache already delivers
download-once-run-forever, and the trade-off is stated rather than
hidden. The trade-off of mounting is a compressed read path and a
Windows host that materializes a tree where POSIX reads lazily; both are
recorded per platform. Isolation is left to the host: the jail policy
governs reachable host paths, not the network.

# Research impact statement

The project has a public development history spanning a v1 line and the
v2 line described here, with continuous releases, a public specification
set and continuous integration. Evidence is published by the
repositories that own it and regenerated by CI rather than transcribed.
A performance covenant gates fourteen budgeted cells across seven runner
triplets on every release; the snapshot of 2026-12-24 covers 20 releases
with 20 of 20 retained verdicts passing and 1,703 per-triplet readings in
the trend window 2026-11-27 to 2026-12-24 (`tebako.org/src/data/perf.json`,
built from the `bench-history` branch). The one trip in the window was
classified `fleet-move` by the fleet witness (native drift ×1.80, pair
delta ×1.03), not as a product regression. Runtime rebuilds are compared
by twin runs on two independent cold arms: the factory's per-leg table
at commit `38babce` (filled by factory PR #475, merged 2026-12-21)
reports all eight legs byte-identical for the interpreter (pre-signing
where signing rewrites published bytes) and environment image, two Windows legs
partial by construction because MSYS2 floats, and the E2 pair crossed
runner providers; the proofs found and fixed real leaks (a gemspec writer
fingerprint, build-log debris, a link-time hash class, and an Apple
clang loop-vectorizer nondeterminism filed upstream) rather than muting
a row. A payload press reproduced identically across two hosts
(the same 806-byte image digest on ubuntu-24.04 x86_64 and macos-14
arm64), and a docs-alone reproduction against released binaries failed
four times before succeeding and found four real defects, all fixed.

The ecosystem dogfoods itself: the project's own specification volume is
built by a metanorma payload installed via Tebako and dispatched through
its shim, and runtime factories for Ruby, Python, Java, Node, Bun, PHP,
R, Julia and .NET publish runtime pairs consumed from the same store.
External adoption in research is still early; that is the next milestone,
and the registry, conformance kit and reproducible-release evidence are
in place for it.

# AI usage disclosure

AI coding assistants were used during development of parts of the
software and documentation, and in drafting and copy-editing this
manuscript. The human author(s) reviewed, edited and validated all
AI-assisted output and made the core design decisions.
[OWNER: confirm this statement and list the tools/models and scope as
JOSS requires before submission.]

# Acknowledgements

[OWNER: acknowledgements and funding statement before submission.]
