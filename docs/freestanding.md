# The freestanding boundary

Status: the boundary as the v2.8 line ships it. The self-hosted CLI — a
tebako package that carries the packager — exists, is published to the
public registry, and its install-and-press loop is evidenced below; the
two remaining items are wiring, named where they live.

## The question this document answers

A tebako package promises that it runs on a host that has nothing prepared
for it. That promise is only meaningful if the set of things the host must
provide is written down, and if the set of things the product must never
reach for is enforced rather than intended. This document states both, and
names where the promise stops.

## Four audiences, four different machines

The audience rule decides what may be compiled or fetched where, and every
statement below is a consequence of it.

1. A person **running** a package needs no compilation machinery and no
   libraries beyond the platform's own. The package arrives as one file and
   starts.
2. A person building **data-only payloads** needs no compilation machinery
   either. Pressing data is an imaging operation, not a build.
3. A person building **runnable payloads** compiles only their own code. The
   interpreter, the loader and the filesystem arrive as published binaries.
4. Only a person working **on tebako itself** needs the compilers, the
   factories and the containers that produce those binaries.

Anything that would make audience 1, 2 or 3 fetch or build tebako-side
machinery is wrong by construction. Prebuilt artifacts flow downward; the
requirement to compile never flows outward.

## What a package carries

A composed package is three independently published parts, glued by the
trailer:

- the **bootstrap**, a Rust loader under the standing 3 MiB gate, which reads
  its own trailer, resolves the runtime, verifies it and hands off;
- the **runtime**, two artifacts: the interpreter executable and the
  environment image that the interpreter mounts as its own root;
- the **payload slices**, bare images that the driver mounts at their
  declared points.

The package therefore carries its interpreter and its filesystem. It does
not carry, and does not need, a compiler, a shell, a package manager, a
network client, or a copy of this toolchain.

## What the host must provide

The host provides the kernel, the platform's C library (glibc or musl on
Linux, the system libraries and ucrt on Windows, libSystem on macOS), the
dynamic loader, and a directory the program may write. It also provides the
network at install time, or a mirror when the network is absent, because
resolution is a fetch. Nothing else is required, and each of those is listed
because a package that needed more would not be freestanding.

## What the product must never require of the host

The rule is that no shipped artifact reaches for a host *tool*. The
distinction matters, because the product does spawn processes: the bootstrap
spawns the interpreter it just resolved, the launcher does the same, and the
shim dispatches to a runtime. Those are the handoff, which is the product's
whole purpose, and the spawned program is one the product published.

What the product does not do is invoke a program it did not publish. A search
of every crate's source for an invocation of `sh`, `curl`, `git` or
`mkdwarfs` finds none: HTTP is in-process (`ureq` with `rustls` and bundled
roots), imaging is in-process (the limnifs and dwarfs-t writers on their Rust
bindings), and cryptography is in-process (the vendored `rnp-rs`). A package
therefore does not care whether the host has a shell, whether `git` is
installed, or whether the platform's image tools exist.

## The gates that keep it true

Three mechanisms keep the boundary from eroding, and each is a build failure
rather than a review habit:

- the **size gate** fails any bootstrap at or above 3,145,728 bytes;
- the **export surface** is checked against a committed list, so a crate
  cannot start leaking a symbol that changes the ABI the factories link;
- `tebako doctor` answers, on a real machine, whether the store is coherent
  — locks, sidecars, orphaned artifacts — which is the same question a user
  asks when a package behaves as though the host were missing something.

## Where the boundary ends

Three operations need machinery, and they are above the line on purpose.

**Pressing** needs the CLI, because it resolves, verifies, images and signs.
That is audience 3's own machine, and the CLI arrives as a published binary
rather than a build.

**Publishing** needs a factory: the recipes, the matrices and the signing
accounts belong to the repositories that own them, never to the package.

**Signing** needs the signer, in-process, with a key the publisher holds.
Verification needs nothing beyond the sidecar digest that travels with the
artifact.

## Self-hosting: the loop, closed and measured

The CLI is distributed as a downloaded binary per platform, verified by
digest. Self-hosting goes one step further: a tebako package that *is*
the CLI, installable from the public registry like any other payload.
That package exists. The feedstock `tebako-packages/tebako-cli` compiles
nothing: it downloads the product release's CLI binary per platform,
verifies it against the release's own SHA256SUMS, and images it as a
`kind: toolkit` payload — `bin/tebako` plus the in-image manifest —
published per platform with its registry row (v2.8.73, seven triplets;
the recipe's eighth, aarch64-windows-ucrt, has no published asset yet).

The toolkit kind is the package calculus's degenerate case, now exercised
by the product itself: the manifest's executables carry no
`runtime_requirement` (spec 03 §2.2), the trailer question never arises
because the artifact is a bare image, and the dispatcher materializes the
binary from the store tree and execs it directly — the same install-time
digest verification and audit journal the interpreter path has, with no
runtime slot at all.

The loop runs on a clean store. With a fresh `TEBAKO_HOME` and the
released CLI as the one download:

1. `tebako add-registry tfs:github:tebako-packages/tebako-cli` registers
   the feedstock's public registry;
2. `tebako install tebako-cli` resolves 2.8.73, fetches the 15.6 MB
   image, verifies it against the registry row's sha256 pin (unsigned
   rides the loud warning plus the journal, per the trust law), and
   lands the `tebako` shim;
3. the shim's `tebako --version` answers `2.8.73` — the payload's
   materialized binary, not the host CLI that installed it;
4. that CLI then presses a hello payload (lean, against a ruby runtime
   resolved and verified into the same store), and the pressed package
   runs — the snake eats its tail, with every step's provenance in the
   store's journal: the unsigned-acceptance line, the
   `payload-installed` line carrying the sha256 and the origin URL, the
   `runtime-fetch-verified` line naming the signer.

What remains is wiring, not machinery, and both items are one decision
each. The official aggregate that `tebako setup` seeds does not yet
carry the tebako-cli row — the feedstock is absent from the aggregate's
`feedstocks.txt`, so a machine that has only run `tebako setup` meets
the named error 65 ("no registered registry carries a payload named
'tebako-cli'") until the feedstock's registry is added; one line in
`tebako-packages/registry` closes that. And the payload's version rides
the feedstock's upstream pin: the published CLI is 2.8.73, whose press
work area still defaults to `~/.tebako` rather than the canonical home
(tebako#1059, fixed on the product line since v2.8.80) until the pin
rolls forward and the feedstock publishes a newer self-package.

The same kind is what the factories need to press their own tooling on
tebako runtimes, which is the arc's second item: the factories' work is
build orchestration, and orchestration is a program, not a script under
an interpreter.

## The refusal that guards the other shape

The toolkit payload is the supported shape for a native tool; the
*stitched* shape is not. Pressing a project whose entrypoint is a native
binary — a four-line C program, measured on the released 2.8.60 CLI —
was once *accepted*: the press embedded a ruby runtime nobody asked for,
wrote a 20,816,080-byte package, and reported success, and the first
execution died:

```
runtime ruby-4.0.6 (cached)
tebako-driver: failed to mount image '/private/tmp/nativetool/pkg'
              at '/__tfs__': Invalid argument
Tebako intialization failed.
```

The press and the boot disagreed about what the artifact is: every entry
a stitched package runs is a program the **interpreter** runs, while a
native entry has no interpreter at all. The press now refuses the shape
up front: it reads the entry's first four bytes and refuses ELF, Mach-O
in both byte orders and PE — including the FAT/universal header that
every macOS system binary carries — with the registered code **144** and
a message naming the file, the format and both remedies. The report that
led to the refusal is tebako#925, and its transcript is the shape the
regression test pins. The toolkit payload above is the first remedy; a
scripted entry under a declared runtime is the second.

## What this document is not

It is not a claim that the boundary has been tested against every hostile
host; that is the hermeticity arc's conformance suite, which attacks the
jail and the fetch paths per release. It is the statement of what the
boundary is, so that the suite has something exact to attack.
