# 42 — Tree solving and lockfiles: one answer for a whole composition

**Status: PARTIAL** (the payload-edge solve, the named-conflict contract
and the lockfile ship with this spec; the runtime-edge seam is spec 05's
resolver and is refused by name until it is wired — §2 states it).

## 1. What resolution does today, and what it cannot do

Resolution today answers ONE question at a time: an entrypoint declares
`runtime_requirement`, the dispatcher picks the newest COMPATIBLE runtime
(spec 05 §4). That is a per-edge decision, and it is correct for what it
covers — a single app over a single runtime.

A composition is not one edge. A press names payloads; each payload's
`requires:` names more payloads, runtimes, toolkits and data; each of
those resolves against a different registry row. Today each edge is
satisfied independently, in traversal order, and two edges that cannot
both be satisfied are discovered as a *runtime* failure — a mount
`EEXIST`, a runtime that does not match — after the package was built.
First-fit over a tree is an accident that usually works.

The tree is a constraint problem, and it has one honest answer: the
maximal assignment that satisfies every edge at once, or a named conflict
that says which requirement, which candidates, and why.

## 2. The requirement closure

The solver's input is a **requirement set**: the edges declared by the
press recipe, closed over the edges of every payload it selects.

```
closure(R0):
  R = R0
  repeat
    for each r in R whose candidate is already fixed by the assignment:
      R += the chosen payload's own requires:      (spec 03 §2.3)
  until R is stable
```

| edge kind | candidate space | skipped when |
|---|---|---|
| `language` | **spec 05's resolver, not a second copy of it**: the solver calls the dispatcher's own runtime-edge pick (engine + optional implementation + constraint against the runtime index), so a runtime edge has exactly one implementation in the ecosystem (invariant 10) | never |
| `runtime` | same seam, spec 30's spawned shape | never |
| `toolkit`, `data` | `kind:` rows with that `name`, constraint on `version` | the host triplet is absent from the edge's `triplets:` list |
| `app` | `kind: app` rows with that name | same as above |

**The runtime seam is named while it is open.** The first implementation of
this spec solves payload edges; a `language` or `runtime` edge is refused
with `solve-runtime-edge` (exit 81) and the message points at spec 05's
resolver, rather than carrying a second matcher that would drift from the
dispatcher's. Closing the seam is a change to this spec's status, not a
silent behaviour.

Two closure rules that are not negotiable:

- **A cycle is a named error**, not a stack overflow: an edge whose
  target is already on the path that produced it closes a loop and
  cannot be part of a satisfying assignment. The search abandons that
  branch (so a candidate superset never unsolves a solvable set — §4's
  monotonicity law), and when no acyclic assignment exists the refusal
  is `solve-cycle`, naming the path as declared
  (`data a@1.0 -> data b@1.0 -> data a@1.0`). It can be legitimate to
  *repeat* a payload in two branches — that is a DAG, not a cycle, and
  it resolves once.
- **A skipped edge is recorded, not silent.** The lockfile carries
  `skipped: [{edge, triplet, reason}]` so a reader can see that the tree
  on this host is smaller than the tree in the manifest.

**Where the per-payload edges come from.** They are not in the registry,
and that is the layer model working as designed: L3 mirrors resolution
fields only, while DEPENDS is L1 (spec 03 §2.3). The caller — the press,
which holds the payloads or has just read their in-image manifests —
supplies each candidate's edges as a **closure map** keyed
`<kind> <name>@<version>`. The solver's answer is therefore a function of
three inputs: the seed edges, the closure map, and the registry
documents. Nothing is fetched; a candidate whose edges are absent from
the map is a named `solve-closure-missing`, never an implicit "assume no
dependencies".

**Every edge carries its source.** A conflict names not just the edge
but who declared it. A seed edge's source is the requirement set itself,
unless the press authors a `source:` on the edge (naming its recipe). An
edge that rode the closure is STAMPED by the solver with the closure key
`<kind> <name>@<version>` of the chosen candidate whose L1 `requires:`
supplied it — the key the press filed the edges under is the one
authority, and a source authored inside a closure entry's list is
overwritten, never trusted (spec 00 §10).

## 3. The candidate space is the registry, as published

Candidates come from the registry document(s) the press is configured
with (spec 04), never from a network probe:

- `status: withdrawn`, `yanked` and `quarantined` rows are **not
  candidates** (spec 04 §2, registry MINOR 13), and a conflict whose only
  satisfying rows are non-active names them with their status — "nothing
  satisfies" and "the only candidate was yanked/quarantined/withdrawn" are
  different findings;
- a row is a candidate for a triplet only if that triplet appears in its
  `platforms:` (or the row is `universal`);
- the constraint language is the one already specified (spec 05 §4):
  ranges (`>= 3.3, < 5.0`) for pure-language edges, ABI lines
  (`~> 3.3.0`) for native-extension edges. The solver uses the same
  parser the dispatcher uses — one grammar, two callers.

## 4. The assignment law

An assignment is a map `(kind, name) -> (version, triplet, artifact
sha256)`. Among all assignments satisfying every edge of the closure, the
solver returns **the maximal one**, ordered by:

1. higher `version` is preferred for the first `(kind, name)` in
   canonical order (kind, then name — byte order, no locale);
2. then higher `version` for the next entry;
3. then the lexicographically smaller artifact digest.

Consequences worth stating as laws, because they are the properties the
tests must hold:

- **Determinism.** The answer is a function of (closure, registry
  bytes). Not of hash-map iteration order, not of traversal order, not of
  which mirror served the document. Two runs over the same inputs
  produce the same assignment and the same lockfile bytes, and the order
  the registry documents are configured in changes neither the answer
  nor a refusal.
- **Core-consistent.** The returned assignment satisfies every edge of
  the expanded closure — the seed edges and every chosen candidate's own
  `requires:` — and every row it carries exists in the candidate space
  as published: matching kind, never withdrawn, and published for the
  triplet the row locks.
- **Monotone in the candidate space.** Widening the candidate space
  (another configured registry, a newly published row) never turns a
  solvable set into a conflict: the search is complete, so a former
  solution remains a solution and is found. For a flat requirement set
  (no candidate contributes further edges) no chosen version decreases.
- **No silent downgrade.** A lower version is chosen only when no higher
  one is part of any satisfying assignment, and the lockfile records the
  chosen version — a reader can always see what was picked.
- **One version per name.** The model has no side-by-side versions of
  the same payload — `(kind, name)`: a data slice and a toolkit that
  share a name are two payloads and coexist; two versions of one
  `(kind, name)` is a conflict, not a multiply-mounted tree.

## 5. Conflicts are named, and they exit 81

```
solve-conflict: <edge as declared> (declared by <source>)
  needs <kind> <name> <constraint> on <triplet>
  candidates: <v1>, <v2>, <v3>
  excluded: <v1> — <reason>; <v2> — <reason>
  pinned: <name> <version> is already required by <forcing edge> (declared by <source>) — one version per name
  fix: <the smallest change that would satisfy it>
```

A failing resolution names the conflicting edges and their sources —
never a silent pick, never a bare error. Two slices requiring disjoint
ranges of one payload render as:

```
solve-conflict: data shared < 4.0 (declared by toolkit slice-b@1.0.0)
  needs data shared < 4.0 on aarch64-macos
  candidates: 3.5.0
  excluded: 4.1.0 — constraint
  pinned: shared 4.1.0 is already required by data shared >= 4.0 (declared by toolkit slice-a@1.0.0) — one version per name
  fix: relax one of the two edges — data shared < 4.0 or data shared >= 4.0 — so one version of shared satisfies both, or split the composition
```

The `pinned:` line is present exactly in the one-version-per-name case:
the first line names the edge the search could not satisfy, the pinned
line names the edge whose pick fixed the name — each with its source.

| reason | meaning |
|---|---|
| `constraint` | the version exists but does not satisfy this edge's constraint |
| `platform` | the version exists but publishes no artifact for this triplet |
| `withdrawn` | the only satisfying rows are withdrawn (and this is printed) |
| `yanked` | the only satisfying rows are yanked (spec 04 §2, MINOR 13) |
| `quarantined` | the only satisfying rows are quarantined (spec 04 §2, MINOR 13) |
| `pinned` | another, already-required edge forces a different version of the same name — the report names that edge and its source |
| `closure` | the chosen candidate's `requires:` are absent from the closure map (`solve-closure-missing`) — the press must supply L1 |

The report rows are a set over version spellings: a version excluded in
several documents for different reasons renders ONE reason by a fixed
priority — a live copy anywhere wins, then `yanked`, then `quarantined`,
then `withdrawn`, then `platform`, then `constraint` — never the
documents' order (the determinism law of
§4 covers the refusal text too).

Exit code **81** (`EX_TEBAKO_SOLVE`) for a conflict, `81` for lockfile
drift (§6), `64` for a malformed requirement set. All three are named;
none is a silent fallback. (`81` is the first code above the allocated
`65`–`80` range; the table in spec 06 gains the row in the same change.)

## 6. The lockfile

`tebako.lock` — YAML, one document, written by the solver and read by the
press. Its bytes are a function of the assignment alone:

```yaml
lock_version: 1
assignments:                    # canonical order: kind, then name
  - kind: data
    name: iso-codes
    version: "2024.2"
    triplet: universal
    sha256: "…"                 # the artifact's own anchor
  - kind: language
    name: ruby
    version: "4.0.7"
    triplet: aarch64-macos
    sha256: "…"
skipped:
  - edge: "toolkit gtk-layer"
    triplet: x86_64-linux-musl
    reason: triplet-not-listed
registries:                     # content, never a URL
  - snapshot: "…"               # spec 41 §2's canonical snapshot root
```

Laws:

- **No URLs, no timestamps, no host names.** A mirror URL in a lockfile
  would make the same tree lock differently depending on where it was
  solved. The `registries:` rows carry the *snapshot root* (spec 41 §2)
  of the document the assignment was solved against, which is a content
  identity and is comparable across mirrors.
- **Round-trip.** `solve(closure, registries)` followed by
  `solve(closure, registries, lock)` returns the same assignment and
  re-renders byte-identical bytes (`lock-roundtrip` in the test names).
- **`--locked`.** A press under `--locked` refuses to change the
  assignment: any difference between the lockfile and the solve is
  `lock-drift`, exit 81. The drift is NAMED before the two full
  listings — each entry that changed (`drifted:`, with the locked and
  solved versions, or the anchor drift when only the digest moved), each
  the lock holds but the solve no longer assigns (`dropped:`), each the
  solve assigns but the lock does not carry (`added:`), and the same
  three classes for skipped rows (`skipped-drifted:` with the locked and
  solved reasons, `skipped-dropped:`, `skipped-added:`) — then the two
  assignments and skipped rows print line by line. That is the flag CI
  uses, and the reason a green run stays green.
- **Invalidation is explicit.** A lockfile from a different
  `lock_version` is refused by name; one whose `registries:` snapshot no
  longer matches the document in hand is refused by name
  `lock-stale-registry` (exit 81), listing the locked and current
  roots — never "re-solved silently and rewritten".

## 7. What this does not cover

- **Inside a payload's own ecosystem.** A payload carrying `Gemfile.lock`
  or `package-lock.json` is authoritative for what it vendors (spec 26's
  press already requires a lockfile for node). The solver resolves
  payloads and runtimes; it does not resolve gems.
- **Signature and trust policy.** Selection happens before verification;
  a verified-failed artifact fails the fetch, not the solve (spec 09).
- **Deltas and transfer.** The lockfile records digests, so a fetch can
  plan deltas from them (spec 39) — planning is downstream of solving.
- **Cross-registry fetching.** A tree spanning two registries solves
  under this spec today only if both documents are configured inputs; the
  transport story is spec 04's.
