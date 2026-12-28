//! Named errors for the L3 resolution layer (spec 00 invariant 9: named
//! errors, never silent fallbacks; spec 04 §1: an unparseable reference is
//! a named error listing the classes, never a guess).

use std::fmt;
use std::path::PathBuf;

use crate::reference::Service;

/// The reference classes, spelled out in every [`ReferenceError::UnknownScheme`]
/// message (spec 04 §1 dispatch table, last row; spec 37 §4 adds the
/// explicit-host forms; spec 38 §2 adds the OCI form).
pub const REFERENCE_CLASSES: &str = "tfs:github:owner/repo:version, \
     tfs:gitlab:owner/repo:version, tfs:bb:owner/repo:version, \
     tfs+github://host/owner/repo:version, tfs+gitlab://host/owner/repo:version, \
     tfs+git://host/owner/repo.git[@ref][#path], \
     tfs+oci://host/repo[:tag|@sha256:digest], tfs+https://url, https://url, \
     file:///path (any of them with an optional ?sha256=<64 hex> pin)";

/// Reference syntax errors (spec 04 §1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReferenceError {
    /// The string matches no reference class — rejected, never guessed.
    UnknownScheme { input: String },
    /// A recognized class whose pieces are malformed (empty owner, bad
    /// sha256 pin, non-absolute file path, …).
    Invalid { input: String, reason: String },
    /// An explicit-host reference names a service with no adapter at that
    /// host (spec 37 §4): Bitbucket Data Center is not a host variant of
    /// `tfs:bb:` — its API differs from Bitbucket Cloud's. A named
    /// refusal, never a guess.
    UnsupportedService { input: String },
    /// Any ssh/git@ URL form (spec 37 §4): git over ssh needs the system
    /// ssh binary — forbidden by the no-shell-outs law (spec 00 invariant
    /// 1). Fail closed by name, exit class 65.
    SshTransportUnsupported { input: String },
}

impl fmt::Display for ReferenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReferenceError::UnknownScheme { input } => write!(
                f,
                "unknown reference '{input}': no default service exists; expected one of {REFERENCE_CLASSES}"
            ),
            ReferenceError::Invalid { input, reason } => {
                write!(f, "invalid reference '{input}': {reason}")
            }
            ReferenceError::UnsupportedService { input } => write!(
                f,
                "UnsupportedService: '{input}' — bitbucket data center is not bitbucket cloud; host the registry over tfs+git: or tfs+https:"
            ),
            ReferenceError::SshTransportUnsupported { input } => write!(
                f,
                "SshTransportUnsupported: '{input}' — git over ssh needs the system ssh binary, forbidden by the no-shell-outs law; use a token over https, or file:"
            ),
        }
    }
}

impl std::error::Error for ReferenceError {}

/// The details a yanked/quarantined refusal carries (spec 04 §2, MINOR
/// 13): the row's reason, its advisory ids and the replacement
/// suggestion. Boxed inside [`RegistryError`] to keep the error enum
/// small.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusRefusal {
    pub reason: String,
    pub advisories: Vec<String>,
    pub replacement: Option<String>,
}

/// Registry errors (spec 04 §2): a bad registry *reference*, an
/// unparseable `tpkg-registry.yaml`, or a semantically invalid one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    /// The registry reference matches no registry form — rejected with the
    /// forms listed, never a fallback chain (spec 04 §2: exactly one
    /// location per form).
    BadRef { input: String, reason: String },
    /// The document carries no `schema_version` (spec 18 C8/S46): an
    /// era-1 document — refused by name, never a silent default.
    PreEra,
    /// YAML structural failure (the document does not match the model).
    Yaml { reason: String },
    /// Semantic validation failure (bad schema_version, dangling default,
    /// malformed sha256, …).
    Invalid { reason: String },
    /// spec 04 §2: the selected version row carries
    /// `status: withdrawn` — the publisher YANKED it. Resolvers refuse by
    /// name: never a silent skip, never a fallback to it; release assets
    /// are immutable, so the fix ships as a new version line.
    Withdrawn { payload: String, version: String },
    /// spec 04 §2 (registry MINOR 13): the selected (or only matching)
    /// row carries `status: yanked` — a signed, advisory-backed takedown.
    /// The named refusal carries the reason, the advisory ids and the
    /// replacement suggestion; a forensic override (`TEBAKO_ALLOW_YANKED`)
    /// is the only way past it.
    Yanked {
        payload: String,
        version: String,
        detail: Box<StatusRefusal>,
    },
    /// spec 04 §2 (registry MINOR 13): the row carries `status:
    /// quarantined` — withheld pending investigation. Skipped when a
    /// healthy alternative exists; the only matching row refuses by name.
    Quarantined {
        payload: String,
        version: String,
        detail: Box<StatusRefusal>,
    },
    /// spec 04 §2 (registry MINOR 13): a signed registry (head `signing:`
    /// block present) declares a yanked/quarantined row with no
    /// `status_signature` — fail closed like other signed rows.
    UnsignedStatus {
        payload: String,
        version: String,
        status: &'static str,
    },
    /// spec 04 §2 (registry MINOR 13): the row's `status_signature` does
    /// not verify over the canonical status payload (tampered bytes or a
    /// broken signature).
    InvalidStatusSignature {
        payload: String,
        version: String,
        reason: Box<str>,
    },
    /// spec 04 §2 (registry MINOR 13): the row's `status_signature` does
    /// not verify against the registry's head key, or the declared keyid
    /// is not the signing key's primary.
    UntrustedStatusSignature {
        payload: String,
        version: String,
        reason: Box<str>,
    },
    /// spec 04 §2 / spec 09 §9.1: the registry's declared head signing
    /// key fingerprint disagrees with the pin recorded in the config book
    /// (or the book pins a key the document does not declare).
    RegistryKeyMismatch { declared: String, pinned: String },
    /// spec 04 §2 (registry MINOR 13): `TEBAKO_ALLOW_YANKED` (or another
    /// resolution override) carries a malformed value — fail closed,
    /// never a silent interpretation.
    InvalidOverride { variable: String, value: String },
}

fn refusal_detail(reason: &str, advisories: &[String], replacement: Option<&str>) -> String {
    let advisories = if advisories.is_empty() {
        "none".to_string()
    } else {
        advisories.join(", ")
    };
    format!(
        "reason: {reason}; advisories: {advisories}; replacement: {}; the override TEBAKO_ALLOW_YANKED=1 resolves it only as a loud, journaled forensic bypass",
        replacement.unwrap_or("none")
    )
}

/// The registry reference forms, spelled out in every
/// [`RegistryError::BadRef`] message (spec 04 §2; spec 37 §4 adds the
/// explicit-host forms and the HTTPS registry location).
pub const REGISTRY_REF_FORMS: &str =
    "tfs:<service>:owner/repo (default-branch tpkg-registry.yaml), \
     tfs+<service>://host/owner/repo (default-branch, explicit host), \
     tfs:<service>:owner/repo:version#tpkg-registry.yaml (release artifact), \
     tfs+<service>://host/owner/repo:version#tpkg-registry.yaml (release artifact, explicit host), \
     tfs+git://host/owner/repo.git[@ref]#path, \
     tfs+oci://host/repo[:tag|@sha256:digest] (registry-class artifact), \
     tfs+https://host/path/tpkg-registry.yaml, file:///path/tpkg-registry.yaml";

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegistryError::BadRef { input, reason } => write!(
                f,
                "invalid registry reference '{input}': {reason}; expected one of {REGISTRY_REF_FORMS}"
            ),
            RegistryError::PreEra => write!(
                f,
                "the registry carries no schema_version — a pre-era (era 1) document; republish the registry with a current tebako"
            ),
            RegistryError::Yaml { reason } => {
                write!(f, "cannot parse the registry yaml: {reason}")
            }
            RegistryError::Invalid { reason } => write!(f, "invalid registry: {reason}"),
            RegistryError::Withdrawn { payload, version } => write!(
                f,
                "WithdrawnPayload: '{payload}' version '{version}' is withdrawn (status: withdrawn) — the publisher yanked it; release assets are immutable, so the fix ships as a new version line"
            ),
            RegistryError::Yanked {
                payload,
                version,
                detail,
            } => write!(
                f,
                "YankedPayload: '{payload}' version '{version}' is yanked (status: yanked) — {}",
                refusal_detail(
                    &detail.reason,
                    &detail.advisories,
                    detail.replacement.as_deref()
                )
            ),
            RegistryError::Quarantined {
                payload,
                version,
                detail,
            } => write!(
                f,
                "QuarantinedPayload: '{payload}' version '{version}' is quarantined (status: quarantined) — {}",
                refusal_detail(
                    &detail.reason,
                    &detail.advisories,
                    detail.replacement.as_deref()
                )
            ),
            RegistryError::UnsignedStatus {
                payload,
                version,
                status,
            } => write!(
                f,
                "UnsignedStatusRow: '{payload}' version '{version}' declares status '{status}' on a signed registry (the head signing: block is present) with no status_signature — an unsigned status declaration fails closed"
            ),
            RegistryError::InvalidStatusSignature {
                payload,
                version,
                reason,
            } => write!(
                f,
                "StatusSignatureInvalid: '{payload}' version '{version}' status_signature does not verify over the canonical status payload: {reason}"
            ),
            RegistryError::UntrustedStatusSignature {
                payload,
                version,
                reason,
            } => write!(
                f,
                "StatusSignatureUntrusted: '{payload}' version '{version}' status_signature is not issued by the registry's head signing key: {reason}"
            ),
            RegistryError::RegistryKeyMismatch { declared, pinned } => write!(
                f,
                "RegistryKeyMismatch: the registry declares signing fingerprint {declared} but the config book pins {pinned} — the signer key changed (SignerKeyChanged); refusing"
            ),
            RegistryError::InvalidOverride { variable, value } => write!(
                f,
                "InvalidOverride: {variable}='{value}' is malformed — accepted: 1/true/yes/on (forensic override) or 0/false/no/off (default); refusing"
            ),
        }
    }
}

impl std::error::Error for RegistryError {}

/// Fetch / cache errors (spec 04 §3, spec 05 §4).
#[derive(Debug)]
pub enum ResolveError {
    /// The reference string did not parse.
    Reference(ReferenceError),
    /// The remote object does not exist (HTTP 404 / ENOENT on file://).
    NotFound { origin: String },
    /// A download failed at the transport layer (after retries).
    DownloadFailed { origin: String, reason: String },
    /// The downloaded bytes do not match the pinned/expected digest; the
    /// download was deleted and nothing entered the cache (spec 04 §3).
    Sha256Mismatch {
        origin: String,
        expected: String,
        actual: String,
    },
    /// A service release carries no `.tfs` asset (no `#artifact` given), or
    /// no asset with the requested `#artifact` name (spec 04 §1).
    AssetNotFound {
        service: Service,
        owner: String,
        repo: String,
        version: String,
        /// The `#artifact` selector when one was given.
        artifact: Option<String>,
    },
    /// A service release carries several candidate `.tfs` assets and there
    /// is no rule to pick one (never a guess — the registry's per-platform
    /// entries disambiguate).
    AmbiguousAssets {
        service: Service,
        owner: String,
        repo: String,
        version: String,
        assets: Vec<String>,
    },
    /// The service API answered with something unusable.
    ServiceFailed { service: Service, reason: String },
    /// A fetch was refused (401/403) and the credential book holds no
    /// usable credential for the host (spec 37 §5 — exit class 69).
    /// `registry` is the book alias whose row directed the fetch (None
    /// for an out-of-book fetch), `looked_for` the env var NAME a
    /// matched entry wanted.
    CredentialRequired {
        registry: Option<String>,
        host: String,
        looked_for: Option<String>,
    },
    /// The anonymous release-API enumeration was rate-limited (403/429
    /// carrying the throttle schedule) and the bounded jittered backoff
    /// exhausted (tebako#1113 — exit class 69). The `#artifact` forms
    /// never reach here: they degrade to the tag-name download URL,
    /// which needs no listing. `host` is the service API host that
    /// rate-limited the read, `rounds` the backoff budget that ran out.
    AnonymousRateLimited { host: String, rounds: u32 },
    /// The git adapter failed (clone, ref resolution, blob lookup).
    Git { url: String, reason: String },
    /// The git fetch's network bound fired (spec 04 §3, tebako#1176):
    /// the peer stalled past the per-request budget (a read that never
    /// answered) or the transport's connect bound. Bounded by
    /// construction — the fetch never hangs; it fails by name and is
    /// safe to retry. Exit class 69 (the unavailable class, like every
    /// fetch failure).
    GitFetchTimeout {
        url: String,
        /// `connect` (the transport's own connect bound fired before the
        /// peer answered) or `read` (the per-request total budget cut a
        /// stalled read).
        phase: &'static str,
        /// The per-request budget (seconds) the read phase is bound to.
        budget_secs: u64,
    },
    /// A `tfs+git:` reference without `#path` names a registry repo, not a
    /// payload file (spec 04 §1) — fetching payload bytes needs the path.
    GitPathRequired { url: String },
    /// A `tfs+git:` reference reached a build without the git adapter
    /// (feature `git` off — the size-capped tebako-bootstrap, spec 04 §3):
    /// a named refusal, never a silent skip.
    GitAdapterDisabled { url: String },
    /// A `tfs+oci:` reference reached a build without the OCI adapter
    /// (feature `oci` off — the size-capped tebako-bootstrap, spec 38
    /// §10): the `GitAdapterDisabled` precedent — steer to managed mode.
    OciAdapterDisabled { reference: String },
    /// A non-HTTPS OCI URL off the loopback carve-out (spec 38 §8 — a
    /// token realm spelled plain HTTP to a remote host; there is no
    /// insecure-registry spelling). Exit class 65.
    OciInsecureTransport { url: String },
    /// `TEBAKO_OCI_LOOPBACK_SCHEME` carried a value other than `http` or
    /// `https` (spec 38 §8 — the loopback scheme override is validated,
    /// never guessed). Exit class 65.
    OciLoopbackSchemeInvalid { value: String },
    /// The manifest/tag/repository a `tfs+oci:` reference names is
    /// absent (NAME_UNKNOWN / MANIFEST_UNKNOWN / TAG_INVALID, spec 38
    /// §9). Exit class 69.
    OciManifestNotFound { origin: String },
    /// The blob a `tfs+oci:` manifest names is absent (BLOB_UNKNOWN,
    /// spec 38 §9). Exit class 69.
    OciBlobUnknown { origin: String },
    /// A manifest violates the spec 38 §3 shape law (≠1 layer, a foreign
    /// `artifactType`, a non-canonical config, a missing required
    /// annotation) — never a best-effort read. Exit class 69.
    OciArtifactMalformed { origin: String, reason: String },
    /// A malformed or Basic-only `WWW-Authenticate`, or an unusable
    /// token endpoint (spec 38 §6/§9). Exit class 69.
    OciTokenChallengeInvalid { reason: String },
    /// The challenge realm's host is not the registry host and no book
    /// entry covers the realm host (spec 38 §6 — credentials never leak
    /// across hosts). Exit class 69.
    OciCrossHostAuthRefused {
        registry_host: String,
        realm_host: String,
    },
    /// The docker-config fallback (spec 38 §6 tier 3) was consulted and
    /// the config did not parse — never a silent skip. Exit class 65.
    DockerConfigMalformed { path: PathBuf, reason: String },
    /// A `credHelpers`/`credsStore` entry would answer for the host —
    /// helpers are shell-outs, forbidden by the no-shell-outs law (spec
    /// 38 §6). Exit class 65.
    DockerCredentialHelperUnsupported { host: String, helper: String },
    /// The publish path's write-once law (spec 38 §7): the tag already
    /// stands and names DIFFERENT bytes than this push would place.
    /// Tags are mutable in the OCI model; tebako treats them as
    /// immutable by policy — re-run with a fresh version. Exit class 69.
    OciTagConflict {
        origin: String,
        tag: String,
        existing: String,
        attempted: String,
        /// Marks the §3 signature sibling's shape (tebako#1211): the
        /// advice names the deliberate supersede instead of the
        /// mint-a-new-serial advice that cannot apply to a derived name.
        signature_class: bool,
    },
    /// TEBAKO_OFFLINE is set and the entry is not cached (spec 05 §4:
    /// cache hit or hard error).
    Offline { what: String },
    /// A `packages:` row names the registry that carries it — a
    /// self-cycle (spec 04 §2a's one-hop bound, tebako#1100). A cycle
    /// is a malformation of the chasing document, never a miss. Exit
    /// class 65.
    ChaseCycle { registry: String, row: String },
    /// The per-entry flock was not acquired within the timeout (spec 05 §4:
    /// 120 s with stale-lock hint).
    LockTimeout { lockfile: PathBuf, waited_secs: u64 },
    /// A cache key (name or version) is not path-safe.
    InvalidCacheKey { key: String, reason: String },
    /// `TEBAKO_FETCH_JOBS` / the config's `fetch_jobs` is not a positive
    /// integer (spec 05 §6: a named error, never a silent clamp).
    InvalidFetchJobs { value: String },
    /// A plan item's commit closure failed (spec 05 §6: signature
    /// verification, the store's place ceremony). `reason` is the
    /// caller's complete named message, surfaced verbatim — the caller's
    /// own error channel carries the precise exit-code taxonomy.
    Commit { reason: String },
    /// `PayloadCache::prune` without `all` or `older_than_days` (the same
    /// rule tebako-cli's runtime `Resolver::prune` enforces).
    PruneNeedsSelector,
    /// An I/O failure inside the cache, with operation and path context.
    CacheIo {
        op: &'static str,
        path: PathBuf,
        reason: String,
    },
    /// The registry reference/model layer (spec 04 §2).
    Registry(RegistryError),
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResolveError::Reference(e) => write!(f, "{e}"),
            ResolveError::NotFound { origin } => write!(f, "not found: {origin}"),
            ResolveError::DownloadFailed { origin, reason } => {
                write!(f, "download failed for {origin}: {reason}")
            }
            ResolveError::Sha256Mismatch {
                origin,
                expected,
                actual,
            } => write!(
                f,
                "sha256 mismatch for {origin}: expected {expected}, got {actual}; download deleted, nothing cached"
            ),
            ResolveError::AssetNotFound {
                service,
                owner,
                repo,
                version,
                artifact,
            } => match artifact {
                Some(a) => write!(
                    f,
                    "{} release {owner}/{repo}:{version} carries no asset named '{a}'",
                    service.name()
                ),
                None => write!(
                    f,
                    "{} release {owner}/{repo}:{version} carries no .tfs asset",
                    service.name()
                ),
            },
            ResolveError::AmbiguousAssets {
                service,
                owner,
                repo,
                version,
                assets,
            } => write!(
                f,
                "{} release {owner}/{repo}:{version} carries several .tfs assets ({}); re-run with #name to select one, or resolve a per-platform entry from the registry",
                service.name(),
                assets.join(", ")
            ),
            ResolveError::ServiceFailed { service, reason } => {
                write!(f, "{} API error: {reason}", service.name())
            }
            ResolveError::CredentialRequired {
                registry,
                host,
                looked_for,
            } => {
                let scope = match registry {
                    Some(alias) => format!("registry '{alias}'"),
                    None => format!("host {host}"),
                };
                let env = match looked_for {
                    Some(var) => {
                        format!(" — its credential names the {var} env var, which is not set;")
                    }
                    None => String::new(),
                };
                write!(
                    f,
                    "{host} refused the fetch (401/403) and {scope} has no usable credential{env} register one under `credentials:` in ~/.tebako/config.yaml (CredentialRequired)"
                )
            }
            ResolveError::AnonymousRateLimited { host, rounds } => write!(
                f,
                "{host} rate-limited the anonymous release enumeration (403/429) and the jittered backoff exhausted after {rounds} rounds — the anonymous tier serves 60 requests/h per egress IP and shared-egress machines drain it; set TEBAKO_GITHUB_TOKEN (or GITHUB_TOKEN / GH_TOKEN) for the authenticated tier, or register a `credentials:` entry for {host} in ~/.tebako/config.yaml (AnonymousRateLimited)"
            ),
            ResolveError::Git { url, reason } => write!(f, "git fetch of {url} failed: {reason}"),
            ResolveError::GitFetchTimeout {
                url,
                phase,
                budget_secs,
            } => {
                let bound = match *phase {
                    "connect" => "the transport's connect bound".to_string(),
                    _ => format!("the {budget_secs}s per-request budget"),
                };
                write!(
                    f,
                    "GitFetchTimeout: the git fetch of {url} stalled in the {phase} phase and was cut at {bound} — the peer never answered (or answered too slowly); the fetch is bounded by construction and safe to retry; check the network path to the host"
                )
            }
            ResolveError::GitPathRequired { url } => write!(
                f,
                "tfs+git://{url} names a repository, not a payload: add #path to select the image file"
            ),
            ResolveError::GitAdapterDisabled { url } => write!(
                f,
                "tfs+git://{url} needs the git adapter, which is not compiled into this build: \
                 fetch it in managed mode (tebako install / the shim) or mirror the payload to tfs+https"
            ),
            ResolveError::OciAdapterDisabled { reference } => write!(
                f,
                "OciAdapterDisabled: {reference} needs the OCI adapter, which is not compiled into this build: \
                 fetch it in managed mode (tebako install / the shim) or mirror the payload to tfs+https"
            ),
            ResolveError::OciInsecureTransport { url } => write!(
                f,
                "OciInsecureTransport: the token realm {url} is neither https:// nor a loopback http:// URL — plain-HTTP registries do not exist (spec 38 §8)"
            ),
            ResolveError::OciLoopbackSchemeInvalid { value } => write!(
                f,
                "OciLoopbackSchemeInvalid: TEBAKO_OCI_LOOPBACK_SCHEME='{value}' is malformed — accepted: `http` (the loopback carve-out default) or `https` (TLS on a loopback registry); refusing"
            ),
            ResolveError::OciManifestNotFound { origin } => write!(
                f,
                "OciManifestNotFound: {origin} names no manifest on the registry (repository, tag, or digest unknown)"
            ),
            ResolveError::OciBlobUnknown { origin } => write!(
                f,
                "OciBlobUnknown: the registry does not hold the blob {origin} names"
            ),
            ResolveError::OciArtifactMalformed { origin, reason } => {
                write!(f, "OciArtifactMalformed: {origin}: {reason}")
            }
            ResolveError::OciTokenChallengeInvalid { reason } => {
                write!(f, "OciTokenChallengeInvalid: {reason}")
            }
            ResolveError::OciCrossHostAuthRefused {
                registry_host,
                realm_host,
            } => write!(
                f,
                "OciCrossHostAuthRefused: {registry_host}'s token realm lives on the foreign host {realm_host}, and no tier-2 `credentials:` entry covers {realm_host} — credentials never leak across hosts; add a `host:` entry for {realm_host}"
            ),
            ResolveError::DockerConfigMalformed { path, reason } => write!(
                f,
                "DockerConfigMalformed: cannot parse {}: {reason}",
                path.display()
            ),
            ResolveError::DockerCredentialHelperUnsupported { host, helper } => write!(
                f,
                "DockerCredentialHelperUnsupported: the docker config answers '{host}' through the '{helper}' credential helper — helpers are shell-outs, forbidden by the no-shell-outs law; move the token into a `credentials:` entry's env var in ~/.tebako/config.yaml"
            ),
            ResolveError::OciTagConflict {
                origin,
                tag,
                existing,
                attempted,
                signature_class,
            } => {
                if *signature_class {
                    write!(
                        f,
                        "OciTagConflict: {origin} tag '{tag}' already points at {existing} — pushing {attempted} would move the tag (write-once, spec 38 §7); a same-subject, same-key signature tag is the idempotent skip once its standing attestation verifies, otherwise supersede it deliberately with --re-attest (signature-class tags only) or publish a new version"
                    )
                } else {
                    write!(
                        f,
                        "OciTagConflict: {origin} tag '{tag}' already points at {existing} — pushing {attempted} would move the tag (write-once, spec 38 §7); re-publish of identical bytes is an idempotent skip, otherwise publish a new version or a new tag"
                    )
                }
            }
            ResolveError::Offline { what } => write!(
                f,
                "{what} is not cached and downloads are disabled (TEBAKO_OFFLINE is set)"
            ),
            ResolveError::ChaseCycle { registry, row } => write!(
                f,
                "ChaseCycle: registry '{registry}' carries a packages: row ('{row}') naming itself — a chase cycle is a malformation of the chasing document, never a miss; fix the registry"
            ),
            ResolveError::LockTimeout {
                lockfile,
                waited_secs,
            } => write!(
                f,
                "another process is installing this payload (no lock after {waited_secs}s; lockfile: {} — remove it if the holder crashed)",
                lockfile.display()
            ),
            ResolveError::InvalidCacheKey { key, reason } => {
                write!(f, "invalid cache key '{key}': {reason}")
            }
            ResolveError::InvalidFetchJobs { value } => {
                write!(
                    f,
                    "invalid fetch job count '{value}' (TEBAKO_FETCH_JOBS / fetch_jobs in config.yaml): expected a positive integer"
                )
            }
            ResolveError::Commit { reason } => write!(f, "{reason}"),
            ResolveError::PruneNeedsSelector => {
                write!(f, "prune requires --all or --older-than Nd")
            }
            ResolveError::CacheIo { op, path, reason } => {
                write!(f, "{reason} ({op} {})", path.display())
            }
            ResolveError::Registry(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ResolveError {}

impl From<ReferenceError> for ResolveError {
    fn from(e: ReferenceError) -> Self {
        ResolveError::Reference(e)
    }
}

impl From<RegistryError> for ResolveError {
    fn from(e: RegistryError) -> Self {
        ResolveError::Registry(e)
    }
}
