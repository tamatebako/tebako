# Spec 03 — Payload manifest (L1)

Normative specification of the in-image manifest: every payload is a
**self-describing artifact**, not a blob. Status: SHIPPED (the block + the
engine shipped; the §3 press/install gate wiring remains — the checks
block's discoverability row).

## 1. Location and form

- Path: `/__tpkg__/manifest.yaml` — inside the image, at a well-known
  location. No sidecars, no central service.
- Format: **YAML** (the locked convention for all authored configuration
  surfaces). The versioned grammar: `docs/spec/schemas/payload-manifest.yaml`
  (the registry's authored form; `crates/tpkg/src/manifest.rs` mirrors it).
- Emission compatibility: the writer quotes plain string scalars that a
  YAML 1.1 parser resolves as a non-string (RFC 3339 timestamps, and
  `yes`/`no`-style words), so the emitted document reads identically
  under YAML 1.2 (Rust `serde_norway`) and YAML 1.1 consumers such as
  Ruby's Psych safe loader. The grammar stays YAML 1.2; the quoting is
  an output rule, and readers still accept either spelling.
- Integrity: the manifest is inside the image, so it is exactly as
  tamper-proof as the content and is covered by the image's digest and
  signature. Any consumer (bootstrap, dispatcher, `tfs` CLI, a foreign
  project) reads it through TFS itself.

## 2. The three blocks

Every manifest is **IDENTITY + PROVIDES + DEPENDS** on a common
provenance/trust layer.

### 2.1 IDENTITY (all kinds)

```yaml
schema_version: 1
kind: app | data | toolkit | runtime | language
name: metanorma
version: 1.2.3
producer: {tool: tebako-cli, tool_version: 0.16.0}
created: 2026-07-26T00:00:00Z
source: {src_sha256: "…", commit: "…", builder: "gha:run:123"}
sbom:                                 # optional — populated by `tebako press --sbom`
  ref: "/__tpkg__/sbom.cdx.json"     #   the embed location of the composite SBOM
                                      #   (spec 15 §8c; non-empty, a resolved
                                      #   in-image path)
  sha256: "<64 lowercase hex>"        #   additive (tebako#1475): the sha256 of the
                                      #   embedded /__tpkg__/sbom.cdx.json bytes —
                                      #   the manifest pins the SBOM (never the
                                      #   reverse; see §7)
digest:
  tree_hash: "…"                      # plaintext merkle root over the tree MINUS the
                                      # manifest path — semantic identity (CAS)
  blob_sha256: "…"                    # transport identity — see the fixed-point rule
signing: {state: unsigned | signed, keyid: "…", mechanism: openpgp}
encryption: {state: none}             # or per-part list {paths, algorithm, envelope_refs} — NEVER keys
era: 2                                # OPTIONAL (additive — schema_minor 17, spec 18):
                                      # the contract era this manifest speaks; absent =
                                      # era 1 (the undeclared pre-era), a declared value
                                      # is >= 2. Consumers that require the contract
                                      # refuse by name (spec 18 §2.2); old readers ignore
                                      # the key (the unknown-field rule).
annotations: {…}                      # free-form; unknown keys preserved
```

### 2.2 PROVIDES (kind-specialized)

**app** (executable):
```yaml
entrypoints:                          # ARRAY — multi-entry suites; N=1 for simple apps
  - name: metanorma                   # the command name (shim registers under this);
                                      # spec 07 §1a: dot-free [a-z0-9][a-z0-9_-]* —
                                      # entries[0] is the primary (exposed bare),
                                      # every later entry is a secondary exposed
                                      # namespaced <primary>.<secondary>
    path: /app/bin/metanorma          # inside the image
    args_default: []                    # interpreter-side defaults composed BETWEEN interpreter
                                        # and entry by the runtime driver (spec 17 §1 — the single
                                        # owner, tebako#503) — java: ["-jar"]. A ZERO-runtime entry
                                        # has no driver: the shim appends them as the program's
                                        # leading args.
    runtime_requirement: {engine: ruby, constraint: ">= 3.3, < 5.0"}
      # OPTIONAL — omit entirely for native entrypoints (see below);
      # range for pure-language; abi-line "~> 3.3.0" for native-extension payloads.
      # engine names the LANGUAGE — mri/jruby/truffleruby are all `ruby`;
      # the OPTIONAL `implementation:` narrows to one (spec 28 §8).
      # The value may ALSO be a LIST of such maps — `any_of` semantics,
      # OR in declaration order — when the admissible set differs per
      # implementation (spec 28 §8); an entry without `implementation:`
      # matches at the language level (the runtime's language_version).
    # native-extension entrypoints ALSO pin the implementation and the
    # platform line:
    runtime_requirement: {engine: ruby, implementation: mri, constraint: "~> 3.3.0", abi: "arm64-darwin-23"}
      # abi = the runtime's own platform string the extensions were built
      # against (ruby: Gem::Platform.local.to_s). The version line and the
      # platform line are ORTHOGONAL — resolution checks both (spec 05 §5).
      # an `abi:` in force REQUIRES `implementation:` — an ABI is
      # per-implementation by construction (spec 28 §8).
    params:                             # OPTIONAL (additive — schema_minor 22):
                                        # the entrypoint's DECLARED call surface
      - name: pattern                   # the one declaration a tool author
        type: string                    # writes; the MCP gateway derives the
        description: "text to match"    # tool's inputSchema from it and routes
        required: true                  # the call's arguments (spec 46 §3.5)
      - name: count
        type: integer                   # string | integer | boolean
      - name: loud
        type: boolean
      - name: greeting
        type: string
        argv: ["--greet", "hi-{value}"] # the argv tokens the parameter
                                        # contributes; {value} = the value
  platforms: [x86_64-linux-gnu, aarch64-macos]  # native-ext apps are triplet-bound;
                                                # universal only for pure-language
capabilities: {exec: true, read: true}
```

`params` (additive — schema_minor 22; old readers ignore the key) is the
ONE declaration of an entrypoint's named call surface, owned by the
payload manifest and consumed by the MCP gateway (spec 46 §3.5): the
gateway advertises exactly these parameters in the tool's `inputSchema`,
binds each to the entrypoint's argv through `argv:` (default `--<name>`
then the value for `string`/`integer`; `--<name>` alone for a boolean
that is `true`), and refuses any argument the entrypoint does not declare
by name. `name` is one argument token (no whitespace, `=`, `;`, `,` or
leading `-`), unique within the entrypoint and never one of the gateway's
own arguments (`argv`, `cwd`, `env`, `limits`); `type` is `string`,
`integer` or `boolean`; `required: true` makes a call without the
parameter a named refusal; an `argv:` template for a value parameter
must carry a `{value}` placeholder and a boolean template must carry
none. Validation is the same at press and at consume (spec 18 §3: the
grammar is additive — a pre-minor-22 reader ignores the key and learns
nothing about the parameters; a newer reader never invents one).
`capabilities` may also carry **`host`** (any kind): the host-access jail
the payload was built to need — a REQUEST the dispatch surfaces compose
with the user's tightening, never a grant to itself. spec 08 §4 is
normative for its shape (`default`, `mounts`, `network`, `argument_files`,
`resources` — the §2.2 consumption bounds — and `hardened` — the §2.3
kernel-hardened profile, which requires the `deny` default).

**The shim-name alphabet (spec 07 §1a, enforced at authoring/press
time — payload-manifest schema_minor 20):** every declared entrypoint
name (app entrypoints and runtime spawn entrypoints), toolkit
executable name, and `requires[].expose[]` / `expose_primary[]` name is
a dot-free `[a-z0-9][a-z0-9_-]*` primary/secondary name. A dot is the
namespace separator, never part of a declared name; a violating name is
a named manifest error when pressed or published, never a dispatch
surprise. Consumer validation stays permissive for published artifacts
(schema evolution law): a legacy dot-bearing secondary entrypoint from
an older press remains dispatchable via `tebako run <payload>:<name>`
but is never exposed or namespaced as a shim.

**Zero-runtime entrypoints (locked):** an entrypoint whose executable is
native (or self-contained) needs NO interpreter payload — inkscape-class
slices, static binaries, shell-free tools. Such apps declare no
`runtime_requirement` and the dispatcher mounts zero runtime payloads.
Runtimes (ruby today; python, julia, others tomorrow) are just one
payload kind among many — never an assumed layer.
A SUITE is one package with N entrypoints — the shim layer exposes one
command per entry, each dispatching to its own image and its own runtime
requirement (spec 07).

**Completeness (locked 2026-08-29):** `entrypoints` declares EVERY command
the image carries that a user may invoke directly — it is the payload's
command declaration, not a primary-executable field. A bundled CLI (a
font manager, a bibliography tool) is as much a provided command as the
app's namesake. The declaration is the COMPLETE inventory; exposure is
an orthogonal per-entrypoint key:

```yaml
  - name: fontist
    path: /bin/fontist
    active: false     # OPTIONAL (default true) — declared but NOT
                      # PATH-registered at install
```

`active` is the payload author's default exposure. The three tiers of a
command's life are distinct and separately owned (tebako#1004):

1. **Declared** — the payload author's complete inventory
   (`provides.entrypoints[]`). Everything dispatchable lives here;
   `tebako run <name>` resolves against this tier alone, so every
   declared command runs regardless of the other two tiers.
2. **Default-active** — the payload author's choice of which declared
   commands claim a PATH name by default (`active: true`; absent the
   key the entry is active). This is a DEFAULT, never a lock: it
   decides only what an unqualified install links.
3. **Linked** — the installing user's per-machine choice of which
   commands actually hold `~/.tebako/shims/<name>`. The installer's
   default is the default-active set; `--only-shims`/`--no-shims`
   narrow it at install (spec 07 §1), `tebako shim hide|expose` adjust
   it afterwards (spec 07 §3), and a hidden name stays hidden across
   reinstalls. The disable axis (dispatch refusal, spec 07 §0) is
   orthogonal to all three tiers and composes with them: a command can
   be linked yet disabled (the shim stands, dispatch refuses) or
   hidden yet enabled (the PATH name is free, `tebako run` answers).

An inactive-but-declared command (tier 1 without tier 2) stays
dispatchable — `tebako shim enable <name>` links it on demand, `tebako
run <name>` reaches it directly, and the user's per-machine
enable/disable always overrides the manifest default (spec 07 §3).
Additive on the wire: pre-flag readers ignore the key and register every
entrypoint (the pre-flag behavior). The declared names are also the only
set a self-contained package's `entries[]` may draw from (§6): the L2
entry names mirror the L1 declaration — one SSOT, cross-checked by
`tebako-pkg validate` (tebako#494).

**runtime** (provides an interpreter):
```yaml
provides: {engine: ruby, implementation: mri, version: 4.0.6, language_version: "4.0", abi_line: "4.0", platform: x86_64-linux-gnu}
  # engine = the LANGUAGE; implementation (REQUIRED for kind: runtime) =
  # which ruby this is (mri/jruby/truffleruby — spec 28 §8).
  # version = the implementation's OWN version line (jruby: 9.4.8);
  # language_version = the language level it implements (jruby 9.4 → "3.1";
  # for mri the two are identical). spec 05 §5 matches on both.
built_from: {src_sha256: "…", patch_set: "v0.2.8"}
env: {GEM_PATH: …}
entrypoints:                          # OPTIONAL (additive — schema_minor 4, spec 30 §2):
  - name: jing                        # the commands this runtime boots as a SEPARATE (spec 07 §1a dot-free grammar)
    path: /bin/jing.jar               # process for a consumer's `kind: runtime` edge
    params: [...]                     # the entrypoint's declared call surface (schema_minor 22; spec 46 §3.5)
    args_default: ["-jar"]            # `expose:` list — the app-entrypoint grammar minus
                                      # runtime_requirement (a runtime runs on itself).
                                      # Absent/empty = the runtime serves only as a
                                      # primary co-mounted runtime.
windows_boot: materialize             # OPTIONAL (additive — schema_minor 11, spec 17 §7):
                                      # the runtime's interpreter cannot consume the
                                      # driver's mounted images on windows (zero-patch,
                                      # no interposition tier) — boot from the extracted
                                      # exec-cache tree instead. Absent = the interpreter
                                      # reads the mounts directly (ruby). POSIX never reads it.
capabilities: {exec: true, read: true, runtime: true}
on_runtime:                           # OPTIONAL (additive — schema_minor 6, spec 33 §2):
  {runtime: java, role: owner,        # the runtime-on-runtime composition block: present
   constraint: "~> 21"}               # iff this runtime declares an owner edge (the
                                      # coupling validates at the manifest level). Old
                                      # readers ignore the key — and find no owner edge.
```

**data** (read-only):
```yaml
mount_semantics: {suggested: /usr/share/fonts}
consumers: [any]
capabilities: {exec: false, read: true}
```
**The data-slice press (`tebako press --data <dir|file> --mount
<guest-path>`, tebako#1454):** a data slice carries no interpreter and no
entrypoint — `provides.capabilities` is exactly `{exec: false, read:
true}` and the kind declares no `entrypoints`. It is an ordinary payload
otherwise: the same IDENTITY/digest block, the same bare `.tfs` image,
the same trust surface (the outer `.sha256` sidecar / detached `.asc`).
The press authors the manifest:
`provides.mount_semantics.suggested` records `--mount`, a directory's
contents become the image tree (a single file lands at the image root
under its basename), the payload name is the output file's stem and the
version the reproducible press stamp (`SOURCE_DATE_EPOCH`-respecting).
The image build stamps `identity.digest.tree_hash` exactly like any
press (§7); `blob_sha256` stays the authored advisory placeholder. A
source tree that already carries a `__tpkg__/manifest.yaml` is refused by
name — the verb authors the slice's manifest, it never discards an
author's. `mount_semantics.suggested` is a SUGGESTION: what exposes the
slice at a guest path is the launcher's mount grant (spec 17 §2.1), never
the manifest itself.

**toolkit** (native layer, e.g. gtk/qt): as runtime, minus the interpreter
contract; PROVIDES names libraries/tools other payloads DEPEND on.

### 2.3 DEPENDS (`requires:`)

```yaml
requires:
  - kind: language            # a language runtime edge
    engine: ruby
    implementation: jruby     # OPTIONAL — absent: any implementation of the
                              # engine whose language_version satisfies the
                              # constraint (spec 28 §8)
    constraint: "~> 3.3.0"
  - kind: toolkit             # a native toolkit layer
    name: gtk-layer
    constraint: ">= 3.24, < 3.25"
    triplets: [aarch64-macos, x86_64-linux-gnu]   # resolves on these hosts
                                                  # only — skipped elsewhere
                                                  # (the per-edge rule below)
    mount: /__layers__/gtk
  - kind: data
    name: iso-codes
    constraint: ">= 2024.1"
    mount: /__app__/share/iso-codes
  - kind: runtime             # a SPAWNED runtime edge (additive — schema_minor 4,
    engine: java              # spec 30): resolves through the RUNTIME index into the
    implementation: temurin   # OPTIONAL (spec 28 §8)
    constraint: ">= 21"       # store's runtimes/ area and is NEVER co-mounted — its
                              # wrapper exe executes FROM THE STORE.
    expose: [java, keytool]   # OPTIONAL — the depended entries this payload surfaces
                              # (spec 30 §3's shim surface)
    expose_primary: [java]    # OPTIONAL (additive — schema_minor 20, spec 07 §1a):
                              # names in expose marked primary (exposed bare);
                              # the rest are secondaries exposed namespaced
                              # <payload-primary>.<name>
    registry: acme            # OPTIONAL (additive — schema_minor 14, spec 37 §3):
                              # the edge resolves ONLY through this registry alias
                              # ([a-z][a-z0-9-]*; whether the alias EXISTS is
                              # resolution-time's UnknownRegistryAlias, never the
                              # manifest's call — a manifest is installable against
                              # a book that names it)
```

- Dependency edges may also name **provided executables** (e.g. an app
  requiring the `inkscape` command resolves against the PROVIDES of the
  inkscape payload) — the provides/requires graph resolves capabilities,
  not just payload names.
- A **`kind: runtime`** edge is spec 30's spawned dependency: the
  depended runtime is dispatched as a CHILD process through its
  store-resident wrapper (never co-mounted, never materialized);
  resolution placement, the spawn wire, the jail union, and the shim
  surface are spec 30 §2–§5's. EXCEPTION: when the DECLARING payload is
  itself `kind: runtime` and the edge carries NO `expose:`, the edge is
  an OWNER edge — runtime-on-runtime composition (spec 33): the depended
  runtime owns the boot's process, and the declarer contributes a second
  env image plus the `on_runtime` argv template.
- **MOUNT RULE (locked):** the mount point is declared in the CONSUMER's
  manifest (docker-compose volume semantics): the consumer's code knows
  where it looks for things; the provider never dictates its mount
  location. The dispatcher resolves the capability, then mounts at the
  consumer-declared path — top-level or inside the app's memfs namespace.
- **Resolution algorithm:** read manifest → build the graph → topological
  order (runtime first, layers, app last) → per node: cache hit on
  (constraint × triplet) → use, else fetch (signature-verified, spec 09)
  → verify → cache (0444 + markers) → compose the mount stack with the
  manifest's declared env → exec. The SAME signed `.tfs` artifact type at
  every graph level — one coherent algebra.
- **PER-EDGE PLATFORM CONDITIONING (`triplets:`, additive — schema_minor
  9, locked 2026-09-12, roadmap 86):** every edge kind EXCEPT
  `kind: language` accepts the OPTIONAL `triplets:` list — the §3 axis's
  vcpkg-form triplets, non-empty, no duplicates
  (validated at parse). This generalizes the toolkit edge's existing
  spelling to `data`, `runtime`, and `executable` edges — one spelling
  per axis (spec 00 invariant 10): payload-level coverage is
  `platforms:`, edge-level conditioning is `triplets:`.
  - **Absent = universal.** An edge without `triplets:` resolves on
    every host — byte-identical with pre-minor-9 behavior.
  - A host outside the list SKIPS the edge: no resolution, no fetch, no
    install row, no lock row, no mount, no spawn surface, no
    exposed-name registration. The skip is LOUD — one journal line
    (`event=edge-platform-skip`, the shim's journal convention) plus a
    stderr note at press / install / dispatch — never silent, never an
    error. A multi-host compose (spec 23) evaluates coverage per target
    host: the edge lands in the lock rows of the covering hosts only.
  - A skipped edge's exposed commands are absent from the shim surface
    on the skipping host; dispatching one anyway (a stale shim, a
    hand-written invocation) is a named error — "not available on this
    platform", exit 69 — never a silent fallback to another provider.
  - **`kind: language` FORBIDS the key** — a skipped language edge would
    boot a payload with no runtime, an incoherent composition; the
    payload-level `platforms:` axis already owns "where this payload
    runs". A language edge carrying `triplets:` is a named manifest
    error at parse, steering the author to `platforms:`.
  - **`critical:` interaction:** the skip applies regardless of
    `critical: true` — `critical` governs reader-ERA refusal (a
    pre-minor reader must refuse an edge it cannot interpret), never
    platform reach. "This host must have the dep" is said with
    `platforms:` on the payload, not with `critical` on the edge.
  - Reader compatibility: a pre-minor-9 reader ignores `triplets:` on
    non-toolkit edges (the unknown-field rule) and resolves the edge
    universally — the safe direction: an extra dependency resolved,
    never a needed dependency skipped.

### 2.4 MATERIALIZE (`materialize:`, additive — schema_minor 1)

```yaml
materialize:
  - /lib/ssl/certs/cacert.pem    # an absolute in-image path, no '..' components
```

A top-level list (any kind may declare it; old readers ignore it under
the unknown-field rule) naming **regular files a C library must read
through its own IO** — the interpreter's patched IO never gets asked, so
the bytes must exist on the host filesystem. The OpenSSL CA cert is the
canonical entry. The driver extracts each declared path after the mounts
and the jail, before the interpreter handoff, to
`<TEBAKO_EXEC_CACHE>/resources/<image-key>/<P>` — whole-file, read-only,
digest-verified. A declared path absent from the image, or not a regular
file, is the manifest lying: boot fails by name (exit 65), never a
skipped entry. The full mechanics and the trust chain are spec 22 §4
(class R); the grammar is registered in
`docs/spec/schemas/payload-manifest.yaml`.

### 2.4a MATERIALIZE DIRS (`materialize_dirs:`, additive — schema_minor 19)

```yaml
materialize_dirs:
  - /lib/ruby/gems/4.0.0/gems/rhoella-cldr-0.2.4/data   # an absolute in-image
                                                        # directory, no '..'
                                                        # components
```

The key is a **top-level sibling of `materialize:`** (never under
`provides:`). Each entry names one subtree **root**; the extraction
walk is recursive, so a declaration covers every descendant (there is
no glob grammar — declare the root, the walk does the rest). A
trailing slash is accepted and ignored. Entries are absolute and
carry no `..` components (validated at parse). The key is additive:
old readers ignore it, and **no `min_runtime_tebako:` floor is
required** — a payload that declares it boots on every tebako
version; drivers carrying the seam (the release line that introduces
schema_minor 19) honor it on windows, and older drivers degrade to
the pre-seam behavior, exactly as if the key were absent. Declare the
floor only when the payload wants boot to *refuse* a pre-seam driver
instead of degrading. The seam serves the drive-qualified spelling of
in-image paths (`A:/…`); payload entrypoints that keep paths lexical
must drive-qualify before handing them to native code (spec 22 §4a's
spelling rule; `TEBAKO_VFS_DRIVE` names the letter).

The directory arm of §2.4 (the windows native-data seam, tebako#1192):
a top-level list (any kind may declare it; old readers ignore it under
the unknown-field rule) naming **in-image directory subtrees a native
library must read through its own OS-level IO** — `CreateFileW`, CRT
`fopen`, Rust `std::fs`. On windows there is no preload interposition:
the interpreter's patched IO serves Ruby only, so a native extension's
open of an in-image path (`A:/…`) is a missing file to the OS, and the
bytes must exist on the host filesystem. POSIX needs no seam — its
interposition sits below libc, so native code there already reads the
mounted image — and **POSIX boots ignore this key entirely** (no
extraction, no boot cost; the declaration is inert there by design).

The driver extracts each declared subtree recursively on windows after
the mounts and the jail, before the interpreter handoff, every regular
file through the per-file class-R protocol of §2.4 (staging,
hash-in-flight, digest record, write-once reuse) into the same
`resources/<image-key>/` namespace; it then assembles the **union
mirror** `<TEBAKO_EXEC_CACHE>/mirror/` (hardlinks to the verified
copies under the VFS spelling minus the drive qualifier) and maps the
VFS drive letter at the mirror root (`DefineDosDeviceW`, per-session,
no admin), so the native open of `A:/…` resolves through the OS to the
verified host bytes. A declared root absent from the image or not a
directory, and a symlink or special entry found inside a walk, is the
manifest lying: boot fails by name (exit 65), never a skipped entry.
An entry colliding with a `materialize:` file entry is contradictory —
one path cannot be both a whole file and a subtree root — and is a
named structural error at validation. The full mechanics, the mapping's
conflict/ownership rules, and the discovery markers
(`TEBAKO_MATERIALIZED_MIRROR`, `TEBAKO_VFS_DRIVE`) are spec 22 §4a; the
grammar is registered in `docs/spec/schemas/payload-manifest.yaml`.

### 2.5 LIBRARY ALIASES (`library_aliases:`, additive — schema_minor 2)

```yaml
library_aliases:
  - name: libfoo-3.dll        # the exact bare name a loader call presents —
                              # no path separator, no drive qualifier
                              # (validated at parse)
    path: /lib/libfoo-3.dll   # the in-image absolute file the name resolves to
```

A top-level list (any kind may declare it; old readers ignore it under
the unknown-field rule) naming the ONLY bare library names that resolve
to the image's own files — the declarative half of the windows Class-L
bare-name rule (semantics: spec 22 §2.1). A loader call presenting a
bare name matching no entry is a HOST reference and passes through
untouched: host-by-default, no probing, no heuristics, no silent
fallback. Matching is verbatim and case-insensitive (the windows
loader's own comparison); the name is never extension-completed (`foo`
does not match `foo.dll`). `path` must be an absolute in-image path of
a regular file, no `..` components — an absent or non-file target is
the manifest lying (a named 65 at boot, the §2.4 precedent). A
duplicate `name` within one image is a named manifest error; two
co-mounted images declaring the same `name` is a named boot error
(authoring ambiguity, the spec 17 §2 slug precedent), never a silent
winner. No platform filter: native images are triplet-bound (§3), so an
alias is platform surface by construction. The grammar is registered in
`docs/spec/schemas/payload-manifest.yaml`.

### 2.6 CHECKS (`checks:`, additive — schema_minor 3)

```yaml
checks:
  html-xml:                        # the check name — [A-Za-z0-9][A-Za-z0-9._-]*
    entry: /bin/metanorma          # in-image executable; "self" on kind
                                   # runtime only (the runtime exe itself)
    argv: ["--type", "iso", "{scratch}/test-iso.adoc", "--agree-to-terms"]
    fixtures: /__tpkg__/check/html-xml   # exec-only; CONTENTS land at the
                                         # host scratch root
    expect: {exit: 0, files: ["test-iso.xml", "test-iso.html"]}
    timeout: 180
  layout:                          # no entry ⇒ STRUCTURAL (the data-slice
    expect:                        # shape): the engine mounts and asserts
      image_files: [/templates/org/cover.adoc]   # in-image, exist + non-empty
```

A top-level map (any kind may declare checks; old readers ignore it under
the unknown-field rule) naming the payload's own acceptance contracts —
"given my declared needs, I do my one real thing". ONE key decides the
shape (MECE, never a `kind:` flag): `entry` present ⇒ an exec check;
absent ⇒ a structural check, which declares no `argv`/`fixtures` and
asserts via `expect.image_files`. `expect.files` are scratch-relative
existence + non-empty assertions; byte-golden assertions do not exist by
construction. A malformed block is a named validation error at press /
`tfs validate` (exit 65), never discovered at run time. The semantics —
the engine, the three moments, SKIP/FAIL discipline — are spec 26; the
grammar is registered in
`docs/spec/schemas/payload-manifest.yaml`.

### 2.7 INTERP ENV (`interp_env:`, additive — schema_minor 8) — IMPLEMENTED 2026-10-07 (tebako#559)

```yaml
interp_env:
  RUBY_YJIT_ENABLE: "1"          # interpreter-option defaults, literal strings
  RUBY_GC_HEAP_FREE_SLOTS: "500000"
```

A top-level map (any kind may declare; old readers ignore it under the
unknown-field rule) carrying **interpreter-option defaults the slice
author owns**: what options the interpreter starts with is a
packaging-time decision (the runtime/payload slice developer's), with
the local user always able to override. The dispatcher exports each
merged key into the runtime process's environment at dispatch, so the
interpreter reads it at its own boot (ruby's `RUBY_YJIT_ENABLE`, python's
`PYTHON_JIT`, the JVM family's option vars — the channel is generic, never
a ruby wart).

MECE against the existing env surfaces: `provides.env:` (runtime kind)
is the runtime's COMPOSED process-env defaults (path-class included,
spec 07 §9); `interp_env:` is the per-slice interpreter-OPTION channel —
scalar only, never path-class, never a `TEBAKO_*` control var (those are
dispatcher/driver-owned; both violations are named manifest errors).
Values are literal strings: no expansion, no execution, no references —
additive and declarative by construction; a malformed block is a named
validation error at press / `tfs validate` (exit 65), never discovered
at run time.

The composition chain and the override order live in spec 07 §9; the
driver-side application rule in spec 17 §2.2; the audit surface in
spec 15 §4. A declaration is a DEFAULT, never a requirement: a
pre-minor-8 consumer ignores the key and ships the interpreter's
built-in behavior.

### 2.8 AUGMENTS (`augments:`) and EXTENSION POINTS (`extension_points:`) — additive, schema_minor 10

The reverse dependency edge: a slice that extends a base payload it
cannot be enumerated BY. The mount rule (§2.3) is unchanged — the
CONSUMER declares; here there are two consumers and both keep their
say: the BASE declares WHERE extensions land, the SLICE declares WHICH
base it extends. Neither touches the other's bytes.

**Base side — PROVIDES gains `extension_points:`** (any kind that can
host in-process content; practically `app`):

```yaml
provides:
  entrypoints: [...]
  extension_points:
    - name: flavors              # symbolic; slices reference it by name
      mount: /flavors.d          # VFS-absolute; the slices mount BELOW it
      layout: gem-home           # enum: gem-home | files (extensible)
```

- `layout: gem-home` — each mounted child is a mini GEM_HOME
  (`gems/`, `specifications/`); composition is the language
  ecosystem's own multi-home search list (GEM_PATH), never a union
  mount: two slices carrying different versions of one gem stay
  VISIBLE-and-resolvable (requirement-based activation) instead of
  one shadowing the other by mount precedence.
- `layout: files` — opaque content the application reads itself
  (fonts, codelists). The app enumerates `<mount>/<slice>/…`.

**Base side, dedup inventory — PROVIDES gains `gems:`** (any payload
staging a gem home; REQUIRED when it declares a `gem-home` extension
point):

```yaml
provides:
  gems:
    - {name: nokogiri, version: "1.18.9"}
    - {name: metanorma-cli, version: "1.16.9"}
```

- Generated, never hand-authored (spec 00 §10): the builder scans the
  staged gem home's `specifications/*.gemspec` before the image seals.
  One generator, two consumers — the dispatcher reads the manifest key
  (the overlap journal, spec 07 §2 step 3a); the release exports the
  same inventory as its `closure.json` asset, the slice press's
  subtraction source. A second hand-written copy anywhere is a bug.

**Slice side — a new top-level block `augments:`** (sibling of
`requires:`):

```yaml
augments:
  - payload: metanorma           # the base payload's name
    constraint: "= 1.16.2"       # vs the base's RESOLVED version
    extension_point: flavors     # names the base's declared point
    built_against:               # provenance, written by the press
      version: "1.16.2"          #   tooling — the exact base release
      closure_sha256: "…"        #   whose inventory was subtracted
```

`augments` IS a dependency declaration, and the slice is NOT
self-contained by construction (a deduped slice's gems resolve against
the BASE's gem home at run time). Dispatch semantics live in spec 07
§2 step 3a; the store scan in spec 05 §3. The scope locks:

- **Root-only.** `augments` attaches slices to the DISPATCHED (root)
  payload. A slice augmenting a slice is the named NestedAugment
  error; `augments` on a root payload's own manifest is ignored
  (journaled `slice-ignored`) — attachment is declared by the slice,
  never claimed by the base.
- **Content-only.** Slices are in-process CONTENT (gem homes, files) —
  `capabilities.exec: false`. An extension carrying executables rides
  the forward `requires`/`expose` machinery (spec 30), never
  `augments`. MECE.
- **No runtime of its own.** The slice's `requires` language edge is
  satisfied by the BASE's resolved runtime (abi line included — a
  mismatch is the dispatch-time loud skip, never a segfault).
- **The binding rule.** A slice deduped against the base's closure
  pins EXACTLY (`constraint: "= x.y.z"` — one slice release per base
  release, shipped in lockstep): subtraction is sound only against
  the exact inventory it subtracted, and the slice's tests ran against
  exactly that base. When the base ships runtime LINES as suffixed
  versions (spec 28; `1.16.9` and `1.16.9-ruby4.0` of one payload
  version), the closures differ per line, so the pin names the LINE's
  exact version (`= 1.16.9-ruby4.0` — the schema_minor-12 grammar,
  spec 05 §5) and one slice release exists per (slice, base LINE)
  pair. Range constraints remain legal for content that
  honestly spans (`layout: files` asset packs); gem-closure slices
  MUST pin exactly. Pre-minor-10 readers ignore both keys (the slice
  then simply attaches nothing — loud at install, never silent);
  pre-minor-12 readers reject a suffixed pin by name (exit 65).
  **Family completion:** when the lines' closure INVENTORIES are
  identical (press-verified at build time against every family row's
  published closure assets — never assumed), ONE slice release MAY
  serve the whole family: it carries one exact-pin `augments` edge
  per family row (each with its own `built_against` provenance naming
  that row), and the dispatcher attaches when any edge matches (spec
  07 §2 step 3a). The binding rule is unchanged — every edge pins
  exactly the row whose inventory the press verified identical to the
  subtraction source.

  **The line-split idiom, worked** (first production use: the
  metanorma flavor slices, metanorma/packed-metanorma-bsi and -nist,
  2026-09-27 — the living instance to copy). A pure-ruby slice that
  serves every runtime line of a base family cannot use ONE exact
  pin: equality clauses are suffix-exact in the versions grammar
  (`= 1.17.0` never matches `1.17.0-ruby3.3`). Nor should it reach
  for a range (`>= 1.17.0-ruby3.3, < 1.17.1`): a range is legal for
  content that honestly spans, but a gem-closure slice subtracts a
  specific inventory, and the binding rule wants each served row
  named. The shipped spelling is one edge per row:

  ```yaml
  augments:
    - payload: metanorma
      constraint: "= 1.17.0"
      extension_point: flavors
      built_against: {version: "1.17.0", closure_sha256: "…"}
    - payload: metanorma
      constraint: "= 1.17.0-ruby3.3"
      extension_point: flavors
      built_against: {version: "1.17.0-ruby3.3", closure_sha256: "…"}
  ```

  Soundness: the press subtracts the INTERSECTION of the family's
  platform/line closures — a gem is subtracted only if present in
  every closure the slice will mount beside — and refuses (build
  error) when the inventories are not identical. One subtraction
  therefore serves every named row; the dispatcher's any-edge match
  (v2.8.19) attaches the slice to whichever row the user's version
  pin selected. A new base line (say `-ruby3.5`) is a NEW row the
  slice does not name: dispatch skips loudly (the unattached-flavor
  journal), and the slice press adds the edge after verifying the
  new row's closure identity — never a silent range stretch.

**Runtime-side grants (locked 2026-11-07; additive — schema_minor 18).**
The extension-point pattern above attaches a slice to an APP payload's
declared point. A slice may instead augment the RUNTIME's own library
layout — the shape the other ecosystems' content plugins take (python's
site-packages, node's node_modules, ruby's gem home beyond the app's
closure). The runtime declares the grant; the slice names the role;
neither spells the other's paths:

```yaml
# the runtime (kind: runtime), PROVIDES gains:
provides:
  engine: python
  # …
  layout_grants:
    - role: site-packages            # the symbolic name slices augment by
      slices_at: /tebako/slices.d    # VFS-absolute; slices mount BELOW it
      layout: python-site            # gem-home | python-site | node-modules | files
      search_env: PYTHONPATH         # the variable the driver extends per slice

# the slice, `augments:` gains the runtime form (MECE with the payload form):
augments:
  - runtime: python                  # the engine name (spec 05 §5)
    role: site-packages              # the runtime's declared grant
    constraint: ">= 3.11, < 3.14"    # vs the runtime's language_version
```

Rules (each a named error, never a guess):

- **The grant names the role.** A `runtime:` edge whose role no
  `layout_grants` entry of the composition's runtime declares fails
  dispatch with `UnknownLayoutGrant` (naming the runtime, the role, and
  the granted set); an edge naming a runtime the composition does not
  resolve fails with `LayoutGrantRuntimeAbsent`. A slice carrying BOTH
  edge forms is a manifest error (`augments[]` is exactly one of the
  payload form or the runtime form per entry).
- **Below, never at.** The slice mounts at `<slices_at>/<slice.name>`
  (spec 07 §2 step 3a's multi-mount, appended after the runtime's own
  mounts). Mounting AT the role's live path is impossible by
  construction — `slices_at` is a directory the runtime's env image
  leaves EMPTY (the factory proves it at build), so a slice never
  shadows the runtime's own library tree.
- **Search order is the runtime's integrity rule.* — the driver
  extends the grant's `search_env` with each attached slice's mount AFTER
  any entries the runtime's own environment already set (append, in
  attachment order). Collision semantics are the engine's own and stay
  honest: ruby's gem activation is requirement-driven (no order shadow);
  python's `sys.path` and node's resolution are first-wins, so a slice
  CAN shadow there — the factory's grant is the statement that it accepts
  the role's content shape. The journal records each extension
  (`event=layout-grant slice=<name> role=<role> path=<mount>`).
- **`layout:` semantics ride the extension-point enum** (§2.8):
  `gem-home` content is a mini GEM_HOME; `python-site` /
  `node-modules` are flat import-root trees; `files` is opaque
  content the runtime's own code enumerates. The runtime's factory
  picks the spelling that matches the engine's search semantics.
- **No runtime of its own, unchanged:** the slice's language
  `requires` edge is satisfied by the SAME runtime it augments (the
  abi line included) — a slice for a python grant carries
  `requires: [{engine: python, …}]` exactly as today.

### 2.9 MIN RUNTIME TEBAKO (`min_runtime_tebako:`, additive — schema_minor 15, tebako#666)

An OPTIONAL top-level key naming the minimum tebako tooling version of
the runtime this payload runs on:

```yaml
min_runtime_tebako: "2.8.8"
```

The author sets it when the payload starts depending on a newer
runtime/driver capability (a mount-ancestor route, a spec-32
`kind: executable` edge, …). The value is 1–4 dot-separated components
of the schema_minor-12 component grammar (leading decimals, optional
`-label` suffix); anything else is a named manifest error at parse.
Absent = no floor. Old readers ignore the key (the unknown-field rule) —
which is exactly why the key exists: the failure mode it retires is a
stale cached runtime failing a newer payload with payload-blaming
wording.

Semantics (the three consumers, all fail-closed with named errors):

- **Resolution (spec 05 §5):** "newest compatible cached" discards
  cached runtimes whose own tebako version is below the floor and
  fetches instead; the miss errors NAME the skipped entries.
  `TEBAKO_OFFLINE=1` keeps fail-closed behavior — cache-or-named-error,
  with the floor named. A downloaded runtime below the floor (a pinned
  stale line) is the named stale-runtime refusal.
- **The driver (spec 17 §8):** a runtime whose tooling version is below
  the floor refuses the manifest by name — "the runtime is too old for
  this payload's manifest (needs X, have Y)" — both when the manifest
  parses (the key itself is old-reader-safe) and when the parse FAILED
  (the manifest uses grammar this runtime predates; the floor is then
  read by a tolerant top-level scan of the raw YAML). Never "corrupt
  manifest / self-description lies" for the stale-runtime class.
- **The floor constrains every runtime the payload's dispatch resolves**
  — its own entrypoint runtime and the spawned runtimes of its
  `requires` edges (a provider payload's floor likewise gates the
  provider's own pair).

The floor is a MINIMUM, not a pin: it never narrows which compatible
runtime wins above it, and it never substitutes for the
`runtime_requirement` constraint (the interpreter version axis is the
requirement's; the tooling axis is the floor's).

### 2.10 ENV PASS (`env_pass:`, additive — schema_minor 16, tebako#737)

The packager's opt-in to the driver's credential scrub. A packaged
app must not exfiltrate the packager's credentials by default: at
boot's end, after every contract read, the driver BLANKS every
`TEBAKO_*` environment variable that is not part of the boot contract
(spec 17 §1/§7's handoff surface including the §2.4 `TEBAKO_PACKAGE_PATH`,
spec 08 §2's jail, spec 22 §6's
exec cache, spec 22 §3's child injection, spec 25 §2's trace, and the
`TEBAKO_MOUNT_*` discovery prefix) — `TEBAKO_GITHUB_TOKEN` above all.
The scrub journals each NAME at debug, never a value.

```yaml
env_pass:
  - TEBAKO_FLAVOR_KEY
```

- Every entry is a `TEBAKO_`-prefixed variable name (uppercase
  alphanumerics and underscore); anything else is a named manifest
  error at parse. The opt-in may only name what the scrub itself
  could take.
- The driver reads the list from the FIRST image's embedded manifest
  (the app payload); an absent/unreadable manifest means NO opt-in —
  the scrub fails safe. A standalone boot (no images) scrubs with no
  opt-in.
- Old readers ignore the key; the scrub is driver behavior, not a
  resolution input — the failure mode the key retires is a packaged
  run silently carrying the press host's credentials.

### 2.11 RUNTIME PROFILE (`runtime_profile:`, additive — schema_minor 22, tebako#1440)

The runtime env-image profile the payload is pinned to. A runtime
env image ships in one of two profiles: `full` — docs, ri data, test
trees and every default gem; the historical shape — and `lean` — the
same tree minus documentation/ri/test trees and unused default gems,
served precompiled (the A2 bytecode line). `lean` is a SIZE choice made
by the runtime factory; it is never a property the consumer code can
infer, so the payload DECLARES it.

```yaml
runtime_profile: lean    # OPTIONAL; full | lean. Absent = full.
```

- The value is the closed two-word vocabulary `full` | `lean`
  (`tpkg::RuntimeProfile`, the ONE owner — spec 00 §10). Any other
  spelling is a named manifest error at parse, never a guess.
- Absent = `full` (the compat window): every payload published before
  the axis existed resolved the full env image and keeps doing so.
  `tebako press` writes the requested profile EXPLICITLY (the press
  default is `full`, and the record says so), so the manifest and the
  recipe's `build.runtime.profile` can never drift apart.
- **One manifest field.** `tebako inspect` reports the declared value
  verbatim in the human view (`runtime_profile: lean`) and as the JSON
  `manifest.runtime_profile` key; a manifest that declares none prints
  none (inspect never invents the default).
- **Resolution binds to the declaration** (spec 05 §5): the dispatcher
  picks ONLY runtime rows of the declared profile. A `full`-pinned
  payload never resolves a `lean` row, and a `lean`-pinned payload
  never falls back to the `full` env image — the missing lean row is a
  named refusal. The lean env image is a DISTINCT runtime row/asset
  (spec 05 §3, spec 13 §2a), never a silent mutation of the full one.
- Only the kinds that can carry a runtime may declare it: `app`,
  `toolkit` and `runtime` (a runtime's own env-image manifest may name
  the profile it was built for). `data` and `language` declaring one is
  the named manifest error. The key is a declaration, not an
  instruction: a payload never mutates a runtime row.
- Old readers ignore the key (the unknown-field rule): a lean-pinned
  payload consumed by a pre-axis reader resolves `full` as it always
  did, and the payload's own bytes are identical either way.

## 3. Platform axis (locked, vcpkg-triplet form)

`platforms` is EITHER `"universal"` (pure-ruby/data) OR an explicit list:

- `aarch64-macos`, `x86_64-macos`
- `x86_64-linux-gnu`, `aarch64-linux-gnu`
- `x86_64-linux-musl`, `aarch64-linux-musl`
- `x86_64-windows-ucrt`, `aarch64-windows-ucrt`
- `wasm32-wasi` (WASI preview1 — pure-language payloads only: one artifact
  for every wasm host; its runtime is LimniFS-only, spec 17 §1a)

(`aarch64-windows-ucrt` joined the axis at payload-manifest schema_minor
13 and `wasm32-wasi` at schema_minor 21; earlier readers reject a triplet
outside their axis by name — exit 65 — which is the designed fail-closed
behavior.)

ONE `Platform` type (tpkg crate) owns the triplet ↔ release-asset-name
mapping (`aarch64-macos` ↔ `macos-arm64`, `x86_64-linux-gnu` ↔
`linux-gnu-x86_64`, `x86_64-windows-ucrt` ↔ `windows-ucrt64`,
`wasm32-wasi` ↔ `wasi-wasm32`, …) and the shard-tag segment
(`wasm32-wasi` → `wasi`, spec 36 §6) — dispatcher, release tooling, and
registry consume the SAME mapping.

A press targets the host platform by default (`tebako press --platform`
selects another axis entry, spec 17 §1a). A host press's pure-language
payload declares `platforms: universal`; a `wasm32-wasi` press records the
target in the pressed payload's `platforms:` coverage (`[wasm32-wasi]`).

## 4. The three tiers (no duplicated authority)

1. **In-image manifest** (this spec) — THE rich layer; signed/encrypted
   with the image.
2. **tpkg trailer** (spec 02) — stays minimal: mount/exec directives,
   per-slot digests, signature; REFERENCES manifests by image digest,
   never duplicates them.
3. **Registry manifest** (`tpkg-registry.yaml`, spec 04) — MIRRORS only
   resolution-relevant fields (kind, name, version, constraints,
   platforms, entrypoints) so the dispatcher resolves without downloading
   every payload.

## 5. Production and consumption

- `tebako press` / `tfs mkimage` embed the manifest at build time (kind
  inferred: app for pressed apps; data for plain images; runtime for
  runtime packages — `provides` filled from the factory's versions data).
  `tebako press --data <dir|file> --mount <guest-path>` (tebako#1454) is
  the explicit data-slice press: a bare `.tfs` with a `kind: data`
  manifest, no interpreter, no entrypoint (§2.2).
- **Payload exclusion at imaging time (additive, 2026-10-09,
  tebako#333):** `tebako press --exclude <glob>` (repeatable) and `tfs
  mkimage --exclude <glob>` leave matching paths out of the BUILT image —
  one grammar, one semantics, one implementation shared by both commands.
  A pattern matches the payload-root-relative path (slash-separated, no
  leading `/`): `*`, `?`, and `[...]` classes follow fnmatch flag-0
  semantics (a `*` run spans `/`), `\` quotes the next character, and a
  matched directory prunes its whole subtree (a trailing `/` on the
  pattern is accepted and stripped — it names the directory). Exclusion
  is imaging-time only: excluded paths are absent from the image, and
  the manifest never records the list (the image simply lacks them).
  The feedstock Tebakofile's `exclude:` list (spec 13 §9) is the same
  grammar, handed to the imager verbatim.
- `tfs info` prints the manifest; `tfs stat` exposes digests.
- The dispatcher (spec 07) resolves runtime compatibility FROM the
  manifest (`runtime_requirement` vs cached runtimes' `provides`).
- The bootstrap reads entrypoint/requirement from the manifest when
  present; the trailer stays the minimal path.

## 6. The package manifest (L2, extension block type 2)

Locked 2026-07-26 (OCI model: manifest beside the layers, readable
without backend knowledge — spec 02 §5b). The package manifest is a YAML
extension block in the container, OUTSIDE every payload image. It owns
composition; payload manifests (this spec) own self-description.

```yaml
schema_version: 1
package: {name: metanorma, version: 1.2.3, producer: {…}, created: …}
entries:                          # one per invocable command (N=1 for simple apps)
  - name: metanorma
    slot: 0                       # which payload image
    entrypoint: metanorma         # which PROVIDES entrypoint inside it
    runtime_ref: ruby@3.4.2;tebako=0.15.9   # per-entry — suites/multi-runtime
    interp_env: {RUBY_YJIT_ENABLE: "1"}     # the press-time
                                  # composition of slot 0's L1 interp_env,
                                  # packager-refined (spec 07 §9's chain)
  - name: mn2pdf
    slot: 1
    entrypoint: mn2pdf
    runtime_ref: ruby@3.3.7;tebako=0.15.9
jail: {…}                         # package-level request (spec 08)
env: {…}                          # package-level env (composition rules: spec 07)
mounts:                           # per-slot mount semantics (locked 2026-08-04)
  - slot: 0
    point: /__tfs__
    mode: union                   # exclusive (default) | union; cow/enc reserved
    precedence: after-env         # union only: this image shadows the env image
lock:                             # the press-time composition lock (spec 23 §4/§13)
  runtime: {version: 0.16.19, carry: false}
  slices: [{name: metanorma, version: 1.2.3, carry: true, slot: 0, sha256: …}]
  spawned:                        # spec 30 edges, press-locked (spec 23 §13.6)
    - engine: java
      constraint: ">= 21, < 26"   # mirrored from slot 0's L1 requires
      expose: [java]              # mirrored from slot 0's L1 requires
      version: "21.0.12"          # the press-time pick
      tebako: "2.1.5"
      carry: true
      exe:   {slot: 1, sha256: …} # carried pair — never mounted
      image: {slot: 2, sha256: …}
```

- `runtime_ref` per entry kills the 128-byte single-field limit (suites,
  multi-runtime packages); the trailer's v1 field stays for v1 loaders.
- `entries[].name` / `entries[].entrypoint` mirror the slot payload's L1
  `provides.entrypoints[]` (§2.2 completeness — one SSOT): every L2 entry
  names a DECLARED L1 entrypoint of its slot, enforced by `tebako-pkg
  validate` (tebako#494). Two entries MAY share one slot — same image,
  different in-image entrypoints: the multi-command single-payload form
  (one app slice carrying several CLIs, e.g. metanorma + fontist).
- `entries[].interp_env` (IMPLEMENTED 2026-10-07, tebako#559 — §2.7's L2 face): the
  press-time COMPOSITION of the slot payload's L1 `interp_env` with the
  packager's refinement (a packager key wins over the same L1 key; L1
  keys pass through untouched otherwise). The mirror exists because the
  size-gated bootstrap reads no image bytes: the standalone dispatcher
  consumes exactly this block, never the in-image L1. `tebako-pkg
  validate` cross-checks the composition against the slot's L1 (every
  L1 key present with its declared or the refined value; a dropped L1
  key is a named validation error, the tebako#494 class) — the block is
  a faithful mirror plus declared overrides, never an independent
  authority. Managed dispatch (registry payloads, no L2) reads the
  store's L1 manifest mirror instead (spec 07 §9's chain).
- v1-era packages without the block behave exactly as today (stub.rb /
  local conventions); the block is additive.
- `mounts` is optional; a slot without a `mounts` row mounts
  **exclusive** (spec 17's historical behavior — a duplicate point is a
  named error). `mode: union` merges the image over the images already
  mounted at `point` with declared precedence — read-only images only,
  directories merge, file conflicts resolve by precedence order (the
  env image is always lowest). `precedence` values: `after-env` (over
  the runtime's env image — the pressed-app form) or `after:<slot>`
  (over another payload slot). The union set is journaled at boot
  (spec 17 §1). `cow`/`enc` are RESERVED mode spellings on the same
  axis (the transforms law: overlays exist only in the Rust TFS) and
  are named errors until their specs land.
- `lock` is optional (absent on pre-spectrum packages — they resolve
  exactly as before). `lock.spawned[]` mirrors the app payload's L1
  `requires[].kind: runtime` edges (engine/implementation/constraint/
  expose) plus the press-time pick and carry verdict (spec 23 §13.6);
  `tebako-pkg validate` cross-checks the mirror against slot 0's L1
  (the tebako#494 class), and the bootstrap resolves the rows at
  dispatch into the store's `runtimes/` area + `TEBAKO_SPAWN_LOCK`
  (spec 30 §2).

**toolkit** (native layer, e.g. inkscape/gtk — the distro-ports model,
spec 13 §9):
```yaml
provides:
  executables: [{name: inkscape, path: /bin/inkscape, version: 1.3}]
  libraries: [{name: xml2, path: /lib, abi: "2.12"}]
exec_tier: dynamic | wrapped | tfs-native | static   # spec 07 §8
exec_closure: [/bin, /lib, /share/inkscape]          # static tier only
capabilities: {exec: true, read: true}
```
`exec_tier` tells the dispatcher HOW to run its executables (preload
shim / link-wrapped / already-TFS-native / extract-closure) — consumers
never care which path a tool took.

## 7. The digest fixed-point rule (locked 2026-07-26)

A manifest inside the image it describes CANNOT name that image's
sha256 (self-reference has no fixed point). Therefore:

- `tree_hash` is computed over the payload tree EXCLUDING
  `/__tpkg__/` (manifest-excluded merkle root — well-defined, and it is
  what CAS/dedup/signing use). The construction (SHA-256, 4 KiB chunks,
  length-prefixed domain-separated serialization) is locked as
  `tfs-merkle-1` in `crates/tpkg/src/merkle.rs`; `tfs mkimage` and
  `tebako press` stamp it at image creation, `tfs info --verify`
  recomputes and compares (roadmap 37, SHIPPED; verification-on-READ
  inside the VFS is a later milestone).
- `blob_sha256` is NOT stored inside an embedded manifest: it lives one
  tier out — in the registry mirror (tier 3) and/or the tpkg trailer's
  per-slot digest array (tier 2, spec 02 §4). Producers fill it there;
  consumers verify the image against the OUTER record, never against a
  self-digest. An embedded manifest carrying a `blob_sha256` is read as
  advisory provenance only (e.g. the digest of the source image it was
  built from), never as a verification input (spec 15 §5).
- **The SBOM rule (tebako#1475, locked 2027-01-01): an SBOM never states
  a digest of the artifact that contains it.** The **embedded** composite
  (`/__tpkg__/sbom.cdx.json`) names the ingredient identity — its
  `metadata.component` is the payload with `hashes` = `tree_hash` (the
  fixed point above, unchanged by embedding the SBOM or by writing
  `identity.sbom.ref`/`sha256`) — and the manifest pins the SBOM's own
  bytes with `identity.sbom.sha256` (the SBOM describes the payload, not
  the manifest, so there is no cycle). The **sidecar**
  (`<artifact>.cdx.json`) names the artifact bytes: its
  `metadata.component` is the pressed artifact with `hashes` =
  `blob_sha256` (the transport identity that by this section cannot live
  inside), and it references the embedded document by digest — a
  CycloneDX `externalReferences` entry `{type: bom, url:
  "embedded:/__tpkg__/sbom.cdx.json", hashes: [{alg: SHA-256, content:
  <sha256 of the embedded document>}]}`. `tebako-verify` /
  `tebako sbom <image> --verify` compares all of these (spec 15 §8c).

## 8. Executable dependency edges (locked 2026-07-27)

`requires` gains a fourth edge kind for the provides/requires capability
graph (the inkscape case):

```yaml
requires:
  - kind: executable          # an executable another payload PROVIDES
    name: inkscape
    constraint: ">= 1.3"
    mount: /opt/inkscape      # consumer-declared, as always
```

Resolution: the dispatcher searches installed + available payloads for a
PROVIDES.executables entry matching `name` + `constraint` (exact name,
never a prefix/guess). Exactly one candidate → use it. Zero → named
`DependencyNotFound(executable, constraint)` with a registry hint. More
than one → named `AmbiguousProvider` listing candidates (payload,
version, source registry) — the user pins with a payload-kind edge
instead. The providing payload is mounted at the consumer-declared
`mount`; its executables run per its own `exec_tier` (spec 07 §8).

The edge gains the OPTIONAL `expose:` list (additive — schema_minor 5,
spec 32): an expose-carrying executable edge gains the SPAWNED payload
surface — each exposed name dispatches the provider payload's own full
spec-17 dispatch as a child process (its own runtime edge, its own
mounts, its own jail union). `mount` and `expose` are orthogonal axes
(VFS surface vs spawn surface; both may hold together), the capability
match widens to `provides.executables` ∪ `provides.entrypoints[].name`,
and every exposed name must resolve to a runtime-carrying entrypoint of
the resolved provider (press/install cross-checked — a runtime-less
match is a named error, never an exec-tier fallback). An exposed name
never takes the exec-tier path — the spawn dispatch owns it. The child
plan, the spawn-lock row, the lock's `spawned[]` payload row, the shim
surface, the jail interaction, and the failure modes are spec 32
§2–§7's.
