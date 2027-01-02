//! tebako — the packager CLI: press + cache subcommands.

use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;

use tebako_cli::error::TebakoError;
use tebako_cli::options::{resolve_prefix, EmbedSet, PressEngine, PressMode, PressOptions};
use tebako_cli::runner::verbose_mode;
use tebako_cli::{cache_list, cache_list_json, cache_prune, cache_seal, press, VERSION_BANNER};

const USAGE: &str = "Usage:
  tebako init [dir] [-e <entry>] [--output <path>] [--force] [--print]
                                      detect the project (ruby: Gemfile/Gemfile.lock,
                                      node: package.json + package-lock.json,
                                      python: pyproject.toml + requirements.txt)
                                      and write a commented editable Tebakofile
                                      (then `tebako press --recipe Tebakofile`)
  tebako press [--accept]             detect the project in the current directory
                                      (Gemfile: the bin/ or exe/ script, or the
                                      single root *.rb; package.json: bin/main;
                                      pyproject.toml: the [project.scripts] command)
                                      and derive the root + entry; --accept writes
                                      the Tebakofile when absent (or reuses and
                                      validates an existing one), shows the engine,
                                      entry, requirement and lockfile it chose, and
                                      presses it in one step
                                      (other lockfiles — pnpm/yarn/bun, uv/poetry/
                                      pipenv/pdm — and other ecosystems — rust,
                                      maven, gradle, dotnet, r, julia — are
                                      refused by name with the candidate list)
  tebako press -r <root> -e <entry> [-o <output>] [-p <prefix>] [-c <cwd>]
               [-R <ruby>] [--engine ruby|node|python] [--platform <triplet>]
               [-m self-contained|shared-runtime] [-l error|warn|debug|trace]
               [--image <path>:<mount>]... [--bootstrap <path>]
               [--tebako-version <v>] [--prefer-local] [--jail <spec>]
               [--no-install] [--quiet-notices] [--sign[=<keyid>] | --no-sign]
               [--format dwarfs|limnifs] [--align-extents] [--exclude <glob>]... [--compose <tebako.yaml>]
               [--carry all|none|<name,...>] [--share <name,...>]
               [--runtime-profile full|lean]
               [--emit-recipe[=<path>]]   render the feedstock recipe from
                                      the press that just succeeded
               [--incremental-from <old-artifact>] [--delta-out <dir>]
               [--key <keyid> | --key-file <path>]
               [--pqc-key <keyid> | --pqc-key-file <path>]
                                      also emit a signed, content-addressed
                                      image delta from a previous pressed
                                      artifact to this package (spec 55;
                                      delta default: <package>.delta; both
                                      signature arms are mandatory)
               (--runtime-profile pins the runtime env image the payload
               resolves against: `full` is the default; `lean` pins the
               runtime's smaller lean env image — a DISTINCT runtime row the
               factories publish beside the full one, never a silent swap,
               spec 03 §2.11 / spec 05 §5)
               (--platform <triplet> targets the host platform by default;
               wasm32-wasi is the one cross-target platform — one portable
               artifact for every wasm host, LimniFS-only and shared-runtime
               only, spec 17 §1a)
  tebako press --recipe <Tebakofile>
                                      re-run a committed press recipe (the
                                      root, entry, engine and requirement,
                                      mode, format, lockfile, jail, sign,
                                      runtime profile, platform and
                                      provides.executables name it declares)
               (lean/fat stay accepted as deprecated aliases)
  tebako press --suite <suite.yaml> [-o <output>] [-p <prefix>] [-R <ruby>]
               one package, N commands (per-entry slots + type-2 manifest)
  tebako press --data <dir|file> --mount <guest-path> [-o <output.tfs>]
               [--format dwarfs|limnifs] [--exclude <glob>]...
                                      press a DATA slice (spec 03 §2.2 kind
                                      data): a bare .tfs carrying a kind-data
                                      manifest — no interpreter, no entrypoint;
                                      mounts into any process through the
                                      preload shim (`tebako exec --mount` or
                                      TEBAKO_MOUNT, spec 17 §2.1)
  tebako run <pkg> [--jail <spec>] [--mount <host:mount:ro|rw>]... [--no-host]
               [--airgap] [--receipt]
               [--record <run-id> [--seed KEY=VALUE]... [--env KEY=VALUE]...
               [--input <path>]... [--pin-time <t> | --clock-free]
               [--entropy-free] [--network-free] [--hermetic]]
               [--] [<args>...]
  tebako exec --mount <slice>:<guest-path>[:ro]... [--jail <spec>] --
              <cmd> [args...]         run ANY dynamic binary with the slices
                                      mounted through the preload shim — no
                                      extraction, read-only, lazy reads through
                                      the blob cache (spec 07 §8, tebako#1454)

  tebako run <engine>[:<command>] [<args>...]
                                       the runtime-own surface: boot the
                                       engine's runtime directly — the bare form runs the
                                       interpreter, :command a declared entrypoint; args
                                       ride verbatim
  tebako x <name>[@<version>] [--json] [--] [<args>...]
                                       the zero-install ephemeral runner: resolve the
                                       payload from the registered registries, place it in
                                       the store's ephemeral area (7-day TTL; no shim, no
                                       installed entry) and run it through the shim/driver
                                       dispatch; --json prints the x_schema: 1 document
                                       (placement + runtime + argv) without executing;
                                       TEBAKO_OFFLINE=1 runs an unexpired entry, a miss is
                                       the named 69 refusal
  tebako x --list [--json]             the ephemeral entries on disk (expired ones marked;
                                       `tebako cache prune` removes them)
  tebako x --install-alias <name> [--uninstall-alias <name>]
                                       opt-in, user-local argv0 alias for `tebako x` (a
                                       link under <TEBAKO_HOME>/bin); `tbx` is never
                                       installed or claimed by default
  tebako trace run <pkg> [--capture <path>] [--out <path>] [--timing]
               [--timeline <path>] [--chrome-trace <path>] [--otlp <path>]
               [--] [<args>...]
  tebako exec (--bundle|--uv|--pip|--npm|--npx) <payload> [--project <dir>]
               [--jail <spec>] [--mount <host:mount:ro|rw>]... [--no-host]
               [--plan] [--] [<args>...]
                                       ecosystem delegation hooks (spec 16 §3.9): the
                                       user's own ecosystem command form, delegated into
                                       the payload — bundle runs the payload's entrypoint
                                       with its own lockfile bound (BUNDLE_GEMFILE /
                                       BUNDLE_PATH pinned to the payload, never the
                                       host's; a leading `exec` word is consumed); uv /
                                       pip / npm / npx run the runtime env image's own
                                       tool with the payload mounted (never the host's).
                                       The project directory (--project, default cwd)
                                       must carry the manager's lockfile — a missing
                                       lockfile or an unsupported manager is a named
                                       refusal (exit 85); --plan prints the composed
                                       plan without executing
  tebako bundle exec <payload> [...]    ruby alias of `tebako exec --bundle`
  tebako uv run <payload> [...]         python alias of `tebako exec --uv`
  tebako pip <payload> [...]            python alias of `tebako exec --pip`
  tebako npm <payload> [...]            node alias of `tebako exec --npm`
  tebako npx <payload> [...]            node alias of `tebako exec --npx`
  tebako trace run <pkg> [--capture <path>] [--out <path>] [--] [<args>...]
                                       run under TEBAKO_JAIL=record with the trace bus
                                       armed; synthesize a suggested manifest.
                                       --timing profiles the boot waterfall
                                       (JSON + Chrome-trace, human report on stderr)
  tebako trace cover --inside <tfs.json> --outside <retrace.json> --prefix <path>
               [--pid N] [--window SECS] [--exclude-probes] [--json] [--layer libc|kernel]
                                       the escapes report: outside
                                       touches under the prefix the inside stream never saw
                                       (exit 0 clean / 1 escapes / 2 error)
  tebako trace import procmon <capture.csv>
                                       the offline converter: a procmon CSV
                                       export becomes the retrace-shaped JSON outside
                                       stream cover consumes (exit 0 converted /
                                       1 zero entries / 2 error)
  tebako trace explain <capture.jsonl>
                                       diagnosis: replay the
                                       capture into the hop chain and name the first
                                       red hop (exit 0 clean / 1 red hop / 2 error)
  tebako trace explain --timing <capture.jsonl> [--json]
               [--chrome-trace <path>] [--otlp <path>]
                                       the boot waterfall: phase timeline,
                                       slowest phase, top paths/blocks (spec 25 §9)
  tebako check <name | image.tfs | package | tebako.yaml>
               [--check <c>] [--list] [--record] [--keep-scratch]
               [--runtime <exe> --runtime-image <env.tfs>]
                                       the payload's in-image acceptance checks
  tebako cache list [--json]
  tebako cache seal [<entry>|--all]   fill + seal LAZY_SEEDING runtime env images
                                       (spec 39 — the synchronous seal pass)
  tebako cache prune [--runtimes] [--payloads] [--all] [--older-than Nd]
                                       bare = runtimes only, plus the expired ephemeral
                                       (`tebako x`) entries (TTL-bound; --all drops the
                                       live ones too); the payload arm never
                                       prunes a pinned or a name's newest version
                                       (no opt-out — prune never strands a pin)
  tebako cache evict [--dry-run]       enforce `store.max_size` (config.yaml) by LRU
                                       eviction — never a pinned or newest version;
                                       --dry-run prints the plan, removes nothing
  tebako cache verify [--quick]        re-hash every cached entry against its
                                       .sha256 anchor; a finding is named, exit 70
  tebako cache export <tar> [--runtime <entry>]... [--payload <name>@<version>]...
  tebako cache import <tar>            the content-addressed store carrier (one
                                       deterministic tar + its .sha256 sidecar);
                                       import verifies every digest before use
  tebako add-registry <ref> [--name <alias>] [--require-signed] [--default]
               [--channel oci] [--mirror-index <base>] [--expect-fingerprint <hex>]
                                       register a tpkg-registry.yaml; a registry
                                       declaring a head signing key asks for the
                                       first-use trust pin (unattended runs pass
                                       the out-of-band fingerprint via the flag)
  tebako list-registries               list the registered registries
  tebako update-registries             refresh the dispatch-time registry cache
  tebako search <term>... [--registry <path-or-ref>]... [--json]
                                       search the published catalogs the machine
                                       knows: every registered registry's payload
                                       rows and its `packages:` catalog rows (the
                                       registry-of-registries axis), read through
                                       the dispatch-time registry cache — a client
                                       over published documents, never a search
                                       service (--registry searches the named
                                       document instead of the book; --json is a
                                       search_schema: 1 document on stdout)
  tebako registry index build <registry>... --out <dir> [--revision <n>]
               [--source-commit <sha>] [--key <id> | --key-file <path>]
               [--pqc-key <id> | --pqc-key-file <path>] [--json]
                                       build and sign a static index mirror
                                       (content-addressed objects + signed root
                                       snapshot; spec 41 §10, tebako#1348)
  tebako registry index verify <mirror> [--registry <path>] [--state <path>]
               [--min-revision <n>] [--require-signed] [--no-record] [--json]
                                       verify a signed index mirror offline:
                                       signature arms, digests, revision
                                       monotonicity, yank inclusion
  tebako registry index resolve <mirror> --registry-ref <ref> [--out <path>]
               [--state <path>] [--require-signed] [--no-record] [--json]
                                       resolve one registry document from a
                                       verified signed index mirror
  tebako registry validate <path-or-url> [--json]
                                       the client-side registry parse as a CI gate
                                       (exit 0 valid / 65 invalid; --json is a
                                       registry_validate_schema document on stdout)
  tebako registry retire <registry-file> <name>@<version> [--force]
                                       remove one version row from a LOCAL registry
                                       file; refuses while an in-registry runtime
                                       edge strands, the default would dangle, or
                                       the row is the payload's last (--force
                                       overrides, loudly)
  tebako registry doctor <path-or-url> [--full] [--sample <n>] [--json]
                                       conformance against the HOST: the document
                                       gate, row resolution, and a ranged probe that
                                       proves the host SERVES each artifact; --full
                                       downloads them and checks the pin and the
                                       declared signatures (exit 0 conformant /
                                       1 problems)
  tebako setup                         seed the official registry into the config
                                       (installer flow; idempotent, user-removable)
  tebako completions <bash|zsh|fish|powershell>
                                       print the shell completion script generated
                                       from the CLI grammar
  tebako init-shell [--shell <sh>] [--position prepend|append] [--print]
               [--uninstall]           install the one-line shims-PATH + completions
                                       hook into the shell startup file (default:
                                       detected from $SHELL); --print emits the hook
                                       line alone for eval
  tebako which <command> [--json]      explain resolution end-to-end: payload
                                       version + provenance, entrypoint, runtime
                                       cache state, signature state (--json is the
                                       which_schema: 1 document; cache-only)
  tebako dev [dir] [--once] [--no-run] [--poll-interval <ms>]
               [--watch-timeout <ms>] [-- <args>...]
                                       the inner loop: watch the project, re-press on
                                       change, run the package in place, restart, and
                                       terminate the child on Ctrl-C; the press output
                                       lives under $TEBAKO_HOME/dev/; human output on
                                       stderr, timings printed (`dev: press 320 ms,
                                       run 210 ms`); --once presses and runs once,
                                       --no-run presses without running
  tebako repl <engine> [-- <args>...]
                                       start the engine's REPL against the resolved
                                       runtime (ruby: irb; python/node: the bare
                                       interpreter; bun: `bun repl`); an engine with
                                       no REPL is refused by name
  tebako debug [--print] [--debugger lldb|gdb|<path>] <package> [-- <args>...]
  tebako debug --attach <pid> [--print] [--debugger lldb|gdb|<path>]
                                       run (or attach) lldb/gdb to the package: the
                                       debugger is spawned directly with the run's
                                       env; --print shows the exact command line
  tebako explain <code | EX_NAME> | --list
                                       resolve a named exit code (spec 06 §4): name,
                                       meaning, spec and docs link; an unknown code
                                       is a named usage error (exit 64)
  tebako schema [manifest|package-manifest|compose|blksum|lazy-seed] [--list]
               [--path] [--vscode] [--write <path>]
                                       the shipped manifest JSON Schemas: print the
                                       document, its canonical path (--path), or the
                                       .vscode yaml.schemas association (--vscode)
  tebako self-update [--version <v>] [--from <file:///dir|https://...>]
               [--prefix <dir>]        signed, explicit update of the installed
                                       tebako/tebako-shim/tfs/tebako-pkg tool set
                                       with sidecar+signature verification and
                                       rollback on failure; refuses TEBAKO_OFFLINE
  tebako self-update [--package <path>] --channel <path|file://|https://>
               [--check] [--json]      in-place update of a pressed desktop
                                       package (spec 16 §9): signed channel, a
                                       content-addressed delta when one exists
                                       (else the full package), both arms verified,
                                       atomic replace keeping <package>.tebako-prev
  tebako self-update [--package <path>] --rollback [--json]
                                       restore the previous package byte-identically
                                       (offline; consumes the saved snapshot)
  tebako channel build <out-dir> --platform <triplet> --package <file>...
                                       publish a desktop update channel: assets +
                                       sidecars + both-arm signatures + deltas +
                                       the signed channel.yaml (spec 16 §9)
  tebako sign <file>...               detached .asc per file (--key <keyid>, --no-sums;
                                       + .pqc.asc on a dual-mode key); a
                                       passphrase-protected --key-file unlocks from
                                       TEBAKO_SIGNING_KEY_PASSPHRASE[_FILE] (spec 09 §11.7)
  tebako keys import <file>            register a public key into the trusted keyring
  tebako keys list                     the trusted signing keys (root, keyring, pins)
  tebako keys remove <fingerprint>     drop a key from the keyring and the pin store
  tebako trust add <file.pem>          add a CA certificate to the TLS trust store
  tebako trust list                    list the TLS trust store's CA certificates
  tebako trust remove <name>           remove a CA certificate from the trust store
  tebako install <ref | [alias/]name[@ver]>    install a payload + register its shims
                                       (--no-shims claims nothing on PATH; --only-shims a,b
                                       narrows the claim — `tebako run <name>` dispatches either way;
                                       --keep/--replace/--as <name> resolve a bare-vs-bare conflict;
                                       yanked/quarantined registry rows refuse unless
                                       TEBAKO_ALLOW_YANKED=1 — forensic only, loud and journaled)
  tebako install <engine>[:<command>]  pre-stage the engine's runtime and register the
                                       runtime-own shim (spec 07 §10 — the bare form
                                       registers the default entry's name)
  tebako uninstall <name> [--yes] [--keep-cache]
                                       remove a payload's shims and cache entry
                                       (or a runtime-own claim + shim, spec 07 §10);
                                       interactive confirmation unless --yes
  tebako uninstall --all [--yes] [--keep-cache]
                                       clean removal of the tebako store entries
                                       (--keep-cache keeps payloads/ and runtimes/)
  tebako bundle <name[@ver]> --output <dir> [--also <name[@ver]>]...
               [--config <org.yaml>] [--archive tar.gz]
                                       an offline bundle: the payload closure + its
                                       runtimes + registry caches + the CLI tool set,
                                       pre-staged for an installer; writes the
                                       BUNDLE.files.yaml integrity manifest;
                                       --also stages an extension slice beside the
                                       target and pins it on the target's defaults
  tebako bundle verify <dir-or-archive.tar.gz>
                                       offline verification: descriptor + integrity
                                       manifest + staged store trust anchors
                                       (exit 0 OK / 70 tampered-or-incomplete)
  tebako bundle install <dir-or-archive.tar.gz> [--prefix <dir>]
               [--home <dir>] [--shim-bin <path>]
                                       offline install: verify first, then stage
                                       atomically into <prefix>/{bin,home} or a
                                       TEBAKO_HOME (a bundle never overwrites)
  tebako bundle diff <old> <new> [--json]
                                       compare two verified bundles (file changes +
                                       payload/runtime identity changes)
  tebako bundle delta <old> <new> --output <dir|archive>
               [--key <keyid> | --key-file <path>]
               [--pqc-key <keyid> | --pqc-key-file <path>] [--json]
                                       a content-addressed delta bundle between two
                                       verified bundles: changed files only under
                                       blobs/sha256/, a manifest binding both bundle
                                       digests, signed with BOTH arms (classical + PQC);
                                       offline, never a network call (spec 50)
  tebako delta create <old-artifact> <new-artifact> --output <dir>
               [--key <keyid> | --key-file <path>]
               [--pqc-key <keyid> | --pqc-key-file <path>] [--json]
                                      a signed, content-addressed image delta
                                      between two single-file artifacts (a
                                      payload image or a pressed package):
                                      content-defined chunks the new file
                                      shares with the old one are named by
                                      their base offset, only the changed
                                      chunks travel under chunks/sha256/
                                      (spec 55)
  tebako delta apply <old-artifact> <delta-dir> --output <new-artifact> [--json]
                                      reconstruct the new artifact from the
                                      base + the verified delta (base digest,
                                      chunk digests and the target digest
                                      checked BEFORE the output is written;
                                      atomic replace)
  tebako delta verify <delta-dir> [--json]
                                      verify a delta offline against the
                                      trusted keyring (schema, both signature
                                      arms, layout, every chunk digest)
  tebako bundle upgrade <installed-prefix-or-home> <delta|bundle>
                                       offline incremental upgrade of an installed
                                       bundle or TEBAKO_HOME (content-addressed); a
                                       delta validates the installed base digest first,
                                       applies atomically, records the rollback snapshot
                                       and journals event=bundle-upgrade
  tebako bundle rollback <installed-prefix-or-home>
                                       restore the previous snapshot the last upgrade
                                       recorded (atomic, journaled event=bundle-rollback;
                                       no recorded snapshot is a named error)
  tebako bundle create <name[@ver]> --output <dir> [--also <name[@ver]>]...
               [--config <org.yaml>] [--profile <profile.yaml>]
               [--evidence <dir>] [--archive tar.gz]
                                       explicit spelling of the bundle create verb
                                       (spec 16 §6 / spec 48 §1); --profile bakes a
                                       declarative configuration profile (environment,
                                       trust CAs/anchors, jail, files, registries)
  tebako bundle verify <dir-or-archive.tar.gz> [--profile-report] [--json]
                                       offline verification: descriptor + integrity
                                       manifest + staged store trust anchors + the
                                       applied profile integrity (exit 0 / 70)
  tebako bundle attest <bundle-dir-or-archive.tar.gz> --checklist <file.yaml>
               [--out <dir>] [--archive tar.gz] [--html]
               [--key <keyid> | --key-file <path>]
               [--pqc-key <keyid> | --pqc-key-file <path>]
                                       evaluate a completeness checklist offline and
                                       emit a signed package completion certificate
                                       (spec 48 §2): completion.json + COMPLETION.txt
                                       + embedded evidence + classical/PQC arms
  tebako completion verify <certificate-dir-or-archive.tar.gz> [--anchors <path>]... [--json]
                                       offline re-verification of a completion
                                       certificate (signatures, sidecars, trust
                                       binding; exit 0 OK / 83 finding / 71 signature)
  tebako profile validate <profile.yaml> [--json]
                                       validate a declarative configuration profile
                                       fail-closed (spec 48 §1 / schema profile.yaml)
  tebako config show [--home <dir>] [--json]
                                       print the store's applied profile/defaults
                                       (read-only, offline)
  tebako shim <verb> …                 the dispatcher's management verbs
                                       (≡ tebako-shim <verb> …: list|use|enable|disable|alias|which|doctor|install-shell|uninstall-shell)
                                       shims are bare primaries (<primary>) or
                                       namespaced secondaries (<primary>.<secondary>),
                                       exposed namespaced by default; a bare secondary
                                       is an explicit opt-in (`tebako shim enable <name> --from <payload>`)
  tebako info [topic] [--remote] [--json]
                                       the store/system surface (system|runtimes|payloads|shims|registries|store)
  tebako runtime capabilities <engine> [--json]
                                       the cached runtime line's declared capabilities
                                       (spec 13 §2a) and the JIT default they imply
                                       (spec 17 §2.2a); offline — reads the cached
                                       release-index mirror; --json is a
                                       runtime_capabilities_schema document on stdout
  tebako doctor [--json]               the diagnostics surface (store / dispatch /
                                       network / trust / registries — read-only;
                                       exit 0 healthy / 1 problems)
  tebako audit [--since <t>] [--until <t>] [--event <e,…>] [--artifact <needle>]
               [--tail <n>] [--journal <path>] [--count]
               [--json [--follow] | --json-doc] [--strict]
               [--seal] [--verify] [--anchor <log>] [--max-age <days>]
                                       the audit ledger: query what this host
                                       fetched, verified, mounted and ran (read-only),
                                       or anchor it (--seal) and check the anchor
                                       (--verify; exit 0 sealed / 80 tampered /
                                       71 forged anchor head); --anchor <log> appends
                                       a checkpoint to an opt-in transparency log
                                       and verifies a journal against it (spec 40);
                                       --max-age <days> fails by name (exit 84) when
                                       the applied advisory snapshot is stale or absent
                                       (spec 50);
                                       --json projects each record to the
                                       schema-versioned JSONL event record
                                       (--follow tails it until interrupted);
                                       --json-doc keeps the audit_schema: 1 document
  tebako audit export [--since <t>] [--until <t>] [--event <e,…>]
               [--journal <path>] [--format jsonl|otlp-json|cef] [--out <file>]
               [--send] [--otel-endpoint <url>] [--strict]
                                       export the structured audit records (JSONL, an
                                       OTLP/HTTP JSON traces payload, or one compact
                                       CEF syslog line per record carrying agent id +
                                       tool + decision for SIEM/SOAR ingestion); export
                                       is local-only unless --send/--otel-endpoint opt
                                       in (TEBAKO_OTEL_ENDPOINT names the default endpoint)
  tebako audit verify [--journal <path>] [--json] [--strict] [--anchor <log>]
                                       verify the journal's hash chain and anchor
                                       (OK summary on success; exit 80 tampered/gap,
                                       71 forged anchor head, 74 no seal/journal)
  tebako audit report [--format json|html|txt] [--since <t>] [--until <t>]
               [--agent <id>] [--anchor <log>] [--out <file>] [--journal <path>]
               [--strict] [--key <keyid> | --key-file <path>]
               [--pqc-key <keyid> | --pqc-key-file <path>]
                                       the offline auditor report from the journal
                                       (runs/receipts, installs, upgrades, signature
                                       verifications, policy hashes, anchor status;
                                       signed classical+PQC with a .sha256 sidecar
                                       when a key is supplied; a tampered journal
                                       fails anchor verification by name, exit 80);
                                       --agent <id> adds the per-agent evidence view
                                       (calls, denials, bounds hits, receipts) mapped
                                       to the NCSC agentic-AI and EU AI Act checklist
  tebako audit report verify <report-file> [--json]
                                       re-check a report's .sha256 sidecar and its
                                       .asc/.pqc.asc arms offline
  tebako audit evidence verify <verdict-file-or-dir | tfs:github:<owner>/<repo>:<tag>#<asset> | <url>>
               [--json]                offline verification of signed
                                       verification-run verdicts (spec 47):
                                       schema + evidence/subject digests + both
                                       signature arms against the trusted keyring
                                       (OK summary on success; exit 65 invalid
                                       verdict, 71 signature, 72 untrusted signer,
                                       74 io, 83 evidence finding)
  tebako mcp [--list [--json] | --json | --calls | --http <loopback-addr>]
                                       the agent-native tool gateway (spec 46):
                                       stdio MCP JSON-RPC server (default), the
                                       HTTP/SSE transport (--http, loopback only),
                                       tool
                                       discovery (--list; --json emits the stable
                                       mcp_tools_schema document), or JSON-lines
                                       calls (--calls); one call = one process
                                       launched through the loader, never a shell.
                                       With TEBAKO_AGENT_ID + TEBAKO_AGENT_CREDENTIAL
                                       it runs as that agent identity (spec 51):
                                       deny-by-default tool allowlist, tighten-only
                                       limits, and the operator kill switch
  tebako agent list [--json]           the agent identities under ~/.tebako/agents,
                                       their allowlists, and the halt state
  tebako agent revoke <id> [--reason <text>]
                                       emergency shutdown: lock out one agent
                                       identity (lock file + journaled
                                       event=agent-revoke); the next dispatch fails closed
  tebako agent restore <id>            lift a revocation (journaled event=agent-restore)
  tebako agent halt [--reason <text>]  halt every agent tool call on this host
                                       (journaled event=agent-halt)
  tebako agent resume                  lift the global halt (event=agent-resume)
  tebako replay <run-id> [--journal <path>] [--package <path>] [--json]
                                       deterministic replay of a recorded run from
                                       the ledger alone (spec 44): re-execute under
                                       the pinned inputs and prove stdout/stderr/exit
                                       byte-identical (exit 0 replayed / 82 finding)
  tebako inspect <artifact> [flags]    payload/package introspection;
                                       --contract prints the contract card
                                       (era, contract versions, mount_root, abi, trust + verdict)
  tebako sbom <image.tfs | name[@version]>
               [--closure <path>] [--ecosystem gem|pypi|npm|cargo|generic]
               [--triplet <triplet>] [--format cyclonedx|spdx] [--out <path>]
               [--random-serial]
                                       the SBOM evidence surface (spec 15 §8):
                                       a deterministic CycloneDX 1.6 document
                                       from the closure (complete, hashed) or the
                                       image's own inventory (degraded, says so);
                                       --format spdx emits the SPDX 3.0 JSON-LD
                                       document for the same inventory (spec 53 §3)
  tebako sbom --stack [<asset.cdx.json>]… [--crate-inventory <file>]…
               [--triplet <triplet>] [--version <ver>] [--out <path>]
               [--format cyclonedx|spdx] [--json]
                                       the tebako stack aggregate (spec 15 §8c.6):
                                       ONE document per release triplet — the
                                       release's per-asset SBOMs merged with the
                                       subject = tebako version × triplet
  tebako oci attachments <tfs+oci://<host>/<repo>[:tag|@digest]> [--out <dir>] [--json]
                                       list/collect the additive SBOM/provenance/VEX OCI
                                       attachment mirrors via the v1.1 Referrers API or
                                       the sibling digest-tag fallback (spec 38 §13)
  tebako oci export <tfs+oci://<host>/<repo>[:tag|@digest] | <artifact> | <layout>>...
               --layout <dir> [--archive <file.tar.gz>] [--tag <tag>]
               [--class <c>] [--triplet <triplet>] [--subject-sha256 <hex>]
               [--keyid <keyid>] [--shard <file>]
               [--sign [--key <keyid> | --key-file <path>]
               [--pqc-key <keyid> | --pqc-key-file <path>]] [--json]
                                       write a standards-conformant OCI image layout
                                       (oci-layout, index.json, blobs/sha256/<digest>) for
                                       air-gapped registries: a tfs+oci:// source pulls
                                       the artifact + its signature/attachment/blksum
                                       siblings, a local artifact renders its §3 manifest,
                                       an existing layout copies verbatim; deterministic
                                       tar.gz with --archive; the layout manifest sidecar
                                       (tebako-layout.yaml) is signed — classical + PQC arm —
                                       with --sign (spec 38 §14)
  tebako oci import --layout <dir|archive>
               (--to tfs+oci://<host>/<repo> | --offline-store <dir>) [--json]
                                       verify a layout fail-closed (digests, shapes,
                                       subject links), then push every entry verbatim into
                                       a registry or materialize a TEBAKO_HOME-shaped
                                       offline store (spec 38 §14)
  tebako oci import --image <oci-layout dir|archive|tfs+oci://ref> --out <slice.tfs>
               [--name <n>] [--version <v>] [--entry <in-image path>] [--json]
                                       migrate a foreign OCI image (layers applied, whiteouts
                                       honoured) or a tebako payload artifact into a payload
                                       .tfs slice with a generated in-image manifest
                                       (spec 38 §15)
  tebako oci import --from-pyinstaller <one-file executable> --out <slice.tfs>
               [--name <n>] [--version <v>] [--json]
                                       migrate a PyInstaller one-file archive into a payload
                                       slice (entry binary + extracted /app tree); unsupported
                                       shapes are refused by name (spec 38 §15)
  tebako oci import --from-appimage <file> --out <slice.tfs> [--json]
                                       AppImage import — refused by name (type 1 ISO 9660,
                                       type 2 SquashFS: no in-process reader; spec 38 §15)
  tebako oci verify --layout <dir|archive> [--require-signed] [--json]
                                       offline digest + signature verification of a layout
                                       (no registry, no network; spec 38 §14)
  tebako compliance bundle (--payload <image.tfs | name[@version]> | --runtime-image <tfs> |
               --runtime-exe <exe> --crates <capture.json> --version <ver> |
               --release-assets <dir>)
               [--closure <path>] [--ecosystem <e>] [--triplet <t>] [--tag <tag>]
               [--release <ref>] [--advisories <ledger.yaml>]
               [--provenance <statement.json>] [--reproducibility <verdict.json>]
               [--key <keyid> | --key-file <path>]
               [--pqc-key <keyid> | --pqc-key-file <path>]
               --out <dir> [--archive tar.gz]
                                       one signed CRA/VEX evidence bundle (spec 45):
                                       compliance.json + CycloneDX 1.6 SBOM(s) +
                                       in-toto Statement v1 / SLSA v1.1 provenance +
                                       OpenVEX and the CSAF 2.0 VEX profile document
                                       derived from the advisory ledger + signatures/
                                       arms + README;
                                       --release-assets bundles a whole release from
                                       its published *.cdx.json SBOMs + .sha256 sidecars;
                                       UNSIGNED (loudly) when no signing key is given
  tebako compliance verify <bundle-dir-or-archive>
                                       offline verification of every digest, signature
                                       arm, attestation and SBOM/VEX/ledger consistency;
                                       a CRA technical-documentation pack verifies through
                                       the same verb (exit 0 OK / 83 finding / 71 signature
                                       / 65 malformed)
  tebako compliance cra --product <product.yaml> --bundle <bundle-dir-or-archive>
               [--incidents <incidents.yaml>] [--profile <profile.yaml>]
               (--key <keyid> | --key-file <path>)
               [--pqc-key <keyid> | --pqc-key-file <path>]
               --out <dir> [--archive tar.gz]
                                       the CRA technical-documentation pack (spec 45 §12):
                                       Annex VII sections + Annex I requirement -> evidence
                                       map + EU declaration of conformity template + CE-readiness
                                       checklist + Article 14 records (timeline.yaml, csaf.json,
                                       vex.json) over the verified compliance bundle; deterministic,
                                       always signed
  tebako advisory bundle [--sbom <sbom.cdx.json>] [--ledger <ledger.yaml>]
               [--max-age <days>] --out <dir|archive>
               [--key <keyid> | --key-file <path>]
               [--pqc-key <keyid> | --pqc-key-file <path>] [--json]
                                       a portable offline advisory ledger snapshot +
                                       OpenVEX for the installed set (spec 50), signed
                                       (opt-in, UNSIGNED loudly without a key)
  tebako advisory apply <bundle-dir-or-archive> --offline [--json]
                                       verify the advisory bundle offline and replace
                                       the local snapshot ($TEBAKO_HOME/advisories/)
                                       atomically; journals event=advisory-applied
  tebako advisory verify [<bundle-dir-or-archive>] [--max-age <days>] [--json]
                                       verify the applied snapshot (or a bundle) and
                                       enforce the freshness window by name
                                       (exit 0 fresh / 84 stale-or-inconsistent)
  tebako advisory timeline --incidents <incidents.yaml> --out <dir> [--as-of <rfc3339>]
               [--title <title>] [--publisher <name>] [--namespace <iri>] [--json]
                                       emit the Article 14 incident-reporting artifacts
                                       (timeline.yaml with the 24h/72h/14d clock, CSAF 2.0
                                       csaf.json, OpenVEX vex.json); a missed or late deadline
                                       fails by name (exit 84)
  tebako verify-reproduce <verdict-file | release-ref#<asset> | https://… | file://…>
               (--source <dir> | --artifacts <dir>) [--source-tarball <file>]... [--json]
                                       the one-command third-party reproduction check
                                       (spec 52): verify the reproducibility verdict,
                                       rebuild its recipe artifact at the pinned
                                       SOURCE_DATE_EPOCH (or take --artifacts), compare
                                       against the pinned digests, and print the report
                                       (exit 0 reproduced / 83 a digest disagreement)
  tebako publish --name <app> [--version <v>] --release tfs:github:<owner>/<repo>[:<tag>]
               (--payload <path> | --payload <triplet>=<path>)...
               [--standalone <triplet>=<path>]... [--sign[=<keyid>] [--pqc-sign <keyid>]]
               [--upload-mirror <dir>] [--oci tfs+oci://<host>/<repo>]
               [--advisories <ledger.yaml>]
               [--tap <org/homebrew-tap> [--tap-dir <dir>]]
               [--registry-out <path>] [--skip-verify]";

fn main() -> ExitCode {
    // spec 16 §3.7: an argv0 that names a recorded `tebako x` alias
    // (installed only by the explicit `tebako x --install-alias <name>`)
    // rewrites argv to `tebako x …`; every other argv0 is the ordinary
    // `tebako` invocation.
    let argv: Vec<String> = std::env::args().collect();
    let args = tebako_cli::x::rewrite_argv0(&argv);
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(CliExit::Error(e)) => {
            println!("Tebako script failed: {} [{}]", e.message, e.code);
            ExitCode::from(e.code.clamp(1, 255) as u8)
        }
        Err(CliExit::Usage(msg)) => {
            eprintln!("{msg}");
            eprintln!("{USAGE}");
            ExitCode::from(1)
        }
    }
}

enum CliExit {
    Error(TebakoError),
    Usage(String),
}

impl From<TebakoError> for CliExit {
    fn from(e: TebakoError) -> Self {
        CliExit::Error(e)
    }
}

impl From<tebako_verify::VerifyError> for CliExit {
    fn from(e: tebako_verify::VerifyError) -> Self {
        CliExit::Error(TebakoError::from(e))
    }
}

fn run(args: &[String]) -> Result<(), CliExit> {
    // The global --version is a LEAD-position flag only: publish has its
    // own value-taking --version, and an any-position scan swallowed it
    // (`tebako publish --version 2.12 …` printed the banner and exited 0
    // having done nothing). --help keeps the any-position form — no
    // subcommand takes it as a value, and `tebako <cmd> --help` printing
    // the global usage is the kinder behavior.
    if matches!(
        args.first().map(|a| a.as_str()),
        Some("--version") | Some("-v")
    ) {
        println!("{VERSION_BANNER}");
        return Ok(());
    }
    if args.iter().any(|a| a == "--help" || a == "-h") || args.is_empty() {
        println!("{VERSION_BANNER}");
        println!("{USAGE}");
        return Ok(());
    }
    // The enforced air-gap mode (tebako#1397): `TEBAKO_AIRGAP=1` refuses
    // any store download, install, or registry action before any network
    // config install or fetch can happen. A malformed value is a named
    // usage error, never silently treated as off.
    let airgap_active = tebako_cli::airgap::active().map_err(CliExit::Error)?;
    if airgap_active {
        tebako_cli::airgap::refuse_store_action(args[0].as_str(), &args[1..])
            .map_err(CliExit::Error)?;
    }
    // Enterprise networking: the network: section of
    // ~/.tebako/config.yaml under the env, installed before any fetch;
    // a malformed section is the named startup error. Runs after the
    // version/help early-outs so those never depend on config health.
    // `doctor` is read-only end to end (spec 35 §1) and this install
    // JOURNALS, so the verb skips it — the network section reports the
    // effective configuration instead of installing it.
    let read_only = args.first().map(|a| a.as_str()) == Some("doctor")
        // `audit` reads the ledger and nothing else: it must not stamp the
        // store or install network config (spec 40 §1's read-only law).
        // `--seal` is the one writing form, and it writes only the seal.
        || (args.first().map(|a| a.as_str()) == Some("audit")
            && !tebako_cli::audit::writes(&args[1..]))
        // `registry doctor` judges a HOST, never the local store: it must
        // not install network config or stamp the layout on the way in.
        || (args.first().map(|a| a.as_str()) == Some("registry")
            && args.get(1).map(|a| a.as_str()) == Some("doctor"))
        // `replay` is read-only over the ledger and must work on a clean
        // host: no network-config install, no store-layout stamp.
        || args.first().map(|a| a.as_str()) == Some("replay")
        // `init` only reads the project directory and writes a Tebakofile;
        // it must not require (or stamp) a store on a fresh machine.
        || args.first().map(|a| a.as_str()) == Some("init")
        // The offline bundle verbs (verify/install/diff/upgrade) never
        // touch the network or the local store's network config.
        || (args.first().map(|a| a.as_str()) == Some("bundle")
            && matches!(
                args.get(1).map(|a| a.as_str()),
                Some(
                    "verify" | "install" | "diff" | "upgrade" | "delta" | "rollback" | "attest"
                )
            ))
        // `sbom diff` reads two local CycloneDX documents and writes
        // nothing to the store (spec 53 §3.1): no network config, no stamp.
        || (args.first().map(|a| a.as_str()) == Some("sbom")
            && args.get(1).map(|a| a.as_str()) == Some("diff"))
        // The profile / config / completion verbs are strictly offline and
        // read-only: no network config install, no store stamp.
        || matches!(
            args.first().map(|a| a.as_str()),
            Some("profile" | "config" | "completion")
        )
        // `explain` and `schema` are pure registry reads (spec 16 §3.8):
        // offline, no store stamp, no network-config install.
        || matches!(
            args.first().map(|a| a.as_str()),
            Some("explain" | "schema")
        )
        // `compliance` is offline by construction: verify touches only the
        // bundle and the local trust store, and bundle reads local inputs.
        || args.first().map(|a| a.as_str()) == Some("compliance")
        // `advisory` is offline by construction (spec 50): the bundle is
        // composed from local inputs, the apply/verify verbs never touch
        // the network.
        || args.first().map(|a| a.as_str()) == Some("advisory")
        // `runtime capabilities` reads the cached entries' manifest mirrors
        // only — no network, no layout stamp (spec 13 §2a / spec 17 §2.2a).
        || (args.first().map(|a| a.as_str()) == Some("runtime")
            && args.get(1).map(|a| a.as_str()) == Some("capabilities"))
        // `which` is cache-only and side-effect free; completions and
        // init-shell never touch the store either. An ecosystem hook's
        // `--plan` (spec 16 §3.9) is the same cache-only, side-effect-free
        // form.
        || matches!(
            args.first().map(|a| a.as_str()),
            Some("which" | "completions" | "init-shell")
        )
        || (matches!(
            args.first().map(|a| a.as_str()),
            Some("exec" | "uv" | "pip" | "npm" | "npx")
        ) && args.iter().any(|a| a == "--plan"))
        // `tebako mcp --list` is discovery only (spec 46 §3): no network
        // config install, no store stamp.
        || (args.first().map(|a| a.as_str()) == Some("mcp")
            && tebako_cli::mcp::is_read_only(&args[1..]))
        // `tebako agent list` reads the policy documents only (spec 51
        // §6): no store stamp, no network-config install.
        || (args.first().map(|a| a.as_str()) == Some("agent")
            && tebako_cli::agent::is_read_only(&args[1..]))
        // `tebako oci verify --layout` is strictly offline and read-only:
        // it never touches the network and never writes the store.
        || (args.first().map(|a| a.as_str()) == Some("oci")
            && args.get(1).map(|a| a.as_str()) == Some("verify"));
    if !read_only {
        if let Some(home) = tfs::journal::tebako_home_dir() {
            tebako_shim::config::install_network_config(&home)
                .map_err(|e| CliExit::Error(TebakoError::new(e.message, e.code.into())))?;
        }
    }

    let subcommand = args[0].as_str();
    let rest = &args[1..];
    // `cache list --json` is a machine contract: the banner moves to
    // stderr so stdout is the document alone. Every other call keeps the
    // banner on stdout (unchanged). `trace cover` is a machine contract
    // too: its stdout byte-compares against the retrace golden fixtures
    // (spec 25 §6.3's parity clause). `trace import` likewise: its
    // stdout is the converted retrace JSON document (spec 25 §6.2); and
    // `trace explain`'s stdout is the diagnosis report alone (§5).
    // `doctor --json` is a machine contract too (spec 35 §4's
    // doctor_schema document). `registry validate --json` joins them:
    // its stdout is the registry_validate_schema document alone.
    let machine_stdout = (subcommand == "cache"
        && rest.first().map(|a| a.as_str()) == Some("list")
        && rest.iter().any(|a| a == "--json"))
        || (subcommand == "trace"
            && matches!(
                rest.first().map(|a| a.as_str()),
                Some("cover" | "import" | "explain")
            ))
        || (subcommand == "doctor" && rest.iter().any(|a| a == "--json"))
        || (subcommand == "audit" && tebako_cli::audit::wants_json(rest))
        || (subcommand == "replay" && rest.iter().any(|a| a == "--json"))
        || (subcommand == "registry"
            && matches!(
                rest.first().map(|a| a.as_str()),
                Some("validate" | "doctor" | "snapshot" | "log" | "index")
            )
            && rest.iter().any(|a| a == "--json"))
        // The note verbs write the artifact itself to stdout when no --out
        // is given (a redirectable C2SP signed note, a proof file): the
        // banner moves to stderr exactly like the --json machine outputs.
        || (subcommand == "registry"
            && rest.first().map(|a| a.as_str()) == Some("log")
            && matches!(
                rest.get(1).map(|a| a.as_str()),
                Some("note" | "cosign-note" | "consistency-proof")
            )
            && !rest.iter().any(|a| a == "--out"))
        // `init --print` stdout is the Tebakofile itself.
        || (subcommand == "init" && rest.iter().any(|a| a == "--print"))
        // `bundle diff --json` (and the delta/rollback documents) emit the
        // document alone; `bundle verify --json` emits bundle_verify_schema;
        // `completion verify --json`, `profile validate --json` and
        // `config show --json` likewise.
        || (subcommand == "bundle"
            && matches!(
                rest.first().map(|a| a.as_str()),
                Some("diff" | "delta" | "rollback" | "verify" | "medium")
            )
            && rest.iter().any(|a| a == "--json"))
        || (matches!(subcommand, "completion" | "profile" | "config")
            && rest.iter().any(|a| a == "--json"))
        // `delta create|apply|verify --json` is one schema_version-1
        // document on stdout (spec 55 §5).
        || (subcommand == "delta" && rest.iter().any(|a| a == "--json"))
        // `advisory --json` is a machine contract (advisory_schema on
        // stdout).
        || (subcommand == "advisory" && rest.iter().any(|a| a == "--json"))
        // `sbom diff --json` is a machine contract (sbom_diff_schema on
        // stdout, spec 53 §3.1).
        || (subcommand == "sbom"
            && rest.first().map(|a| a.as_str()) == Some("diff")
            && rest.iter().any(|a| a == "--json"))
        // `runtime capabilities --json` is a machine contract
        // (runtime_capabilities_schema on stdout).
        || (subcommand == "runtime"
            && rest.first().map(|a| a.as_str()) == Some("capabilities")
            && rest.iter().any(|a| a == "--json"))
        // `which --json` is the which_schema document; completions and
        // `init-shell --print` are shell source evaluated by the user's
        // shell, so the banner stays on stderr.
        || (subcommand == "which" && rest.iter().any(|a| a == "--json"))
        // `tebako exec` (the data-payload wrapper, spec 07 §8 tier 1,
        // tebako#1454) replaces the process with the user's command: the
        // child's stdout is the program's own stream, so the banner stays
        // on stderr.
        || (subcommand == "exec" && !exec_is_hook(rest))
        // `tebako exec … --plan` (and its hook aliases, tebako#1463) print
        // the composed plan alone — a script parses `program=`/`arg=`/`env=`.
        || (matches!(subcommand, "exec" | "uv" | "pip" | "npm" | "npx" | "bundle")
            && rest.iter().any(|a| a == "--plan"))
        // `search --json` is the search_schema document alone.
        || (subcommand == "search" && rest.iter().any(|a| a == "--json"))
        // `x --json` is the x_schema document alone (only the flags
        // before the target count — a trailing --json is the payload's).
        || (subcommand == "x" && tebako_cli::x::wants_json(rest))
        || subcommand == "completions"
        || (subcommand == "init-shell" && rest.iter().any(|a| a == "--print"))
        // `tebako mcp` stdout is the protocol stream (or the discovery
        // document) alone — the banner moves to stderr on every form.
        || subcommand == "mcp"
        // `tebako schema` stdout is the JSON Schema document itself (or the
        // canonical path / yaml.schemas block) — the banner moves to stderr.
        || subcommand == "schema"
        // `tebako agent list --json` is the agent_list_schema document alone.
        || (subcommand == "agent" && rest.iter().any(|a| a == "--json"))
        // `tebako oci … --json` is the oci_layout_schema document alone.
        || (subcommand == "oci" && rest.iter().any(|a| a == "--json"))
        // `self-update --json` (tool-set and desktop lanes) and
        // `channel build --json` print one machine document alone.
        || (matches!(subcommand, "self-update" | "channel")
            && rest.iter().any(|a| a == "--json"));
    if machine_stdout {
        eprintln!("{VERSION_BANNER}");
    } else {
        println!("{VERSION_BANNER}");
    }
    // spec 18 C13: the store layout check runs once per process, ahead of
    // every store-touching verb (S41: a newer stamp is the upgrade
    // refusal; S42: a pre-versioning store is stamped and the named
    // migration announced on stderr — tebako-resolve::store owns both).
    // `doctor` skips it: the check can STAMP/MIGRATE, and the store
    // section's job is to REPORT the stamp it finds, not to move it.
    if !read_only {
        if let Ok(home) = tebako_home() {
            match tebako_resolve::store::check_once(&home) {
                Ok(tebako_resolve::store::LayoutCheck::Migrated) => {
                    eprintln!(
                        "tebako: note: {}",
                        tebako_resolve::store::migration_message(&home)
                    );
                }
                Ok(_) => {}
                Err(e) => {
                    return Err(CliExit::Error(tebako_cli::error::TebakoError::new(
                        e.to_string(),
                        74,
                    )));
                }
            }
        }
    }
    match subcommand {
        "init" => run_init(rest),
        "dev" => run_dev(rest),
        "repl" => tebako_cli::repl::run(rest).map_err(CliExit::Error),
        "debug" => tebako_cli::debug::run(rest).map_err(CliExit::Error),
        "explain" => tebako_cli::explain::run(rest).map_err(CliExit::Error),
        "schema" => tebako_cli::schema_cmd::run(rest).map_err(CliExit::Error),
        "press" => {
            let opts = parse_press(rest)?;
            press(&opts)?;
            Ok(())
        }
        "run" => run_package(rest),
        "x" => run_x(rest),
        "exec" => {
            // `tebako exec --mount <slice>:<guest>[:ro] -- <cmd>` is the
            // data-payload wrapper (tebako#1454); every other `exec` form
            // — the hook manager flags, or a bare invocation whose usage
            // error names the hook grammar — goes to the hook engine
            // (tebako#1463). The wrapper's grammar requires a `--mount`,
            // so the flag is the discriminator.
            if exec_is_hook(rest) || !rest.iter().any(|a| a == "--mount") {
                run_hooks(None, rest)
            } else {
                run_exec(rest)
            }
        }
        "uv" | "pip" | "npm" | "npx" => {
            let manager = tebako_cli::hooks::HookManager::parse(subcommand)
                .expect("the match arm names a hook manager");
            run_hooks(Some(manager), rest)
        }
        "trace" => run_trace(rest),
        "check" => run_check(rest),
        "cache" => run_cache(rest),
        "add-registry" => run_add_registry(rest),
        "list-registries" => run_list_registries(rest),
        "update-registries" => run_update_registries(rest),
        "search" => run_search(rest),
        "registry" => run_registry(rest),
        "keys" => run_keys(rest),
        "trust" => run_trust(rest),
        "install" => run_install(rest),
        "uninstall" => run_uninstall(rest),
        "bundle" => run_bundle(rest),
        "delta" => run_delta(rest),
        "profile" => run_profile(rest),
        "config" => run_config(rest),
        "completion" => run_completion(rest),
        "shim" => run_shim(rest),
        "info" => run_info(rest),
        "runtime" => run_runtime(rest),
        "doctor" => run_doctor(rest),
        "audit" => tebako_cli::audit::run(rest).map_err(CliExit::Error),
        "verify-reproduce" => tebako_cli::reproduce::run(rest).map_err(CliExit::Error),
        "replay" => run_replay(rest),
        "mcp" => run_mcp(rest),
        "agent" => run_agent(rest),
        "sbom" => tebako_cli::sbom::run(rest).map_err(CliExit::Error),
        "compliance" => tebako_cli::compliance::run(rest).map_err(CliExit::Error),
        "advisory" => tebako_cli::advisory::run(rest).map_err(CliExit::Error),
        "oci" => tebako_cli::oci::run(rest).map_err(CliExit::Error),
        "inspect" => run_inspect(rest),
        "publish" => run_publish(rest),
        "sign" => tebako_cli::sign::run(rest).map_err(CliExit::Error),
        "blksum" => tebako_cli::blksum::run(rest).map_err(CliExit::Error),
        "solve" => tebako_cli::solve::run(rest.to_vec()).map_err(CliExit::Error),
        "clean" | "hash" => Err(CliExit::Usage(format!(
            "'tebako {subcommand}' is a later tebako-rs milestone"
        ))),
        "setup" => run_setup(rest),
        "completions" => run_completions(rest),
        "init-shell" => run_init_shell(rest),
        "which" => run_which(rest),
        "self-update" => run_self_update(rest),
        "channel" => run_channel(rest),
        other => Err(CliExit::Usage(format!(
            "unknown command '{other}'\n  next: run `tebako --help` to list commands"
        ))),
    }
}

/// The tebako home the registry/install surface works against
/// ($TEBAKO_HOME > platform default — tebako-shim's rule).
fn tebako_home() -> Result<PathBuf, CliExit> {
    let env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
    tebako_shim::tebako_home(&env).map_err(|e| {
        CliExit::Error(tebako_cli::error::TebakoError::new(
            e.message,
            i32::from(e.code),
        ))
    })
}

/// `tebako exec (--bundle|--uv|--pip|--npm|--npx) <payload>` and the
/// ecosystem alias verbs (`bundle exec`, `uv`, `pip`, `npm`, `npx`) — the
/// delegation hooks (spec 16 §3.9): parse, compose the payload's own
/// dispatch plan with the delegation overlay, and exec it (or print the
/// plan with `--plan`).
fn run_hooks(
    manager: Option<tebako_cli::hooks::HookManager>,
    args: &[String],
) -> Result<(), CliExit> {
    tebako_cli::hooks::run(manager, args).map_err(CliExit::Error)
}

/// `tebako shim <verb> …` ≡ `tebako-shim <verb> …` (spec 07 §3's dual
/// spelling): the shim crate is a library dependency (spec 14 §3 — no
/// shell-outs), so the passthrough rebuilds argv with the shim's own
/// argv0 and the management face answers (tebako-shim/src/main.rs's
/// shape: Print → stdout + exit code; Exec is unreachable from the
/// management verbs and maps to a named internal error, never an exec).
fn run_shim(args: &[String]) -> Result<(), CliExit> {
    let ctx = tebako_shim::Ctx::from_env()
        .map_err(|e| CliExit::Error(TebakoError::new(e.message, i32::from(e.code))))?;
    let mut argv: Vec<String> = Vec::with_capacity(args.len() + 1);
    argv.push("tebako-shim".to_string());
    argv.extend(args.iter().cloned());
    match tebako_shim::run(&argv, &ctx) {
        Ok(tebako_shim::Action::Print { text, code }) => {
            print!("{text}");
            if code != 0 {
                return Err(CliExit::Error(TebakoError::new(
                    format!("tebako shim: the verb exited with code {code}"),
                    i32::from(code),
                )));
            }
            Ok(())
        }
        Ok(tebako_shim::Action::Exec(_)) => Err(CliExit::Error(TebakoError::new(
            "tebako shim: a management verb resolved to a dispatch plan — internal error (the dispatch face needs argv0 = the command name; invoke the shim link itself)",
            74,
        ))),
        Err(e) => Err(CliExit::Error(TebakoError::new(
            e.message,
            i32::from(e.code),
        ))),
    }
}

/// `tebako info [topic] [--remote] [--json]` — the store/system surface.
fn run_info(args: &[String]) -> Result<(), CliExit> {
    let mut topic: Option<&str> = None;
    let mut remote = false;
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--remote" => remote = true,
            "--json" => json = true,
            other if topic.is_none() && !other.starts_with('-') => topic = Some(other),
            other => {
                return Err(CliExit::Usage(format!(
                    "unknown info option '{other}' (usage: tebako info [topic] [--remote] [--json])"
                )))
            }
        }
    }
    let (out, code) = tebako_cli::info::run(&tebako_home()?, topic, remote, json)?;
    print!("{out}");
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

/// `tebako runtime capabilities <engine> [--json]` — the cached runtime
/// line's declared capabilities and derived JIT default (spec 13 §2a,
/// spec 17 §2.2a). Offline read-only.
fn run_runtime(args: &[String]) -> Result<(), CliExit> {
    const USAGE_RUNTIME: &str = "usage: tebako runtime capabilities <engine> [--json]";
    match args.first().map(|a| a.as_str()) {
        Some("capabilities") => {
            let mut engine: Option<&str> = None;
            let mut json = false;
            for arg in &args[1..] {
                match arg.as_str() {
                    "--json" => json = true,
                    other if engine.is_none() && !other.starts_with('-') => engine = Some(other),
                    other => {
                        return Err(CliExit::Usage(format!(
                            "unknown runtime capabilities option '{other}' ({USAGE_RUNTIME})"
                        )))
                    }
                }
            }
            let engine = engine.ok_or_else(|| {
                CliExit::Usage(format!(
                    "tebako runtime capabilities needs an engine ({USAGE_RUNTIME})"
                ))
            })?;
            let (out, code) = tebako_cli::runtime::capabilities(&tebako_home()?, engine, json)?;
            print!("{out}");
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        Some(other) => Err(CliExit::Usage(format!(
            "unknown runtime verb '{other}' ({USAGE_RUNTIME})"
        ))),
        None => Err(CliExit::Usage(USAGE_RUNTIME.to_string())),
    }
}

/// `tebako init [dir] [-e <entry>] [--output <path>] [--force] [--print]`
/// — detect the project and write an editable `Tebakofile` that
/// `tebako press --recipe` re-runs. Ambiguous projects fail named with
/// the candidate list; an existing recipe is never overwritten without
/// `--force`.
fn run_init(args: &[String]) -> Result<(), CliExit> {
    const USAGE_INIT: &str =
        "usage: tebako init [dir] [-e <entry>] [-o <path>] [--force] [--print]";
    let mut dir: Option<String> = None;
    let mut entry: Option<String> = None;
    let mut output: Option<String> = None;
    let mut force = false;
    let mut print = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-e" | "--entry-point" | "--entry" | "-o" | "--output" => {
                let flag = args[i].as_str();
                i += 1;
                let Some(value) = args.get(i) else {
                    return Err(CliExit::Usage(USAGE_INIT.to_string()));
                };
                match flag {
                    "-o" | "--output" => output = Some(value.clone()),
                    _ => entry = Some(value.clone()),
                }
            }
            "--force" => force = true,
            "--print" => print = true,
            other if dir.is_none() && !other.starts_with('-') => dir = Some(other.to_string()),
            _ => return Err(CliExit::Usage(USAGE_INIT.to_string())),
        }
        i += 1;
    }
    let root = dir.unwrap_or_else(|| ".".to_string());
    let plan = tebako_cli::detect::detect_with_entry(
        std::path::Path::new(&root),
        entry.as_deref().map(std::path::Path::new),
    )
    .map_err(CliExit::Usage)?;
    let recipe_path = output
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| plan.root.join("Tebakofile"));
    if !print && recipe_path.exists() && !force {
        return Err(CliExit::Error(TebakoError::new(
            format!(
                "{} already exists — pass --force to overwrite or --output <path>",
                recipe_path.display()
            ),
            65,
        )));
    }
    let text = tebako_cli::recipe::init_render(&plan, &recipe_path).map_err(CliExit::Error)?;
    if print {
        print!("{text}");
        return Ok(());
    }
    if let Some(parent) = recipe_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| {
                CliExit::Error(TebakoError::new(
                    format!("cannot create {}: {e}", parent.display()),
                    65,
                ))
            })?;
        }
    }
    std::fs::write(&recipe_path, &text).map_err(|e| {
        CliExit::Error(TebakoError::new(
            format!("cannot write {}: {e}", recipe_path.display()),
            65,
        ))
    })?;
    println!("Wrote {}", recipe_path.display());
    println!(
        "Review the entry, runtime requirement and lockfile, then run: tebako press --recipe {}",
        recipe_path.display()
    );
    Ok(())
}

/// `tebako dev [dir] [--once] [--no-run] [--poll-interval <ms>]
/// [--watch-timeout <ms>] [-- <args>...]` — the inner loop (spec 16
/// §3.7): watch the project, re-press on change, run the package in
/// place, restart, terminate the child on Ctrl-C.
///
/// The press is the SAME `tebako press --accept` the author runs (one
/// press pipeline); only the output coordinates are the loop's: the
/// package and the press prefix live under `$TEBAKO_HOME/dev/<tag>/` (the
/// store's work area, outside the watched tree — a package inside the
/// project root would trip the press's in-root warning (a 5 s pause
/// every cycle) and re-trigger the watcher on its own output).
fn run_dev(args: &[String]) -> Result<(), CliExit> {
    const USAGE: &str = "usage: tebako dev [dir] [--once] [--no-run] [--poll-interval <ms>] [--watch-timeout <ms>] [-- <args>...]";
    let mut dir: Option<String> = None;
    let mut opts = tebako_cli::dev::DevOptions::new(PathBuf::from("."));
    let mut after_dash = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if after_dash {
            opts.run_args.push(arg.to_string());
            i += 1;
            continue;
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (arg, None),
        };
        let take = |i: &mut usize| -> Result<String, CliExit> {
            if let Some(v) = inline.clone() {
                return Ok(v);
            }
            *i += 1;
            args.get(*i).cloned().ok_or_else(|| {
                CliExit::Usage(format!("option '{flag}' requires a value — {USAGE}"))
            })
        };
        match flag {
            "--" => after_dash = true,
            "--once" => opts.once = true,
            "--no-run" => opts.no_run = true,
            "--poll-interval" => {
                let value = take(&mut i)?;
                let ms = value.parse::<u64>().map_err(|_| {
                    CliExit::Usage(format!(
                        "--poll-interval expects milliseconds, got '{value}' — {USAGE}"
                    ))
                })?;
                if ms == 0 {
                    return Err(CliExit::Usage(format!(
                        "--poll-interval must be at least 1 ms — {USAGE}"
                    )));
                }
                opts.poll_interval = std::time::Duration::from_millis(ms);
            }
            "--watch-timeout" => {
                let value = take(&mut i)?;
                let ms = value.parse::<u64>().map_err(|_| {
                    CliExit::Usage(format!(
                        "--watch-timeout expects milliseconds, got '{value}' — {USAGE}"
                    ))
                })?;
                opts.watch_timeout = Some(std::time::Duration::from_millis(ms));
            }
            other if other.starts_with('-') => {
                return Err(CliExit::Usage(format!(
                    "unknown dev option '{other}' — {USAGE}"
                )));
            }
            other if dir.is_none() => dir = Some(other.to_string()),
            other => {
                return Err(CliExit::Usage(format!(
                    "unexpected dev argument '{other}' — {USAGE} (pass payload args after `--`)"
                )));
            }
        }
        i += 1;
    }
    if opts.watch_timeout.is_some() && opts.once {
        return Err(CliExit::Usage(
            "--once runs one press+run and exits; --watch-timeout bounds a watch run — pass one"
                .to_string(),
        ));
    }
    let root = match dir {
        Some(dir) => PathBuf::from(dir),
        None => std::env::current_dir().map_err(|e| {
            CliExit::Error(TebakoError::new(
                format!("cannot read the current directory: {e}"),
                74,
            ))
        })?,
    };
    let root = root.canonicalize().map_err(|e| {
        CliExit::Usage(format!(
            "tebako dev: the project directory {} is not readable: {e}",
            root.display()
        ))
    })?;
    if !root.is_dir() {
        return Err(CliExit::Usage(format!(
            "tebako dev: {} is not a directory",
            root.display()
        )));
    }
    opts.watch_dir = root.clone();
    let home = tebako_home()?;
    let tag = dev_project_tag(&root);
    let dev_dir = home.join("dev").join(&tag);
    std::fs::create_dir_all(&dev_dir).map_err(|e| {
        CliExit::Error(TebakoError::new(
            format!("cannot create the dev work area {}: {e}", dev_dir.display()),
            74,
        ))
    })?;
    let package_stem = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "app".to_string());
    let package = dev_dir.join(&package_stem);
    let root_display = root.to_string_lossy().replace('\\', "/");
    let package_display = package.to_string_lossy().replace('\\', "/");
    let prefix_display = dev_dir.to_string_lossy().replace('\\', "/");
    let mut do_press = move || -> Result<PathBuf, TebakoError> {
        let press_args: Vec<String> = vec![
            "--accept".to_string(),
            "-r".to_string(),
            root_display.clone(),
            "-o".to_string(),
            package_display.clone(),
            "-p".to_string(),
            prefix_display.clone(),
        ];
        let parsed = parse_press(&press_args).map_err(|e| match e {
            CliExit::Error(e) => e,
            CliExit::Usage(message) => TebakoError::new(message, 64),
        })?;
        press(&parsed)
    };
    let mut report = |line: &str| eprintln!("{line}");
    let code =
        tebako_cli::dev::run_loop(&opts, &mut do_press, &mut report).map_err(CliExit::Error)?;
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

/// The dev work-area tag for a project root: a readable name plus a
/// short digest of the canonical path, so two same-named projects never
/// share a work area.
fn dev_project_tag(root: &std::path::Path) -> String {
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "project".to_string());
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let digest = tebako_resolve::sha256_hex(root.to_string_lossy().as_bytes());
    format!("{safe}-{}", &digest[..12])
}

/// `tebako doctor [--json]` — the spec 35 diagnostics surface. Read-only
/// end to end: the startup mutations (network-config install, the layout
/// stamp check) are skipped for it above, and the sections report what
/// they find. TEBAKO_OFFLINE skips the network probes. The exit code IS
/// the verdict (0 healthy / 1 problems) — process::exit, run_info's
/// pattern.
fn run_doctor(args: &[String]) -> Result<(), CliExit> {
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            other => {
                return Err(CliExit::Usage(format!(
                    "unknown doctor option '{other}' (usage: tebako doctor [--json])"
                )))
            }
        }
    }
    let offline = std::env::var_os("TEBAKO_OFFLINE").is_some();
    let env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
    let (out, code) = tebako_cli::doctor::run(&tebako_home()?, json, offline, &env)?;
    print!("{out}");
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

/// `tebako inspect <artifact> [flags]` — the spec-15 artifact surface.
fn run_inspect(args: &[String]) -> Result<(), CliExit> {
    let mut path: Option<String> = None;
    let mut opts = tebako_cli::inspect::InspectOptions::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--manifest" => opts.manifest = true,
            "--provides" => opts.provides = true,
            "--requires" => opts.requires = true,
            "--platforms" => opts.platforms = true,
            "--json" => opts.json = true,
            "--verify" => opts.verify = true,
            "--require-signed" => {
                opts.verify = true;
                opts.require_signed = true;
            }
            "--backend-json" => opts.backend_json = true,
            "--index" => opts.index = true,
            "--contract" => opts.contract = true,
            "--data" => opts.data = true,
            "--slot" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| CliExit::Usage("--slot needs a number".to_string()))?;
                opts.slot = Some(
                    value
                        .parse()
                        .map_err(|_| CliExit::Usage(format!("--slot needs a number, got '{value}'")))?,
                );
            }
            other if path.is_none() && !other.starts_with('-') => path = Some(other.to_string()),
            other => {
                return Err(CliExit::Usage(format!(
                    "unknown inspect option '{other}' (usage: tebako inspect <artifact> [--contract|--data|--manifest|--provides|--requires|--platforms|--json|--verify|--require-signed|--backend-json|--index|--slot N])"
                )))
            }
        }
        i += 1;
    }
    let path =
        path.ok_or_else(|| CliExit::Usage("tebako inspect needs an artifact path".to_string()))?;
    let (out, code) = tebako_cli::inspect::inspect(std::path::Path::new(&path), &opts)?;
    print!("{out}");
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

/// Whether a `tebako exec` argv is the ecosystem-hook form (tebako#1463)
/// rather than the data-payload wrapper (tebako#1454): the hook flags
/// (--bundle/--uv/--pip/--npm/--npx, and the hook-only --project/
/// --no-host/--plan) select the hook engine; anything else is the
/// `--mount` wrapper.
fn exec_is_hook(args: &[String]) -> bool {
    args.iter().any(|a| {
        matches!(
            a.as_str(),
            "--bundle"
                | "--uv"
                | "--pip"
                | "--npm"
                | "--npx"
                | "--project"
                | "--no-host"
                | "--plan"
        )
    })
}

/// `tebako exec --mount <slice>:<guest-path>[:ro]... [--jail <spec>] --
/// <cmd> [args...]` (spec 07 §8 tier 1, tebako#1454): launch any dynamic
/// binary with the declared slabs mounted through the preload shim.
fn run_exec(args: &[String]) -> Result<(), CliExit> {
    const USAGE: &str = "usage: tebako exec --mount <slice>:<guest-path>[:ro]... [--jail <spec>] -- <cmd> [args...]";
    let mut mounts: Vec<String> = Vec::new();
    let mut jail: Option<String> = None;
    let mut cmd: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--mount" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| CliExit::Usage(format!("--mount needs a value\n{USAGE}")))?;
                mounts.push(value.clone());
            }
            "--jail" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| CliExit::Usage(format!("--jail needs a value\n{USAGE}")))?;
                jail = Some(value.clone());
            }
            "--" => {
                cmd = args[i + 1..].to_vec();
                break;
            }
            other => {
                return Err(CliExit::Usage(format!(
                    "unknown exec option '{other}' — everything after '--' is the command\n{USAGE}"
                )))
            }
        }
        i += 1;
    }
    if mounts.is_empty() {
        return Err(CliExit::Usage(format!(
            "tebako exec needs at least one --mount <slice>:<guest-path>\n{USAGE}"
        )));
    }
    if cmd.is_empty() {
        return Err(CliExit::Usage(format!(
            "tebako exec needs a command after '--'\n{USAGE}"
        )));
    }
    tebako_cli::exec::exec_mounted(&mounts, jail.as_deref(), &cmd).map_err(CliExit::Error)
}

fn run_add_registry(args: &[String]) -> Result<(), CliExit> {
    let mut registry_ref: Option<&str> = None;
    let mut opts = tebako_shim::config::AddRegistryOptions::default();
    let mut expect_fingerprint: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--name" => {
                let Some(value) = args.get(i + 1) else {
                    return Err(CliExit::Usage(
                        "usage: tebako add-registry <ref> [--name <alias>] [--require-signed] [--default] [--channel oci] [--mirror-index <base>] [--expect-fingerprint <hex>]".to_string(),
                    ));
                };
                opts.name = Some(value.clone());
                i += 2;
            }
            "--require-signed" => {
                opts.require_signed = true;
                i += 1;
            }
            "--default" => {
                opts.default = true;
                i += 1;
            }
            "--channel" => {
                let Some(value) = args.get(i + 1) else {
                    return Err(CliExit::Usage(
                        "usage: tebako add-registry <ref> [--name <alias>] [--require-signed] [--default] [--channel oci] [--mirror-index <base>] [--expect-fingerprint <hex>]".to_string(),
                    ));
                };
                match value.as_str() {
                    "oci" => opts.channel = Some(tebako_shim::config::BookChannel::Oci),
                    other => {
                        return Err(CliExit::Usage(format!(
                            "unknown channel '{other}' — the one declared channel is 'oci' (spec 38 §11)"
                        )))
                    }
                }
                i += 2;
            }
            // tebako#1348 (spec 41 §10): the signed index mirror base
            // for this registry — file:// or https://, no default host.
            "--mirror-index" => {
                let Some(value) = args.get(i + 1) else {
                    return Err(CliExit::Usage(
                        "usage: tebako add-registry <ref> [--name <alias>] [--require-signed] [--default] [--channel oci] [--mirror-index <base>] [--expect-fingerprint <hex>]".to_string(),
                    ));
                };
                opts.mirror_index = Some(value.clone());
                i += 2;
            }
            // tebako#617 (spec 09 §9.1): the out-of-band consent channel
            // for a registry head `signing:` block — unattended runs
            // (scripts, CI) never get a blind yes.
            "--expect-fingerprint" => {
                let Some(value) = args.get(i + 1) else {
                    return Err(CliExit::Usage(
                        "usage: tebako add-registry <ref> [--name <alias>] [--require-signed] [--default] [--channel oci] [--mirror-index <base>] [--expect-fingerprint <hex>]".to_string(),
                    ));
                };
                let fp = value.trim().to_ascii_uppercase();
                if !matches!(fp.len(), 40 | 64) || !fp.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err(CliExit::Usage(format!(
                        "--expect-fingerprint takes the key's fingerprint — 40 hex (v4) or 64 hex (v6) (got '{value}') — \
                         copy it from the publisher's out-of-band announcement"
                    )));
                }
                expect_fingerprint = Some(fp);
                i += 2;
            }
            other if registry_ref.is_none() && !other.starts_with("--") => {
                registry_ref = Some(other);
                i += 1;
            }
            _ => {
                return Err(CliExit::Usage(
                    "usage: tebako add-registry <ref> [--name <alias>] [--require-signed] [--default] [--channel oci] [--mirror-index <base>]".to_string(),
                ));
            }
        }
    }
    let Some(registry_ref) = registry_ref else {
        return Err(CliExit::Usage(
            "usage: tebako add-registry <ref> [--name <alias>] [--require-signed] [--default] [--channel oci] [--mirror-index <base>] [--expect-fingerprint <hex>]"
                .to_string(),
        ));
    };
    // tebako#617: the consent channel — the out-of-band flag wins;
    // else a full terminal gets the interactive prompt; pipes get the
    // named unattended error from the gate itself.
    let consent = match expect_fingerprint {
        Some(fp) => tebako_cli::install::SigningConsent::Expect(fp),
        None if std::io::stdin().is_terminal() && std::io::stderr().is_terminal() => {
            tebako_cli::install::SigningConsent::Prompt
        }
        None => tebako_cli::install::SigningConsent::Unattended,
    };
    let home = tebako_home()?;
    let (outcome, registry) =
        tebako_cli::install::add_registry_opts(&home, registry_ref, &opts, consent)?;
    let names: Vec<&str> = registry.payloads.iter().map(|p| p.name.as_str()).collect();
    match outcome {
        tebako_shim::config::AddRegistryOutcome::Added => println!(
            "registered registry {registry_ref} ({} payload(s): {})",
            names.len(),
            names.join(", ")
        ),
        tebako_shim::config::AddRegistryOutcome::AlreadyPresent => {
            println!("registry {registry_ref} was already registered")
        }
        tebako_shim::config::AddRegistryOutcome::Updated => {
            println!(
                "updated registry {registry_ref} ({} payload(s): {})",
                names.len(),
                names.join(", ")
            )
        }
    }
    // tebako#1100 (spec 04 §2a): a registry carrying packages: rows gets
    // its chase probed at registration — the add already succeeded on
    // the document alone; hop failures are warnings, never a failure.
    if !registry.packages.is_empty() {
        let (registries, rows, failures) = tebako_cli::install::chase_probe(
            &home,
            registry_ref,
            &registry,
            &tebako_resolve::Fetcher::new(),
        );
        println!("chase probe: {registries} feedstock registries, {rows} payload rows");
        for (chased, reason) in failures {
            eprintln!("tebako: warning: chase probe of {chased} failed: {reason}");
        }
    }
    Ok(())
}

/// `tebako registry <verb>` — the registry-file maintenance surface:
/// `validate` (tebako#680: the client-side parse as a CI gate, the exit
/// code IS the verdict — run_doctor's pattern) and `retire` (tebako#675:
/// the journaled local row removal).
fn run_registry(args: &[String]) -> Result<(), CliExit> {
    let Some(verb) = args.first() else {
        return Err(CliExit::Usage(
            "usage: tebako registry <validate|retire|doctor|snapshot|log|index> …".to_string(),
        ));
    };
    match verb.as_str() {
        "validate" => {
            let mut input: Option<&str> = None;
            let mut json = false;
            for arg in &args[1..] {
                match arg.as_str() {
                    "--json" => json = true,
                    other if input.is_none() && !other.starts_with('-') => input = Some(other),
                    _ => {
                        return Err(CliExit::Usage(
                            "usage: tebako registry validate <path-or-url> [--json]".to_string(),
                        ))
                    }
                }
            }
            let Some(input) = input else {
                return Err(CliExit::Usage(
                    "usage: tebako registry validate <path-or-url> [--json]".to_string(),
                ));
            };
            let (out, code) = tebako_cli::registry::validate(input, json)?;
            print!("{out}");
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        "doctor" => {
            const FORM: &str =
                "usage: tebako registry doctor <path-or-url> [--full] [--sample <n>] [--json]";
            let mut input: Option<&str> = None;
            let mut json = false;
            let mut full = false;
            let mut sample: Option<usize> = None;
            let mut i = 1;
            while i < args.len() {
                let arg = &args[i];
                let (flag, inline) = match arg.split_once('=') {
                    Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
                    _ => (arg.as_str(), None),
                };
                match flag {
                    "--json" => json = true,
                    "--full" => full = true,
                    "--sample" => {
                        let value = match inline {
                            Some(v) => v,
                            None => {
                                i += 1;
                                args.get(i).cloned().ok_or_else(|| {
                                    CliExit::Usage(format!(
                                        "option '--sample' requires a value\n{FORM}"
                                    ))
                                })?
                            }
                        };
                        sample = Some(value.parse::<usize>().map_err(|_| {
                            CliExit::Usage(format!(
                                "--sample takes a positive count, not '{value}'\n{FORM}"
                            ))
                        })?);
                        if sample == Some(0) {
                            return Err(CliExit::Usage(format!(
                                "--sample 0 would check nothing\n{FORM}"
                            )));
                        }
                    }
                    other if input.is_none() && !other.starts_with('-') => input = Some(other),
                    _ => return Err(CliExit::Usage(FORM.to_string())),
                }
                i += 1;
            }
            let Some(input) = input else {
                return Err(CliExit::Usage(FORM.to_string()));
            };
            let (out, code) = tebako_cli::registry::doctor(input, full, sample, json)?;
            print!("{out}");
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        "retire" => {
            const FORM: &str =
                "usage: tebako registry retire <registry-file> <name>@<version> [--force]";
            let mut positional: Vec<&str> = Vec::new();
            let mut force = false;
            for arg in &args[1..] {
                match arg.as_str() {
                    "--force" => force = true,
                    other if !other.starts_with('-') => positional.push(other),
                    _ => return Err(CliExit::Usage(FORM.to_string())),
                }
            }
            let [path, target] = positional.as_slice() else {
                return Err(CliExit::Usage(FORM.to_string()));
            };
            let (name, version) = target.split_once('@').ok_or_else(|| {
                CliExit::Usage(format!(
                    "invalid target '{target}' — the form is <name>@<version>"
                ))
            })?;
            if name.is_empty() || version.is_empty() {
                return Err(CliExit::Usage(format!(
                    "invalid target '{target}' — the form is <name>@<version>"
                )));
            }
            let report = tebako_cli::registry::retire(
                &tebako_home()?,
                std::path::Path::new(path),
                name,
                version,
                force,
            )?;
            print!("{report}");
            Ok(())
        }
        "snapshot" => {
            const FORM: &str =
                "usage: tebako registry snapshot <path-or-url> [--json] [--out <path>]";
            let mut input: Option<&str> = None;
            let mut json = false;
            let mut out: Option<&str> = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--json" => json = true,
                    "--out" => {
                        i += 1;
                        out = Some(args.get(i).ok_or_else(|| {
                            CliExit::Usage(FORM.to_string())
                        })?);
                    }
                    other if input.is_none() && !other.starts_with('-') => input = Some(other),
                    _ => return Err(CliExit::Usage(FORM.to_string())),
                }
                i += 1;
            }
            let Some(input) = input else {
                return Err(CliExit::Usage(FORM.to_string()));
            };
            let (text, code) = tebako_cli::registry_log::snapshot(input, json, out)
                .map_err(CliExit::Error)?;
            print!("{text}");
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        "log" => {
            const FORM: &str = "usage: tebako registry log <verify <log> [--registry <path>] | \
prove <log> --registry <path> --row <name>@<version> | \
countersign <log> (--witness-key <keyid> | --witness-key-file <path>) \
[--registry-id <id>] [--memory <path>] | \
keygen --name <origin> --role <log|cosigner> [--algorithm <ed25519|ml-dsa-44>] [--out <path>] | \
note <log> --key-file <path> [--out <path>] | \
verify-note <note> --log <log> [--key <vkey>]... [--require-cosignatures <n>] | \
cosign-note <note> --key-file <path> --tlog-key <vkey> [--memory <path>] \
[--proof <path>] [--out <path>] | \
consistency-proof <log> --from <m> --to <n> [--old-root <base64>] \
[--new-root <base64>] [--out <path>] | \
trust-note <vkey>> [--json]";
            let verb = args.get(1).map(|s| s.as_str()).unwrap_or("");
            let mut log: Option<&str> = None;
            let mut log_file: Option<&str> = None;
            let mut registry: Option<&str> = None;
            let mut row: Option<&str> = None;
            let mut verify_root: Option<&str> = None;
            let mut witness_key: Option<&str> = None;
            let mut witness_key_file: Option<&str> = None;
            let mut registry_id: Option<&str> = None;
            let mut memory: Option<&str> = None;
            let mut name: Option<&str> = None;
            let mut role: Option<&str> = None;
            let mut algorithm: Option<&str> = None;
            let mut key_file: Option<&str> = None;
            let mut out: Option<&str> = None;
            let mut keys: Vec<String> = Vec::new();
            let mut tlog_keys: Vec<String> = Vec::new();
            let mut require_cosignatures: usize = 0;
            let mut proof: Option<&str> = None;
            let mut from: Option<usize> = None;
            let mut to: Option<usize> = None;
            let mut old_root: Option<&str> = None;
            let mut new_root: Option<&str> = None;
            let mut json = false;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--json" => json = true,
                    "--registry" => {
                        i += 1;
                        registry =
                            Some(args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?);
                    }
                    "--row" => {
                        i += 1;
                        row = Some(args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?);
                    }
                    "--verify-root" => {
                        i += 1;
                        verify_root =
                            Some(args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?);
                    }
                    "--witness-key" => {
                        i += 1;
                        witness_key =
                            Some(args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?);
                    }
                    "--witness-key-file" => {
                        i += 1;
                        witness_key_file =
                            Some(args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?);
                    }
                    "--registry-id" => {
                        i += 1;
                        registry_id =
                            Some(args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?);
                    }
                    "--memory" => {
                        i += 1;
                        memory =
                            Some(args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?);
                    }
                    "--log" => {
                        i += 1;
                        log_file =
                            Some(args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?);
                    }
                    "--name" => {
                        i += 1;
                        name = Some(args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?);
                    }
                    "--role" => {
                        i += 1;
                        role = Some(args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?);
                    }
                    "--algorithm" => {
                        i += 1;
                        algorithm =
                            Some(args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?);
                    }
                    "--key-file" => {
                        i += 1;
                        key_file =
                            Some(args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?);
                    }
                    "--out" => {
                        i += 1;
                        out = Some(args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?);
                    }
                    "--key" => {
                        i += 1;
                        keys.push(
                            args.get(i)
                                .ok_or_else(|| CliExit::Usage(FORM.to_string()))?
                                .to_string(),
                        );
                    }
                    "--tlog-key" => {
                        i += 1;
                        tlog_keys.push(
                            args.get(i)
                                .ok_or_else(|| CliExit::Usage(FORM.to_string()))?
                                .to_string(),
                        );
                    }
                    "--require-cosignatures" => {
                        i += 1;
                        let value =
                            args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?;
                        require_cosignatures = value.parse().map_err(|_| {
                            CliExit::Usage(format!(
                                "--require-cosignatures expects a non-negative integer (got '{value}')"
                            ))
                        })?;
                    }
                    "--proof" => {
                        i += 1;
                        proof =
                            Some(args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?);
                    }
                    "--from" => {
                        i += 1;
                        let value =
                            args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?;
                        from = Some(value.parse().map_err(|_| {
                            CliExit::Usage(format!(
                                "--from expects a non-negative integer (got '{value}')"
                            ))
                        })?);
                    }
                    "--to" => {
                        i += 1;
                        let value =
                            args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?;
                        to = Some(value.parse().map_err(|_| {
                            CliExit::Usage(format!(
                                "--to expects a non-negative integer (got '{value}')"
                            ))
                        })?);
                    }
                    "--old-root" => {
                        i += 1;
                        old_root =
                            Some(args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?);
                    }
                    "--new-root" => {
                        i += 1;
                        new_root =
                            Some(args.get(i).ok_or_else(|| CliExit::Usage(FORM.to_string()))?);
                    }
                    other if log.is_none() && !other.starts_with('-') => log = Some(other),
                    _ => return Err(CliExit::Usage(FORM.to_string())),
                }
                i += 1;
            }
            let need = |v: Option<&str>| -> Result<String, CliExit> {
                v.map(str::to_string).ok_or_else(|| CliExit::Usage(FORM.to_string()))
            };
            let (text, code) = match verb {
                "verify" => {
                    let log = need(log)?;
                    tebako_cli::registry_log::log_verify(&log, registry, json)
                        .map_err(CliExit::Error)?
                }
                "prove" => {
                    let (Some(registry), Some(row)) = (registry, row) else {
                        return Err(CliExit::Usage(FORM.to_string()));
                    };
                    let log = need(log)?;
                    tebako_cli::registry_log::log_prove(&log, registry, row, json, verify_root)
                        .map_err(CliExit::Error)?
                }
                "countersign" => {
                    let log = need(log)?;
                    tebako_cli::registry_log::log_countersign(
                        &log,
                        witness_key,
                        witness_key_file,
                        registry_id,
                        memory,
                        json,
                    )
                    .map_err(CliExit::Error)?
                }
                "keygen" => tebako_cli::registry_note::keygen_cli(
                    &need(name)?,
                    &need(role)?,
                    algorithm.unwrap_or("ed25519"),
                    out,
                    json,
                )
                .map_err(CliExit::Error)?,
                "note" => {
                    let log = need(log)?;
                    let key_file = need(key_file)?;
                    tebako_cli::registry_note::note_cli(&log, &key_file, out, json)
                        .map_err(CliExit::Error)?
                }
                "verify-note" => {
                    let note = need(log)?;
                    let head_log = need(log_file)?;
                    tebako_cli::registry_note::verify_note_cli(
                        &note,
                        &head_log,
                        &keys,
                        require_cosignatures,
                        json,
                    )
                    .map_err(CliExit::Error)?
                }
                "cosign-note" => {
                    let note = need(log)?;
                    let key_file = need(key_file)?;
                    tebako_cli::registry_note::cosign_note_cli(
                        &note,
                        &key_file,
                        &tlog_keys,
                        memory,
                        proof,
                        out,
                        json,
                    )
                    .map_err(CliExit::Error)?
                }
                "consistency-proof" => {
                    let log = need(log)?;
                    let from = from.ok_or_else(|| CliExit::Usage(FORM.to_string()))?;
                    let to = to.ok_or_else(|| CliExit::Usage(FORM.to_string()))?;
                    tebako_cli::registry_note::consistency_proof_cli(
                        &log, from, to, old_root, new_root, out, json,
                    )
                    .map_err(CliExit::Error)?
                }
                "trust-note" => {
                    let vkey = need(log)?;
                    tebako_cli::registry_note::trust_note_cli(&vkey, json)
                        .map_err(CliExit::Error)?
                }
                other => {
                    return Err(CliExit::Usage(format!(
                        "unknown registry log verb '{other}' ({FORM})"
                    )))
                }
            };
            print!("{text}");
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        "index" => run_registry_index(&args[1..]),
        other => Err(CliExit::Usage(format!(
            "unknown registry verb '{other}' — usage: tebako registry <validate|retire|doctor|snapshot|log|index> …"
        ))),
    }
}

/// `tebako registry index <build|verify|resolve>` — the signed index
/// mirror verbs (spec 41 §10, tebako#1348).
fn run_registry_index(args: &[String]) -> Result<(), CliExit> {
    let verb = args.first().map(|s| s.as_str()).unwrap_or("");
    match verb {
        "build" => {
            const FORM: &str =
                "usage: tebako registry index build <registry>... --out <dir> \
[--revision <n>] [--source-commit <sha>] \
[--key <keyid> | --key-file <path>] [--pqc-key <keyid> | --pqc-key-file <path>] [--json]";
            let mut inputs: Vec<String> = Vec::new();
            let mut out: Option<String> = None;
            let mut revision: Option<u64> = None;
            let mut source_commit: Option<String> = None;
            let mut key: Option<String> = None;
            let mut key_file: Option<String> = None;
            let mut pqc_key: Option<String> = None;
            let mut pqc_key_file: Option<String> = None;
            let mut json = false;
            let take = |args: &[String], i: &mut usize, flag: &str| -> Result<String, CliExit> {
                *i += 1;
                args.get(*i)
                    .cloned()
                    .ok_or_else(|| CliExit::Usage(format!("{flag} requires a value\n{FORM}")))
            };
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--json" => json = true,
                    "--out" => out = Some(take(args, &mut i, "--out")?),
                    "--revision" => {
                        let value = take(args, &mut i, "--revision")?;
                        revision = Some(value.parse().map_err(|_| {
                            CliExit::Usage(format!(
                                "--revision takes a non-negative integer (got '{value}')\n{FORM}"
                            ))
                        })?);
                    }
                    "--source-commit" => {
                        source_commit = Some(take(args, &mut i, "--source-commit")?)
                    }
                    "--key" => key = Some(take(args, &mut i, "--key")?),
                    "--key-file" => key_file = Some(take(args, &mut i, "--key-file")?),
                    "--pqc-key" => pqc_key = Some(take(args, &mut i, "--pqc-key")?),
                    "--pqc-key-file" => {
                        pqc_key_file = Some(take(args, &mut i, "--pqc-key-file")?)
                    }
                    other if !other.starts_with('-') => inputs.push(other.to_string()),
                    _ => return Err(CliExit::Usage(FORM.to_string())),
                }
                i += 1;
            }
            let Some(out) = out else {
                return Err(CliExit::Usage(FORM.to_string()));
            };
            if key.is_some() && key_file.is_some() {
                return Err(CliExit::Usage(format!(
                    "--key and --key-file are exclusive\n{FORM}"
                )));
            }
            if pqc_key.is_some() && pqc_key_file.is_some() {
                return Err(CliExit::Usage(format!(
                    "--pqc-key and --pqc-key-file are exclusive\n{FORM}"
                )));
            }
            let home = tebako_home()?;
            let opts = tebako_cli::registry_index::BuildOptions {
                inputs: &inputs,
                out_dir: std::path::Path::new(&out),
                revision,
                source_commit: source_commit.as_deref(),
                key: key.as_deref(),
                key_file: key_file.as_deref().map(std::path::Path::new),
                pqc_key: pqc_key.as_deref(),
                pqc_key_file: pqc_key_file.as_deref().map(std::path::Path::new),
            };
            let outcome = tebako_cli::registry_index::build(&home, &opts)
                .map_err(CliExit::Error)?;
            let (human, document) = tebako_cli::registry_index::build_report(&outcome);
            print!("{}", if json { document } else { human });
            Ok(())
        }
        "verify" => {
            const FORM: &str =
                "usage: tebako registry index verify <mirror> [--registry <path>] \
[--state <path>] [--min-revision <n>] [--require-signed] [--no-record] [--json]";
            let mut mirror: Option<&str> = None;
            let mut registry: Option<&str> = None;
            let mut state: Option<&str> = None;
            let mut min_revision: Option<u64> = None;
            let mut require_signed = false;
            let mut no_record = false;
            let mut json = false;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--json" => json = true,
                    "--require-signed" => require_signed = true,
                    "--no-record" => no_record = true,
                    "--registry" => {
                        i += 1;
                        registry = Some(
                            args.get(i)
                                .ok_or_else(|| CliExit::Usage(FORM.to_string()))?,
                        );
                    }
                    "--state" => {
                        i += 1;
                        state = Some(
                            args.get(i)
                                .ok_or_else(|| CliExit::Usage(FORM.to_string()))?,
                        );
                    }
                    "--min-revision" => {
                        i += 1;
                        let value = args
                            .get(i)
                            .ok_or_else(|| CliExit::Usage(FORM.to_string()))?;
                        min_revision = Some(value.parse().map_err(|_| {
                            CliExit::Usage(format!(
                                "--min-revision takes a non-negative integer (got '{value}')"
                            ))
                        })?);
                    }
                    other if mirror.is_none() && !other.starts_with('-') => mirror = Some(other),
                    _ => return Err(CliExit::Usage(FORM.to_string())),
                }
                i += 1;
            }
            let Some(mirror) = mirror else {
                return Err(CliExit::Usage(FORM.to_string()));
            };
            let home = tebako_home()?;
            let fetcher = tebako_resolve::Fetcher::new();
            let opts = tebako_cli::registry_index::VerifyOptions {
                require_signed: require_signed || tebako_cli::install::require_signed(),
                state_path: state.map(std::path::PathBuf::from),
                record: !no_record,
                min_revision,
                local_registry: registry.map(str::to_string),
            };
            let (human, document) =
                tebako_cli::registry_index::verify(&home, &fetcher, mirror, &opts)
                    .map_err(CliExit::Error)?;
            print!("{}", if json { document } else { human });
            Ok(())
        }
        "resolve" => {
            const FORM: &str =
                "usage: tebako registry index resolve <mirror> --registry-ref <ref> \
[--out <path>] [--state <path>] [--require-signed] [--no-record] [--json]";
            let mut mirror: Option<&str> = None;
            let mut registry_ref: Option<&str> = None;
            let mut out: Option<&str> = None;
            let mut state: Option<&str> = None;
            let mut require_signed = false;
            let mut no_record = false;
            let mut json = false;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--json" => json = true,
                    "--require-signed" => require_signed = true,
                    "--no-record" => no_record = true,
                    "--registry-ref" => {
                        i += 1;
                        registry_ref = Some(
                            args.get(i)
                                .ok_or_else(|| CliExit::Usage(FORM.to_string()))?,
                        );
                    }
                    "--out" => {
                        i += 1;
                        out = Some(
                            args.get(i)
                                .ok_or_else(|| CliExit::Usage(FORM.to_string()))?,
                        );
                    }
                    "--state" => {
                        i += 1;
                        state = Some(
                            args.get(i)
                                .ok_or_else(|| CliExit::Usage(FORM.to_string()))?,
                        );
                    }
                    other if mirror.is_none() && !other.starts_with('-') => mirror = Some(other),
                    _ => return Err(CliExit::Usage(FORM.to_string())),
                }
                i += 1;
            }
            let (Some(mirror), Some(registry_ref)) = (mirror, registry_ref) else {
                return Err(CliExit::Usage(FORM.to_string()));
            };
            let home = tebako_home()?;
            let fetcher = tebako_resolve::Fetcher::new();
            let (human, document) = tebako_cli::registry_index::resolve_verb(
                &home,
                &fetcher,
                mirror,
                registry_ref,
                out.map(std::path::Path::new),
                require_signed || tebako_cli::install::require_signed(),
                state.map(std::path::PathBuf::from),
                !no_record,
            )
            .map_err(CliExit::Error)?;
            print!("{}", if json { document } else { human });
            Ok(())
        }
        other => Err(CliExit::Usage(format!(
            "unknown registry index verb '{other}' — usage: tebako registry index <build|verify|resolve> …"
        ))),
    }
}

/// `tebako setup` (spec 37 §6): seed the official registry entry — the
/// installer-facing, idempotent config write. Takes no arguments; the
/// seeded value is distribution content, never a resolution default.
fn run_setup(args: &[String]) -> Result<(), CliExit> {
    if !args.is_empty() {
        return Err(CliExit::Usage("usage: tebako setup".to_string()));
    }
    let (outcome, registry) = tebako_cli::install::seed_official_registry(&tebako_home()?)?;
    let count = registry.payloads.len();
    match outcome {
        tebako_shim::config::AddRegistryOutcome::Added => println!(
            "seeded the official registry {} ({count} payload(s))",
            tebako_cli::install::OFFICIAL_REGISTRY_REF
        ),
        tebako_shim::config::AddRegistryOutcome::AlreadyPresent => {
            println!("the official registry is already seeded ({count} payload(s))")
        }
        tebako_shim::config::AddRegistryOutcome::Updated => println!(
            "re-seeded the official registry {} ({count} payload(s))",
            tebako_cli::install::OFFICIAL_REGISTRY_REF
        ),
    }
    Ok(())
}

/// `tebako keys import <file>` — register a public key (armored or
/// binary export) into the trusted keyring (`~/.tebako/keyring/
/// trusted.pgp`), TOFU-deduplicated by fingerprint. This is the manual
/// path the trust-anchor key-retrieval refusal names (a key NOT on the
/// tamatebako root chain enters the trust store only by the operator's
/// hand, here).
fn run_keys(args: &[String]) -> Result<(), CliExit> {
    let Some(verb) = args.first() else {
        return Err(CliExit::Usage(
            "keys subcommand expected: import <file> | list | remove <fingerprint>".to_string(),
        ));
    };
    match verb.as_str() {
        "import" => {
            let [file] = &args[1..] else {
                return Err(CliExit::Usage(
                    "usage: tebako keys import <file>".to_string(),
                ));
            };
            let bytes = std::fs::read(file).map_err(|e| {
                CliExit::Error(TebakoError::new(format!("cannot read {file}: {e}"), 74))
            })?;
            let home = tebako_home()?;
            match tebako_signer::register_trusted(&home, &bytes) {
                Ok(tebako_signer::RegisterOutcome::Added(fingerprint)) => {
                    println!("registered {fingerprint} in the trusted keyring");
                }
                Ok(tebako_signer::RegisterOutcome::AlreadyTrusted(fingerprint)) => {
                    println!("{fingerprint} is already trusted");
                }
                Err(e) => {
                    return Err(CliExit::Error(TebakoError::new(
                        format!("cannot import {file}: {e}"),
                        72,
                    )));
                }
            }
            Ok(())
        }
        // tebako#617 (spec 09 §9): the key-store ergonomics — every trust
        // input in one report; removal across the pin store + keyring.
        "list" => {
            if args.len() != 1 {
                return Err(CliExit::Usage("usage: tebako keys list".to_string()));
            }
            let rows = tebako_cli::keys::list_keys(&tebako_home()?)?;
            for row in &rows {
                let mut line = format!("{}  ({})", row.fingerprint, row.sources.join(", "));
                if !row.registries.is_empty() {
                    line.push_str(&format!("  registries: {}", row.registries.join(", ")));
                }
                println!("{line}");
            }
            Ok(())
        }
        "remove" => {
            let [fingerprint] = &args[1..] else {
                return Err(CliExit::Usage(
                    "usage: tebako keys remove <fingerprint>".to_string(),
                ));
            };
            let removed = tebako_cli::keys::remove_key(&tebako_home()?, fingerprint)?;
            println!(
                "removed {removed} from the trust stores — artifacts signed by it now fail closed again"
            );
            Ok(())
        }
        other => Err(CliExit::Usage(format!(
            "unknown keys subcommand '{other}' (usage: tebako keys <import <file> | list | remove <fingerprint>>)"
        ))),
    }
}

/// `tebako trust <verb>` — the operator CA certificate store
/// (tebako#541): the boot merges a non-empty store into the runtime's
/// TLS trust input; these verbs are the store's write/read surface.
fn run_trust(args: &[String]) -> Result<(), CliExit> {
    let Some(verb) = args.first() else {
        return Err(CliExit::Usage(
            "trust subcommand expected: add <file.pem> | list | remove <name>".to_string(),
        ));
    };
    match verb.as_str() {
        "add" => {
            let [file] = &args[1..] else {
                return Err(CliExit::Usage("usage: tebako trust add <file.pem>".to_string()));
            };
            match tebako_cli::trust::add(&tebako_home()?, std::path::Path::new(file))? {
                tebako_cli::trust::TrustAddOutcome::Added(name) => println!(
                    "added {name} to the CA trust store — boots merge it into the runtime's TLS trust"
                ),
                tebako_cli::trust::TrustAddOutcome::AlreadyPresent(name) => {
                    println!("{name} is already in the CA trust store (identical content)")
                }
            }
            Ok(())
        }
        "list" => {
            if args.len() != 1 {
                return Err(CliExit::Usage("usage: tebako trust list".to_string()));
            }
            let home = tebako_home()?;
            let rows = tebako_cli::trust::list(&home)?;
            if rows.is_empty() {
                println!("no CA certificates in the trust store — tebako trust add <file.pem> adds one");
            } else {
                for row in &rows {
                    match row.certs {
                        Some(n) => println!(
                            "{}  ({} certificate(s), sha256 {}…)",
                            row.name,
                            n,
                            &row.sha256[..12]
                        ),
                        None => println!(
                            "{}  (CORRUPT — does not parse; remove it with `tebako trust remove {0}`)",
                            row.name
                        ),
                    }
                }
            }
            if tebako_cli::trust::signing_keys_present(&home) {
                println!("(signing keys are a separate store — see `tebako keys list`)");
            }
            Ok(())
        }
        "remove" => {
            let [name] = &args[1..] else {
                return Err(CliExit::Usage(
                    "usage: tebako trust remove <name>".to_string(),
                ));
            };
            let removed = tebako_cli::trust::remove(&tebako_home()?, name)?;
            println!("removed {removed} from the CA trust store");
            Ok(())
        }
        other => Err(CliExit::Usage(format!(
            "unknown trust subcommand '{other}' (usage: tebako trust <add <file.pem> | list | remove <name>>)"
        ))),
    }
}

fn run_list_registries(args: &[String]) -> Result<(), CliExit> {
    if !args.is_empty() {
        return Err(CliExit::Usage("usage: tebako list-registries".to_string()));
    }
    let registries = tebako_cli::install::list_registries(&tebako_home()?)?;
    if registries.is_empty() {
        println!("no registries registered — tebako add-registry <ref> registers one");
    } else {
        for row in &registries {
            let alias = row.alias.as_deref().unwrap_or("-");
            let mut flags = String::new();
            if row.default {
                flags.push_str(" [default]");
            }
            if row.require_signed {
                flags.push_str(" [require-signed]");
            }
            let freshness = match &row.freshness {
                tebako_shim::regcache::RegistryFreshness::Local => "local".to_string(),
                tebako_shim::regcache::RegistryFreshness::Fresh(age) => {
                    format!("cached {age}s ago")
                }
                tebako_shim::regcache::RegistryFreshness::Stale(age) => {
                    format!("stale ({age}s old — next dispatch refreshes)")
                }
                tebako_shim::regcache::RegistryFreshness::Missing => {
                    "not cached (fetched on demand)".to_string()
                }
                tebako_shim::regcache::RegistryFreshness::BadRef(e) => format!("invalid ref: {e}"),
            };
            println!("{}\t{}{}\t{}", alias, row.reference, flags, freshness);
        }
    }
    Ok(())
}

fn run_search(args: &[String]) -> Result<(), CliExit> {
    const USAGE_SEARCH: &str =
        "usage: tebako search <term>... [--registry <path-or-ref>]... [--json]";
    let mut terms: Vec<String> = Vec::new();
    let mut registries: Vec<String> = Vec::new();
    let mut json = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "--registry" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    return Err(CliExit::Usage(format!(
                        "--registry needs a path or registry reference ({USAGE_SEARCH})"
                    )));
                };
                registries.push(value.clone());
            }
            other if other.starts_with('-') => {
                return Err(CliExit::Usage(format!(
                    "unknown search option '{other}' ({USAGE_SEARCH})"
                )));
            }
            other => terms.push(other.to_string()),
        }
        i += 1;
    }
    if terms.is_empty() {
        return Err(CliExit::Usage(USAGE_SEARCH.to_string()));
    }
    let (out, code) = tebako_cli::search::run(&tebako_home()?, &terms, &registries, json)?;
    print!("{out}");
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

fn run_update_registries(args: &[String]) -> Result<(), CliExit> {
    if !args.is_empty() {
        return Err(CliExit::Usage(
            "usage: tebako update-registries".to_string(),
        ));
    }
    let outcome = tebako_cli::install::update_registries(&tebako_home()?)?;
    for r in &outcome.refreshed {
        println!("refreshed {r}");
    }
    for r in &outcome.local {
        println!("{r}: file:// registry — read directly at dispatch, nothing to cache");
    }
    for (r, e) in &outcome.failed {
        eprintln!("tebako: {r}: {e}");
    }
    if outcome.refreshed.is_empty() && outcome.local.is_empty() && outcome.failed.is_empty() {
        println!("no registries registered — tebako add-registry <ref> registers one");
    }
    if !outcome.failed.is_empty() {
        return Err(CliExit::Error(tebako_cli::error::TebakoError::new(
            format!(
                "{} registr{} failed to refresh",
                outcome.failed.len(),
                if outcome.failed.len() == 1 {
                    "y"
                } else {
                    "ies"
                }
            ),
            69,
        )));
    }
    Ok(())
}

fn run_install(args: &[String]) -> Result<(), CliExit> {
    let mut target: Option<&String> = None;
    let mut link_shims = false;
    let mut no_shims = false;
    let mut only_shims: Option<String> = None;
    let mut policy = tebako_shim::namespace::ConflictPolicy::Fail;
    let mut policy_set = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--shims" => link_shims = true,
            "--no-shims" => no_shims = true,
            "--only-shims" => {
                i += 1;
                match args.get(i) {
                    Some(v) => only_shims = Some(v.clone()),
                    None => {
                        return Err(CliExit::Usage(
                            "--only-shims expects a comma-separated command list".to_string(),
                        ))
                    }
                }
            }
            _ if arg.starts_with("--only-shims=") => {
                only_shims = Some(arg.trim_start_matches("--only-shims=").to_string())
            }
            "--keep" => {
                if policy_set {
                    return Err(CliExit::Usage(
                        "--keep, --replace, and --as are mutually exclusive".to_string(),
                    ));
                }
                policy = tebako_shim::namespace::ConflictPolicy::Keep;
                policy_set = true;
            }
            "--replace" => {
                if policy_set {
                    return Err(CliExit::Usage(
                        "--keep, --replace, and --as are mutually exclusive".to_string(),
                    ));
                }
                policy = tebako_shim::namespace::ConflictPolicy::Replace;
                policy_set = true;
            }
            "--as" => {
                i += 1;
                let Some(name) = args.get(i) else {
                    return Err(CliExit::Usage("--as expects a shim name".to_string()));
                };
                if policy_set {
                    return Err(CliExit::Usage(
                        "--keep, --replace, and --as are mutually exclusive".to_string(),
                    ));
                }
                policy = tebako_shim::namespace::ConflictPolicy::As(name.clone());
                policy_set = true;
            }
            _ if arg.starts_with("--as=") => {
                if policy_set {
                    return Err(CliExit::Usage(
                        "--keep, --replace, and --as are mutually exclusive".to_string(),
                    ));
                }
                policy = tebako_shim::namespace::ConflictPolicy::As(
                    arg.trim_start_matches("--as=").to_string(),
                );
                policy_set = true;
            }
            _ if target.is_none() => target = Some(&args[i]),
            _ => {
                return Err(CliExit::Usage(
                    "usage: tebako install <ref | [alias/]name[@version] | ./package> [--shims] [--no-shims] [--only-shims a,b,...] [--keep|--replace|--as <name>]"
                        .to_string(),
                ))
            }
        }
        i += 1;
    }
    let Some(target) = target else {
        return Err(CliExit::Usage(
            "usage: tebako install <ref | [alias/]name[@version] | ./package | engine[:command]> [--shims] [--no-shims] [--only-shims a,b,...]"
                .to_string(),
        ));
    };
    // tebako#1004 §2: the PATH-claim selection for registry installs.
    // --shims stays the local-install opt-in; mixing the axes is a usage
    // error, never a guess.
    let selection = match (no_shims, &only_shims) {
        (true, Some(_)) => {
            return Err(CliExit::Usage(
                "--no-shims and --only-shims name opposite selections — pick one".to_string(),
            ))
        }
        (true, None) => tebako_cli::install::ShimSelection::Nothing,
        (false, Some(list)) => {
            let mut names = std::collections::BTreeSet::new();
            for name in list.split(',') {
                let name = name.trim();
                if name.is_empty() {
                    return Err(CliExit::Usage(
                        "--only-shims carries an empty name — comma-separate command names"
                            .to_string(),
                    ));
                }
                tebako_shim::manifest::check_path_component("command name", name)
                    .map_err(|e| CliExit::Usage(format!("--only-shims: {}", e.message)))?;
                names.insert(name.to_string());
            }
            tebako_cli::install::ShimSelection::Only(names)
        }
        (false, None) => tebako_cli::install::ShimSelection::Declared,
    };
    // A local pressed package (fat or lean): slot-wise install from its
    // own bytes — never a registry flow. Shims link only
    // via the explicit --shims.
    let path = std::path::Path::new(target);
    if path.is_file() && tebako_cli::install::is_tpkg_package(path) {
        if only_shims.is_some() {
            return Err(CliExit::Usage(
                "--only-shims applies to registry installs — a local package claims nothing unless --shims"
                    .to_string(),
            ));
        }
        let outcome = tebako_cli::install::install_local_with_policy(
            &tebako_home()?,
            path,
            link_shims,
            None,
            &policy,
        )?;
        for note in &outcome.notes {
            eprintln!("tebako: note: {note}");
        }
        for slice in &outcome.installed {
            match slice.status {
                tebako_resolve::InstallStatus::Hit => {
                    println!(
                        "{} {} already present ({})",
                        slice.name,
                        slice.version,
                        slice.path.display()
                    )
                }
                tebako_resolve::InstallStatus::Installed => println!(
                    "installed {} {} -> {}",
                    slice.name,
                    slice.version,
                    slice.path.display()
                ),
            }
        }
        for shim in &outcome.shims {
            println!("  shim {}", shim.display());
        }
        return Ok(());
    }
    if link_shims {
        return Err(CliExit::Usage(
            "--shims only applies to a local package install (registry installs claim the declared set by default — narrow with --only-shims or --no-shims)"
                .to_string(),
        ));
    }
    let outcome = tebako_cli::install::install_selected_with_policy(
        &tebako_home()?,
        target,
        None,
        None,
        &selection,
        &policy,
    )?;
    for note in &outcome.notes {
        eprintln!("tebako: note: {note}");
    }
    match outcome.status {
        tebako_resolve::InstallStatus::Hit => println!(
            "{} {} is already installed ({})",
            outcome.name,
            outcome.version,
            outcome.path.display()
        ),
        tebako_resolve::InstallStatus::Installed => println!(
            "installed {} {} -> {}",
            outcome.name,
            outcome.version,
            outcome.path.display()
        ),
    }
    if let Some(signer) = &outcome.signer {
        println!("  signature verified (signer {signer})");
    }
    for shim in &outcome.shims {
        println!("  shim {}", shim.display());
    }
    Ok(())
}

fn confirm_destructive(what: &str, yes: bool, next_command: &str) -> Result<(), CliExit> {
    if yes {
        return Ok(());
    }
    let stdin = std::io::stdin();
    let interactive = stdin.is_terminal();
    if interactive {
        eprint!("{what} — proceed? [y/N] ");
    }
    let mut answer = String::new();
    let read = stdin.read_line(&mut answer).map_err(|e| {
        CliExit::Error(TebakoError::new(
            format!("cannot read the uninstall confirmation: {e} — nothing was removed"),
            74,
        ))
    })?;
    // A scripted caller (`< /dev/null`, no stdin) keeps the historical
    // non-interactive uninstall behaviour: an EOF is not a refusal. An
    // explicit piped answer still decides ("n" cancels, "y" proceeds).
    if read == 0 && !interactive {
        return Ok(());
    }
    if matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        return Ok(());
    }
    Err(CliExit::Error(TebakoError::new(
        format!(
            "uninstall cancelled — nothing was removed\n  confirm with y/yes at the prompt, or pass --yes\n  next: {next_command}"
        ),
        64,
    )))
}

fn run_uninstall(args: &[String]) -> Result<(), CliExit> {
    let mut name: Option<&str> = None;
    let mut all = false;
    let mut yes = false;
    let mut keep_cache = false;
    for arg in args {
        match arg.as_str() {
            "--all" => all = true,
            "--yes" | "-y" => yes = true,
            "--keep-cache" => keep_cache = true,
            other if other.starts_with('-') => {
                return Err(CliExit::Usage(format!(
                    "unknown uninstall option '{other}' (usage: tebako uninstall <name> [--yes] [--keep-cache] | tebako uninstall --all [--yes] [--keep-cache])"
                )))
            }
            other => {
                if name.replace(other).is_some() {
                    return Err(CliExit::Usage(
                        "usage: tebako uninstall <name> [--yes] [--keep-cache] | tebako uninstall --all [--yes] [--keep-cache]".to_string(),
                    ));
                }
            }
        }
    }
    if all {
        if name.is_some() {
            return Err(CliExit::Usage(
                "tebako uninstall --all takes no payload name".to_string(),
            ));
        }
        let hint = if keep_cache {
            "tebako uninstall --all --yes --keep-cache"
        } else {
            "tebako uninstall --all --yes"
        };
        let home = tebako_home()?;
        confirm_destructive(
            &format!(
                "This removes the tebako store entries under {}{}",
                home.display(),
                if keep_cache {
                    " (keeping payloads/ and runtimes/)"
                } else {
                    ""
                }
            ),
            yes,
            hint,
        )?;
        let outcome = tebako_cli::install::uninstall_all(&home, keep_cache)?;
        for path in &outcome.removed {
            println!("removed {}", path.display());
        }
        for path in &outcome.kept {
            println!("kept {}", path.display());
        }
        // The managed shell hooks are ours too: strip the init-shell block
        // (all four shells) and the PATH-only shim block (bash/zsh/fish/csh)
        // from their startup files, best-effort with a loud warning.
        let env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
        if let Ok(user_home) = tebako_cli::shell_init::user_home(&env) {
            for shell in [
                tebako_cli::shell_init::InitShell::Bash,
                tebako_cli::shell_init::InitShell::Zsh,
                tebako_cli::shell_init::InitShell::Fish,
                tebako_cli::shell_init::InitShell::Powershell,
            ] {
                let file = tebako_cli::shell_init::startup_file(shell, &user_home);
                match tebako_cli::shell_init::uninstall(&file) {
                    Ok(tebako_shim::shell::Change::Removed) => {
                        println!("removed shell hook from {}", file.display());
                    }
                    Ok(_) => {}
                    Err(e) => eprintln!(
                        "tebako: warning: could not remove the shell hook from {}: {}",
                        file.display(),
                        e.message
                    ),
                }
            }
            for shell in [
                tebako_shim::shell::Shell::Bash,
                tebako_shim::shell::Shell::Zsh,
                tebako_shim::shell::Shell::Fish,
                tebako_shim::shell::Shell::Csh,
            ] {
                let file = tebako_shim::shell::startup_file(shell, &user_home);
                match tebako_shim::shell::uninstall(&file) {
                    Ok(tebako_shim::shell::Change::Removed) => {
                        println!("removed shim PATH block from {}", file.display());
                    }
                    Ok(_) => {}
                    Err(e) => eprintln!(
                        "tebako: warning: could not remove the shim PATH block from {}: {}",
                        file.display(),
                        e.message
                    ),
                }
            }
        }
        println!(
            "tebako uninstall --all: {} removed, {} kept",
            outcome.removed.len(),
            outcome.kept.len()
        );
        return Ok(());
    }
    let Some(name) = name else {
        return Err(CliExit::Usage(
            "usage: tebako uninstall <name> [--yes] [--keep-cache] | tebako uninstall --all [--yes] [--keep-cache]".to_string(),
        ));
    };
    let home = tebako_home()?;
    let hint = if keep_cache {
        format!("tebako uninstall {name} --yes --keep-cache")
    } else {
        format!("tebako uninstall {name} --yes")
    };
    confirm_destructive(&format!("Remove {name} from the tebako store?"), yes, &hint)?;
    let outcome = tebako_cli::install::uninstall_with(&home, name, keep_cache)?;
    match &outcome.runtime_own {
        Some(engine) => println!(
            "removed {} (the runtime-own claim on the {} engine)",
            outcome.name, engine
        ),
        None => println!("removed {} ({})", outcome.name, outcome.versions.join(", ")),
    }
    for shim in &outcome.shims_removed {
        println!("  unlinked {}", shim.display());
    }
    if outcome.kept_cache {
        println!(
            "  kept cached payload {}",
            home.join("payloads").join(&outcome.name).display()
        );
    }
    Ok(())
}

fn run_completions(args: &[String]) -> Result<(), CliExit> {
    let [shell] = args else {
        return Err(CliExit::Usage(
            "usage: tebako completions <bash|zsh|fish|powershell>".to_string(),
        ));
    };
    let script = tebako_cli::completions::generate(shell)?;
    print!("{script}");
    Ok(())
}

fn run_init_shell(args: &[String]) -> Result<(), CliExit> {
    use tebako_cli::shell_init::{self, InitShell};
    use tebako_shim::shell::Position;
    let mut shell: Option<String> = None;
    let mut position = Position::Prepend;
    let mut print = false;
    let mut uninstall = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) => (f, Some(v.to_string())),
            None => (arg, None),
        };
        match flag {
            "--shell" => {
                shell = match inline {
                    Some(v) => Some(v),
                    None => {
                        i += 1;
                        Some(args.get(i).cloned().ok_or_else(|| {
                            CliExit::Usage(
                                "usage: tebako init-shell [--shell <sh>] [--position prepend|append] [--print] [--uninstall]"
                                    .to_string(),
                            )
                        })?)
                    }
                };
            }
            "--position" => {
                let value = match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        args.get(i).cloned().ok_or_else(|| {
                            CliExit::Usage(
                                "usage: tebako init-shell [--shell <sh>] [--position prepend|append] [--print] [--uninstall]"
                                    .to_string(),
                            )
                        })?
                    }
                };
                position = Position::parse(&value).map_err(|e| {
                    CliExit::Error(TebakoError::new(e.message, i32::from(e.code)))
                })?;
            }
            "--print" => print = true,
            "--uninstall" => uninstall = true,
            other => {
                return Err(CliExit::Usage(format!(
                    "unknown init-shell option '{other}' (usage: tebako init-shell [--shell <sh>] [--position prepend|append] [--print] [--uninstall])"
                )))
            }
        }
        i += 1;
    }
    let sh = match shell.as_deref() {
        Some(name) => InitShell::parse(name)?,
        None => {
            let env_shell = std::env::var("SHELL").ok();
            InitShell::detect(env_shell.as_deref())?
        }
    };
    if print {
        println!("{}", shell_init::hook_line(sh, position));
        return Ok(());
    }
    let env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
    let user_home = shell_init::user_home(&env)?;
    let file = shell_init::startup_file(sh, &user_home);
    if uninstall {
        match shell_init::uninstall(&file)? {
            tebako_shim::shell::Change::Removed => {
                println!("removed the tebako shell hook from {}", file.display());
            }
            tebako_shim::shell::Change::NotPresent => {
                println!("no tebako shell hook in {} — nothing to do", file.display());
            }
            _ => {}
        }
    } else {
        match shell_init::install(sh, &file, position)? {
            tebako_shim::shell::Change::Installed => println!(
                "installed the tebako shell hook in {} ({})\n  restart the shell, or re-source the file",
                file.display(),
                sh.name()
            ),
            tebako_shim::shell::Change::AlreadyPresent => println!(
                "the tebako shell hook is already present in {} — nothing to do",
                file.display()
            ),
            _ => {}
        }
    }
    Ok(())
}

fn run_which(args: &[String]) -> Result<(), CliExit> {
    let mut command: Option<&str> = None;
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            other if other.starts_with('-') => {
                return Err(CliExit::Usage(format!(
                    "unknown which option '{other}' (usage: tebako which <command> [--json])"
                )))
            }
            other => {
                if command.replace(other).is_some() {
                    return Err(CliExit::Usage(
                        "usage: tebako which <command> [--json]".to_string(),
                    ));
                }
            }
        }
    }
    let Some(command) = command else {
        return Err(CliExit::Usage(
            "usage: tebako which <command> [--json]".to_string(),
        ));
    };
    let home = tebako_home()?;
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
    let out = tebako_cli::which::explain(&home, &cwd, &env, command, json)?;
    print!("{out}");
    Ok(())
}

fn run_self_update(args: &[String]) -> Result<(), CliExit> {
    const USAGE: &str = "usage: tebako self-update [--version <v>] [--from <file:///dir|https://...>] [--prefix <dir>]\n       tebako self-update [--package <path>] --channel <path|file://|https://> [--check] [--rollback] [--json]";
    const USAGE_PACKAGE: &str = "usage: tebako self-update [--package <path>] --channel <path|file:///dir|https://...> [--check] [--rollback] [--json]";
    let mut version: Option<String> = None;
    let mut from: Option<String> = None;
    let mut prefix: Option<PathBuf> = None;
    let mut package: Option<PathBuf> = None;
    let mut channel: Option<String> = None;
    let mut check = false;
    let mut rollback = false;
    let mut json = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) => (f, Some(v.to_string())),
            None => (arg, None),
        };
        let value = |i: &mut usize| -> Result<String, CliExit> {
            if let Some(v) = inline.clone() {
                return Ok(v);
            }
            *i += 1;
            args.get(*i)
                .cloned()
                .ok_or_else(|| CliExit::Usage(USAGE.to_string()))
        };
        match flag {
            "--version" => version = Some(value(&mut i)?),
            "--from" => from = Some(value(&mut i)?),
            "--prefix" => prefix = Some(PathBuf::from(value(&mut i)?)),
            "--package" => package = Some(PathBuf::from(value(&mut i)?)),
            "--channel" => channel = Some(value(&mut i)?),
            "--check" => check = true,
            "--rollback" => rollback = true,
            "--json" => json = true,
            other => {
                return Err(CliExit::Usage(format!(
                    "unknown self-update option '{other}'\n{USAGE}"
                )))
            }
        }
        i += 1;
    }
    let home = tebako_home()?;
    let env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
    // The desktop lane targets a pressed package: --package, else
    // TEBAKO_PACKAGE_PATH (spec 17 §2.4). The tool-set lane owns
    // --version/--from/--prefix; the two never mix.
    let tools_lane_flags = version.is_some() || from.is_some() || prefix.is_some();
    let env_package = env
        .get("TEBAKO_PACKAGE_PATH")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let desktop_lane = package.is_some()
        || channel.is_some()
        || rollback
        || (env_package.is_some() && !tools_lane_flags);
    if desktop_lane && tools_lane_flags {
        return Err(CliExit::Usage(format!(
            "--package/--channel/--check/--rollback (desktop package lane) and --version/--from/--prefix (tool-set lane) never combine\n{USAGE}"
        )));
    }
    if desktop_lane {
        let package = match package.or(env_package) {
            Some(p) => p,
            None => {
                return Err(CliExit::Usage(format!(
                    "self-update: --package <path> is required (TEBAKO_PACKAGE_PATH is not set and no --package was given)\n{USAGE_PACKAGE}"
                )))
            }
        };
        if check && rollback {
            return Err(CliExit::Usage(format!(
                "--check reports an available update and --rollback restores the previous package — they never combine\n{USAGE_PACKAGE}"
            )));
        }
        if rollback {
            if channel.is_some() {
                return Err(CliExit::Usage(format!(
                    "--rollback restores the saved previous package and reads no channel\n{USAGE_PACKAGE}"
                )));
            }
            let outcome = tebako_cli::desktop_update::rollback_package(&home, &package)?;
            if json {
                use tebako_json::Value;
                let doc = Value::Object(vec![
                    (
                        "self_update_schema".to_string(),
                        Value::Number("1".to_string()),
                    ),
                    ("action".to_string(), Value::String("rollback".to_string())),
                    (
                        "package".to_string(),
                        Value::String(outcome.package.display().to_string()),
                    ),
                    ("name".to_string(), Value::String(outcome.name.clone())),
                    (
                        "version".to_string(),
                        Value::String(outcome.version.clone()),
                    ),
                    (
                        "restored_from".to_string(),
                        Value::String(outcome.restored_from.display().to_string()),
                    ),
                    ("sha256".to_string(), Value::String(outcome.sha256.clone())),
                    ("updated".to_string(), Value::Bool(false)),
                ]);
                let mut text = tebako_json::to_string(&doc);
                text.push('\n');
                print!("{text}");
            } else {
                println!(
                    "rolled back {} to {} {} (restored from {})",
                    outcome.package.display(),
                    outcome.name,
                    outcome.version,
                    outcome.restored_from.display()
                );
            }
            return Ok(());
        }
        let channel = match channel {
            Some(c) => c,
            None => {
                return Err(CliExit::Usage(format!(
                    "self-update: --channel <path|file://|https://> is required to check or update the package {}\n{USAGE_PACKAGE}",
                    package.display()
                )))
            }
        };
        let outcome = tebako_cli::desktop_update::update_package(
            &tebako_cli::desktop_update::PackageUpdateOptions {
                home: &home,
                package: &package,
                channel: &channel,
                check,
                env: &env,
            },
        )?;
        if json {
            use tebako_json::Value;
            let fields = vec![
                (
                    "self_update_schema".to_string(),
                    Value::Number("1".to_string()),
                ),
                (
                    "action".to_string(),
                    Value::String(if check { "check" } else { "update" }.to_string()),
                ),
                (
                    "package".to_string(),
                    Value::String(outcome.package.display().to_string()),
                ),
                ("name".to_string(), Value::String(outcome.payload.clone())),
                (
                    "platform".to_string(),
                    Value::String(outcome.platform.clone()),
                ),
                (
                    "installed".to_string(),
                    Value::String(outcome.installed.clone()),
                ),
                (
                    "available".to_string(),
                    outcome
                        .available
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                ),
                ("updated".to_string(), Value::Bool(outcome.updated)),
                (
                    "via".to_string(),
                    outcome
                        .via
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                ),
                (
                    "transferred_bytes".to_string(),
                    Value::Number(outcome.transferred_bytes.to_string()),
                ),
                (
                    "full_size".to_string(),
                    Value::Number(outcome.full_size.to_string()),
                ),
                (
                    "previous".to_string(),
                    outcome
                        .previous
                        .as_ref()
                        .map(|p| Value::String(p.display().to_string()))
                        .unwrap_or(Value::Null),
                ),
                (
                    "signer".to_string(),
                    outcome
                        .signer
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                ),
                (
                    "channel".to_string(),
                    Value::String(outcome.channel.clone()),
                ),
                (
                    "note".to_string(),
                    outcome
                        .note
                        .clone()
                        .map(Value::String)
                        .unwrap_or(Value::Null),
                ),
            ];
            let doc = Value::Object(fields);
            let mut text = tebako_json::to_string(&doc);
            text.push('\n');
            print!("{text}");
        } else {
            println!(
                "{}",
                outcome
                    .note
                    .clone()
                    .unwrap_or_else(|| format!("{} {}", outcome.payload, outcome.installed))
            );
            if let Some(prev) = &outcome.previous {
                println!("  previous package kept at {}", prev.display());
            }
            if outcome.updated || outcome.available.is_some() {
                println!(
                    "  signature: {}",
                    outcome
                        .signer
                        .as_deref()
                        .map(|s| format!("verified (signer {s})"))
                        .unwrap_or_else(|| "unsigned (accepted with a warning)".to_string())
                );
            }
            if outcome.updated {
                println!(
                    "  transferred {} of {} bytes; rollback: tebako self-update --package {} --rollback",
                    outcome.transferred_bytes,
                    outcome.full_size,
                    outcome.package.display()
                );
            }
        }
        return Ok(());
    }
    if rollback || check {
        return Err(CliExit::Usage(format!(
            "--check/--rollback address a pressed package (--package or TEBAKO_PACKAGE_PATH)\n{USAGE}"
        )));
    }
    let opts = tebako_cli::self_update::UpdateOptions {
        home: &home,
        version: version.as_deref(),
        from: from.as_deref(),
        prefix: prefix.as_deref(),
        env: &env,
    };
    let outcome = tebako_cli::self_update::self_update(&opts)?;
    if json {
        use tebako_json::Value;
        let doc = Value::Object(vec![
            (
                "self_update_schema".to_string(),
                Value::Number("1".to_string()),
            ),
            ("action".to_string(), Value::String("tools".to_string())),
            (
                "version".to_string(),
                Value::String(outcome.version.clone()),
            ),
            (
                "prefix".to_string(),
                Value::String(outcome.prefix.display().to_string()),
            ),
            ("source".to_string(), Value::String(outcome.source.clone())),
            (
                "signer".to_string(),
                outcome
                    .signer
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            ),
            (
                "tools".to_string(),
                Value::Array(
                    outcome
                        .tools
                        .iter()
                        .map(|p| Value::String(p.display().to_string()))
                        .collect(),
                ),
            ),
        ]);
        let mut text = tebako_json::to_string(&doc);
        text.push('\n');
        print!("{text}");
        return Ok(());
    }
    println!(
        "updated the tebako tool set to {} in {} (source: {})",
        outcome.version,
        outcome.prefix.display(),
        outcome.source
    );
    println!(
        "  signature: {}",
        outcome
            .signer
            .as_deref()
            .map(|s| format!("verified (signer {s})"))
            .unwrap_or_else(|| "unsigned (accepted with a warning)".to_string())
    );
    for path in &outcome.tools {
        println!("  installed {}", path.display());
    }
    Ok(())
}

/// `tebako channel build <out-dir>` (spec 16 §9): the publisher side of
/// the desktop update channel — copy each package asset, sidecar and
/// sign it, build and sign a delta between consecutive releases, then
/// write, sidecar and sign `channel.yaml`.
fn run_channel(args: &[String]) -> Result<(), CliExit> {
    const USAGE: &str = "usage: tebako channel build <out-dir> --platform <triplet> --package <file>... [--key <keyid>|--key-file <path>] [--pqc-key <keyid>|--pqc-key-file <path>] [--expires <rfc3339>] [--min-version <v>] [--require-signed] [--json]";
    let Some(sub) = args.first().map(|a| a.as_str()) else {
        return Err(CliExit::Usage(USAGE.to_string()));
    };
    if sub != "build" {
        return Err(CliExit::Usage(format!(
            "unknown channel subcommand '{sub}'\n{USAGE}"
        )));
    }
    let mut out_dir: Option<PathBuf> = None;
    let mut platform: Option<String> = None;
    let mut packages: Vec<PathBuf> = Vec::new();
    let mut keys = tebako_cli::compliance::SigningKeys::default();
    let mut expires: Option<String> = None;
    let mut min_version: Option<String> = None;
    let mut require_signed = false;
    let mut json = false;
    let mut i = 1;
    while i < args.len() {
        let arg = args[i].as_str();
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) => (f, Some(v.to_string())),
            None => (arg, None),
        };
        let value = |i: &mut usize| -> Result<String, CliExit> {
            if let Some(v) = inline.clone() {
                return Ok(v);
            }
            *i += 1;
            args.get(*i)
                .cloned()
                .ok_or_else(|| CliExit::Usage(format!("{flag} needs a value\n{USAGE}")))
        };
        match flag {
            "--platform" => platform = Some(value(&mut i)?),
            "--package" => packages.push(PathBuf::from(value(&mut i)?)),
            "--key" => keys.keyid = Some(value(&mut i)?),
            "--key-file" => keys.key_file = Some(PathBuf::from(value(&mut i)?)),
            "--pqc-key" => keys.pqc_keyid = Some(value(&mut i)?),
            "--pqc-key-file" => keys.pqc_key_file = Some(PathBuf::from(value(&mut i)?)),
            "--expires" => expires = Some(value(&mut i)?),
            "--min-version" => min_version = Some(value(&mut i)?),
            "--require-signed" => require_signed = true,
            "--json" => json = true,
            other if other.starts_with('-') => {
                return Err(CliExit::Usage(format!(
                    "unknown channel build option '{other}'\n{USAGE}"
                )))
            }
            other => {
                if out_dir.is_some() {
                    return Err(CliExit::Usage(USAGE.to_string()));
                }
                out_dir = Some(PathBuf::from(other));
            }
        }
        i += 1;
    }
    let (Some(out_dir), Some(platform)) = (out_dir, platform) else {
        return Err(CliExit::Usage(USAGE.to_string()));
    };
    if packages.is_empty() {
        return Err(CliExit::Usage(USAGE.to_string()));
    }
    let home = tebako_home()?;
    let outcome = tebako_cli::desktop_update::build_channel(
        &home,
        &tebako_cli::desktop_update::ChannelBuildRequest {
            out_dir: &out_dir,
            platform: &platform,
            packages: &packages,
            keys: &keys,
            expires_at: expires.as_deref(),
            min_version: min_version.as_deref(),
            require_signed,
        },
    )?;
    if json {
        use tebako_json::Value;
        let doc = Value::Object(vec![
            (
                "channel_build_schema".to_string(),
                Value::Number("1".to_string()),
            ),
            (
                "channel".to_string(),
                Value::String(outcome.channel.display().to_string()),
            ),
            (
                "sha256".to_string(),
                Value::String(outcome.channel_sha256.clone()),
            ),
            (
                "payload".to_string(),
                Value::String(outcome.payload.clone()),
            ),
            (
                "platform".to_string(),
                Value::String(outcome.platform.clone()),
            ),
            (
                "releases".to_string(),
                Value::Array(
                    outcome
                        .releases
                        .iter()
                        .map(|(version, asset)| {
                            Value::Object(vec![
                                ("version".to_string(), Value::String(version.clone())),
                                ("asset".to_string(), Value::String(asset.clone())),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "deltas".to_string(),
                Value::Array(
                    outcome
                        .deltas
                        .iter()
                        .map(|(from, to, asset)| {
                            Value::Object(vec![
                                ("from".to_string(), Value::String(from.clone())),
                                ("to".to_string(), Value::String(to.clone())),
                                ("asset".to_string(), Value::String(asset.clone())),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("keyid".to_string(), Value::String(outcome.keyid.clone())),
            (
                "pqc_keyid".to_string(),
                outcome
                    .pqc_keyid
                    .clone()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            ),
        ]);
        let mut text = tebako_json::to_string(&doc);
        text.push('\n');
        print!("{text}");
        return Ok(());
    }
    println!(
        "built the {} channel for {} ({}) at {}",
        outcome.payload,
        outcome.platform,
        outcome.channel_sha256,
        outcome.channel.display()
    );
    for (version, asset) in &outcome.releases {
        println!("  release {version}: {asset} (+ .sha256, .asc, .pqc.asc)");
    }
    for (from, to, asset) in &outcome.deltas {
        println!("  delta {from} -> {to}: {asset} (+ .sha256, .asc, .pqc.asc)");
    }
    println!(
        "  signed by {} (pqc arm: {})",
        outcome.keyid,
        outcome
            .pqc_keyid
            .as_deref()
            .unwrap_or("none — not a dual-mode key")
    );
    Ok(())
}

/// `tebako bundle` (spec 16 §6): the offline application bundle — the
/// payload closure + its runtime closure + registry caches + the
/// platform's CLI tool set, staged from the builder's own TEBAKO_HOME
/// (its registry registrations and runtime preferences seed the bundle's
/// config; `--config` layers the org overlay) into `<out>/{bin,home}` +
/// BUNDLE.yaml, optionally packed (`--archive tar.gz`). `--also`
/// (repeatable) stages an extension slice beside the target and pins it
/// on the target's `defaults:` entry (spec 07 §4's map form).
fn run_bundle(args: &[String]) -> Result<(), CliExit> {
    match args.first().map(|a| a.as_str()) {
        Some("exec") => return run_hooks(Some(tebako_cli::hooks::HookManager::Bundle), &args[1..]),
        Some("verify") => return run_bundle_verify(&args[1..]),
        Some("install") => return run_bundle_install(&args[1..]),
        Some("diff") => return run_bundle_diff(&args[1..]),
        Some("upgrade") => return run_bundle_upgrade(&args[1..]),
        Some("delta") => return run_bundle_delta(&args[1..]),
        Some("rollback") => return run_bundle_rollback(&args[1..]),
        Some("medium") => return run_bundle_medium(&args[1..]),
        Some("attest") => {
            return tebako_cli::completion::run_attest(&args[1..]).map_err(CliExit::Error)
        }
        _ => {}
    }
    // `tebako bundle create <...>` is the explicit spelling of the create
    // verb (spec 48 §1); the bare `tebako bundle <...>` form stays.
    let args = match args.first().map(|a| a.as_str()) {
        Some("create") => &args[1..],
        _ => args,
    };
    const USAGE_BUNDLE: &str = "usage: tebako bundle create <name[@version]> --output <dir> [--also <name[@version]>]... [--config <org.yaml>] [--profile <profile.yaml>] [--evidence <dir>] [--archive tar.gz]\n       tebako bundle verify <dir-or-archive.tar.gz> | install <dir-or-archive.tar.gz> [--prefix <dir>] [--home <dir>] [--shim-bin <path>] | diff <old> <new> [--json] | delta <old> <new> --output <dir|archive> [--key <keyid> | --key-file <path>] [--pqc-key <keyid> | --pqc-key-file <path>] [--json] | medium <artifact>... --output <dir|archive> (--expires <rfc3339> | --max-age <days>) [--revision <n>] [--key <keyid> | --key-file <path>] [--pqc-key <keyid> | --pqc-key-file <path>] [--json] | upgrade <installed> <delta|bundle> | rollback <installed> [--json] | attest <dir-or-archive.tar.gz> --checklist <file.yaml> [--out <dir>] | exec <payload> [...]  (ruby delegation hook, spec 16 §3.9)";
    let mut target: Option<String> = None;
    let mut output: Option<String> = None;
    let mut overlay: Option<String> = None;
    let mut profile: Option<String> = None;
    let mut evidence: Option<String> = None;
    let mut also: Vec<String> = Vec::new();
    let mut archive: Option<tebako_cli::bundle::ArchiveFormat> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--output" | "-o" | "--config" | "--profile" | "--evidence" | "--archive"
            | "--also" => {
                let flag = args[i].as_str();
                i += 1;
                let Some(value) = args.get(i) else {
                    return Err(CliExit::Usage(USAGE_BUNDLE.to_string()));
                };
                match flag {
                    "--config" => overlay = Some(value.clone()),
                    "--profile" => profile = Some(value.clone()),
                    "--evidence" => evidence = Some(value.clone()),
                    "--also" => also.push(value.clone()),
                    "--archive" => {
                        archive = Some(
                            tebako_cli::bundle::ArchiveFormat::parse(value)
                                .map_err(CliExit::Error)?,
                        );
                    }
                    _ => output = Some(value.clone()),
                }
            }
            other if target.is_none() && !other.starts_with('-') => {
                target = Some(other.to_string());
            }
            _ => return Err(CliExit::Usage(USAGE_BUNDLE.to_string())),
        }
        i += 1;
    }
    let (Some(target), Some(output)) = (target, output) else {
        return Err(CliExit::Usage(USAGE_BUNDLE.to_string()));
    };
    // The tool set ships beside the running exe (a full CLI installation
    // is the bundle's source — bundle refuses a partial set by name).
    let exe = std::env::current_exe().map_err(|e| {
        CliExit::Error(TebakoError::new(
            format!("cannot locate the tebako exe: {e}"),
            65,
        ))
    })?;
    let tools_dir = exe
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
    let outcome = tebako_cli::bundle::bundle(&tebako_cli::bundle::BundleRequest {
        builder_home: &tebako_home()?,
        tools_dir: &tools_dir,
        target: &target,
        also: &also,
        output: std::path::Path::new(&output),
        overlay: overlay.as_deref().map(std::path::Path::new),
        profile: profile.as_deref().map(std::path::Path::new),
        evidence: evidence.as_deref().map(std::path::Path::new),
        archive,
        env: &env,
    })?;
    println!(
        "bundled {} {} -> {}",
        outcome.payload.0,
        outcome.payload.1,
        outcome.dir.display()
    );
    for (name, version) in &outcome.slices {
        println!("  slice {name} {version}");
    }
    for (engine, lang, tebako) in &outcome.runtimes {
        println!("  runtime {engine} {lang} (tebako {tebako})");
    }
    for command in &outcome.commands {
        println!("  command {command}");
    }
    if let Some((id, sha256)) = &outcome.profile {
        println!("  profile {id} (sha256 {sha256})");
    }
    if let Some(archive) = &outcome.archive {
        println!("  archive {}", archive.display());
    }
    Ok(())
}

/// `tebako delta create|apply|verify` (spec 55 §3–§4) — the signed,
/// content-addressed image delta: a re-press of a changed tree shares most
/// chunks with the previous image, and an update transfers only the chunks
/// the new artifact has and the old one lacks.
fn run_delta(args: &[String]) -> Result<(), CliExit> {
    const USAGE_DELTA: &str = "usage: tebako delta create <old-artifact> <new-artifact> --output <dir> [--key <keyid> | --key-file <path>] [--pqc-key <keyid> | --pqc-key-file <path>] [--json]\n       tebako delta apply <old-artifact> <delta-dir> --output <new-artifact> [--json]\n       tebako delta verify <delta-dir> [--json]";
    let Some(verb) = args.first().map(|a| a.as_str()) else {
        return Err(CliExit::Usage(USAGE_DELTA.to_string()));
    };
    let rest = &args[1..];
    let mut positionals: Vec<String> = Vec::new();
    let mut output: Option<PathBuf> = None;
    let mut keys = tebako_cli::compliance::SigningKeys::default();
    let mut json = false;
    let mut i = 0;
    let value = |i: &mut usize, flag: &str| -> Result<String, CliExit> {
        rest.get(*i + 1)
            .cloned()
            .ok_or_else(|| CliExit::Usage(format!("{flag} needs a value\n{USAGE_DELTA}")))
    };
    while i < rest.len() {
        match rest[i].as_str() {
            "--output" => {
                output = Some(PathBuf::from(value(&mut i, "--output")?));
                i += 2;
            }
            "--key" => {
                keys.keyid = Some(value(&mut i, "--key")?);
                i += 2;
            }
            "--key-file" => {
                keys.key_file = Some(PathBuf::from(value(&mut i, "--key-file")?));
                i += 2;
            }
            "--pqc-key" => {
                keys.pqc_keyid = Some(value(&mut i, "--pqc-key")?);
                i += 2;
            }
            "--pqc-key-file" => {
                keys.pqc_key_file = Some(PathBuf::from(value(&mut i, "--pqc-key-file")?));
                i += 2;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            other if other.starts_with('-') => return Err(CliExit::Usage(USAGE_DELTA.to_string())),
            other => {
                positionals.push(other.to_string());
                i += 1;
            }
        }
    }
    let home = tebako_home()?;
    match verb {
        "create" => {
            let (Some(old), Some(new), Some(output)) =
                (positionals.first(), positionals.get(1), output)
            else {
                return Err(CliExit::Usage(USAGE_DELTA.to_string()));
            };
            if positionals.len() != 2 {
                return Err(CliExit::Usage(USAGE_DELTA.to_string()));
            }
            let outcome = tebako_cli::image_delta::create(
                &tebako_cli::image_delta::ImageDeltaRequest {
                    old: std::path::Path::new(old),
                    new: std::path::Path::new(new),
                    output: &output,
                    keys: &keys,
                },
                &home,
            )?;
            if json {
                use tebako_json::Value;
                let doc = Value::Object(vec![
                    ("schema_version".to_string(), Value::Number("1".to_string())),
                    (
                        "output".to_string(),
                        Value::String(outcome.dir.display().to_string()),
                    ),
                    (
                        "base".to_string(),
                        Value::Object(vec![
                            (
                                "image_sha256".to_string(),
                                Value::String(outcome.base_sha256.clone()),
                            ),
                            (
                                "size".to_string(),
                                Value::Number(outcome.base_size.to_string()),
                            ),
                        ]),
                    ),
                    (
                        "target".to_string(),
                        Value::Object(vec![
                            (
                                "image_sha256".to_string(),
                                Value::String(outcome.target_sha256.clone()),
                            ),
                            (
                                "size".to_string(),
                                Value::Number(outcome.target_size.to_string()),
                            ),
                        ]),
                    ),
                    (
                        "reused_chunks".to_string(),
                        Value::Number(outcome.reused_chunks.to_string()),
                    ),
                    (
                        "added_chunks".to_string(),
                        Value::Number(outcome.added_chunks.to_string()),
                    ),
                    (
                        "reused_bytes".to_string(),
                        Value::Number(outcome.reused_bytes.to_string()),
                    ),
                    (
                        "added_bytes".to_string(),
                        Value::Number(outcome.added_bytes.to_string()),
                    ),
                    (
                        "delta_bytes".to_string(),
                        Value::Number(outcome.delta_bytes.to_string()),
                    ),
                    (
                        "transfer_ratio".to_string(),
                        Value::String(format!("{:.4}", outcome.transfer_ratio())),
                    ),
                    ("keyid".to_string(), Value::String(outcome.keyid.clone())),
                    (
                        "pqc_keyid".to_string(),
                        Value::String(outcome.pqc_keyid.clone()),
                    ),
                ]);
                let mut text = tebako_json::to_string(&doc);
                text.push('\n');
                print!("{text}");
            } else {
                println!("{}", outcome.summary_line());
            }
            Ok(())
        }
        "apply" => {
            let (Some(old), Some(delta), Some(output)) =
                (positionals.first(), positionals.get(1), output)
            else {
                return Err(CliExit::Usage(USAGE_DELTA.to_string()));
            };
            if positionals.len() != 2 {
                return Err(CliExit::Usage(USAGE_DELTA.to_string()));
            }
            let outcome = tebako_cli::image_delta::apply(
                std::path::Path::new(old),
                std::path::Path::new(delta),
                &output,
                &home,
            )?;
            if json {
                use tebako_json::Value;
                let doc = Value::Object(vec![
                    ("schema_version".to_string(), Value::Number("1".to_string())),
                    (
                        "output".to_string(),
                        Value::String(outcome.output.display().to_string()),
                    ),
                    ("sha256".to_string(), Value::String(outcome.sha256.clone())),
                    ("size".to_string(), Value::Number(outcome.size.to_string())),
                    (
                        "chunks".to_string(),
                        Value::Number(outcome.chunks.to_string()),
                    ),
                    (
                        "reused_chunks".to_string(),
                        Value::Number(outcome.reused_chunks.to_string()),
                    ),
                    (
                        "added_chunks".to_string(),
                        Value::Number(outcome.added_chunks.to_string()),
                    ),
                    (
                        "reused_bytes".to_string(),
                        Value::Number(outcome.reused_bytes.to_string()),
                    ),
                    (
                        "added_bytes".to_string(),
                        Value::Number(outcome.added_bytes.to_string()),
                    ),
                ]);
                let mut text = tebako_json::to_string(&doc);
                text.push('\n');
                print!("{text}");
            } else {
                println!("{}", outcome.summary());
            }
            Ok(())
        }
        "verify" => {
            let Some(delta) = positionals.first() else {
                return Err(CliExit::Usage(USAGE_DELTA.to_string()));
            };
            if positionals.len() != 1 || output.is_some() {
                return Err(CliExit::Usage(USAGE_DELTA.to_string()));
            }
            let report = tebako_cli::image_delta::verify(std::path::Path::new(delta), &home)?;
            if json {
                use tebako_json::Value;
                let doc = Value::Object(vec![
                    ("schema_version".to_string(), Value::Number("1".to_string())),
                    (
                        "delta".to_string(),
                        Value::String(report.dir.display().to_string()),
                    ),
                    (
                        "base".to_string(),
                        Value::Object(vec![
                            (
                                "image_sha256".to_string(),
                                Value::String(report.base_sha256.clone()),
                            ),
                            (
                                "size".to_string(),
                                Value::Number(report.base_size.to_string()),
                            ),
                        ]),
                    ),
                    (
                        "target".to_string(),
                        Value::Object(vec![
                            (
                                "image_sha256".to_string(),
                                Value::String(report.target_sha256.clone()),
                            ),
                            (
                                "size".to_string(),
                                Value::Number(report.target_size.to_string()),
                            ),
                        ]),
                    ),
                    (
                        "chunks".to_string(),
                        Value::Number(report.chunks.to_string()),
                    ),
                    (
                        "reused_chunks".to_string(),
                        Value::Number(report.reused_chunks.to_string()),
                    ),
                    (
                        "added_chunks".to_string(),
                        Value::Number(report.added_chunks.to_string()),
                    ),
                    (
                        "reused_bytes".to_string(),
                        Value::Number(report.reused_bytes.to_string()),
                    ),
                    (
                        "added_bytes".to_string(),
                        Value::Number(report.added_bytes.to_string()),
                    ),
                    (
                        "transfer_ratio".to_string(),
                        Value::String(format!("{:.4}", report.transfer_ratio())),
                    ),
                    ("keyid".to_string(), Value::String(report.keyid.clone())),
                    (
                        "pqc_keyid".to_string(),
                        Value::String(report.pqc_keyid.clone()),
                    ),
                ]);
                let mut text = tebako_json::to_string(&doc);
                text.push('\n');
                print!("{text}");
            } else {
                println!("{}", report.summary());
            }
            Ok(())
        }
        _ => Err(CliExit::Usage(USAGE_DELTA.to_string())),
    }
}

/// `tebako bundle verify <dir-or-archive.tar.gz> [--profile-report] [--json]`
/// (spec 16 §6 / spec 48 §1) — offline.
fn run_bundle_verify(args: &[String]) -> Result<(), CliExit> {
    const USAGE_VERIFY: &str =
        "usage: tebako bundle verify <dir-or-archive.tar.gz> [--profile-report] [--json] | tebako bundle verify <medium|MEDIUM.yaml> [--print-digest-banner] [--json]";
    let mut source: Option<&str> = None;
    let mut profile_report = false;
    let mut digest_banner = false;
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--profile-report" => profile_report = true,
            "--print-digest-banner" => digest_banner = true,
            "--json" => json = true,
            other if source.is_none() && !other.starts_with('-') => source = Some(other),
            _ => return Err(CliExit::Usage(USAGE_VERIFY.to_string())),
        }
    }
    let Some(source) = source else {
        return Err(CliExit::Usage(USAGE_VERIFY.to_string()));
    };
    // A sneakernet medium (a directory carrying MEDIUM.yaml, or a
    // MEDIUM.yaml path) is verified by the media-manifest lane (spec 50
    // §9): signature arms, every media file, completeness, expiry and the
    // anti-rollback revision rule.
    let target = std::path::Path::new(source);
    let medium_manifest = if target.is_dir() {
        target.join(tebako_cli::medium::MEDIUM_FILE).is_file()
    } else {
        target
            .file_name()
            .map(|name| name == tebako_cli::medium::MEDIUM_FILE)
            .unwrap_or(false)
    };
    if medium_manifest {
        let outcome = tebako_cli::medium::verify_medium(target, &tebako_home()?)?;
        if json {
            let mut text = tebako_json::to_string(&tebako_cli::medium::verify_document(&outcome));
            text.push('\n');
            print!("{text}");
            return Ok(());
        }
        println!("{}", tebako_cli::medium::summary(&outcome));
        for line in tebako_cli::medium::artifact_lines(&outcome) {
            println!("  {line}");
        }
        if digest_banner {
            println!("{}", outcome.digest_banner());
        }
        return Ok(());
    }
    let report = tebako_cli::bundle::verify(target)?;
    if json {
        let mut text = tebako_json::to_string(&report.to_json());
        text.push('\n');
        print!("{text}");
        return Ok(());
    }
    println!("{}", report.summary());
    if profile_report {
        for line in report.profile_lines() {
            println!("  {line}");
        }
    }
    Ok(())
}

/// `tebako bundle install <dir-or-archive.tar.gz> [--prefix <dir>]
/// [--home <dir>] [--shim-bin <path>]` (spec 16 §6) — verify first,
/// then install offline and atomically.
fn run_bundle_install(args: &[String]) -> Result<(), CliExit> {
    const USAGE_INSTALL: &str = "usage: tebako bundle install <dir-or-archive.tar.gz> [--prefix <dir>] [--home <dir>] [--shim-bin <path>]";
    let mut source: Option<String> = None;
    let mut prefix: Option<String> = None;
    let mut home: Option<String> = None;
    let mut shim_bin: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--prefix" | "--home" | "--shim-bin" => {
                let flag = args[i].as_str();
                i += 1;
                let Some(value) = args.get(i) else {
                    return Err(CliExit::Usage(USAGE_INSTALL.to_string()));
                };
                match flag {
                    "--prefix" => prefix = Some(value.clone()),
                    "--home" => home = Some(value.clone()),
                    _ => shim_bin = Some(value.clone()),
                }
            }
            other if source.is_none() && !other.starts_with('-') => {
                source = Some(other.to_string())
            }
            _ => return Err(CliExit::Usage(USAGE_INSTALL.to_string())),
        }
        i += 1;
    }
    let Some(source) = source else {
        return Err(CliExit::Usage(USAGE_INSTALL.to_string()));
    };
    let env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
    let outcome = tebako_cli::bundle::install_bundle(&tebako_cli::bundle::InstallRequest {
        source: std::path::Path::new(&source),
        prefix: prefix.as_deref().map(std::path::Path::new),
        home: home.as_deref().map(std::path::Path::new),
        shim_bin: shim_bin.as_deref().map(std::path::Path::new),
        env: &env,
    })?;
    println!("installed {} {}", outcome.payload.0, outcome.payload.1);
    if let Some(prefix) = &outcome.prefix {
        println!("  prefix {}", prefix.display());
    }
    if let Some(home) = &outcome.home {
        println!("  home {}", home.display());
    }
    println!("  files {}", outcome.files);
    if let Some((id, sha256)) = &outcome.profile {
        println!("  profile {id} (sha256 {sha256}) applied");
    }
    for shim in &outcome.shims {
        println!("  shim {shim}");
    }
    for note in &outcome.notes {
        println!("  note {note}");
    }
    Ok(())
}

/// `tebako bundle diff <old> <new> [--json]` (spec 16 §6).
fn run_bundle_diff(args: &[String]) -> Result<(), CliExit> {
    const USAGE_DIFF: &str = "usage: tebako bundle diff <old-bundle> <new-bundle> [--json]";
    let mut json = false;
    let mut positionals: Vec<&str> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            other if !other.starts_with('-') => positionals.push(other),
            _ => return Err(CliExit::Usage(USAGE_DIFF.to_string())),
        }
    }
    let (Some(old), Some(new)) = (positionals.first(), positionals.get(1)) else {
        return Err(CliExit::Usage(USAGE_DIFF.to_string()));
    };
    if positionals.len() != 2 {
        return Err(CliExit::Usage(USAGE_DIFF.to_string()));
    }
    let diff = tebako_cli::bundle::diff(std::path::Path::new(old), std::path::Path::new(new))?;
    if json {
        print!("{}", diff.to_json());
        return Ok(());
    }
    if diff.is_empty() {
        println!("no differences");
        return Ok(());
    }
    println!("bundle diff: {old} -> {new}");
    if diff.payload_changed {
        println!(
            "  payload {} {} -> {} {}",
            diff.old.payload, diff.old.version, diff.new.payload, diff.new.version
        );
    }
    if diff.platform_changed {
        println!("  platform {} -> {}", diff.old.platform, diff.new.platform);
    }
    if diff.tebako_changed {
        println!("  tebako {} -> {}", diff.old.tebako, diff.new.tebako);
    }
    for (engine, version, tebako) in &diff.runtimes_added {
        println!("  runtime + {engine} {version} (tebako {tebako})");
    }
    for (engine, version, tebako) in &diff.runtimes_removed {
        println!("  runtime - {engine} {version} (tebako {tebako})");
    }
    for change in &diff.runtimes_changed {
        println!(
            "  runtime ~ {} {} (tebako {}) -> {} (tebako {})",
            change.engine, change.old.1, change.old.2, change.new.1, change.new.2
        );
    }
    for path in &diff.added {
        println!("  added {path}");
    }
    for path in &diff.changed {
        println!("  changed {path}");
    }
    for path in &diff.removed {
        println!("  removed {path}");
    }
    Ok(())
}

/// `tebako bundle delta <old> <new> --output <dir|archive>` (spec 50) —
/// a content-addressed, dual-signed delta between two verified bundles.
fn run_bundle_delta(args: &[String]) -> Result<(), CliExit> {
    const USAGE_DELTA: &str = "usage: tebako bundle delta <old-bundle> <new-bundle> --output <dir|archive> [--key <keyid> | --key-file <path>] [--pqc-key <keyid> | --pqc-key-file <path>] [--json]";
    let mut positionals: Vec<String> = Vec::new();
    let mut output: Option<PathBuf> = None;
    let mut keys = tebako_cli::compliance::SigningKeys::default();
    let mut json = false;
    let mut i = 0;
    let value = |i: &mut usize, flag: &str| -> Result<String, CliExit> {
        args.get(*i + 1)
            .cloned()
            .ok_or_else(|| CliExit::Usage(format!("{flag} needs a value\n{USAGE_DELTA}")))
    };
    while i < args.len() {
        match args[i].as_str() {
            "--output" => {
                output = Some(PathBuf::from(value(&mut i, "--output")?));
                i += 2;
            }
            "--key" => {
                keys.keyid = Some(value(&mut i, "--key")?);
                i += 2;
            }
            "--key-file" => {
                keys.key_file = Some(PathBuf::from(value(&mut i, "--key-file")?));
                i += 2;
            }
            "--pqc-key" => {
                keys.pqc_keyid = Some(value(&mut i, "--pqc-key")?);
                i += 2;
            }
            "--pqc-key-file" => {
                keys.pqc_key_file = Some(PathBuf::from(value(&mut i, "--pqc-key-file")?));
                i += 2;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            other if other.starts_with('-') => return Err(CliExit::Usage(USAGE_DELTA.to_string())),
            other => {
                positionals.push(other.to_string());
                i += 1;
            }
        }
    }
    let (Some(old), Some(new), Some(output)) = (positionals.first(), positionals.get(1), output)
    else {
        return Err(CliExit::Usage(USAGE_DELTA.to_string()));
    };
    if positionals.len() != 2 {
        return Err(CliExit::Usage(USAGE_DELTA.to_string()));
    }
    let home = tebako_home()?;
    let outcome = tebako_cli::bundle::delta(
        &tebako_cli::bundle::DeltaRequest {
            old: std::path::Path::new(old),
            new: std::path::Path::new(new),
            output: &output,
            keys: &keys,
        },
        &home,
    )?;
    if json {
        use tebako_json::Value;
        let doc = Value::Object(vec![
            ("schema_version".to_string(), Value::Number("1".to_string())),
            (
                "output".to_string(),
                Value::String(
                    outcome
                        .dir
                        .as_ref()
                        .or(outcome.archive.as_ref())
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                ),
            ),
            (
                "base".to_string(),
                Value::Object(vec![
                    ("payload".to_string(), Value::String(outcome.base.0.clone())),
                    ("version".to_string(), Value::String(outcome.base.1.clone())),
                    (
                        "bundle_digest".to_string(),
                        Value::String(outcome.base_digest.clone()),
                    ),
                ]),
            ),
            (
                "target".to_string(),
                Value::Object(vec![
                    (
                        "payload".to_string(),
                        Value::String(outcome.target.0.clone()),
                    ),
                    (
                        "version".to_string(),
                        Value::String(outcome.target.1.clone()),
                    ),
                    (
                        "bundle_digest".to_string(),
                        Value::String(outcome.target_digest.clone()),
                    ),
                ]),
            ),
            (
                "added".to_string(),
                Value::Number(outcome.added.to_string()),
            ),
            (
                "changed".to_string(),
                Value::Number(outcome.changed.to_string()),
            ),
            (
                "removed".to_string(),
                Value::Number(outcome.removed.to_string()),
            ),
            (
                "unchanged".to_string(),
                Value::Number(outcome.unchanged.to_string()),
            ),
            (
                "signer".to_string(),
                Value::Object(vec![
                    ("keyid".to_string(), Value::String(outcome.keyid.clone())),
                    (
                        "pqc_keyid".to_string(),
                        Value::String(outcome.pqc_keyid.clone()),
                    ),
                ]),
            ),
        ]);
        println!("{}", tebako_json::to_line(&doc));
        return Ok(());
    }
    println!(
        "bundle delta: {} ({}) -> {} {}",
        outcome
            .dir
            .as_ref()
            .or(outcome.archive.as_ref())
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        if outcome.archive.is_some() {
            "archive"
        } else {
            "directory"
        },
        outcome.target.0,
        outcome.target.1
    );
    println!("  base   {} {}", outcome.base.0, outcome.base.1);
    println!("  base digest   {}", outcome.base_digest);
    println!("  target digest {}", outcome.target_digest);
    println!(
        "  added {} changed {} removed {} unchanged {}",
        outcome.added, outcome.changed, outcome.removed, outcome.unchanged
    );
    println!(
        "  signed: both arms — classical keyid {}, pqc keyid {}",
        outcome.keyid, outcome.pqc_keyid
    );
    Ok(())
}

/// `tebako bundle medium <artifact>... --output <dir|archive>` (spec 50
/// §9) — assemble a sneakernet medium: the artifacts (bundles, deltas,
/// advisory bundles) placed verbatim beside a signed media manifest
/// (`MEDIUM.yaml`) carrying the monotonic revision, the expiry, and the
/// sha256 + size of every media file plus the bundle digests it carries.
fn run_bundle_medium(args: &[String]) -> Result<(), CliExit> {
    const USAGE_MEDIUM: &str = "usage: tebako bundle medium <artifact>... --output <dir|archive> (--expires <rfc3339> | --max-age <days>) [--revision <n>] [--key <keyid> | --key-file <path>] [--pqc-key <keyid> | --pqc-key-file <path>] [--json]";
    let mut artifacts: Vec<PathBuf> = Vec::new();
    let mut output: Option<PathBuf> = None;
    let mut revision: Option<u64> = None;
    let mut expires: Option<String> = None;
    let mut max_age: Option<u64> = None;
    let mut keys = tebako_cli::compliance::SigningKeys::default();
    let mut json = false;
    let mut i = 0;
    let value = |i: &mut usize, flag: &str| -> Result<String, CliExit> {
        args.get(*i + 1)
            .cloned()
            .ok_or_else(|| CliExit::Usage(format!("{flag} needs a value\n{USAGE_MEDIUM}")))
    };
    while i < args.len() {
        match args[i].as_str() {
            "--output" => {
                output = Some(PathBuf::from(value(&mut i, "--output")?));
                i += 2;
            }
            "--revision" => {
                let raw = value(&mut i, "--revision")?;
                revision = Some(raw.parse::<u64>().map_err(|_| {
                    CliExit::Usage(format!(
                        "--revision '{raw}' is not a positive integer\n{USAGE_MEDIUM}"
                    ))
                })?);
                i += 2;
            }
            "--expires" => {
                expires = Some(value(&mut i, "--expires")?);
                i += 2;
            }
            "--max-age" => {
                let raw = value(&mut i, "--max-age")?;
                max_age = Some(raw.parse::<u64>().map_err(|_| {
                    CliExit::Usage(format!(
                        "--max-age '{raw}' is not a day count\n{USAGE_MEDIUM}"
                    ))
                })?);
                i += 2;
            }
            "--key" => {
                keys.keyid = Some(value(&mut i, "--key")?);
                i += 2;
            }
            "--key-file" => {
                keys.key_file = Some(PathBuf::from(value(&mut i, "--key-file")?));
                i += 2;
            }
            "--pqc-key" => {
                keys.pqc_keyid = Some(value(&mut i, "--pqc-key")?);
                i += 2;
            }
            "--pqc-key-file" => {
                keys.pqc_key_file = Some(PathBuf::from(value(&mut i, "--pqc-key-file")?));
                i += 2;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            other if other.starts_with('-') => {
                return Err(CliExit::Usage(USAGE_MEDIUM.to_string()))
            }
            other => {
                artifacts.push(PathBuf::from(other));
                i += 1;
            }
        }
    }
    let Some(output) = output else {
        return Err(CliExit::Usage(USAGE_MEDIUM.to_string()));
    };
    if artifacts.is_empty() {
        return Err(CliExit::Usage(USAGE_MEDIUM.to_string()));
    }
    let home = tebako_home()?;
    let outcome = tebako_cli::medium::produce(
        &tebako_cli::medium::MediumRequest {
            artifacts: &artifacts,
            output: &output,
            revision,
            expires: expires.as_deref(),
            max_age_days: max_age,
            keys: &keys,
        },
        &home,
    )?;
    if json {
        use tebako_json::Value;
        let s = |v: &str| Value::String(v.to_string());
        let files: Vec<Value> = outcome
            .files
            .iter()
            .map(|(path, sha256, size)| {
                Value::Object(vec![
                    ("path".to_string(), Value::String(path.clone())),
                    ("sha256".to_string(), Value::String(sha256.clone())),
                    ("size".to_string(), Value::Number(size.to_string())),
                ])
            })
            .collect();
        let artifacts: Vec<Value> = outcome
            .artifacts
            .iter()
            .map(|(path, role, payload, version)| {
                Value::Object(vec![
                    ("path".to_string(), Value::String(path.clone())),
                    ("role".to_string(), Value::String(role.clone())),
                    (
                        "payload".to_string(),
                        payload.as_deref().map(s).unwrap_or(Value::Null),
                    ),
                    (
                        "version".to_string(),
                        version.as_deref().map(s).unwrap_or(Value::Null),
                    ),
                ])
            })
            .collect();
        let doc = Value::Object(vec![
            (
                "medium_schema".to_string(),
                Value::Number(tebako_cli::medium::DOCUMENT_VERSION.to_string()),
            ),
            (
                "output".to_string(),
                Value::String(
                    outcome
                        .dir
                        .as_ref()
                        .or(outcome.archive.as_ref())
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                ),
            ),
            (
                "revision".to_string(),
                Value::Number(outcome.revision.to_string()),
            ),
            (
                "expires".to_string(),
                Value::String(outcome.expires.clone()),
            ),
            (
                "generated_at".to_string(),
                Value::String(outcome.generated_at.clone()),
            ),
            (
                "manifest_sha256".to_string(),
                Value::String(outcome.manifest_digest.clone()),
            ),
            ("files".to_string(), Value::Array(files)),
            ("artifacts".to_string(), Value::Array(artifacts)),
            (
                "signer".to_string(),
                Value::Object(vec![
                    ("keyid".to_string(), Value::String(outcome.keyid.clone())),
                    (
                        "pqc_keyid".to_string(),
                        Value::String(outcome.pqc_keyid.clone()),
                    ),
                ]),
            ),
        ]);
        println!("{}", tebako_json::to_line(&doc));
        return Ok(());
    }
    println!(
        "bundle medium: {} ({}) — revision {}, expires {}",
        outcome
            .dir
            .as_ref()
            .or(outcome.archive.as_ref())
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        if outcome.archive.is_some() {
            "archive"
        } else {
            "directory"
        },
        outcome.revision,
        outcome.expires
    );
    println!("  manifest sha256:{}", outcome.manifest_digest);
    for (path, role, payload, version) in &outcome.artifacts {
        match (payload, version) {
            (Some(payload), Some(version)) => println!("  {role} {path}: {payload} {version}"),
            _ => println!("  {role} {path}"),
        }
    }
    println!(
        "  signed: both arms — classical keyid {}, pqc keyid {}",
        outcome.keyid, outcome.pqc_keyid
    );
    Ok(())
}

/// `tebako bundle rollback <installed-prefix-or-home>` (spec 50) —
/// restore the previous snapshot the last upgrade recorded.
fn run_bundle_rollback(args: &[String]) -> Result<(), CliExit> {
    const USAGE_ROLLBACK: &str =
        "usage: tebako bundle rollback <installed-prefix-or-home> [--json]";
    let mut target: Option<&str> = None;
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            other if other.starts_with('-') => {
                return Err(CliExit::Usage(USAGE_ROLLBACK.to_string()))
            }
            other => {
                if target.is_some() {
                    return Err(CliExit::Usage(USAGE_ROLLBACK.to_string()));
                }
                target = Some(other);
            }
        }
    }
    let Some(target) = target else {
        return Err(CliExit::Usage(USAGE_ROLLBACK.to_string()));
    };
    let outcome = tebako_cli::bundle::rollback_bundle(std::path::Path::new(target))?;
    if json {
        use tebako_json::Value;
        let doc = Value::Object(vec![
            ("schema_version".to_string(), Value::Number("1".to_string())),
            (
                "layout".to_string(),
                Value::String(outcome.layout.to_string()),
            ),
            (
                "target".to_string(),
                Value::String(outcome.target.display().to_string()),
            ),
            (
                "payload".to_string(),
                Value::String(outcome.payload.clone()),
            ),
            (
                "version".to_string(),
                Value::String(outcome.version.clone()),
            ),
            (
                "restored".to_string(),
                Value::Number(outcome.restored.to_string()),
            ),
            (
                "removed".to_string(),
                Value::Number(outcome.removed.to_string()),
            ),
        ]);
        println!("{}", tebako_json::to_line(&doc));
        return Ok(());
    }
    println!(
        "bundle rollback: restored {} {} ({})",
        outcome.payload, outcome.version, outcome.layout
    );
    println!("  target {}", outcome.target.display());
    println!("  restored {}", outcome.restored);
    println!("  removed {}", outcome.removed);
    Ok(())
}

/// `tebako bundle upgrade <installed-prefix-or-home> <delta|bundle>`
/// (spec 16 §6, spec 50) — offline, incremental, content-addressed.
fn run_bundle_upgrade(args: &[String]) -> Result<(), CliExit> {
    const USAGE_UPGRADE: &str =
        "usage: tebako bundle upgrade <installed-prefix-or-home> <delta|bundle>";
    let mut positionals: Vec<&str> = Vec::new();
    for arg in args {
        match arg.as_str() {
            other if !other.starts_with('-') => positionals.push(other),
            _ => return Err(CliExit::Usage(USAGE_UPGRADE.to_string())),
        }
    }
    let (Some(target), Some(bundle)) = (positionals.first(), positionals.get(1)) else {
        return Err(CliExit::Usage(USAGE_UPGRADE.to_string()));
    };
    if positionals.len() != 2 {
        return Err(CliExit::Usage(USAGE_UPGRADE.to_string()));
    }
    let outcome = tebako_cli::bundle::upgrade_bundle(
        std::path::Path::new(target),
        std::path::Path::new(bundle),
    )?;
    let from = outcome
        .old_identity
        .as_ref()
        .map(|old| format!("{} {} -> ", old.payload, old.version))
        .unwrap_or_default();
    println!(
        "upgraded {from}{} {} ({})",
        outcome.payload.0, outcome.payload.1, outcome.layout
    );
    println!("  target {}", outcome.target.display());
    println!("  home {}", outcome.home.display());
    println!("  added {}", outcome.added);
    println!("  changed {}", outcome.changed);
    println!("  unchanged {}", outcome.unchanged);
    println!("  removed {}", outcome.removed.len());
    for note in &outcome.notes {
        println!("  note {note}");
    }
    Ok(())
}

/// `<triplet>=<path>` when the left side is a platform triplet, else the
/// universal `<path>` (a path carrying '=' keeps it — the left side must
/// be a triplet for the bound form).
fn parse_payload_arg(value: &str) -> Result<(Option<tpkg::Platform>, PathBuf), CliExit> {
    if let Some((lhs, rhs)) = value.split_once('=') {
        if let Some(platform) = tpkg::Platform::from_triplet(lhs) {
            if rhs.is_empty() {
                return Err(CliExit::Usage(format!(
                    "invalid payload argument '{value}' (<triplet>=<path>)"
                )));
            }
            return Ok((Some(platform), PathBuf::from(rhs)));
        }
    }
    Ok((None, PathBuf::from(value)))
}

fn parse_publish(args: &[String]) -> Result<tebako_cli::publish::PublishOptions, CliExit> {
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;
    let mut release: Option<String> = None;
    let mut payloads = Vec::new();
    let mut standalones = Vec::new();
    let mut sign: Option<Option<String>> = None;
    let mut pqc_sign: Option<String> = None;
    let mut upload_mirror: Option<PathBuf> = None;
    let mut tap: Option<String> = None;
    let mut tap_dir: Option<PathBuf> = None;
    let mut license: Option<String> = None;
    let mut desc: Option<String> = None;
    let mut homepage: Option<String> = None;
    let mut registry_out: Option<String> = None;
    let mut skip_verify = false;
    let mut oci: Option<String> = None;
    let mut source: Option<String> = None;
    let mut recipe: Option<String> = None;
    let mut provenance = true;
    let mut sbom_payload_only = false;
    let mut advisories: Option<PathBuf> = None;
    let mut re_attest = false;

    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let (flag, inline_value) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };
        let take_value = |i: &mut usize| -> Result<String, CliExit> {
            if let Some(v) = inline_value.clone() {
                return Ok(v);
            }
            *i += 1;
            args.get(*i)
                .cloned()
                .ok_or_else(|| CliExit::Usage(format!("option '{flag}' requires a value")))
        };
        match flag {
            "--name" => name = Some(take_value(&mut i)?),
            "--version" => version = Some(take_value(&mut i)?),
            "--release" => release = Some(take_value(&mut i)?),
            "--payload" => {
                let (triplet, path) = parse_payload_arg(&take_value(&mut i)?)?;
                payloads.push(tebako_cli::publish::PayloadInput { triplet, path });
            }
            "--standalone" => {
                let value = take_value(&mut i)?;
                match parse_payload_arg(&value)? {
                    (Some(triplet), path) => standalones.push((triplet, path)),
                    (None, _) => {
                        return Err(CliExit::Usage(format!(
                            "--standalone expects <triplet>=<path>, got '{value}'"
                        )))
                    }
                }
            }
            "--sign" => sign = Some(inline_value.clone()),
            "--pqc-sign" => pqc_sign = Some(take_value(&mut i)?),
            "--upload-mirror" => upload_mirror = Some(PathBuf::from(take_value(&mut i)?)),
            "--tap" => tap = Some(take_value(&mut i)?),
            "--tap-dir" => tap_dir = Some(PathBuf::from(take_value(&mut i)?)),
            "--license" => license = Some(take_value(&mut i)?),
            "--desc" => desc = Some(take_value(&mut i)?),
            "--homepage" => homepage = Some(take_value(&mut i)?),
            "--registry-out" => registry_out = Some(take_value(&mut i)?),
            "--skip-verify" => skip_verify = true,
            "--oci" => oci = Some(take_value(&mut i)?),
            "--source" => source = Some(take_value(&mut i)?),
            "--recipe" => recipe = Some(take_value(&mut i)?),
            "--no-provenance" => provenance = false,
            "--sbom-payload-only" => sbom_payload_only = true,
            "--advisories" => advisories = Some(PathBuf::from(take_value(&mut i)?)),
            "--re-attest" => re_attest = true,
            other => return Err(CliExit::Usage(format!("unknown publish option '{other}'"))),
        }
        i += 1;
    }

    let name = name.ok_or_else(|| CliExit::Usage("publish requires --name <app>".to_string()))?;
    let release =
        release.ok_or_else(|| CliExit::Usage("publish requires --release <ref>".to_string()))?;
    if payloads.is_empty() {
        return Err(CliExit::Usage(
            "publish requires at least one --payload".to_string(),
        ));
    }
    if tap_dir.is_some() && tap.is_none() {
        return Err(CliExit::Usage("--tap-dir needs --tap".to_string()));
    }

    Ok(tebako_cli::publish::PublishOptions {
        name,
        version,
        release,
        payloads,
        standalones,
        sign,
        pqc_sign,
        upload_mirror,
        tap,
        tap_dir,
        license,
        desc,
        homepage,
        registry_out,
        skip_verify,
        oci,
        source,
        recipe,
        provenance,
        sbom_payload_only,
        advisories,
        re_attest,
    })
}

fn run_publish(args: &[String]) -> Result<(), CliExit> {
    let opts = parse_publish(args)?;
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let outcome = tebako_cli::publish::publish(&opts, &tebako_home()?, &cwd)?;
    for note in &outcome.notes {
        eprintln!("tebako: note: {note}");
    }
    println!(
        "published {} {} to tfs:github release tag {}",
        outcome.name, outcome.version, outcome.tag
    );
    for (artifact, sha) in &outcome.artifacts {
        println!("  {artifact}  sha256:{sha}");
    }
    for (sidecar, sha) in &outcome.blksums {
        println!("  {sidecar}  sha256:{sha}");
    }
    if let Some(signer) = &outcome.signer {
        println!("  signed (keyid {signer}): {} .asc", outcome.ascs.len());
        if let Some(pqc) = &outcome.pqc_signer {
            println!("  pqc arm signed (keyid {pqc}): the registry pin names that primary");
        }
    }
    if let Some((asset, sha)) = &outcome.provenance {
        println!("  provenance {asset}  sha256:{sha}");
    }
    for origin in &outcome.oci_refs {
        println!("  oci {origin}");
    }
    if let Some(path) = &outcome.registry_path {
        println!("  registry {}", path.display());
    }
    if let Some(path) = &outcome.formula_path {
        println!("  tap formula {}", path.display());
    } else if let Some(formula) = &outcome.formula {
        println!("{formula}");
    }
    if let Some(verified) = &outcome.verified {
        println!("  {verified}");
    }
    Ok(())
}

/// `tebako run <pkg> [--jail <spec>] [--mount <host:mount:ro|rw>]...
/// [--no-host] [--] [<args>...]` — the dispatch surface for a pressed
/// package (spec 08 §2): the flags are the USER tightening; the package's
/// own `jail:` request is composed in (manifest request ∩ user policy)
/// and the effective jail rides TEBAKO_JAIL to the package's bootstrap.
/// Never returns on success on unix (the process is replaced).
///
/// spec 07 §10's second target class: a token naming NO existing file
/// parses as `<engine>[:<command>]` — the runtime-own surface; the args
/// after it ride verbatim (this surface owns no flags), the wire is the
/// spec-17 handoff exactly.
/// `tebako x <name>[@<version>] [--] [args...]` — the zero-install
/// ephemeral runner (spec 16 §3.7). The verb's own module owns the argv
/// grammar, the ephemeral placement and the dispatch plan; a run form
/// EXECS the payload (replacing this process), so only the non-executing
/// forms (`--list`, `--json`, the alias actions) return a code here.
fn run_x(args: &[String]) -> Result<(), CliExit> {
    let home = tebako_home()?;
    let code = tebako_cli::x::run(&home, args).map_err(CliExit::Error)?;
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

fn run_package(args: &[String]) -> Result<(), CliExit> {
    // Leading `--airgap` / `--receipt` before the target token are accepted
    // as run flags (tebako#1397); for a package target they are normalised
    // after the package so the existing grammar sees them, and for the
    // runtime-own target they configure the engine plan.
    let mut prefix_airgap = false;
    let mut prefix_receipt = false;
    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--airgap" => prefix_airgap = true,
            "--receipt" => prefix_receipt = true,
            _ => break,
        }
        idx += 1;
    }
    if idx < args.len() {
        match tebako_cli::engine::classify_run_target(&args[idx]) {
            Ok(tebako_cli::engine::RunTarget::Engine(erf)) => {
                let env_airgap = tebako_cli::airgap::active().map_err(CliExit::Error)?;
                let airgap = prefix_airgap || env_airgap;
                let plan = tebako_cli::engine::run_engine_plan(&erf, &args[idx + 1..], airgap)?;
                return finish_run(plan, airgap, prefix_receipt);
            }
            Ok(tebako_cli::engine::RunTarget::Package) => {}
            Err(e) if e.code == 64 => return Err(CliExit::Usage(e.message)),
            Err(e) => return Err(CliExit::Error(e)),
        }
    }
    let args: Vec<String> = if idx > 0 && idx < args.len() {
        let mut normalized = Vec::with_capacity(args.len());
        normalized.push(args[idx].clone());
        normalized.extend_from_slice(&args[..idx]);
        normalized.extend_from_slice(&args[idx + 1..]);
        normalized
    } else {
        args.to_vec()
    };
    let parsed = match tebako_cli::run::parse_run_args(&args) {
        Ok(parsed) => parsed,
        Err(msg) => {
            if tebako_cli::run::uses_record_option(&args) {
                return Err(CliExit::Error(TebakoError::new(msg, 64)));
            }
            return Err(CliExit::Usage(msg));
        }
    };
    if let Some(run_id) = parsed.record.clone() {
        let code = tebako_cli::replay::record_run(&parsed, &run_id).map_err(CliExit::Error)?;
        std::process::exit(code);
    }
    let airgap = tebako_cli::run::airgap_requested(&parsed).map_err(CliExit::Error)?;
    let receipt = parsed.receipt;
    let plan = tebako_cli::run::plan_run(&parsed).map_err(CliExit::Error)?;
    finish_run(plan, airgap, receipt)
}

/// Execute a run plan, recording and sealing a run receipt when the run is
/// air-gapped or `--receipt` was asked for (tebako#1397).
fn finish_run(plan: tebako_cli::run::RunPlan, airgap: bool, receipt: bool) -> Result<(), CliExit> {
    if !airgap && !receipt {
        let err = tebako_cli::run::exec_plan(&plan);
        return Err(CliExit::Error(err));
    }
    let outcome = tebako_cli::run::exec_plan_captured(&plan).map_err(CliExit::Error)?;
    tebako_cli::receipt::record_receipt(&plan, &outcome, airgap).map_err(CliExit::Error)?;
    if outcome.exit_code != 0 {
        std::process::exit(outcome.exit_code);
    }
    Ok(())
}

/// `tebako mcp [--list [--json] | --json | --calls]` — the spec 46 gateway.
/// The stdout stream is protocol JSON alone, so every error is written to
/// stderr directly (never the main handler's stdout line).
fn run_mcp(args: &[String]) -> Result<(), CliExit> {
    let home = match tebako_home() {
        Ok(home) => home,
        Err(CliExit::Error(e)) => {
            eprintln!("tebako mcp: {} [{}]", e.message, e.code);
            std::process::exit(e.code.clamp(1, 255));
        }
        Err(other) => return Err(other),
    };
    match tebako_cli::mcp::run(args, &home) {
        Ok(0) => Ok(()),
        Ok(code) => std::process::exit(code),
        Err(e) if e.code == tebako_cli::mcp::EX_USAGE => Err(CliExit::Usage(e.message)),
        Err(e) => {
            eprintln!("tebako mcp: {} [{}]", e.message, e.code);
            std::process::exit(e.code.clamp(1, 255));
        }
    }
}

/// `tebako agent list [--json] | revoke <id> [--reason <text>] | restore <id>
/// | halt [--reason <text>] | resume` — the operator control of the agent
/// identity policy and the kill switch (spec 51 §6).
fn run_agent(args: &[String]) -> Result<(), CliExit> {
    let home = match tebako_home() {
        Ok(home) => home,
        Err(CliExit::Error(e)) => {
            eprintln!("tebako agent: {} [{}]", e.message, e.code);
            std::process::exit(e.code.clamp(1, 255));
        }
        Err(other) => return Err(other),
    };
    match tebako_cli::agent::run(args, &home) {
        Ok(0) => Ok(()),
        Ok(code) => std::process::exit(code),
        Err(e) if e.code == tebako_cli::agent::EX_USAGE => Err(CliExit::Usage(e.message)),
        Err(e) => {
            eprintln!("tebako agent: {} [{}]", e.message, e.code);
            std::process::exit(e.code.clamp(1, 255));
        }
    }
}

/// `tebako replay <run-id> [--journal <path>] [--package <path>] [--json]` —
/// deterministic replay from the audit ledger (spec 44). The exit code IS
/// the verdict: 0 replayed, 82 finding (the report still prints).
fn run_replay(args: &[String]) -> Result<(), CliExit> {
    let (out, code) = tebako_cli::replay::run(args).map_err(CliExit::Error)?;
    print!("{out}");
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

/// `tebako trace <run|cover|import|explain> ...` — the spec 25
/// front-ends. `run` (§4, phase T1, discovery) runs the package under
/// `TEBAKO_JAIL=record` with the interception bus armed, then
/// synthesizes the capture into a suggested-manifest draft; it never
/// returns on success (the process exits with the payload's exit code).
/// `cover` (§6, phase T3) is the escapes correlator; it never returns
/// either (the exit code is the coverage verdict: 0 clean / 1 escapes /
/// 2 usage-or-IO, the retrace-correlate parity codes). `import` (§6.2,
/// the rest of T3) is the procmon converter; it never returns (0
/// converted / 1 zero entries / 2 usage-or-IO, procmon2retrace's codes).
/// `explain` (§5, phase T4) is the diagnosis replay; it never returns
/// (0 clean / 1 red hop / 2 usage-or-IO). The spawn/resolve emission is
/// T2 (bus-side, landed).
fn run_trace(args: &[String]) -> Result<(), CliExit> {
    let Some(action) = args.first() else {
        return Err(CliExit::Usage(
            "trace subcommand expected: run | cover | import | explain".to_string(),
        ));
    };
    match action.as_str() {
        "run" => {
            let parsed =
                tebako_cli::trace::parse_trace_run_args(&args[1..]).map_err(CliExit::Usage)?;
            tebako_cli::trace::trace_run(&parsed)?;
            Ok(())
        }
        "cover" => tebako_cli::trace::cover::trace_cover(&args[1..]),
        "import" => tebako_cli::trace::import::trace_import(&args[1..]),
        "explain" => tebako_cli::trace::explain::trace_explain(&args[1..]),
        other => Err(CliExit::Usage(format!(
            "unknown trace subcommand '{other}'"
        ))),
    }
}

/// `tebako check <target> [flags]` — the spec 26 §2 check engine. The
/// verdict lines print as checks run; the engine's return is the process
/// exit code (0, or EX_TEBAKO_CHECK when any check FAILs).
fn run_check(args: &[String]) -> Result<(), CliExit> {
    let parsed = tebako_cli::check::parse_check_args(args).map_err(CliExit::Usage)?;
    let code = tebako_cli::check::run(&parsed)?;
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

fn run_cache(args: &[String]) -> Result<(), CliExit> {
    let Some(action) = args.first() else {
        return Err(CliExit::Usage(
            "cache subcommand expected: list | seal | prune | evict | verify | export | import"
                .to_string(),
        ));
    };
    match action.as_str() {
        "list" => {
            let mut json = false;
            for arg in &args[1..] {
                match arg.as_str() {
                    "--json" => json = true,
                    other => return Err(CliExit::Usage(format!("unknown cache option '{other}'"))),
                }
            }
            if json {
                cache_list_json();
            } else {
                cache_list();
            }
            Ok(())
        }
        "seal" => {
            let mut all = false;
            let mut entry: Option<String> = None;
            for arg in &args[1..] {
                match arg.as_str() {
                    "--all" => all = true,
                    s if s.starts_with("--") => {
                        return Err(CliExit::Usage(format!("unknown cache option '{s}'")));
                    }
                    s => {
                        if entry.is_some() {
                            return Err(CliExit::Usage(format!(
                                "cache seal takes at most one entry ('{s}' is a second)"
                            )));
                        }
                        entry = Some(s.to_string());
                    }
                }
            }
            match (&entry, all) {
                (Some(_), true) => Err(CliExit::Usage(
                    "cache seal takes an entry OR --all, not both".to_string(),
                )),
                (None, false) => Err(CliExit::Usage(
                    "cache seal expects an entry name or --all".to_string(),
                )),
                _ => {
                    cache_seal(entry.as_deref(), all)?;
                    Ok(())
                }
            }
        }
        "prune" => {
            let mut runtimes = false;
            let mut payloads = false;
            let mut all = false;
            let mut older_than: Option<String> = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--runtimes" => runtimes = true,
                    "--payloads" => payloads = true,
                    "--all" => all = true,
                    "--older-than" => {
                        i += 1;
                        older_than = args.get(i).cloned();
                    }
                    s if s.starts_with("--older-than=") => {
                        older_than = Some(s["--older-than=".len()..].to_string());
                    }
                    other => return Err(CliExit::Usage(format!("unknown cache option '{other}'"))),
                }
                i += 1;
            }
            cache_prune(runtimes, payloads, all, older_than.as_deref())?;
            Ok(())
        }
        // `tebako cache evict [--dry-run]` (spec 05 §3.2, tebako#1449):
        // enforce `store.max_size` — LRU eviction that never touches a
        // pinned or newest version; the plan always prints.
        "evict" => {
            let mut dry_run = false;
            for arg in &args[1..] {
                match arg.as_str() {
                    "--dry-run" => dry_run = true,
                    other => return Err(CliExit::Usage(format!("unknown cache option '{other}'"))),
                }
            }
            tebako_cli::store_ops::cache_evict(dry_run)?;
            Ok(())
        }
        // `tebako cache verify [--quick]` (spec 05 §4): re-hash every
        // cached entry against its `.sha256` anchor; a finding is named
        // and the exit code is 70.
        "verify" => {
            let mut quick = false;
            for arg in &args[1..] {
                match arg.as_str() {
                    "--quick" => quick = true,
                    other => return Err(CliExit::Usage(format!("unknown cache option '{other}'"))),
                }
            }
            let code = tebako_cli::store_ops::cache_verify(quick)?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        // `tebako cache export <tar> [--runtime <entry>]... [--payload
        // <name>@<version>]...` / `cache import <tar>` (spec 05 §4): the
        // content-addressed carrier a CI job caches instead of
        // re-downloading runtimes.
        "export" | "import" => {
            let mut tar: Option<PathBuf> = None;
            let mut selection = tebako_cli::store_ops::ExportSelection::default();
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--runtime" => {
                        i += 1;
                        let value = args.get(i).cloned().ok_or_else(|| {
                            CliExit::Usage("option '--runtime' requires a value".to_string())
                        })?;
                        selection.runtimes.insert(value);
                    }
                    "--payload" => {
                        i += 1;
                        let value = args.get(i).cloned().ok_or_else(|| {
                            CliExit::Usage("option '--payload' requires a value".to_string())
                        })?;
                        if !value.contains('@') {
                            return Err(CliExit::Usage(format!(
                                "--payload expects <name>@<version>, got '{value}'"
                            )));
                        }
                        selection.payloads.insert(value);
                    }
                    s if s.starts_with("--") => {
                        return Err(CliExit::Usage(format!("unknown cache option '{s}'")));
                    }
                    s => {
                        if tar.is_some() {
                            return Err(CliExit::Usage(format!(
                                "cache {action} takes one tar path ('{s}' is a second)"
                            )));
                        }
                        tar = Some(PathBuf::from(s));
                    }
                }
                i += 1;
            }
            let Some(tar) = tar else {
                return Err(CliExit::Usage(format!(
                    "usage: tebako cache {action} <tar>{}",
                    if action == "export" {
                        " [--runtime <entry>]... [--payload <name>@<version>]..."
                    } else {
                        ""
                    }
                )));
            };
            if action == "export" {
                tebako_cli::store_ops::cache_export(&tar, &selection)?;
            } else {
                if !selection.is_empty() {
                    return Err(CliExit::Usage(
                        "cache import restores the whole carrier — selectors are an export option"
                            .to_string(),
                    ));
                }
                tebako_cli::store_ops::cache_import(&tar)?;
            }
            Ok(())
        }
        other => Err(CliExit::Usage(format!(
            "unknown cache subcommand '{other}'"
        ))),
    }
}

/// The line `tebako press --accept` prints to show exactly what it chose:
/// the engine, entry point, runtime requirement and lockfile the accepted
/// Tebakofile carries (the same facts the press will run with).
fn describe_recipe_choice(loaded: &tebako_cli::recipe::PressRecipe) -> String {
    format!(
        "Accepted Tebakofile: engine {}, entry \"{}\", runtime requirement {}, lockfile {}, runtime profile {}",
        loaded.engine.as_str(),
        loaded.entry,
        loaded
            .requirement
            .as_deref()
            .map(|r| format!("\"{r}\""))
            .unwrap_or_else(|| "not declared".to_string()),
        loaded
            .lockfile
            .as_deref()
            .map(|l| format!("\"{l}\""))
            .unwrap_or_else(|| "none".to_string()),
        loaded
            .runtime_profile
            .map(|p| format!("\"{p}\""))
            .unwrap_or_else(|| "\"full\"".to_string()),
    )
}

/// Hand-rolled press option parsing (Thor's surface: long and short
/// spellings, '--opt=value' and '--opt value').
fn parse_press(args: &[String]) -> Result<PressOptions, CliExit> {
    let mut root: Option<String> = None;
    let mut entrance: Option<String> = None;
    let mut output: Option<String> = None;
    let mut prefix: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut ruby: Option<String> = None;
    let mut mode = PressMode::Lean;
    let mut embed: Option<EmbedSet> = None;
    let mut mode_explicit = false;
    let mut engine_requested: Option<PressEngine> = None;
    let mut recipe_path: Option<PathBuf> = None;
    let mut log_level = "error".to_string();
    let mut image_specs: Vec<String> = Vec::new();
    let mut bootstrap: Option<PathBuf> = None;
    let mut tebako_version = tebako_cli::DEFAULT_TEBAKO_VERSION.to_string();
    let mut tebako_version_explicit = false;
    let mut prefer_local = false;
    let mut devmode = false;
    let mut suite: Option<PathBuf> = None;
    let mut jail: Option<String> = None;
    let mut no_install = false;
    let mut quiet_notices: Option<bool> = None;
    let mut sign: Option<tpkg::settings::SignCli> = None;
    let mut format = tebako_cli::options::PressImageFormat::Limnifs;
    let mut format_explicit = false;
    let mut align_extents = false;
    let mut exclude: Vec<String> = Vec::new();
    let mut compose: Option<PathBuf> = None;
    let mut carry: Option<String> = None;
    let mut share: Option<String> = None;
    let mut emit_recipe: Option<PathBuf> = None;
    let mut accept = false;
    let mut platform: Option<tpkg::Platform> = None;
    let mut sbom = false;
    let mut sbom_runtime: Vec<PathBuf> = Vec::new();
    let mut sbom_stack: Vec<PathBuf> = Vec::new();
    let mut no_sbom_embed = false;
    let mut platform_explicit = false;
    let mut data: Option<String> = None;
    let mut data_mount: Option<String> = None;
    let mut incremental_from: Option<PathBuf> = None;
    let mut delta_out: Option<PathBuf> = None;
    let mut delta_keys = tebako_cli::compliance::SigningKeys::default();
    let mut runtime_profile = tpkg::RuntimeProfile::Full;
    let mut runtime_profile_explicit = false;

    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let (flag, inline_value) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };
        let take_value = |i: &mut usize| -> Result<String, CliExit> {
            if let Some(v) = inline_value.clone() {
                return Ok(v);
            }
            *i += 1;
            args.get(*i)
                .cloned()
                .ok_or_else(|| CliExit::Usage(format!("option '{flag}' requires a value")))
        };
        match flag {
            "-r" | "--root" => root = Some(take_value(&mut i)?),
            "-e" | "--entry-point" | "--entry" => entrance = Some(take_value(&mut i)?),
            "-o" | "--output" => output = Some(take_value(&mut i)?),
            "-p" | "--prefix" => prefix = Some(take_value(&mut i)?),
            "-c" | "--cwd" => cwd = Some(take_value(&mut i)?),
            "-R" | "--Ruby" => ruby = Some(take_value(&mut i)?),
            "-m" | "--mode" => {
                let v = take_value(&mut i)?;
                let (m, warning) = PressMode::parse_named(&v).map_err(CliExit::Usage)?;
                if let Some(w) = warning {
                    eprintln!("tebako: WARNING: {w}");
                }
                mode = m;
                mode_explicit = true;
            }
            "--embed" => {
                let v = take_value(&mut i)?;
                embed = Some(
                    PressMode::parse_embed(&v)
                        .map_err(|e| CliExit::Usage(format!("invalid --embed '{v}': {e}")))?,
                );
            }
            "-l" | "--log-level" => log_level = take_value(&mut i)?,
            "--image" => image_specs.push(take_value(&mut i)?),
            "--bootstrap" => bootstrap = Some(PathBuf::from(take_value(&mut i)?)),
            "--tebako-version" => {
                tebako_version = take_value(&mut i)?;
                tebako_version_explicit = true;
            }
            "--prefer-local" => prefer_local = true,
            "--suite" => suite = Some(PathBuf::from(take_value(&mut i)?)),
            "--jail" => jail = Some(take_value(&mut i)?),
            "--no-install" => no_install = true,
            "--quiet-notices" => quiet_notices = Some(true),
            "--no-quiet-notices" => quiet_notices = Some(false),
            // --sign (the press-local key) or --sign=<keyid> (a secret
            // key from $TEBAKO_HOME/keys); --no-sign is the opt-out
            // (spec 09 §9). A bare --sign never eats the next argument
            // (the tebako-pkg sign command's rule).
            "--sign" => {
                sign = Some(match &inline_value {
                    Some(keyid) => tpkg::settings::SignCli::Keyid(keyid.clone()),
                    None => tpkg::settings::SignCli::PressLocal,
                })
            }
            "--no-sign" => sign = Some(tpkg::settings::SignCli::NoSign),
            "--format" => {
                let v = take_value(&mut i)?;
                format =
                    tebako_cli::options::PressImageFormat::parse(&v).map_err(CliExit::Usage)?;
                format_explicit = true;
            }
            "--align-extents" => align_extents = true,
            "--engine" => {
                let v = take_value(&mut i)?;
                engine_requested = Some(PressEngine::parse(&v).map_err(CliExit::Usage)?);
            }
            // spec 03 §2.11: the runtime env-image profile the payload is
            // pinned to. `full` is the default; `lean` pins the runtime's
            // lean env image (a DISTINCT runtime row — spec 05 §5).
            "--runtime-profile" => {
                let v = take_value(&mut i)?;
                runtime_profile = tpkg::RuntimeProfile::parse(&v).map_err(CliExit::Usage)?;
                runtime_profile_explicit = true;
            }
            "--platform" => {
                let v = take_value(&mut i)?;
                platform = Some(
                    tebako_cli::options::parse_press_platform(&v)
                        .map_err(|e| CliExit::Usage(format!("invalid --platform '{v}': {e}")))?,
                );
                platform_explicit = true;
            }
            // The data-slice press (spec 03 §2.2 kind data, tebako#1454):
            // a bare `.tfs` with a kind-data manifest — no interpreter,
            // no entrypoint.
            "--data" => data = Some(take_value(&mut i)?),
            "--mount" => data_mount = Some(take_value(&mut i)?),
            "--recipe" => recipe_path = Some(PathBuf::from(take_value(&mut i)?)),
            "--accept" => accept = true,
            // --incremental-from <artifact> / --delta-out <dir> (spec 55
            // §5): emit a signed image delta from a previous pressed
            // artifact to the package this press produces.
            "--incremental-from" => incremental_from = Some(PathBuf::from(take_value(&mut i)?)),
            "--delta-out" => delta_out = Some(PathBuf::from(take_value(&mut i)?)),
            "--key" => delta_keys.keyid = Some(take_value(&mut i)?),
            "--key-file" => delta_keys.key_file = Some(PathBuf::from(take_value(&mut i)?)),
            "--pqc-key" => delta_keys.pqc_keyid = Some(take_value(&mut i)?),
            "--pqc-key-file" => delta_keys.pqc_key_file = Some(PathBuf::from(take_value(&mut i)?)),
            "--exclude" => exclude.push(take_value(&mut i)?),
            // --sbom (spec 15 §8c, tebako#1475): the pressed package's
            // composite SBOM — sidecar + embedded /__tpkg__/sbom.cdx.json.
            "--sbom" => sbom = true,
            "--sbom-runtime" => sbom_runtime.push(PathBuf::from(take_value(&mut i)?)),
            "--sbom-stack" => sbom_stack.push(PathBuf::from(take_value(&mut i)?)),
            "--no-sbom-embed" => no_sbom_embed = true,
            "-D" | "--devmode" => devmode = true,
            "--compose" => compose = Some(PathBuf::from(take_value(&mut i)?)),
            "--carry" => carry = Some(take_value(&mut i)?),
            "--share" => share = Some(take_value(&mut i)?),
            // --emit-recipe (the default path) or --emit-recipe=<path>. A
            // bare flag never eats the next argument (the --sign rule).
            "--emit-recipe" => {
                emit_recipe = Some(match &inline_value {
                    Some(path) => PathBuf::from(path),
                    None => PathBuf::new(),
                })
            }
            "-t" | "--tebafile" => {
                let _ = take_value(&mut i)?;
                return Err(CliExit::Usage(
                    ".tebako.yml is not supported by the tebako-rs CLI (pass the options directly)"
                        .to_string(),
                ));
            }
            other => return Err(CliExit::Usage(format!("unknown option '{other}'"))),
        }
        i += 1;
    }

    // spec 20 §10.1: the aligned extents (`--align-extents`) ride the
    // path-index side table, and only a runtime line at or above the
    // floor reads the table — a pre-floor reader refuses an indexed
    // image at mount-open (EINVAL). Refuse the flag by name rather than
    // emit an image the target runtime cannot open.
    if align_extents
        && tpkg::versions::below_floor(&tebako_version, tebako_cli::PATH_INDEX_RUNTIME_FLOOR)
    {
        return Err(CliExit::Usage(format!(
            "--align-extents writes the path-index side table into the image, and runtime line {tebako_version} predates it: a pre-{floor} runtime reader refuses an indexed image at mount-open (EINVAL) — press with --tebako-version {floor} or newer, or drop --align-extents",
            floor = tebako_cli::PATH_INDEX_RUNTIME_FLOOR
        )));
    }

    // --data <dir|file> (spec 03 §2.2 kind data, tebako#1454): the
    // DATA-SLICE press. Its own press shape — the application-press
    // surface (root/entry/engine/stitch/recipe) has no meaning for a
    // slice with no interpreter and no entrypoint, so the combination is
    // a named refusal rather than a silently ignored flag. What a slice
    // press keeps: -o/--output, --format, --exclude, -c/--cwd (the
    // relative-path base) and -l/--log-level.
    if let Some(data_source) = data {
        for (flag, present) in [
            ("-r/--root", root.is_some()),
            ("-e/--entry-point", entrance.is_some()),
            ("-R/--Ruby", ruby.is_some()),
            ("--engine", engine_requested.is_some()),
            ("-m/--mode", mode_explicit),
            ("--embed", embed.is_some()),
            ("--suite", suite.is_some()),
            ("--recipe", recipe_path.is_some()),
            ("--accept", accept),
            ("--emit-recipe", emit_recipe.is_some()),
            ("--compose", compose.is_some()),
            ("--carry", carry.is_some()),
            ("--share", share.is_some()),
            ("--image", !image_specs.is_empty()),
            ("--bootstrap", bootstrap.is_some()),
            ("--tebako-version", tebako_version_explicit),
            ("--platform", platform_explicit),
            ("--jail", jail.is_some()),
            ("--no-install", no_install),
            ("--sign/--no-sign", sign.is_some()),
            (
                "--quiet-notices/--no-quiet-notices",
                quiet_notices.is_some(),
            ),
            ("--prefer-local", prefer_local),
            ("-D/--devmode", devmode),
            (
                "--runtime-profile <non-default>",
                runtime_profile != tpkg::RuntimeProfile::Full,
            ),
        ] {
            if present {
                return Err(CliExit::Usage(format!(
                    "{flag} is an application-press option and does not combine with --data — a data slice has no interpreter, entrypoint, runtime, jail or trailer to stitch"
                )));
            }
        }
        let mount = data_mount.ok_or_else(|| {
            CliExit::Usage(
                "tebako press --data <dir|file> requires --mount <guest-path> (the slice's suggested mount point, e.g. --mount /usr/share/fonts)"
                    .to_string(),
            )
        })?;
        if !mount.starts_with('/') {
            return Err(CliExit::Usage(format!(
                "--mount '{mount}' must be an absolute guest path (e.g. --mount /usr/share/fonts)"
            )));
        }
        let fs_current = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .to_string_lossy()
            .replace('\\', "/");
        return Ok(PressOptions {
            root_arg: String::new(),
            entrance: String::new(),
            output,
            prefix: resolve_prefix(prefix.as_deref()),
            cwd: cwd.map(|c| c.replace('\\', "/")),
            ruby_requested: None,
            engine: PressEngine::Ruby,
            engine_requirement: None,
            expose_name: None,
            mode,
            embed: None,
            log_level,
            image_specs: Vec::new(),
            bootstrap: None,
            tebako_version,
            tebako_version_explicit: false,
            prefer_local: false,
            verbose: verbose_mode(),
            devmode: false,
            fs_current,
            suite: None,
            jail: None,
            no_install: false,
            quiet_notices: None,
            sign: None,
            format,
            exclude,
            align_extents,
            compose: None,
            carry: None,
            share: None,
            mode_explicit,
            emit_recipe: None,
            platform: None,
            runtime_profile: tpkg::RuntimeProfile::Full,
            sbom: false,
            sbom_runtime: Vec::new(),
            sbom_stack: Vec::new(),
            no_sbom_embed: false,
            data: Some(data_source),
            data_mount: Some(mount),
            incremental_from: None,
            delta_out: None,
            delta_keys: Default::default(),
        });
    }

    // spec 55 §5: the incremental press lane is checked BEFORE any heavy
    // work — a delta that cannot be signed must not cost a press.
    if delta_out.is_some() && incremental_from.is_none() {
        return Err(CliExit::Usage(
            "--delta-out names where the image delta lands, but this press carries no --incremental-from <old-artifact> to diff against"
                .to_string(),
        ));
    }
    if incremental_from.is_some() && suite.is_some() {
        return Err(CliExit::Usage(
            "--incremental-from describes one pressed package; a suite press builds one package per entry — drop --suite or --incremental-from"
                .to_string(),
        ));
    }
    let delta_key_named = delta_keys.classical_requested() || delta_keys.pqc_requested();
    if delta_key_named && incremental_from.is_none() {
        return Err(CliExit::Usage(
            "--key/--key-file/--pqc-key/--pqc-key-file sign the image delta that --incremental-from emits; pass --incremental-from <old-artifact>"
                .to_string(),
        ));
    }
    if incremental_from.is_some() && !delta_keys.classical_requested() {
        return Err(CliExit::Usage(
            "--incremental-from emits a signed image delta: pass --key <keyid> or --key-file <path> with a dual-mode (PQC-capable) key, or --pqc-key/--pqc-key-file"
                .to_string(),
        ));
    }

    // The requirement the chosen engine declared in the project manifest
    // (engines.node / requires-python), when one carries it into the
    // payload's manifest and the runtime constraint.
    let mut requirement: Option<String> = None;
    let mut expose_name: Option<String> = None;
    // The recipe-applied fields both `--recipe` and `--accept` feed the
    // press: the accepted Tebakofile is loaded back through the same
    // `recipe::load` the explicit `--recipe` path uses, so the two paths
    // can never diverge.
    let applied_recipe = if accept {
        if recipe_path.is_some() {
            return Err(CliExit::Usage(
                "--accept writes or reuses the local Tebakofile; --recipe names a recipe file — pass one"
                    .to_string(),
            ));
        }
        if suite.is_some() {
            return Err(CliExit::Usage(
                "--accept describes one project press; a suite press carries its own suite document, so the two do not combine"
                    .to_string(),
            ));
        }
        if emit_recipe.is_some() {
            return Err(CliExit::Usage(
                "--accept writes the editable Tebakofile and presses it; --emit-recipe renders the post-press feedstock recipe — pass one"
                    .to_string(),
            ));
        }
        let project_dir = match root.as_deref() {
            Some(r) => PathBuf::from(r),
            None => cwd
                .as_deref()
                .map(PathBuf::from)
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from(".")),
        };
        let candidate = project_dir.join("Tebakofile");
        if candidate.is_file() {
            // An existing Tebakofile is respected and validated: it owns
            // the root, entry and engine, so restating them on the command
            // line is a named refusal (the `--recipe` rule).
            if entrance.is_some() || engine_requested.is_some() {
                return Err(CliExit::Usage(format!(
                    "{} already exists and carries the root, entry point and engine — do not pass -e/--engine with --accept (edit the Tebakofile instead, or remove it to regenerate)",
                    candidate.display()
                )));
            }
            println!("Using existing Tebakofile {}", candidate.display());
            let loaded = tebako_cli::recipe::load(&candidate).map_err(CliExit::Usage)?;
            println!("{}", describe_recipe_choice(&loaded));
            Some(loaded)
        } else {
            let plan = tebako_cli::detect::detect_with_entry(
                &project_dir,
                entrance.as_deref().map(std::path::Path::new),
            )
            .map_err(CliExit::Usage)?;
            let plan_engine = match plan.kind {
                tebako_cli::detect::ProjectKind::Ruby => PressEngine::Ruby,
                tebako_cli::detect::ProjectKind::Node => PressEngine::Node,
                tebako_cli::detect::ProjectKind::Python => PressEngine::Python,
            };
            if let Some(requested) = engine_requested {
                if requested != plan_engine {
                    return Err(CliExit::Usage(format!(
                        "--engine {} conflicts with the detected {} project in {} — a Tebakofile names its own project's engine; pass -e <entry> to resolve a detection ambiguity instead",
                        requested.as_str(),
                        plan.kind.as_str(),
                        project_dir.display()
                    )));
                }
            }
            let text =
                tebako_cli::recipe::init_render(&plan, &candidate).map_err(CliExit::Error)?;
            if let Some(parent) = candidate.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        CliExit::Error(TebakoError::new(
                            format!("cannot create {}: {e}", parent.display()),
                            65,
                        ))
                    })?;
                }
            }
            std::fs::write(&candidate, &text).map_err(|e| {
                CliExit::Error(TebakoError::new(
                    format!("cannot write {}: {e}", candidate.display()),
                    65,
                ))
            })?;
            let loaded = tebako_cli::recipe::load(&candidate).map_err(CliExit::Usage)?;
            println!("Wrote {}", candidate.display());
            println!("{}", describe_recipe_choice(&loaded));
            Some(loaded)
        }
    } else if recipe_path.is_some() {
        // The recipe is the authored press: it carries root, entry and
        // engine, so restating them on the command line is a named
        // refusal rather than a silent precedence rule.
        if suite.is_some() {
            return Err(CliExit::Usage(
                "--recipe describes one project press; a suite press carries its own suite document, so the two do not combine"
                    .to_string(),
            ));
        }
        if root.is_some() || entrance.is_some() || engine_requested.is_some() {
            return Err(CliExit::Usage(
                "--recipe carries the root, entry point and engine — do not pass -r/-e/--engine with it"
                    .to_string(),
            ));
        }
        let path = recipe_path.as_ref().expect("checked above");
        Some(tebako_cli::recipe::load(path).map_err(CliExit::Usage)?)
    } else {
        None
    };
    let recipe_applied = applied_recipe.is_some();
    if let Some(loaded) = applied_recipe {
        root = Some(loaded.root.to_string_lossy().replace('\\', "/"));
        entrance = Some(loaded.entry.replace('\\', "/"));
        engine_requested = Some(loaded.engine);
        requirement = loaded.requirement;
        if !mode_explicit {
            mode = loaded.mode.unwrap_or(mode);
        }
        if !format_explicit {
            format = loaded.format.unwrap_or(format);
        }
        if !runtime_profile_explicit {
            runtime_profile = loaded.runtime_profile.unwrap_or(runtime_profile);
        }
        if !platform_explicit {
            match loaded.platforms.as_slice() {
                [] => {}
                [only] => platform = Some(*only),
                many => {
                    let legs: Vec<&str> = many.iter().map(|p| p.as_triplet()).collect();
                    return Err(CliExit::Usage(format!(
                        "the recipe names {} platforms ({}) — a single press proves one leg; pass --platform <triplet> to pick the leg this machine presses",
                        many.len(),
                        legs.join(", ")
                    )));
                }
            }
        }
        if jail.is_none() {
            jail = loaded.jail;
        }
        if sign.is_none() {
            sign = loaded.sign.map(|signed| {
                if signed {
                    tpkg::settings::SignCli::PressLocal
                } else {
                    tpkg::settings::SignCli::NoSign
                }
            });
        }
        // The recipe's exposed command (shim) name rides the forged
        // manifest's entrypoint AND names the package output when -o is
        // absent (an explicit -o still wins).
        if let Some(name) = loaded.executable {
            if output.is_none() {
                output = Some(loaded.root.join(&name).to_string_lossy().replace('\\', "/"));
            }
            expose_name = Some(name);
        }
    }
    // spec 03 §2.11: the profile rides the pressed payload's L1 manifest,
    // and a suite press writes no per-entry L1 manifest — an explicit
    // non-default profile with --suite is refused by name, never dropped.
    if suite.is_some() && runtime_profile != tpkg::RuntimeProfile::Full {
        return Err(CliExit::Usage(format!(
            "--runtime-profile {} pins the pressed payload's env-image profile (spec 03 §2.11), and a suite press writes no per-entry L1 manifest — press each suite entry individually to pin a profile",
            runtime_profile
        )));
    }
    if !recipe_applied {
        if suite.is_some() {
            // Thor's required-options check, message shape included. A suite
            // carries its own roots/entries, so -r/-e are neither required nor
            // accepted with --suite.
            if root.is_some() || entrance.is_some() {
                return Err(CliExit::Usage(
                    "--root/--entry-point come from the suite file with --suite (do not pass them)"
                        .to_string(),
                ));
            }
        } else {
            // Zero-ceremony press: when either coordinate is absent, detect the
            // project (the Gemfile layout, package.json's bin/main, or
            // pyproject's [project.scripts]) and fill what was omitted. The
            // explicit `-e <entry>` remedy keeps both the project kind and its
            // requirement — it names the entry, never the language. An
            // ambiguous or unsupported project is a NAMED refusal that says
            // what was found and how to be explicit — never a guess.
            let project_dir = match root.as_deref() {
                Some(r) => std::path::PathBuf::from(r),
                None => cwd
                    .as_deref()
                    .map(std::path::PathBuf::from)
                    .or_else(|| std::env::current_dir().ok())
                    .unwrap_or_else(|| std::path::PathBuf::from(".")),
            };
            let engine_is_manifest_backed = matches!(
                engine_requested,
                Some(PressEngine::Node) | Some(PressEngine::Python)
            );
            let manifest_for_engine = match engine_requested {
                Some(PressEngine::Node) => project_dir.join("package.json").is_file(),
                Some(PressEngine::Python) => project_dir.join("pyproject.toml").is_file(),
                _ => false,
            };
            if root.is_none()
                || entrance.is_none()
                || (engine_is_manifest_backed && manifest_for_engine)
            {
                let entry_override = entrance.as_deref().map(std::path::Path::new);
                match tebako_cli::detect::detect_with_entry(&project_dir, entry_override) {
                    Ok(plan) => {
                        let plan_engine = match plan.kind {
                            tebako_cli::detect::ProjectKind::Ruby => PressEngine::Ruby,
                            tebako_cli::detect::ProjectKind::Node => PressEngine::Node,
                            tebako_cli::detect::ProjectKind::Python => PressEngine::Python,
                        };
                        if root.is_none() {
                            root = Some(plan.root.to_string_lossy().into_owned());
                        }
                        if entrance.is_none() {
                            entrance = Some(plan.entry.to_string_lossy().replace('\\', "/"));
                        }
                        if engine_requested.is_none() {
                            engine_requested = Some(plan_engine);
                        }
                        if engine_requested == Some(plan_engine) {
                            requirement = plan.requirement;
                        }
                    }
                    Err(message) => {
                        if root.is_none() || entrance.is_none() {
                            return Err(CliExit::Usage(message));
                        }
                        // Both coordinates were explicit and the manifest does
                        // not parse for the chosen engine: the backend names
                        // its own manifest error when the press reaches it.
                    }
                }
            }
            let mut missing = String::new();
            if root.is_none() {
                missing += " '--root'";
            }
            if entrance.is_none() {
                if !missing.is_empty() {
                    missing += ", ";
                }
                missing += " '--entry-point'";
            }
            if !missing.is_empty() {
                return Err(CliExit::Usage(format!(
                    "No value provided for required options {missing}"
                )));
            }
        }
    }

    let fs_current = std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .to_string_lossy()
        .replace('\\', "/");

    Ok(PressOptions {
        root_arg: root.unwrap_or_default().replace('\\', "/"),
        entrance: entrance.unwrap_or_default().replace('\\', "/"),
        output,
        prefix: resolve_prefix(prefix.as_deref()),
        cwd: cwd.map(|c| c.replace('\\', "/")),
        ruby_requested: ruby,
        engine: engine_requested.unwrap_or(PressEngine::Ruby),
        engine_requirement: requirement,
        expose_name,
        mode,
        embed,
        log_level,
        image_specs,
        bootstrap,
        tebako_version,
        tebako_version_explicit,
        prefer_local,
        verbose: verbose_mode(),
        devmode,
        fs_current,
        suite,
        jail,
        no_install,
        quiet_notices,
        sign,
        format,
        exclude,
        align_extents,
        compose,
        carry,
        share,
        mode_explicit,
        emit_recipe,
        platform,
        sbom,
        sbom_runtime,
        sbom_stack,
        no_sbom_embed,
        data: None,
        data_mount: None,
        incremental_from,
        delta_out,
        delta_keys,
        runtime_profile,
    })
}

/// `tebako profile validate <file.yaml> [--json]` (spec 48 §1).
fn run_profile(args: &[String]) -> Result<(), CliExit> {
    const USAGE_PROFILE: &str = "usage: tebako profile validate <profile.yaml> [--json]";
    let Some(verb) = args.first().map(|a| a.as_str()) else {
        return Err(CliExit::Usage(USAGE_PROFILE.to_string()));
    };
    if verb != "validate" {
        return Err(CliExit::Usage(USAGE_PROFILE.to_string()));
    }
    let mut file: Option<&str> = None;
    let mut json = false;
    for arg in &args[1..] {
        match arg.as_str() {
            "--json" => json = true,
            other if file.is_none() && !other.starts_with('-') => file = Some(other),
            _ => return Err(CliExit::Usage(USAGE_PROFILE.to_string())),
        }
    }
    let Some(file) = file else {
        return Err(CliExit::Usage(USAGE_PROFILE.to_string()));
    };
    let report = tebako_cli::profile::validate(std::path::Path::new(file))?;
    if json {
        let doc = tebako_json::Value::Object(vec![
            (
                "profile_validate_schema".to_string(),
                tebako_json::Value::Number("1".to_string()),
            ),
            ("ok".to_string(), tebako_json::Value::Bool(true)),
            (
                "id".to_string(),
                tebako_json::Value::String(report.id.clone()),
            ),
            (
                "sha256".to_string(),
                tebako_json::Value::String(report.sha256.clone()),
            ),
            (
                "environment".to_string(),
                tebako_json::Value::Number(report.environment.to_string()),
            ),
            ("jail".to_string(), tebako_json::Value::Bool(report.jail)),
            (
                "files".to_string(),
                tebako_json::Value::Number(report.files.to_string()),
            ),
            (
                "ca".to_string(),
                tebako_json::Value::Number(report.ca.to_string()),
            ),
            (
                "anchors".to_string(),
                tebako_json::Value::Number(report.anchors.to_string()),
            ),
            (
                "registries".to_string(),
                tebako_json::Value::Number(report.registries.to_string()),
            ),
            (
                "runtime".to_string(),
                tebako_json::Value::Number(report.runtime.to_string()),
            ),
        ]);
        let mut text = tebako_json::to_string(&doc);
        text.push('\n');
        print!("{text}");
    } else {
        println!("{}", report.summary());
    }
    Ok(())
}

/// `tebako config show [--home <dir>] [--json]` (spec 48 §1).
fn run_config(args: &[String]) -> Result<(), CliExit> {
    const USAGE_CONFIG: &str = "usage: tebako config show [--home <dir>] [--json]";
    let Some(verb) = args.first().map(|a| a.as_str()) else {
        return Err(CliExit::Usage(USAGE_CONFIG.to_string()));
    };
    if verb != "show" {
        return Err(CliExit::Usage(USAGE_CONFIG.to_string()));
    }
    let mut home_arg: Option<String> = None;
    let mut json = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "--home" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    return Err(CliExit::Usage(USAGE_CONFIG.to_string()));
                };
                home_arg = Some(value.clone());
            }
            _ => return Err(CliExit::Usage(USAGE_CONFIG.to_string())),
        }
        i += 1;
    }
    let home = match home_arg {
        Some(dir) => std::path::PathBuf::from(dir),
        None => tebako_home()?,
    };
    let show = tebako_cli::profile::config_show(&home)?;
    if json {
        let mut text = tebako_json::to_string(&show.to_json());
        text.push('\n');
        print!("{text}");
    } else {
        for line in show.lines() {
            println!("{line}");
        }
    }
    Ok(())
}

/// `tebako completion verify <certificate-dir-or-archive> [--anchors <path>]... [--json]`
/// (spec 48 §2) — strictly offline.
fn run_completion(args: &[String]) -> Result<(), CliExit> {
    let Some(verb) = args.first().map(|a| a.as_str()) else {
        return Err(CliExit::Usage(
            "usage: tebako completion verify <certificate-dir-or-archive.tar.gz> [--anchors <path>]... [--json]"
                .to_string(),
        ));
    };
    if verb != "verify" {
        return Err(CliExit::Usage(
            "usage: tebako completion verify <certificate-dir-or-archive.tar.gz> [--anchors <path>]... [--json]"
                .to_string(),
        ));
    }
    tebako_cli::completion::run_verify(&args[1..]).map_err(CliExit::Error)
}
