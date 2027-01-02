# The preload shim's host fast path

The interposition shim (`crates/libtfs-preload`, spec 07 §8 tier 1)
routes every intercepted path call through the engine, whose state is one
process-global lock (`tfs::context`). Correct, and for a multi-threaded
interpreter it means one shared cacheline per `stat` of a host file the
runtime does not even hold. The fast path (`crates/tfs/src/fastpath.rs`,
spec 22 §2.2) answers the host passthrough for a path no mount touches
without that lock. It is an optimisation, and these are the invariants
that keep it one:

1. **The filter is derived, never authored.** It is a fixed-size set of
   64-bit prefix hashes of the mount table (every mount point and every
   strict ancestor of one), republished by the context on every
   mount-table or policy mutation and read through a seqlock. Nothing
   authors it; it cannot disagree with the mount table for longer than a
   publication in flight (a reader retries, never reads half a set).
2. **A miss falls back.** A probe answers "outside" only for a canonical
   absolute path whose every prefix hash-misses the mount-point set and
   whose full-path hash-misses the boundary-ancestor set. A hash
   collision, a saturated table, a dlmap-cache spelling, a relative path,
   a trailing slash, a `.`/`..`/empty component, a bare drive — all of
   them answer "ask the engine".
3. **The jail stays authoritative.** The fast answer exists only while
   the bound policy provably never denies (the open default with no
   grants, no airgap, not the record policy). Under any policy that can
   deny or journal — including an OPEN default with an ro grant, where a
   write is `EROFS` — every call takes the engine path, so the verdict,
   the errno, the trace and the audit-journal line are the engine's,
   bit for bit. The shim's jail tests are unchanged and green.
4. **A memo caches a decision, never a descriptor.** After the engine
   answers the host passthrough, the verdict is remembered for the
   current published generation (bounded, per-thread, generation-keyed);
   any mount-table or policy change kills every entry, and a COW mount
   disables the memo. A path→fd memo is impossible by construction: two
   opens of one path own independent offsets, so the engine's fd table is
   the descriptor state and its only owner.
5. **Observability is unchanged.** The fast path emits the engine's own
   host `open`/`stat` events and the spec 25 §9 counters, with the same
   shapes (including the `no-mounts` reason), so a capture or a
   `tebako trace run --timing` waterfall reads the same stream before
   and after. What moves is wall time.
6. **A mount at `/` gains nothing, honestly.** The app payload mounts at
   `/` in the v2 dispatch shape, which covers every absolute path: the
   image must be consulted, so the filter answers "ask the engine". The
   memo then carries the repeated host probes of the same spelling.

The measurement axis is spec 27 §11.3 (`concurrency` covenant cell,
`ruby-statloop16` / `python-statloop16` workloads) and, for the routing
layer itself, `libtfs-preload`'s `host_path_scaling_sixteen_way` test.
