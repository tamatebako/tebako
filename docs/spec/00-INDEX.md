# Tebako Specifications — Index

This directory is the **normative specification set** for the tebako
packaging and loading ecosystem. It supersedes prose in READMEs and
historical plans. Code that disagrees with these specs
is wrong; a spec that disagrees with shipped, tested reality is stale —
fix one of them in the same PR. Unshipped behavior is marked **PLANNED**;
partial coverage **PARTIAL**; shipped and tested **SHIPPED**.

## Vocabulary

- **payload** — a single TFS image (`.tfs`) with an in-image manifest.
- **runtime** — a payload of kind `runtime`: provides an interpreter.
- **package / tpkg** — the three-part executable: bootstrap + slots + trailer.
- **bootstrap** — the Rust loader (`tebako-bootstrap`), process entry point.
- **TFS** — the userland virtual filesystem layer (spec 11).
- **shim** — a registered command on PATH that dispatches into a payload.
- **bundle** — the runtime publish unit (spec 36): one `<stem>.tar.gz`
  per (version × triplet) carrying the exe + env image + member pins.

## Layer model (every concept lives at exactly one layer)

| Layer | Name | Contents | Spec |
|-------|------|----------|------|
| L0 | Wire container | tpkg trailer, slots, bootstrap bytes | 02 |
| L1 | Payload manifest | IDENTITY / PROVIDES / DEPENDS, in-image YAML | 03 |
| L2 | Package semantics | runtime role, entrypoint choice, jail policy, mount composition | 03, 07, 08 |
| L3 | Resolution & trust | references, registry, cache, mirrors, signatures, encryption | 04, 05, 09, 10 |

**Orthogonality law:** runtime-or-not and entrypoint location are
orthogonal to the image format. `format_id` answers only "how do I read
these bytes". Roles are L2, declared by manifests — never encoded in the
format axis (the v1 `TPKG_FORMAT_RUNTIME` slot type is a legacy role wart,
spec 02 §6).

## Reading order

1. [01 — System overview](01-overview.md) — what tebako is, repos, crates, capabilities
2. [02 — tpkg wire format](02-tpkg-wire-format.md) — byte-exact container spec
3. [03 — Payload manifest](03-payload-manifest.md) — IDENTITY / PROVIDES / DEPENDS
4. [04 — References and registries](04-references-and-registry.md) — MECE reference syntax (+ the 2026-09-06 enterprise-networking amendment)
5. [05 — Resolution and cache](05-resolution-and-cache.md) — runtime_ref, release index, machine cache (+ the 2026-09-08 python wheel-tag mapping)
6. [06 — Launcher ABI](06-launcher-abi.md) — bootstrap → runtime handoff, exit codes
7. [07 — Shims and dispatch](07-shims-and-dispatch.md) — executable registration and version management (+ the 2026-09-05 routing amendment)
8. [08 — Jails](08-jails.md) — host-access policy, bind-mount semantics, the network axis (outbound-peer grants)
9. [09 — Trust and signing](09-trust-and-signing.md) — chain of trust, authenticated releases
10. [10 — Encryption](10-encryption.md) — encrypted volumes, key model, PQC
11. [11 — TFS virtual filesystem](11-tfs-vfs-model.md) — mounts, backends, COW, encapsulation
12. [12 — Comparisons with other technologies](12-comparisons.md) — tebako vs the field
13. [13 — Factories and releases](13-factories-and-releases.md) — source/runtime factories, drift loop, pipelines; §4a: the wrapper-factory release-tag grammar — `v<line>` or `v<line>-<N>` (N ≥ 2), the serial that lets tag-on-merge publish a second release on one tools line, flavor-aware (tebako#1248); §5a: the product release's SBOMs — one CycloneDX `.cdx.json` per non-installer part from the legs' real Cargo resolution, plus the link-unit tarballs' in-tarball build-time crate capture (SHIPPED, tebako#1120 / tebako#1121)
14. [14 — Engineering process](14-process.md) — design → implementation → validation order, coding rules
15. [15 — The info surface](15-info-command.md) — payload and package introspection (`tfs info` / `tebako-pkg info`), verification exit codes, JSON contract; §8: the SBOM evidence surface — `tebako sbom` (CycloneDX 1.6 from a closure or the degraded image inventory; deterministic by construction) (SHIPPED, tebako#1120); §8a: the runtime-artifact family — `--runtime` (env image: interpreter build + both gem classes, never closure-complete) and `--runtime-exe` (the exe re-subjected to the build-time crate capture, complete by construction) (SHIPPED, tebako#1121)
16. [16 — Distribution and installation](16-distribution-and-installation.md) — personas, channels (brew/curl|sh/tebako install), slim/fat, trust per channel
17. [17 — Runtime driver contract](17-runtime-driver-contract.md) — the language-agnostic loader↔runtime surface (argv, env, IO, exit codes); §1a: the `wasm32-wasi` host form — preopen contract, unchanged driver handoff, LimniFS-only, open-flag translation (tebako#1309); §7: the windows materialize tier (grant-gated exec-cache tree boot for zero-patch interpreters)
18. [18 — The contract graph](18-contract-set.md) — the contract-set vocabulary (era/version/mount-root), the negotiation semantics, the refusal grammar
19. [19 — The bootstrap, distributed](19-bootstrap-distribution.md) — how tebako reaches a machine without a compiler
20. [20 — LimniFS backend](20-limnifs-backend.md) — image format 5: detection, the backend adapter contract, backend cargo features, the writer path; the DEFAULT image format for `tfs mkimage` and `tebako press` (SHIPPED, v0.2.0)
21. [21 — Crypto consolidation](21-crypto-consolidation.md) — one crypto home per layer: OpenPGP keeps trust and identity, ENC keeps confidentiality, limnifs-native crypto is evidence, never anchor (PROPOSED DECISION)
22. [22 — Runtime-native interposition](22-runtime-native-interposition.md) — the generalized hooks: loader/exec/resource interposition inside the runtime, the documented interface, and the death of per-gem adapters (the spec-18 contract's runtime-internal half)
23. [23 — Declarative composition and needs resolution](23-declarative-composition.md) — the fully declarative slice stack: D1 needs / D2 composition doc / D3 press-baked union / D4-D5 operator surfaces; deny-safe by default, the needs-check law (PLANNED)
24. [24 — Declarative overlays](24-declarative-overlays.md) — write areas and key bindings: the gated COW write gate, `TEBAKO_OVERLAYS` / `TEBAKO_DECRYPT`, the record-mode fold-in, exit 68 (PARTIAL)
25. [25 — Trace observability](25-trace-observability.md) — the interception bus, `tebako trace run|explain|cover|import`, the escapes correlation (PARTIAL — all four phases' code shipped: the bus + `trace run` (T1), the spawn/resolve emission (T2), `trace cover` + the procmon converter `trace import` (T3), `trace explain` (T4); the remainder is the §8 dogfood legs, not code)
26. [26 — Payload checks](26-payload-checks.md) — the in-image self-validation contract: the `checks:` manifest block, `tebako check` at press/install/discovery moments, SKIP discipline, exit 79 (PARTIAL — the block + the engine shipped; the §3 press/install gate wiring remains)
27. [27 — Benchmarks](27-benchmarks.md) — the tebako-bench harness contract: the three arms (v1-exe / v2-press / v2-managed), suite/platforms/result documents + versioned schemas, the in-process sampler semantics (RUSAGE_CHILDREN discipline, ru_maxrss normalization), warm/cold modes and the cache-wipe set, named-gap records, statistical rules; the covenant gate on the release fan-in (SHIPPED — the covenant trips red on an injected regression, proven in CI); the controlled cross-system benchmark vs Docker/OCI, Nix, uv, npm, Bun, conda and the native host on shared fixtures with a canonical methodology digest and a signed spec 47 verdict report (§12, SHIPPED)
28. [28 — Runtime variants](28-runtime-variants.md) — one payload version, N builds keyed by `runtime_requirement`: the selector grammar on six surfaces (CLI/env/pins/composition/config/registry), the variant id derivation, the registry `variants:` grammar, the store layout, multi-engine `any_of`, the D2 key alignment (PARTIAL — §8's implementation axis SHIPPED: `provides.implementation`/`language_version`, the `any_of` list form of `runtime_requirement`, the registry engine/implementation axis on `kind: runtime` entries; the variant dimension §1–§7/§9 PLANNED)
29. [29 — The wrapper-exe driver pattern](29-wrapper-exe-driver.md) — the spec-17 driver as a standalone tebako-owned exe for repacked runtimes (openjdk, truffleruby): the wire-identical wrapper, the `layout.interpreter` declaration, kernel visibility via spec 07 §8's locked tiers (preload / seccomp-notify / exec-cache — never FUSE), failure and size discipline (SHIPPED — the seccomp-notify tier PLANNED)
30. [30 — Runtime as a spawned dependency](30-runtime-spawned-dependency.md) — the kind-runtime DEPENDS edge: a payload spawns another runtime's entries through the dispatcher (never a co-mounted VFS java, never a host fallback): the store-resident wrapper dispatch, argument carry-over by re-mount, the `expose:` shim surface, union-of-needs jails (NORMATIVE)
31. [31 — macOS signing and notarization](31-macos-signing-notarization.md) — the Gatekeeper artifact plane: payloads are data (never assessed), stitch-then-sign, the derived entitlement vocabulary + press merge, sign-then-hash, the tebako-org and publisher pipelines (PARTIAL — the pipelines ship; the repair/sign legs ride the APPLE_SIGNING_ENABLED gate)
32. [32 — Payload as a spawned dependency](32-spawned-payload-dependency.md) — the `kind: executable` DEPENDS edge's `expose:` form (schema_minor 5): a payload spawns another PAYLOAD's entries as a child through the provider's own full spec-17 dispatch (its own runtime edge, its own mounts, three-way jail union) — spec 30's machinery reused, never duplicated; the hermetic all-platform answer to interpreter-needing console scripts (xml2rfc; kills the host-python convention) (NORMATIVE)
33. [33 — Runtime-on-runtime composition](33-runtime-on-runtime.md) — a `kind: runtime` payload's OWNER edge: the depended runtime owns the process (its spec-29 wrapper + env image), the depending runtime contributes a second env image + the manifest-declared argv template (jruby on java, truffleruby-jvm on graalvm); no new wire token, no third artifact class (SHIPPED — the managed-mode dispatch, the spec 23 §13.6 press/lock row, and the driver's composition + named refusals; the standalone (bootstrap) composition is fail-closed by construction — the named 65 — and stays that way unless a future spec amends the bootstrap's exec target)
34. [34 — Windows Authenticode signing](34-windows-authenticode-signing.md) — the Windows trust plane: SmartScreen/MOTW vs AppLocker/WDAC vs AV (no server-blessed gate), the artifact plane table, stitch-then-sign and sign-then-hash, mandatory RFC 3161 timestamping, the Azure Artifact Signing decision record, the OIDC trust inventory + `WINDOWS_SIGNING_ENABLED` gate, the org/publisher pipelines (PLANNED — Azure procurement in flight)
35. [35 — Diagnostics](35-diagnostics.md) — `tebako doctor`: the five-section read-only diagnostic surface (store / dispatch / network-TLS / trust / registries), the TLS-interception naming verdict, the structured shim-report composition rule, the `doctor_schema` JSON contract (SHIPPED)
36. [36 — Release bundles](36-release-bundles.md) — the runtime publish unit: one `<stem>.tar.gz` per leg (exe + env image + member pins), the shard's additive `bundle` block, the resolver's bundle fetch/unpack/verify path, the release-topology policy (tips by default, catalog = migrations with auto line-shards, withdrawal bounds growth) — the 1,000-asset-ceiling answer (SHIPPED)
37. [37 — The registry book](37-registry-book.md) — federation: aliased policy-bearing registries (`alias/name` scoping, `require_signed`, origin binding), the locked credential-confinement model (per-registry tier over per-host, never cross-host), the explicit-host service forms (`tfs+github://`/`tfs+gitlab://` for GHE/self-hosted/Gitea/Forgejo, HTTPS-hosted registries), the installer-seeded official aggregate (never compiled in), private runtimes via MINOR 1 (SHIPPED)
38. [38 — OCI distribution](38-oci-distribution.md) — the `tfs+oci://` channel: payloads, runtime bundles, and registry indexes as generic OCI Distribution v1.1 artifacts (one artifact per file, layer digest IS the sha256 anchor), per-triplet tags (never an image index), sibling digest-tag signatures, the docker-config credential fallback + Bearer challenge flow, write-once publish, the `oci:` registry mirror field (SHIPPED)
39. [39 — Lazy range-fetch mounting](39-lazy-range-mount.md) — the eStargz insight on a seekable format: the env image mounts over HTTPS Range reads via a fifth mount-source kind (remote-range, below the format backend — transport is not a format), per-4-MiB-group publisher-anchored digests verify BEFORE any byte serves (whole-file sha256 re-verified at seal), the LAZY_SEEDING store state + background seal pass, the mount mode DEFAULT-ON (opt-out `TEBAKO_RUNTIME_LAZY=0`) with the install-time blksum cache keeping the mount-open zero-network (SHIPPED)
40. [40 — The audit ledger](40-audit-ledger.md) — `tebako audit`: the one host-local append-only record stream (the bootstrap's fetch/verify/mount/exec decisions + the driver's policy/VFS/overlay/decrypt decisions), the read-only query contract (`--since` / `--until` / `--event` / `--artifact` / `--tail`, `audit_schema: 1`), the chained-digest anchor beside the journal (`--seal`, `--verify`, exit 80), the opt-in transparency-log anchor (`--anchor <log>`, spec 41-shaped head records + RFC 6962 root, named `altered` / `removed` / `anchor-*` findings, tebako#1269), and the auditor's offline walk (SHIPPED)
41. [41 — Registry transparency](41-registry-transparency.md) — completeness for the public fabric: the canonical snapshot (one sorted line per row, every column from its SSOT), the RFC 6962 tree (domain-separated leaves, per-leaf proof lengths), the head log (`seq`/`ts`/`root`/`rows`/`prev` with a byte-exact signed payload, a fork named at the head where it happens; amended tebako#1103 — the `wkey`/`wsig` countersignature slot witnesses each head from a second-org key, verified with the primary and never instead of it, a single-signature checkpoint named as such, a forged second signature in the 71 class), amended tebako#1293/#1294 — the chain law is named as the append-only growth proof (the snapshot tree is a row-set commitment; RFC 6962 consistency proofs do not apply between sorted snapshot roots), the witness persists the last countersigned head per registry and refuses a split view, stale head, gap or non-successor, and `registry log countersign` enforces it), §8 (tebako#1295) — plural invited witnesses: the append-only head-record tree (RFC 6962 consistency proofs), the C2SP signed-note `tlog-checkpoint` publication, timestamped Ed25519 checkpoint cosignatures (type 0x04), C2SP vkeys and note keys, per-origin note witness memory, and `keygen` / `note` / `verify-note` / `cosign-note` / `consistency-proof` / `trust-note` (ML-DSA-44 type 0x06 PLANNED), `registry snapshot` / `registry log verify` / `registry log prove` / `registry log countersign`, the tombstone law on spec 04's `status: withdrawn`, and the exit classes (0 sound / 80 an integrity finding / 71 a forged head or witness seal / 72 an untrusted signer) (SHIPPED)
42. [42 — Tree solving and lockfiles](42-tree-solving.md) — one answer for a whole composition: the requirement closure over `requires:` edges (a cycle is named, a skipped edge is recorded), the candidate space as published (withdrawn rows excluded and named), the maximal-assignment law (deterministic, one version per name, no silent downgrade), named conflicts with exit 81, and `tebako.lock` (content anchors and snapshot roots, never URLs; byte-identical round-trip; `--locked` refuses drift) (PARTIAL)
43. [43 — Windows native file interposition](43-windows-native-file-interposition.md) — the parity arc for tebako#1192: boot-time self-hooking of the NT file surface (`NtCreateFile` family, never injection), sentinel-handle virtualization served from the tfs, the jail enforced at the same hook — so native extensions read the image and stay confined on windows exactly as POSIX's preload already gives the whole process (PLANNED; the spec 22 §4a `materialize_dirs:` seam is the interim declared-subtree answer)
44. [44 — Deterministic replay](44-deterministic-replay.md) — deep hermeticity: `tebako run --record <run-id>` writes the `replay-*` journal vocabulary (package/argv/cwd/env/read-set/seeds/time-source pins + output digests), `tebako replay <run-id>` re-executes a recorded run on a clean host and proves stdout/stderr/exit byte-identical; every non-deterministic axis (time, entropy, network) is a named source class — a declaration overridden by journal observation, refused with `stochastic-input` when unpinned, never silent drift; the `replay_report_schema: 1` verdict document and exit 82 (SHIPPED)
45. [45 — The compliance bundle](45-compliance-bundle.md) — `tebako compliance bundle` composes one self-contained CRA/VEX evidence directory (`compliance.json` manifest + CycloneDX 1.6 SBOM(s) + in-toto/SLSA provenance + advisory snapshot + mechanically derived OpenVEX + reproducibility verdict + `signatures/` classical/PQC arms + README), optionally as a deterministic `tar.gz`; unsigned loudly when no key is given; `tebako compliance verify <dir-or-archive>` checks every digest, signature arm, attestation and SBOM/VEX/ledger consistency strictly offline (exit 0 OK / 83 finding / 71 signature / 65 malformed / 64 usage)
46. [46 — The MCP gateway](46-mcp-gateway.md) — agent-native tool execution: `tebako mcp` (stdio MCP JSON-RPC 2.0 server), `--list [--json]` discovery (`mcp_tools_schema: 1`: payload identity, `.tfs` sha256, entrypoint, declared policy, runtime requirement, signature state), `--calls` JSON-lines mode; one call = one process launched through the loader plan (no shell, scrubbed environment, `PATH` = packaged bins), policy composed from the payload manifest ∩ caller ceilings with the tighten-only gate (a looser/malformed bound is the named exit 73), the structured result (`exit_code`, `tebako_error`, `stdout`, `stderr`, `duration_ms`, `journal_ref`, `effective_policy`), and the `event=mcp-call` journal record (SHIPPED)
47. [47 — Durable verification evidence: signed verdicts](47-evidence-verdicts.md) — a signed, schema-versioned JSON verdict per verification run (schema `docs/spec/schemas/verdict.yaml`), published write-once as release assets with per-asset `.sha256` + `.asc` + `.pqc.asc` sidecars and/or append-only git records; `tebako audit evidence verify <file-or-dir|release-ref|url> [--json]` checks the shape, evidence and subject digests, and both signature arms offline against the trusted keyring (`TEBAKO_REQUIRE_SIGNED=1` fails closed; exit 83 = `EX_TEBAKO_EVIDENCE`); `audit_evidence_schema: 1`; public pages cite the immutable artifact URL + digest, never a CI run id (SHIPPED — verifier; workflow publication rules are normative guidance)

## Locked invariants (all specs subordinate to these)

1. No shell-outs, no system dependencies, in any shipped artifact.
2. Loader size gate < 3 MB per platform, enforced in CI.
3. Tebako-owned C/C++ only in `dwarfs-t` (upstream ruby's own C source
   is vendored, not ours). Everything else Rust / pure Ruby / Docker.
4. Orthogonality law (above).
5. Transforms law: write (COW) and encryption (ENC) overlays exist ONLY in
   the Rust TFS. dwarfs-t is read-only + creation-time Writer; no backend
   learns to write.
6. YAML for all authored config/manifests; versioned JSON Schemas.
7. Signing and encryption are per-package opt-in; verification of signed
   artifacts is always strict; v1 readers never break on v2 packages.
8. Golden parity vs any C++/gem predecessor, or a documented deviation.
9. MECE reference syntax; no default service; named errors and named exit
   codes, never silent fallbacks.
