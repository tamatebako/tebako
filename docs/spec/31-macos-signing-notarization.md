# Spec 31 — macOS signing and notarization

**Status: PARTIAL — §5's org pipelines (tebako release legs + factory
runtime leg, gated on `APPLE_SIGNING_ENABLED`) and the §6.3 probe-proven
notarization gate landed 2026-09-09; §5a (the pkg installer leg —
Developer ID Installer + productsign + staple) spec'd 2026-09-12 with its
pipeline in roadmap 83 PR-2, awaiting the owner-provisioned Installer
certificate and its first armed release; §2–§4 (the tpkg `signing:` block,
press entitlement merge, the publisher pipeline) remain PLANNED
(drafted 2026-09-04).** Amends spec 03 §2 (the L1 manifest gains the `signing:` block),
spec 23 §2 (a second non-host sibling declaration) and §4 (press merges
the entitlement union). No wire-format change; no trailer change; no
change to spec 09's trust layer — Apple signing and tebako payload
signing are orthogonal planes (§1.0). First proving ground: packed-mn
(the v1 notarization user). Windows and Linux appear here only for
comparison (§7) — macOS is the only server-blessed application gate among
the supported platforms.

## 0. What Gatekeeper actually assesses

macOS assesses **Mach-O code that carries the `com.apple.quarantine`
xattr** — set only by quarantine-opt-in downloaders (browsers, Mail),
never by curl, gh, or tebako's in-process HTTP client. Data files are
never assessed. That one fact splits the artifact plane cleanly:

| artifact | kind | Apple signature | who signs |
|---|---|---|---|
| bootstrap exe | Mach-O | yes — it is the user-facing download | the tebako org, once, at tebako release |
| tebako CLI tools | Mach-O | yes | the tebako org (tebako release) |
| runtime exe (per engine × version × arch) | Mach-O | yes (§5 — defense in depth) | the tebako org (factory release) |
| env `.tfs` image | **data** | no | — |
| payload `.tfs` slices | **data** | no | — |
| stitched self-contained package | Mach-O (bootstrap + slots) | yes — **post-stitch only** (§1.2) | **the app publisher** |

## 1. The execution-model consequences (normative)

### 1.0 Two signing planes, never conflated

Spec 09's OpenPGP trust (tebako-signer) anchors trust **inside** the
tebako ecosystem: who published this payload, may my machine load it.
Apple signing is the **OS platform gate**: may this Mach-O execute on a
macOS host at all. Neither substitutes for the other; a package may
carry either, both, or neither. This spec changes nothing about spec 09.

### 1.1 Payloads are data; Gatekeeper never sees them

The interpreter exe is signed once by the tebako org; every program it
ever runs is mounted data. Notarization attaches to the *interpreter*,
never to the *program*: a payload update (metanorma 1.16.9 → 1.16.10)
re-touches no Apple machinery. An interpreted payload on macOS is
therefore **more** platform-independent than a native app, not less —
its executable carrier is shared, already-signed infrastructure.

### 1.2 Stitch-then-sign, never sign-then-stitch

Appending slots to a signed bootstrap invalidates its CodeDirectory.
Therefore `tebako press` (self-contained mode) emits an **unsigned**
stitched exe; signing is a post-press step in the publisher's pipeline
(§4). Shared-runtime (lean) packages skip this entirely: the bootstrap
bytes the user runs are the tebako org's already-signed release bytes.
Press never signs; no `--codesign` flag exists. (The `--sign` flag, when
implemented, means spec 09's OpenPGP package signing — the other plane.)

"Unsigned" is a property of the press output **by construction**, not a
request to the publisher: when the input bootstrap is a Mach-O carrying
`LC_CODE_SIGNATURE`, the press excises the stale signature before
appending slots, in the same shape `codesign --remove-signature`
produces — the command is removed from the load-command table
(ncmds/sizeofcmds decremented, the vacated bytes zeroed), the byte
stream is truncated at the superblob's `dataoff` when the superblob is
the file tail (it always is in linker output), and the `__LINKEDIT`
segment's filesize/vmsize are extended to cover the FINAL package
length (codesign strict-validates that the file ends inside a segment;
trailing bytes outside it fail validation). Universal binaries are
excised per slice without moving slice boundaries; the tail slice's
fat_arch size grows to keep the appended regions inside the slice. A
signed input would otherwise leave a stale superblob mid-file: strict
validation fails and even `codesign --remove-signature` errors out, so
the exe is un-signable downstream and un-runnable on arm64 (which
requires a VALID signature). Mach-O press output must be **codesigned
before distribution** — arm64 refuses unsigned executables; installers
do this post-press. Non-Mach-O inputs (PE/ELF) pass through untouched.
Post-press codesigning appends the superblob AFTER the trailer; readers
still find the trailer via the logical-EOF rule of spec 02 §1, so a
signed package stays fully loadable. For immediate local runs, the
`tebako press` CLI ad-hoc signs its own output (`codesign --sign -
--force` — no identity, no notarization); the publisher's real
signature replaces it downstream. Because the locator lives in the
runtime exe's embedded driver, RUNNING a signed package requires a
runtime line built from a tebako carrying it (ruby ≥ 0.16.26); a
pre-locator driver reads only the physical EOF and refuses the payload
mount (`EINVAL`). Pressing is unaffected — the press never involves a
runtime.

### 1.3 The store download plane is unquarantined by construction

The bootstrap's in-process downloader (ureq) sets no quarantine xattr,
and a bare CLI Mach-O does not propagate quarantine to files it writes —
so cached runtime exes and materialized subprocess executables (spec 29's
exec-cache tier, e.g. openjdk's `bin/java`) exec without assessment.
This is the same mechanism class as npm/pip/brew shims. Byte-identical
materialization preserves any upstream Mach-O signature (an Adoptium java
stays Adoptium-signed inside the copy).

### 1.4 Hardened runtime changes the dlopen rules

A hardened-runtime process by default refuses unsigned dylibs. A tebako
runtime dlopens native extension `.bundle`s that live as *mounted data*
and materialize unsigned — so a signed runtime's entitlement set MUST
carry `disable-library-validation` (§2). The day signing lands, the
acceptance canary re-runs: a nokogiri `.bundle` load under the signed
hardened-runtime exe (§6). Unsigned/adhoc builds need nothing — which is
why pre-signing builds probe clean and prove nothing about the signed
shape.

### 1.5 Entitlements are derived and merged, never authored per-pipeline

A slice manifest knows what it needs (`jit`, `dlopen-unsigned`, the
preload tier). Press merges the entitlement union from the composed
slices' manifests and emits the merged `.entitlements` plist for the
signing pipeline — the same "payload declares its needs" philosophy as
spec 23's jail/bind model, reviewable in the repo, SSOT-honest.

## 2. The `signing:` block (spec 03 §2 / spec 23 §2 amendment)

Additive L1 manifest key (schema_minor bump; old readers ignore it, new
readers enforce). One spelling, one grammar — MECE:

```yaml
signing:
  macos:
    entitlements:
      - id: disable-library-validation
        why: "native extension .bundles materialize unsigned from the image"
      - id: allow-jit
        why: "YJIT — MAP_JIT on arm64"
```

- `id:` is drawn from the CLOSED vocabulary of §3 — an unknown id is a
  named manifest validation error (fail-closed; Apple accepts arbitrary
  entitlement keys, but a signing profile is a security contract and a
  typo must not silently widen it).
- `why:` is MANDATORY per entry (the same discipline as spec 23 §2's
  host needs).
- The block is inert on non-macOS targets (like `when: [macos]` host
  needs): recorded, never applied, never an error.

## 3. The entitlement vocabulary (closed, normative)

| id | Xcode key | when a slice declares it |
|---|---|---|
| `disable-library-validation` | `com.apple.security.cs.disable-library-validation` | the process dlopens unsigned or materialized code — **EVERY runtime slice** (gem `.bundle`s), and any package using spec 29's preload tier (the unsigned preload dylib) |
| `allow-jit` | `com.apple.security.cs.allow-jit` | a JITing runtime (MRI with YJIT; any future jit) — MAP_JIT on arm64 |
| `allow-unsigned-executable-memory` | `com.apple.security.cs.allow-unsigned-executable-memory` | a JIT without MAP_JIT support |
| `allow-dyld-environment-variables` | `com.apple.security.cs.allow-dyld-environment-variables` | spec 29's preload tier under hardened runtime (`DYLD_INSERT_LIBRARIES` is stripped without it) |
| `disable-executable-page-protection` | `com.apple.security.cs.disable-executable-page-protection` | last resort only; press emits a LOUD warning when the merged set contains it |

Derivation rule (normative): press ADDS `disable-library-validation` to
the merged set whenever the composition carries a runtime slice and no
slice declared it — with a named info line, never silently. All other
entries come only from explicit declaration.

## 4. The publisher pipeline (fat apps; the packed-mn reference)

Lean (shared-runtime) apps do **nothing** — they ship data slices; users
run the tebako org's signed bootstrap and runtime exes. Fat
(self-contained) apps:

```
tebako press …                      # unsigned stitched exe + merged .entitlements
codesign --sign "Developer ID Application: <publisher>" \
         --options runtime --timestamp \
         --entitlements <merged>.entitlements <stitched exe>
zip <stitched exe> && xcrun notarytool submit <zip> \
         --key <api.p8> --key-id … --issuer … --wait
```

- The publisher signs with **its own** Developer ID Application identity
  (metanorma/ribose for packed-mn), never the tebako org's. Secrets live
  in the publisher's repo.
- Notarytool latency (minutes) belongs in publish pipelines, never in
  press or in run paths.
- Stapling: bare exes cannot be stapled; notarize the distribution zip
  (Gatekeeper also resolves tickets online). The pkg/dmg wrapper that CAN
  carry the offline ticket is §5a's installer leg, no longer optional
  polish.
- The composite action `tamatebako/tebako//actions/sign-notarize`
  packages exactly this sequence; the feedstock template inherits it.

## 5. The tebako-org pipeline (tebako + factory releases)

- **Sign-then-hash is mandatory.** Signing embeds a timestamp; digests
  must cover the final signed bytes. Every macOS leg signs and notarizes
  BEFORE its own publish invocation computes the `.sha256` sidecar and
  the shard (spec 13 §2a — the post-de-rendezvous shape; the pin
  flow (factory contract.yml, feedstock versions.yaml mirrors) hashes
  signed bytes). A workflow that hashes unsigned bytes and signs after is
  a bug on arrival.
- Runtime exes (factory macOS legs) sign with the §3-derived runtime
  profile (`disable-library-validation` + `allow-jit` when the build has
  YJIT) before the `.sha256` sidecars are written.
- Store artifacts are signed **even though** §1.3's downloads are
  unquarantined: corporate/MDM profiles increasingly assess unquarantined
  exec too, and the signature is the durable identity statement.
- Gating: the signing steps run exactly when the repo variable
  `APPLE_SIGNING_ENABLED=true` is set; absent secrets with the gate on is
  a fast workflow failure with a named step error, never a partial
  release. Required secrets: the Developer ID Application certificate
  (p12 + password), the App Store Connect API key (.p8, key id, issuer
  id).

## 5a. The pkg installer leg (roadmap 83 — the system pkg)

The OS-native pkg container is its own signing surface, layered OVER §5's
signed+notarized Mach-Os (the installer-over-signed-binaries stack —
spec 16 §7's three surfaces):

- **A DIFFERENT certificate.** The pkg container authenticates with a
  **Developer ID Installer** identity via `productsign` — §5's Developer
  ID **Application** certificate cannot productsign, and Apple issues the
  two as separate types (a reused CSR across the two requests is
  rejected; each needs its own). Setup mirrors §5's keychain discipline
  (`ci/macos-sign-setup-installer.sh`: throwaway keychain, import, sign
  by HASH, never by name).
- **Gating:** the repo variable `APPLE_INSTALLER_SIGNING_ENABLED=true`
  arms the pkg leg's productsign; the leg REQUIRES §5's
  `APPLE_SIGNING_ENABLED` armed beside it — a signed-but-unnotarized pkg
  is a named misconfiguration, never shipped. Secrets:
  `APPLE_DEVELOPER_ID_INSTALLER_P12` +
  `APPLE_DEVELOPER_ID_INSTALLER_P12_PASSWORD` beside §5's set.
- **Notarize + STAPLE.** The pkg goes through notarytool like any Mach-O
  zip, but unlike a bare exe a pkg CARRIES the stapled ticket — `xcrun
  stapler staple` makes the stapled pkg pass Gatekeeper **offline** (the
  §6.3 note's "stapling exists only for pkg/dmg containers" becomes
  load-bearing here). This is the macOS first-run answer for managed
  machines.
- **Content:** the release's own signed bytes only — the leg downloads
  this release's four PATH tools back from the release and verifies each
  against the macOS leg's sign-then-hash fragments before wrapping
  (spec 16 §7 rule 2). Install root `/opt/tebako`, PATH via
  `/etc/paths.d/tebako` (SIP-safe), no user-scope files.
- **Ship gates (all in-leg, before upload):** `pkgutil
  --check-signature` names the Installer identity; `xcrun stapler
  validate`; `spctl --assess -t install -v` — for a pkg this IS the
  right assessment (unlike §6.3's bare-exe carve-out); and ALWAYS (armed
  or not) a real `installer -pkg -target /` rehearsal proving the payload
  lands and the installed tool runs. A disarmed leg still builds +
  rehearses the pkg (the template's CI signal) and ships NOTHING.

**Posture (locked 2026-12-04):** prove-and-ship coupled, per leg class,
honest about what each can prove.

1. **Signed tag legs prove + ship coupled.** The full trust-path
   rehearsal — sign, notarize, staple, `spctl --assess` (§6.3a), the
   real `installer -pkg -target /`, and the detached seed's effects
   within the budget — is the shipping gate and is never lowered.
   Developer ID + notarization is Apple's blessed path and stays
   durable; this proof is the shipping authority.
2. **Unsigned legs prove structurally and ship nothing.** Apple trust
   evaluation refuses unsigned packages on current runner images
   (`PKInstallErrorDomain Code=101`, macOS 26+ — the macos-latest image
   moved, and unsigned installs are going away everywhere). The
   structural rehearsal (the pkg's contents + the postinstall contract)
   is the honest form for those legs: it proves the container is
   well-formed; the runtime proof lives on the signed legs. The refusal
   is the structural-expected outcome, never a failure — and nothing
   ships from an unsigned leg anyway.
3. **Gate triage, never waiver by reflex.** An ambiguous, uniform-ratio
   breach (a host slowdown whose ratio holds) adjudicates as ambient;
   an extreme outlier (e.g. `dispatch.version.warm` at 68 s against the
   bound — the 0.17.16 getcwd-spin shim, packed-metanorma's v1.18.9-2
   build) root-causes as a defect. A noisy gate is usually an unrooted
   bug; fixing the bug is the answer, not lowering the gate.
4. **Runner images are never pinned to keep unsigned live-install
   rehearsals alive.** The retirement treadmill is not worth buying
   proof for a dev-mode path (unsigned pkgs are not production); the
   structural fallback above is the durable form.
5. **Failures downstream of a gate are downstream, not primary.** A
   release-creation gate blocking the upload legs (the v1.18.9-2
   `release not found` chain) is fixed at the primary failure, never by
   shipping around it.

## 6. Acceptance (fail-closed, one CI tier each)

1. **The dylib canary** — a signed hardened-runtime runtime exe loads
   nokogiri's `.bundle` from a mounted image (dogfood covers it). Failure
   signature: `code signature … invalid` / dlopen refusal.
2. **The JIT canary** — with `allow-jit` merged, `RUBY_YJIT_ENABLE=1
   <signed runtime> -e 'abort unless RubyVM::YJIT.enabled?'` passes on
   arm64 (the phase-0 probe, re-run against the signed exe).
3. **The notarization gate** — for bare CLI Mach-Os, `codesign --verify
   --strict --check-notarization -R=notarized <exe>` plus a
   quarantine-xattr exec canary (each notarized binary is left marked
   `com.apple.quarantine`, so the leg's own ship gate / boot smoke runs
   it under Gatekeeper's exact download path) pass in the release
   workflow before the per-asset `.sha256` sidecars are computed. The check POLLS with a
   bounded budget: the notary service's `Accepted` verdict precedes
   online-ticket visibility by seconds-to-minutes (the v2.8.1 x86_64
   leg failed 3 s after `Accepted` while arm64's passed 1 s after, the
   identical script and identity having passed both legs in v2.8.0) —
   `stapler staple` on the pkg path polls the same way. A ticket that
   never becomes visible fails the leg, named, never a user box.
   `spctl -a -vv -t execute` is
   NOT the gate for standalone executables: it is bundle-oriented and
   rejects bare CLI Mach-Os BY DESIGN ("the code is valid but does not
   seem to be an app") regardless of notarization state — proven by the
   spec-31 sign-probe (tebako#522, run 34319254822). Stapling likewise
   exists only for pkg/dmg containers: `xcrun stapler validate` applies
   where a stapled container ships, never to a bare exe (its ticket is
   online-only, resolved by Gatekeeper at first exec).
4. **Press validation** — `--platform macos-*` with a runtime slice and
   no `disable-library-validation` in the merged set after derivation is
   unreachable (§3 derives it); an unknown entitlement id fails the
   manifest validation with the named error; entitlement flags on
   non-macOS targets are a named press error.
5. **The pkg gates (§5a)** — on an armed leg, in-leg before upload:
   `pkgutil --check-signature` names the Developer ID **Installer**
   identity (never the Application one), `xcrun stapler validate` proves
   the stapled ticket, `spctl --assess -t install -v` accepts
   (`source=Notarized Developer ID`), and the `installer -pkg -target /`
   rehearsal runs the installed tool. The §5a wire-up's proving run is
   roadmap 83's first armed release.

## 7. The other platforms (comparison, non-normative)

Windows: Authenticode signing is a reputation input to SmartScreen, not a
server-blessed gate — nothing here applies; the Authenticode story is its
own spec riding the same sign-then-hash law (spec 34 — Azure Artifact
Signing; #542). Linux: no platform gate at all.

## 8. Landing order

1. This spec + the spec 23 §2 sibling note (docs-only PR).
2. The tpkg model + press merge + plist emission + §6.4 validation
   (product PR).
3. The tebako release workflow macOS signing legs behind
   `APPLE_SIGNING_ENABLED` (CI PR; secrets are the owner's task).
4. The factory macOS runtime signing leg (after the YJIT phase-0 PR —
   the entitlement profile depends on the YJIT verdict).
5. The packed-mn signing leg (publisher secrets — the metanorma org).
