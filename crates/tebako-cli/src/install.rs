//! `tebako add-registry | list-registries | install | uninstall`
//! (spec 04 §2, spec 16 §3.3 — registry listing + native install,
//! item 1).
//!
//! - **add-registry <ref>** — validates the reference, fetches the
//!   registry once (proving it parses), and appends it to
//!   `~/.tebako/config.yaml` `registries:` (the one authored-config write;
//!   other keys preserved). Shipped config has ZERO registries — explicit
//!   only. A registry carrying `packages:` rows gets its chase probed at
//!   registration (spec 04 §2a, tebako#1100 — the probe reports, never
//!   blocks).
//! - **install <ref | name[@ver]>** — a REFERENCE resolves directly
//!   (download → verify → cache → register shims); a NICKNAME searches
//!   the REGISTERED registries only (zero hits → a named error listing
//!   them plus the add-registry hint; several → AmbiguousRegistries).
//!   A miss in a registry carrying `packages:` rows chases each row's
//!   `registry:` one bounded hop (spec 04 §2a). Version omitted → the
//!   registry default; `@ver` → exactly that. The
//!   host-triplet artifact is selected DECLARATIVELY from the registry
//!   entry (`universal` or `platforms[host]`) — never adapter-side
//!   guessing.
//! - **uninstall <name>** — removes the payload's shims and cache entry;
//!   the trust-anchor digests survive in the audit journal.
//!
//! Trust discipline: the reference's own `?sha256=` pin is verified at
//! the fetch boundary; the registry's per-triplet sha256 is the cache's
//! expected anchor; a registry-carried OpenPGP signature is verified
//! BEFORE anything enters the cache (strict — spec 09 §3), and an
//! unsigned entry is refused when the resolving registry's book entry
//! carries `require_signed: true` (spec 37 §2.2 — the named
//! `UnsignedRegistryPayload`, exit 70) or accepted with the v1-legacy
//! stderr warning + audit journal line (`TEBAKO_REQUIRE_SIGNED=1`
//! hard-fails). Cache hits are
//! trusted per the `.sha256` anchor — never re-verified per run
//! (spec 05 §4). `TEBAKO_OFFLINE=1`: cache hit or the named hard error.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tebako_resolve::plan::{
    execute_plan, CommitReport, FetchItem, FetchPlan, OciClass, StagedArtifact,
};
use tebako_resolve::registry::{
    chase_packages, ChaseReport, PlatformSelection, RegistryPayload, RegistryRef, RegistryVersion,
    SelectionOutcome, SignaturePin, VariantView, VersionRequest,
};
use tebako_resolve::{
    CacheEntry, FetchedPayload, Fetcher, InstallStatus, PayloadCache, Reference, RegistryError,
    ResolveError, Transport,
};
use tebako_shim::config::{self, AddRegistryOutcome};
use tebako_shim::manifest::{self, Manifest, PayloadRecord};
use tebako_shim::namespace;
use tebako_shim::registry_status;

pub use tebako_shim::namespace::ConflictPolicy;
use tebako_shim::runtime::RuntimeResolution;
use tebako_shim::{manage, versions, ShimError};
use tebako_term::set::ProgressSet;
use tpkg::Platform;

use crate::closure_tree::{ClosureTree, NodeState, TreeNode};
use crate::error::TebakoError;
use crate::image_manifest;

// Exit codes: the spec 06 §4 named set (the tebako-cli TebakoError code
// is the process exit code).
const EX_USAGE: i32 = 64;
const EX_TEBAKO_MANIFEST: i32 = 65;
const EX_TEBAKO_UNAVAILABLE: i32 = 69;
const EX_TEBAKO_SHA: i32 = 70;
const EX_TEBAKO_SIGNATURE: i32 = 71;
const EX_TEBAKO_TRUST: i32 = 72;
const EX_TEBAKO_IO: i32 = 74;

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, code)
}

pub(crate) fn map_resolve(e: ResolveError) -> TebakoError {
    let code = match &e {
        ResolveError::Reference(_) | ResolveError::GitPathRequired { .. } => EX_USAGE,
        ResolveError::PruneNeedsSelector => EX_USAGE,
        ResolveError::Sha256Mismatch { .. } => EX_TEBAKO_SHA,
        ResolveError::NotFound { .. }
        | ResolveError::DownloadFailed { .. }
        | ResolveError::AssetNotFound { .. }
        | ResolveError::AmbiguousAssets { .. }
        | ResolveError::ServiceFailed { .. }
        | ResolveError::Git { .. }
        // tebako#1176's bounded git fetch — the unavailable class (69):
        // a stalled peer cut at the per-request budget is a fetch
        // failure, retryable, never a hang.
        | ResolveError::GitFetchTimeout { .. }
        | ResolveError::GitAdapterDisabled { .. }
        | ResolveError::Offline { .. } => EX_TEBAKO_UNAVAILABLE,
        // spec 38 §9's OCI pull failures — the unavailable class (69):
        // the manifest/tag not served, the blob unknown, the artifact
        // shape refused, the token dance unusable, the cross-host realm
        // refusal, the feature-gated adapter — and §7's publish-side
        // write-once refusal (the tag names different bytes).
        ResolveError::OciManifestNotFound { .. }
        | ResolveError::OciBlobUnknown { .. }
        | ResolveError::OciArtifactMalformed { .. }
        | ResolveError::OciTokenChallengeInvalid { .. }
        | ResolveError::OciCrossHostAuthRefused { .. }
        | ResolveError::OciTagConflict { .. }
        | ResolveError::OciAdapterDisabled { .. } => EX_TEBAKO_UNAVAILABLE,
        // spec 38 §9's 65-class OCI failures ride the manifest class with
        // the other usage/manifest errors (the invalid-reference family).
        ResolveError::OciInsecureTransport { .. }
        | ResolveError::OciLoopbackSchemeInvalid { .. }
        | ResolveError::DockerConfigMalformed { .. }
        | ResolveError::DockerCredentialHelperUnsupported { .. } => EX_TEBAKO_MANIFEST,
        // spec 04 §2's status refusals are the availability class (the
        // version is not offered), never a manifest malformation.
        ResolveError::Registry(RegistryError::Withdrawn { .. })
        | ResolveError::Registry(RegistryError::Yanked { .. })
        | ResolveError::Registry(RegistryError::Quarantined { .. }) => EX_TEBAKO_UNAVAILABLE,
        // registry MINOR 13's status-signature classes mirror the signed
        // row's: unsigned on a signed registry 70, invalid signature 71,
        // untrusted/key-mismatched signer 72, malformed override 64.
        ResolveError::Registry(RegistryError::UnsignedStatus { .. }) => EX_TEBAKO_SHA,
        ResolveError::Registry(RegistryError::InvalidStatusSignature { .. }) => EX_TEBAKO_SIGNATURE,
        ResolveError::Registry(RegistryError::UntrustedStatusSignature { .. })
        | ResolveError::Registry(RegistryError::RegistryKeyMismatch { .. }) => EX_TEBAKO_TRUST,
        ResolveError::Registry(RegistryError::InvalidOverride { .. }) => EX_USAGE,
        // spec 37 §5's credential refusal — the unavailable class (69):
        // the message names the registry (or host), the env var looked
        // for, and the `credentials:` steer.
        ResolveError::CredentialRequired { .. } => EX_TEBAKO_UNAVAILABLE,
        // tebako#1113's anonymous rate limit — the unavailable class
        // (69): the message names the host, the exhausted backoff
        // budget, and the authenticated-tier remediation.
        ResolveError::AnonymousRateLimited { .. } => EX_TEBAKO_UNAVAILABLE,
        ResolveError::Registry(_) | ResolveError::InvalidCacheKey { .. } => EX_TEBAKO_MANIFEST,
        // tebako#1100's chase cycle refusal — the manifest class (65): a
        // registry carrying a packages: row that names itself is a
        // malformation, never a miss.
        ResolveError::ChaseCycle { .. } => EX_TEBAKO_MANIFEST,
        ResolveError::InvalidFetchJobs { .. } => EX_TEBAKO_MANIFEST,
        // The commit closures' cancel marker — the caller's error slot
        // carries the precise named error; a bare Commit surfacing here
        // is the install path's own failure class.
        ResolveError::Commit { .. } => EX_TEBAKO_INSTALL,
        ResolveError::LockTimeout { .. } | ResolveError::CacheIo { .. } => EX_TEBAKO_IO,
    };
    TebakoError::new(e.to_string(), code)
}

/// registry MINOR 13's status/override errors carry their own exit class
/// (`RegistryError` alone maps everything to 65): the refusal 69, the
/// status-signature classes 70/71/72, a malformed override 64.
pub(crate) fn map_registry_status(e: RegistryError) -> TebakoError {
    TebakoError::new(
        e.to_string(),
        i32::from(registry_status::registry_error_code(&e)),
    )
}

pub(crate) fn map_shim(e: ShimError) -> TebakoError {
    TebakoError::new(e.message, i32::from(e.code))
}

// ---------------------------------------------------------------------
// add-registry / list-registries
// ---------------------------------------------------------------------

/// `tebako add-registry <ref>` (spec 04 §2): validate the reference,
/// fetch + parse the registry once, then register the canonical ref.
/// Returns the outcome and the fetched registry (for the summary line).
/// Library callers get the unattended consent class — a not-yet-trusted
/// `signing:` block is the named error (tebako#617).
pub fn add_registry(
    home: &Path,
    registry_ref: &str,
) -> Result<(AddRegistryOutcome, tebako_resolve::Registry), TebakoError> {
    add_registry_with(home, registry_ref, &Fetcher::new())
}

/// `tebako add-registry <ref> [--name <alias>] [--require-signed]
/// [--default]` (spec 37 §2): the book-keys form of [`add_registry`],
/// with the `signing:`-block consent channel the CLI resolved from
/// `--expect-fingerprint` and the terminal probe (tebako#617).
pub fn add_registry_opts(
    home: &Path,
    registry_ref: &str,
    opts: &tebako_shim::config::AddRegistryOptions,
    consent: SigningConsent,
) -> Result<(AddRegistryOutcome, tebako_resolve::Registry), TebakoError> {
    add_registry_full(home, registry_ref, opts, consent, &Fetcher::new())
}

/// The transport-injected half of [`add_registry`] (tests).
pub fn add_registry_with<T: Transport>(
    home: &Path,
    registry_ref: &str,
    fetcher: &Fetcher<T>,
) -> Result<(AddRegistryOutcome, tebako_resolve::Registry), TebakoError> {
    add_registry_full(
        home,
        registry_ref,
        &tebako_shim::config::AddRegistryOptions::default(),
        SigningConsent::Unattended,
        fetcher,
    )
}

/// How `tebako add-registry` obtains consent for pinning a registry
/// head `signing:` key (spec 09 §9.1, tebako#617): ask the operator on
/// a terminal, check against an out-of-band expected fingerprint, or
/// refuse unattended (pipes and scripts get the named error naming the
/// flag).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SigningConsent {
    /// Interactive: display the presented fingerprint and ask y/N.
    Prompt,
    /// Non-interactive: consent exactly when the presented fingerprint
    /// matches (case-insensitive; the pin is stored uppercase).
    Expect(String),
    /// No consent channel: a signing block from a not-yet-trusted key
    /// aborts with the named error.
    Unattended,
}

/// A `file://` reference that names a DIRECTORY means the registry
/// document the directory holds: the registry file's name is fixed
/// (`tpkg-registry.yaml`), and a library is a directory by design — the
/// library guide's first command names one that way, so the document is
/// resolved rather than taught.
///
/// Only an existing directory is rewritten. A missing path, a pinned
/// directory (a digest of a directory names nothing), and every non-`file`
/// form return unchanged and keep their own named error at fetch time —
/// no guessing about what the author meant.
fn resolve_registry_directory(r: RegistryRef) -> RegistryRef {
    let path = match &r {
        RegistryRef::File(Reference::File { path, sha256: None }) => path.clone(),
        _ => return r,
    };
    let dir = Path::new(&path);
    if !dir.is_dir() {
        return r;
    }
    let document = tebako_http::file_url(&dir.join("tpkg-registry.yaml"));
    RegistryRef::parse(&document).unwrap_or(r)
}

/// The transport-injected half of [`add_registry_opts`] (tests).
pub fn add_registry_full<T: Transport>(
    home: &Path,
    registry_ref: &str,
    opts: &tebako_shim::config::AddRegistryOptions,
    consent: SigningConsent,
    fetcher: &Fetcher<T>,
) -> Result<(AddRegistryOutcome, tebako_resolve::Registry), TebakoError> {
    let r = resolve_registry_directory(
        RegistryRef::parse(registry_ref).map_err(|e| err(EX_USAGE, e.to_string()))?,
    );
    // spec 06 §5a's wiring rule: the network read renders through
    // tebako-term — a one-shot quiet-gated line (an index read, not an
    // artifact stream — no bar).
    let canonical = r.as_canonical_string();
    tebako_term::set::ProgressSet::stderr().line(&format!("fetching registry {canonical}"));
    let (bytes, oci_manifest) = fetcher
        .fetch_registry_with_oci_digest(&r)
        .map_err(map_resolve)?;
    let text = String::from_utf8(bytes.clone()).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("the registry file is not UTF-8: {e}"),
        )
    })?;
    let registry = tebako_resolve::Registry::from_yaml(&text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("cannot parse the registry: {e}"),
        )
    })?;
    // registry MINOR 13: every status_signature verifies against the
    // head signing key before the registry is added (fail closed).
    registry_status::verify_registry_status_signatures(&registry, None)
        .map_err(map_registry_status)?;
    // tebako#617 (spec 09 §9.1): the head `signing:` block gates the
    // book write — the key must be consistent with its declared
    // fingerprint and either already trusted (embedded root / keyring /
    // an earlier pin) or consented + pinned. The fingerprint rides the
    // book entry so re-adds short-circuit and `tebako keys list` can
    // show the binding. No block → the pre-signing flow unchanged.
    let mut opts = opts.clone();
    opts.signing_fingerprint = match &registry.signing {
        Some(signing) => Some(tofu_signing(home, &canonical, signing, &consent)?),
        None => None,
    };
    let outcome = config::add_registry(home, &canonical, &opts).map_err(map_shim)?;
    // Prime the dispatch-time registry cache with the bytes just fetched
    //: the shim's registry-default link then resolves this
    // remote registry without a second fetch. A prime failure never fails
    // the add — dispatch refreshes on demand; noted, not silent.
    if r.is_remote() {
        if let Err(e) = tebako_shim::regcache::prime_with_oci_digest(
            home,
            &r.as_canonical_string(),
            &bytes,
            oci_manifest.as_deref(),
        ) {
            eprintln!(
                "tebako: note: could not prime the dispatch registry cache: {}",
                e.message
            );
        }
    }
    Ok((outcome, registry))
}

/// The add-registry chase probe (spec 04 §2a, tebako#1100): a registry
/// carrying `packages:` rows gets its chase probed at registration —
/// each row's `registry:` fetched once through the same machinery, the
/// failures named as warnings in the return. The probe never fails the
/// add (a broken chase ref never blocks a registration) and never
/// writes the book; every hop is journaled (`name=-` — the probe is not
/// a payload lookup). Returns (feedstock registries, payload rows,
/// failures as (row ref, reason)).
pub fn chase_probe<T: Transport>(
    home: &Path,
    registry_ref: &str,
    registry: &tebako_resolve::Registry,
    fetcher: &Fetcher<T>,
) -> (usize, usize, Vec<(String, String)>) {
    let primary = RegistryRef::parse(registry_ref)
        .map(resolve_registry_directory)
        .map(|r| r.as_canonical_string())
        .unwrap_or_else(|_| registry_ref.to_string());
    let mut seen: Vec<String> = Vec::new();
    let mut failures = Vec::new();
    for row in &registry.packages {
        let parsed = match RegistryRef::parse(&row.registry) {
            Ok(parsed) => parsed,
            Err(e) => {
                // from_yaml's producer gate refuses unparsable refs, so
                // this is unreachable from a validated registry — the
                // warning arm keeps a hand-built model honest.
                let reason = e.to_string();
                journal(
                    home,
                    &format!(
                        "event=registry-chase primary={primary} chased={} name=- outcome=probe-failed reason={reason}",
                        row.registry
                    ),
                );
                failures.push((row.registry.clone(), reason));
                continue;
            }
        };
        let canonical = parsed.as_canonical_string();
        if seen.iter().any(|s| s == &canonical) {
            continue;
        }
        seen.push(canonical);
        let outcome = match fetcher.resolve_registry(&parsed) {
            Ok(_) => "probe-ok",
            Err(e) => {
                let reason = e.to_string();
                journal(
                    home,
                    &format!(
                        "event=registry-chase primary={primary} chased={} name=- outcome=probe-failed reason={reason}",
                        row.registry
                    ),
                );
                failures.push((row.registry.clone(), reason));
                continue;
            }
        };
        journal(
            home,
            &format!(
                "event=registry-chase primary={primary} chased={} name=- outcome={outcome}",
                row.registry
            ),
        );
    }
    (seen.len(), registry.packages.len(), failures)
}

/// The trust-on-first-use gate of `add_registry` (spec 09 §9.1,
/// tebako#617): the head `signing:` block must be self-consistent (the
/// armored key's own fingerprint IS the declared fingerprint — a
/// mismatch is the registry's malformation, exit 65), then the key must
/// be trusted or consented. Already trusted (embedded root / keyring /
/// an earlier pin) short-circuits silently-to-a-note; otherwise the
/// consent channel decides and the armored key is pinned at
/// `$TEBAKO_HOME/trust/<FINGERPRINT>.pub` with a journal event. Answers
/// the uppercase fingerprint for the book entry. Every refusal happens
/// BEFORE the book write — a declined or unattended add leaves no
/// registry entry and no pin.
fn tofu_signing(
    home: &Path,
    canonical_ref: &str,
    signing: &tebako_resolve::RegistrySigning,
    consent: &SigningConsent,
) -> Result<String, TebakoError> {
    let declared = signing.fingerprint.to_ascii_uppercase();
    let presented =
        tebako_signer::public_key_fingerprint(signing.key.as_bytes()).map_err(|e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "registry '{canonical_ref}' carries a signing block whose public key is unreadable \
                     ({e}) — the registry's self-description is inconsistent; nothing was added\n  \
                     remedy: report this to the registry publisher; the block's key must match its declared fingerprint"
                ),
            )
        })?
        .to_uppercase();
    if presented != declared {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "registry '{canonical_ref}' declares signing fingerprint {declared} but the block's public \
                 key has fingerprint {presented} — the registry's self-description is inconsistent; nothing was added\n  \
                 remedy: report this to the registry publisher; do not trust this registry until the block is fixed"
            ),
        ));
    }
    if tebako_signer::is_trusted(home, &declared).map_err(map_trust_signer)? {
        tebako_term::set::ProgressSet::stderr()
            .line(&format!("registry signing key {declared} already trusted"));
        return Ok(declared);
    }
    match consent {
        SigningConsent::Expect(expected) => {
            let expected = expected.to_ascii_uppercase();
            if expected != presented {
                return Err(err(
                    EX_TEBAKO_TRUST,
                    format!(
                        "registry '{canonical_ref}' presents signing key fingerprint {presented} but \
                         --expect-fingerprint declared {expected} — refusing to add the registry; nothing was pinned\n  \
                         remedy: cross-check the fingerprint against the publisher's out-of-band announcement and retry"
                    ),
                ));
            }
        }
        SigningConsent::Prompt => {
            eprintln!("registry '{canonical_ref}' declares a signing key:");
            eprintln!("  fingerprint: {presented}");
            if let Some(url) = &signing.url {
                eprintln!("  publisher cross-check: {url}");
            }
            eprintln!(
                "  cross-check the fingerprint against the publisher's out-of-band announcement before trusting"
            );
            eprint!("trust this key and pin it for future verifications? [y/N] ");
            let mut answer = String::new();
            std::io::stdin().read_line(&mut answer).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!(
                        "could not read the trust confirmation from stdin ({e}) — nothing was added"
                    ),
                )
            })?;
            if !consent_answered_yes(&answer) {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "registry '{canonical_ref}' was not added: the signing key was not confirmed — nothing was pinned\n  \
                         remedy: re-run with --expect-fingerprint {presented} once you have cross-checked it out of band"
                    ),
                ));
            }
        }
        SigningConsent::Unattended => {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "registry '{canonical_ref}' declares signing key fingerprint {presented}, which is not yet \
                     trusted, and no confirmation channel is available (not an interactive terminal) — nothing was added\n  \
                     remedy: re-run interactively to confirm, or re-run with --expect-fingerprint {presented} after \
                     cross-checking it against the publisher's out-of-band announcement"
                ),
            ));
        }
    }
    match tebako_signer::pin_trusted(home, signing.key.as_bytes()).map_err(map_trust_signer)? {
        tebako_signer::PinOutcome::Pinned(_) => {
            journal(
                home,
                &format!(
                    "event=registry-key-pinned fingerprint={declared} registry={canonical_ref}"
                ),
            );
            tebako_term::set::ProgressSet::stderr()
                .line(&format!("registry signing key pinned: {declared}"));
        }
        tebako_signer::PinOutcome::AlreadyPinned(_) => {
            tebako_term::set::ProgressSet::stderr()
                .line(&format!("registry signing key {declared} already pinned"));
        }
    }
    Ok(declared)
}

/// The trust-store maintenance failures of the add-registry gate:
/// trust-class stays 72, everything else is the io class (74).
fn map_trust_signer(e: tebako_signer::SignerError) -> TebakoError {
    match e {
        tebako_signer::SignerError::Trust(_) => err(EX_TEBAKO_TRUST, e.to_string()),
        other => err(
            EX_TEBAKO_IO,
            format!("could not maintain the trust store: {other}"),
        ),
    }
}

// ---------------------------------------------------------------------
// tebako setup — the official seed (spec 37 §6)
// ---------------------------------------------------------------------

/// The official registry's reference (spec 37 §6). ONLY the setup /
/// installer flow carries this value — no resolution path defaults to
/// it; a from-source `tebako` that never ran setup still ships zero
/// registries. The repo is a CI-generated aggregate; each feedstock's
/// own `tpkg-registry.yaml` stays the authored authority.
pub const OFFICIAL_REGISTRY_REF: &str = "tfs:github:tebako-packages/registry";

/// `tebako setup` (spec 37 §6): seed the official registry entry into
/// the user config — authored, user-visible, user-removable config
/// content (`name: official`, `default: true`). The seed fetches +
/// validates the aggregate and primes the dispatch cache, exactly the
/// `add-registry` path: an unreachable or malformed official registry
/// is the same named error, never a silently-written dead entry.
/// Idempotent — an unchanged seed reports `AlreadyPresent`.
pub fn seed_official_registry(
    home: &Path,
) -> Result<(AddRegistryOutcome, tebako_resolve::Registry), TebakoError> {
    seed_official_registry_with(home, &Fetcher::new())
}

/// The transport-injected half of [`seed_official_registry`] (tests).
pub fn seed_official_registry_with<T: Transport>(
    home: &Path,
    fetcher: &Fetcher<T>,
) -> Result<(AddRegistryOutcome, tebako_resolve::Registry), TebakoError> {
    let opts = tebako_shim::config::AddRegistryOptions {
        name: Some("official".to_string()),
        require_signed: false,
        default: true,
        ..tebako_shim::config::AddRegistryOptions::default()
    };
    add_registry_full(
        home,
        OFFICIAL_REGISTRY_REF,
        &opts,
        // The official registry's signing key is the embedded root —
        // is_trusted short-circuits without a consent channel.
        SigningConsent::Unattended,
        fetcher,
    )
}

/// One `tebako list-registries` row (spec 37 §2): the resolved alias
/// (None when the ref carries no `owner/repo` and no `name:` was
/// authored), the reference, the policy flags, and the dispatch cache's
/// freshness.
#[derive(Debug, Clone)]
pub struct RegistryRow {
    pub alias: Option<String>,
    pub reference: String,
    pub default: bool,
    pub require_signed: bool,
    pub freshness: tebako_shim::regcache::RegistryFreshness,
}

/// `tebako list-registries`: the registered book, in config order.
pub fn list_registries(home: &Path) -> Result<Vec<RegistryRow>, TebakoError> {
    let cfg = config::load_config(home).map_err(map_shim)?;
    let book = cfg.registry_book().map_err(map_shim)?;
    Ok(book
        .into_iter()
        .map(|row| RegistryRow {
            alias: row.alias,
            reference: row.entry.reference().to_string(),
            default: row.entry.default,
            require_signed: row.entry.require_signed,
            freshness: tebako_shim::regcache::freshness(home, row.entry.reference()),
        })
        .collect())
}

/// What `tebako update-registries` did: per-registry outcome
/// of the force-renew of the dispatch-time cache.
#[derive(Debug, Default)]
pub struct UpdateRegistriesOutcome {
    /// Remote registries fetched and (re-)published into the cache.
    pub refreshed: Vec<String>,
    /// `file://` registries (read directly at dispatch — nothing to cache).
    pub local: Vec<String>,
    /// `(ref, error)` pairs that failed to refresh.
    pub failed: Vec<(String, String)>,
}

/// `tebako update-registries`: force-renew every registered registry's
/// dispatch cache. Every ref is attempted; failures are collected, not
/// fatal to the other refs (the CLI maps a non-empty `failed` to a
/// non-zero exit).
pub fn update_registries(home: &Path) -> Result<UpdateRegistriesOutcome, TebakoError> {
    update_registries_with(home, &Fetcher::new())
}

/// The transport-injected half of [`update_registries`] (tests).
pub fn update_registries_with<T: Transport>(
    home: &Path,
    fetcher: &Fetcher<T>,
) -> Result<UpdateRegistriesOutcome, TebakoError> {
    let cfg = config::load_config(home).map_err(map_shim)?;
    let mut out = UpdateRegistriesOutcome::default();
    for entry in &cfg.registries {
        let reg_ref = entry.reference();
        match tebako_shim::regcache::refresh_with(home, reg_ref, fetcher) {
            Ok(tebako_shim::regcache::RefreshOutcome::Refreshed) => {
                out.refreshed.push(reg_ref.to_string())
            }
            Ok(tebako_shim::regcache::RefreshOutcome::LocalSkipped) => {
                out.local.push(reg_ref.to_string())
            }
            Err(e) => out.failed.push((reg_ref.to_string(), e.message)),
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------
// install
// ---------------------------------------------------------------------

/// Which declared commands claim PATH names at install (tebako#1004 §2).
/// The dispatch claim itself is untouched in every arm — `tebako run
/// <name>` reaches the tool regardless; this axis is only the PATH
/// manifestation (the shim link).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ShimSelection {
    /// The manifest's `active` set, minus names the user hid
    /// (`tebako shim hide` — a freed name stays freed across reinstalls).
    #[default]
    Declared,
    /// Exactly these commands. A name the payload never declares, or one
    /// the user hid, is a named usage error — never a dangling link,
    /// never a silent re-claim of a freed name.
    Only(std::collections::BTreeSet<String>),
    /// No PATH claims at all (`--no-shims`).
    Nothing,
}

/// Apply the selection to one payload's declared commands. `declared` is
/// the install's candidate set (the manifest's active dispatchables, or
/// a spawned runtime's exposed commands). Answers (links, notes): the
/// note names a hidden subtraction once, per install (spec 07's "loud
/// note" — a silently narrowed PATH is exactly the #1004 complaint).
fn select_shims(
    home: &Path,
    declared: &[String],
    selection: &ShimSelection,
) -> Result<(Vec<String>, Vec<String>), TebakoError> {
    let hidden = config::load_hidden(home).map_err(map_shim)?;
    match selection {
        ShimSelection::Nothing => Ok((Vec::new(), Vec::new())),
        ShimSelection::Declared => {
            let kept: Vec<String> = declared
                .iter()
                .filter(|c| hidden.contains(*c))
                .cloned()
                .collect();
            let notes = if kept.is_empty() {
                Vec::new()
            } else {
                vec![format!(
                    "kept hidden off PATH: {} (`tebako shim expose <name>` reclaims)",
                    kept.join(", ")
                )]
            };
            Ok((
                declared
                    .iter()
                    .filter(|c| !hidden.contains(*c))
                    .cloned()
                    .collect(),
                notes,
            ))
        }
        ShimSelection::Only(names) => {
            for name in names {
                if !declared.iter().any(|d| d == name) {
                    return Err(err(
                        EX_USAGE,
                        format!(
                            "--only-shims names \"{name}\", which this install does not declare (declared: {})",
                            declared.join(", ")
                        ),
                    ));
                }
                if hidden.contains(name) {
                    return Err(err(
                        EX_USAGE,
                        format!(
                            "--only-shims names \"{name}\", which is hidden — `tebako shim expose {name}` first (the freed name stays freed otherwise)"
                        ),
                    ));
                }
            }
            Ok((names.iter().cloned().collect(), Vec::new()))
        }
    }
}

/// One incoming PATH link claim (spec 07 §1a): the shim name to link,
/// the declared entrypoint it dispatches to, and — for a bare
/// author-marked-primary exposed name — its namespaced alternative (the
/// bare-vs-local warning's suggestion).
#[derive(Debug, Clone)]
pub(crate) struct LinkClaim {
    pub(crate) shim_name: String,
    pub(crate) entry: String,
    pub(crate) namespaced: Option<String>,
}

impl LinkClaim {
    /// Build the active exposure claims of a payload's own entrypoints.
    pub(crate) fn from_manifest(m: &Manifest, active_only: bool) -> Vec<LinkClaim> {
        m.entry_exposures()
            .into_iter()
            .filter(|e| !active_only || e.active)
            .map(|e| LinkClaim {
                shim_name: e.shim_name,
                entry: e.entry,
                namespaced: None,
            })
            .collect()
    }
}

/// The linked shim names and their entrypoints (a claim pair).
type LinkPairs = Vec<(String, String)>;

/// Apply the spec 07 §1a collision matrix to one install's candidate
/// link claims: bare-vs-bare conflicts resolved per `policy` (`--keep` /
/// `--replace` / `--as <name>`, every resolution journaled), the
/// bare-vs-local host probing warning (opt-out `tebako shim hide` +
/// namespaced suggestion), and link-owner records for deterministic
/// dispatch. Namespaced claims never conflict by construction.
pub(crate) fn resolve_install_links(
    home: &Path,
    incoming_payload: &str,
    incoming_version: &str,
    claims: &[LinkClaim],
    policy: &ConflictPolicy,
    env: &BTreeMap<String, String>,
) -> Result<(LinkPairs, Vec<String>), TebakoError> {
    let mut notes: Vec<String> = Vec::new();
    let mut links: LinkPairs = Vec::new();
    let mut renamed: Option<(String, String)> = None;
    let mut skipped_prefix: Option<String> = None;
    for claim in claims {
        let original = claim.shim_name.clone();
        if let Some(prefix) = &skipped_prefix {
            if original.starts_with(&format!("{prefix}.")) {
                notes.push(format!(
                    "shim \"{original}\": skipped with the kept primary namespace \"{prefix}\""
                ));
                continue;
            }
        }
        let mut shim = original.clone();
        if let Some((old, new)) = &renamed {
            if let Some(rest) = original.strip_prefix(&format!("{old}.")) {
                shim = format!("{new}.{rest}");
            }
        }
        if !shim.contains('.') {
            let owners =
                namespace::bare_owners(home, &shim, Some(incoming_payload)).map_err(map_shim)?;
            if !owners.is_empty() {
                match policy {
                    ConflictPolicy::Fail => {
                        return Err(err(
                            EX_TEBAKO_MANIFEST,
                            namespace::conflict_message(
                                &shim,
                                incoming_payload,
                                incoming_version,
                                &owners,
                            ),
                        ));
                    }
                    ConflictPolicy::Keep => {
                        let standing = owners
                            .iter()
                            .map(|o| o.to_string())
                            .collect::<Vec<_>>()
                            .join(", ");
                        notes.push(format!(
                            "shim \"{shim}\": kept the standing owner ({standing}) — payload \"{incoming_payload}\" {incoming_version} was not linked under it"
                        ));
                        journal(
                            home,
                            &format!(
                                "event=shim-conflict-keep name={shim} incoming={incoming_payload} version={incoming_version} standing={standing}"
                            ),
                        );
                        skipped_prefix = Some(shim);
                        continue;
                    }
                    ConflictPolicy::Replace => {
                        let standing = owners
                            .iter()
                            .map(|o| o.to_string())
                            .collect::<Vec<_>>()
                            .join(", ");
                        // A standing user-tier alias loses the name to the
                        // payload's shim (the shim moves, journaled).
                        if owners
                            .iter()
                            .any(|o| matches!(o, namespace::BareOwner::Alias { .. }))
                        {
                            let mut aliases = config::load_aliases(home).map_err(map_shim)?;
                            aliases.remove(&shim);
                            config::save_aliases(home, &aliases).map_err(map_shim)?;
                        }
                        journal(
                            home,
                            &format!(
                                "event=shim-conflict-replace name={shim} incoming={incoming_payload} version={incoming_version} standing={standing}"
                            ),
                        );
                    }
                    ConflictPolicy::As(new_name) => {
                        if renamed.is_some() {
                            return Err(err(
                                EX_USAGE,
                                format!(
                                    "--as resolves one bare-namespace conflict at a time — additional conflict on \"{shim}\" needs its own install invocation"
                                ),
                            ));
                        }
                        namespace::validate_bare_name(new_name, "--as name").map_err(map_shim)?;
                        if new_name == &original {
                            return Err(err(
                                EX_USAGE,
                                format!(
                                    "--as names the same conflicting name \"{new_name}\" — pick another name"
                                ),
                            ));
                        }
                        let mut new_owners =
                            namespace::bare_owners(home, new_name, Some(incoming_payload))
                                .map_err(map_shim)?;
                        if let Some(owner) =
                            namespace::runtime_own_owner(home, new_name).map_err(map_shim)?
                        {
                            new_owners.push(owner);
                        }
                        if claims.iter().any(|c| {
                            &c.shim_name == new_name && c.shim_name.as_str() != original.as_str()
                        }) {
                            new_owners.push(namespace::BareOwner::Alias {
                                target: format!(
                                    "another claim of payload \"{incoming_payload}\" {incoming_version}"
                                ),
                            });
                        }
                        if !new_owners.is_empty() {
                            return Err(err(
                                EX_TEBAKO_MANIFEST,
                                namespace::conflict_message(
                                    new_name,
                                    incoming_payload,
                                    incoming_version,
                                    &new_owners,
                                ),
                            ));
                        }
                        let mut aliases = config::load_aliases(home).map_err(map_shim)?;
                        aliases.insert(
                            new_name.clone(),
                            config::AliasTarget::Payload {
                                payload: incoming_payload.to_string(),
                                entry: claim.entry.clone(),
                            },
                        );
                        config::save_aliases(home, &aliases).map_err(map_shim)?;
                        let standing = owners
                            .iter()
                            .map(|o| o.to_string())
                            .collect::<Vec<_>>()
                            .join(", ");
                        journal(
                            home,
                            &format!(
                                "event=shim-conflict-rename name={shim} as={new_name} incoming={incoming_payload} version={incoming_version} standing={standing}"
                            ),
                        );
                        notes.push(format!(
                            "shim \"{shim}\": renamed to \"{new_name}\" for payload \"{incoming_payload}\" {incoming_version} (standing owner: {standing})"
                        ));
                        renamed = Some((original.clone(), new_name.clone()));
                        shim = new_name.clone();
                    }
                }
            }
        }
        if let Some(note) =
            namespace::local_shadow_note(env, home, &shim, claim.namespaced.as_deref())
        {
            let existing = namespace::host_resolution(env, home, &shim)
                .map(|s| s.existing().display().to_string())
                .unwrap_or_default();
            journal(
                home,
                &format!(
                    "event=payload-shim-shadow payload={incoming_payload} version={incoming_version} command={shim} existing={existing}"
                ),
            );
            notes.push(note);
        }
        if !links.iter().any(|(n, _)| n == &shim) {
            links.push((shim, claim.entry.clone()));
        }
    }
    if !links.is_empty() {
        let mut owners = config::load_link_owners(home).map_err(map_shim)?;
        for (shim, entry) in &links {
            owners.insert(
                shim.clone(),
                config::LinkOwner {
                    payload: incoming_payload.to_string(),
                    version: incoming_version.to_string(),
                    entry: entry.clone(),
                },
            );
        }
        config::save_link_owners(home, &owners).map_err(map_shim)?;
    }
    Ok((links, notes))
}

/// What an install produced.
#[derive(Debug)]
pub struct InstallOutcome {
    pub name: String,
    pub version: String,
    pub status: InstallStatus,
    /// The cached image (`payloads/<name>/<version>.tfs`).
    pub path: PathBuf,
    pub sha256: String,
    /// The registered commands (entrypoints).
    pub commands: Vec<String>,
    /// The shim links created.
    pub shims: Vec<PathBuf>,
    /// The verified signer keyid (16 hex) when the entry was signed.
    pub signer: Option<String>,
    /// Human notes (fallback path convention, manifest/ref mismatches).
    pub notes: Vec<String>,
}

/// Everything needed to place one payload — the two install forms
/// converge on this. `pub(crate)` for the compose press path (spec 23
/// §13): it resolves through the same registry selection, then stops
/// before the install verbs (mirror/shims/materialize are install's,
/// never press's).
pub(crate) struct InstallPlan {
    pub(crate) name: String,
    pub(crate) version: String,
    /// The payload kind (the registry declares it; the ref form assumes
    /// app — its mirror falls back to the entrypoint convention).
    pub(crate) kind: tpkg::PayloadKind,
    pub(crate) reference: Reference,
    /// The row's ordered fallback locators (spec 04 §2, registry MINOR
    /// 10): ordinary references served AFTER `reference` fails, each
    /// attempt held to `expected_sha256` — the row's digest is the only
    /// anchor, so a mirror can only serve those bytes or fail by name.
    /// Empty for the ref form and for rows that declare none.
    pub(crate) mirrors: Vec<Reference>,
    /// The registry per-triplet sha256 anchor (the cache's expected
    /// digest; the reference's own pin is verified at the fetch boundary).
    pub(crate) expected_sha256: Option<String>,
    signature: Option<SignaturePin>,
    /// The additive PQC arm (spec 09 §5b): a declared arm whose
    /// `<asset>.pqc.asc` must fetch and verify over the same bytes as the
    /// classical arm; absent on pre-hybrid rows (classical-only behavior).
    pqc_signature: Option<SignaturePin>,
    /// Spec 37 §2.2: the resolving registry's fail-closed signature
    /// policy — `Some(name)` (the registry's alias, else its reference)
    /// when the book entry demands signed rows; an unsigned row is then
    /// the named `UnsignedRegistryPayload` (exit 70) at the fetch
    /// boundary. `None` = the registry (or the ref form) imposes none.
    require_signed: Option<String>,
    /// Spec 37 §7's origin binding: the resolving registry's canonical
    /// reference, bound onto the cache entry at install (a hit bound
    /// elsewhere is the explicit rebind). `None` for the ref form and
    /// local installs — they bind nothing.
    pub(crate) origin_registry: Option<String>,
    /// Spec 37 §5: the resolving registry's book alias — the tier-1
    /// credential key for every fetch this plan directs (the payload,
    /// its `.asc`). `None` for the ref form (the anonymous scope).
    pub(crate) registry_alias: Option<String>,
    /// Registry-declared entrypoint names (the ref form has none and
    /// falls back to the payload name).
    pub(crate) entrypoints: Vec<String>,
    /// engine + constraint + the optional implementation (spec 28 §8) and
    /// abi line (native-extension payloads, spec 05 §5)
    runtime_requirement: Option<(String, String, Option<String>, Option<String>)>,
    /// Name form: the embedded manifest MUST agree with the registry's
    /// name/version (the registry is the trust source).
    strict_identity: bool,
}

/// `tebako install <ref | name[@ver]>`. `host` overrides the detected
/// host platform (tests); `shim_binary` overrides the dispatcher binary
/// to link (tests; production: $TEBAKO_SHIM_BINARY or the sibling of the
/// tebako binary).
pub fn install(
    home: &Path,
    target: &str,
    host: Option<Platform>,
    shim_binary: Option<&Path>,
) -> Result<InstallOutcome, TebakoError> {
    install_with(home, target, host, shim_binary, &Fetcher::new())
}

/// [`install_selected`] carrying the spec 07 §1a collision policy
/// (`--keep` / `--replace` / `--as <name>`).
pub fn install_selected_with_policy(
    home: &Path,
    target: &str,
    host: Option<Platform>,
    shim_binary: Option<&Path>,
    selection: &ShimSelection,
    policy: &ConflictPolicy,
) -> Result<InstallOutcome, TebakoError> {
    install_with_selection_policy(
        home,
        target,
        host,
        shim_binary,
        selection,
        policy,
        &Fetcher::new(),
    )
}

/// [`install`] carrying the PATH-claim selection (tebako#1004 §2).
pub fn install_selected(
    home: &Path,
    target: &str,
    host: Option<Platform>,
    shim_binary: Option<&Path>,
    selection: &ShimSelection,
) -> Result<InstallOutcome, TebakoError> {
    install_with_selection(home, target, host, shim_binary, selection, &Fetcher::new())
}

/// The transport-injected half of [`install`] (tests).
pub fn install_with<T: Transport + Sync>(
    home: &Path,
    target: &str,
    host: Option<Platform>,
    shim_binary: Option<&Path>,
    fetcher: &Fetcher<T>,
) -> Result<InstallOutcome, TebakoError> {
    install_with_selection_policy(
        home,
        target,
        host,
        shim_binary,
        &ShimSelection::default(),
        &ConflictPolicy::Fail,
        fetcher,
    )
}

/// [`install_with`] with the caller's environment view injected (the
/// bundle stages into a home whose mirror/prefs ride its own env map,
/// never the process environment — the hermetic form).
pub(crate) fn install_with_env<T: Transport + Sync>(
    home: &Path,
    target: &str,
    host: Option<Platform>,
    shim_binary: Option<&Path>,
    fetcher: &Fetcher<T>,
    env: &BTreeMap<String, String>,
) -> Result<InstallOutcome, TebakoError> {
    install_with_selection_env_policy(
        home,
        target,
        host,
        shim_binary,
        &ShimSelection::default(),
        &ConflictPolicy::Fail,
        fetcher,
        env,
    )
}

/// [`install_with`] carrying the PATH-claim selection (tebako#1004 §2):
/// the choice narrows every link site of the install — the payload's own
/// dispatchables, its dependency closure's, and the spawned runtimes'
/// exposed commands.
pub fn install_with_selection<T: Transport + Sync>(
    home: &Path,
    target: &str,
    host: Option<Platform>,
    shim_binary: Option<&Path>,
    selection: &ShimSelection,
    fetcher: &Fetcher<T>,
) -> Result<InstallOutcome, TebakoError> {
    install_with_selection_policy(
        home,
        target,
        host,
        shim_binary,
        selection,
        &ConflictPolicy::Fail,
        fetcher,
    )
}

/// [`install_with_selection`] carrying the spec 07 §1a collision policy.
pub fn install_with_selection_policy<T: Transport + Sync>(
    home: &Path,
    target: &str,
    host: Option<Platform>,
    shim_binary: Option<&Path>,
    selection: &ShimSelection,
    policy: &ConflictPolicy,
    fetcher: &Fetcher<T>,
) -> Result<InstallOutcome, TebakoError> {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    install_with_selection_env_policy(
        home,
        target,
        host,
        shim_binary,
        selection,
        policy,
        fetcher,
        &env,
    )
}

#[allow(clippy::too_many_arguments)]
fn install_with_selection_env_policy<T: Transport + Sync>(
    home: &Path,
    target: &str,
    host: Option<Platform>,
    shim_binary: Option<&Path>,
    selection: &ShimSelection,
    policy: &ConflictPolicy,
    fetcher: &Fetcher<T>,
    env: &BTreeMap<String, String>,
) -> Result<InstallOutcome, TebakoError> {
    let outcome = if looks_like_reference(target) {
        let plan = plan_from_reference(target)?;
        finish_install(
            home,
            fetcher,
            plan,
            shim_binary,
            selection,
            &mut Vec::new(),
            &mut ClosureTree::new(target.to_string()),
            0,
            env,
            policy,
        )
    } else if let Some(erf) = engine_install_target(home, target)? {
        install_engine(home, &erf, shim_binary, selection)
    } else {
        let plan = plan_from_nickname(home, fetcher, target, host, env)?;
        finish_install(
            home,
            fetcher,
            plan,
            shim_binary,
            selection,
            &mut Vec::new(),
            &mut ClosureTree::new(target.to_string()),
            0,
            env,
            policy,
        )
    }?;
    // The store budget's automatic pass (spec 05 §3.2, tebako#1449): a
    // successful install may have crossed `store.max_size`. Best-effort —
    // the install has landed, the budget pass never fails it.
    crate::store_ops::auto_evict(home);
    Ok(outcome)
}

// ---- the engine form (spec 07 §10 — the runtime-own command surface) ----

/// tebako#996: the order PATH puts the shims dir and an existing
/// resolution of the same command in — the note's wording key. The
/// carried path is the existing provider.
#[derive(Debug, PartialEq, Eq)]
enum Shadow {
    /// The shims dir leads the existing resolution — the new shim wins now.
    Shadows(PathBuf),
    /// The existing resolution leads the shims dir — it wins today.
    Trails(PathBuf),
    /// The shims dir is not on PATH at all (install-shell is the fix).
    NotOnPath(PathBuf),
}

/// Where PATH already resolves `command` outside the shims dir, and the
/// order relation. Detection only — the registration's note is the honest
/// surfacing, never a block. The env under test is the caller's captured
/// one (the install's own view), not a live read.
fn existing_resolution(
    env: &BTreeMap<String, String>,
    home: &Path,
    command: &str,
) -> Option<Shadow> {
    let path_var = env
        .get("PATH")
        .or_else(|| env.get("Path"))
        .map(String::as_str)?;
    let shims = home.join("shims");
    let mut shims_rank = None;
    let mut found = None;
    for (rank, dir) in std::env::split_paths(path_var).enumerate() {
        if dir == shims {
            // PATH resolution is first-wins; a duplicated entry keeps its
            // leading rank.
            if shims_rank.is_none() {
                shims_rank = Some(rank);
            }
        } else if found.is_none() {
            found = executable_in(&dir, command).map(|exe| (rank, exe));
        }
        if shims_rank.is_some() && found.is_some() {
            break;
        }
    }
    let (rank, existing) = found?;
    Some(match shims_rank {
        Some(s) if s < rank => Shadow::Shadows(existing),
        Some(_) => Shadow::Trails(existing),
        None => Shadow::NotOnPath(existing),
    })
}

/// `dir`'s executable spelling of `command`, when one stands: on POSIX a
/// regular file with any execute bit; on Windows the exact name first,
/// then each PATHEXT extension (the shell's own resolution order).
#[cfg(unix)]
fn executable_in(dir: &Path, command: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let candidate = dir.join(command);
    let meta = std::fs::metadata(&candidate).ok()?;
    (meta.is_file() && meta.permissions().mode() & 0o111 != 0).then_some(candidate)
}

/// `dir`'s executable spelling of `command`, when one stands: on POSIX a
/// regular file with any execute bit; on Windows the exact name first,
/// then each PATHEXT extension (the shell's own resolution order).
#[cfg(windows)]
fn executable_in(dir: &Path, command: &str) -> Option<PathBuf> {
    let exact = dir.join(command);
    if exact.is_file() {
        return Some(exact);
    }
    let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
    for ext in exts.split(';').filter(|e| !e.is_empty()) {
        let candidate = dir.join(format!("{command}{}", ext.to_ascii_lowercase()));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// The install target's engine-form test (spec 07 §10): a token carrying
/// `:` is unconditionally the engine grammar (a nickname never carries
/// one); a bare engine-shaped token is the engine form when the engine
/// resolves on this machine ([`crate::engine::engine_known`] — a cached
/// runtime, a config preference, a registered registry's `kind: runtime`
/// entry, or the ruby default), else the nickname walk decides. The
/// engine reading WINS the bare token it answers: a payload of the same
/// name stays reachable through its qualified forms (`alias/name`, the
/// references).
fn engine_install_target(
    home: &Path,
    target: &str,
) -> Result<Option<crate::engine::EngineRef>, TebakoError> {
    match crate::engine::parse_engine_ref(target)? {
        Some(erf) if erf.command.is_some() => Ok(Some(erf)),
        Some(erf) if crate::engine::engine_known(home, &erf.engine) => Ok(Some(erf)),
        _ => Ok(None),
    }
}

/// The env image's declared spawn surface: the embedded manifest's
/// runtime entrypoints. Absent manifest → `None` (the bare form still
/// answers — the default entry's name falls back to the engine; the
/// command form is the named error, the expose cross-check's class).
fn runtime_entrypoints(
    image: &Path,
    manifest_text: Option<&str>,
) -> Result<Option<Vec<tpkg::Entrypoint>>, TebakoError> {
    let Some(text) = manifest_text else {
        return Ok(None);
    };
    let manifest = tpkg::PayloadManifest::from_yaml(text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "the embedded manifest of {} does not parse: {e}",
                image.display()
            ),
        )
    })?;
    match &manifest.provides {
        tpkg::Provides::Runtime(rt) => Ok(Some(rt.entrypoints.clone())),
        _ => Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{} is not a runtime payload — the engine surface installs runtime entrypoints only",
                image.display()
            ),
        )),
    }
}

/// The env image's `layout.interpreter` (the wrapper pattern's default
/// entry, spec 29 §2) — a tolerant read of the one key this surface
/// consumes (the grammar's owner is tebako-driver::layout; unknown keys
/// tolerated within the MAJOR, the driver's own read rule).
fn layout_interpreter(text: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct LayoutTip {
        interpreter: Option<String>,
    }
    serde_norway::from_str::<LayoutTip>(text)
        .ok()?
        .interpreter
        .filter(|s| !s.is_empty())
}

/// The collision rule (spec 07 §10): a PAYLOAD-provided name wins over a
/// runtime-own name — an install that would shadow an existing payload
/// claim is refused by name, never a silent shadow.
fn refuse_payload_claim(home: &Path, engine: &str, command: &str) -> Result<(), TebakoError> {
    match tebako_shim::resolve::provider_for_bare_default(home, command).map_err(map_shim)? {
        tebako_shim::resolve::BareProvider::None => Ok(()),
        tebako_shim::resolve::BareProvider::One(payload) => Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "the command \"{command}\" is already provided by the payload \"{payload}\" — the payload surface wins the name (spec 07 §10's collision rule); the {engine} runtime-own shim was not registered"
            ),
        )),
        tebako_shim::resolve::BareProvider::Ambiguous(payloads) => Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "the command \"{command}\" is already provided by the payloads {} — the payload surface wins the name (spec 07 §10's collision rule); the {engine} runtime-own shim was not registered",
                payloads.join(", ")
            ),
        )),
    }
}

/// `tebako install <engine>[:<command>]` (spec 07 §10): pre-stage the
/// engine's runtime into the store (the same store-first resolution every
/// payload's runtime requirement rides — the version chain per engine
/// included), verify the asked command against the env image's declared
/// spawn surface, register the runtime-own shim, and record the claim
/// (the engine class + the wire token — `self` for the bare form) so the
/// dispatcher's list/disable answer the class.
///
/// tebako#996: when PATH already resolves the command OUTSIDE the shims
/// dir, the registration notes the shadow loudly — who provides it today
/// and which way PATH orders the two — never a silent takeover of the
/// user's mise/rbenv/homebrew/system command. Detection only; the note is
/// the honest surfacing, never a block.
fn install_engine(
    home: &Path,
    erf: &crate::engine::EngineRef,
    shim_binary: Option<&Path>,
    selection: &ShimSelection,
) -> Result<InstallOutcome, TebakoError> {
    let ctx = tebako_shim::Ctx {
        home: home.to_path_buf(),
        // A deleted cwd must not kill the install (the dispatch rule).
        cwd: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("/")),
        env: std::env::vars().collect(),
    };
    let engine = erf.engine.as_str();
    // The command form's name is known upfront: a payload claim on it
    // refuses BEFORE any download.
    if let Some(command) = &erf.command {
        refuse_payload_claim(home, engine, command)?;
    }
    // Cache-hit or download — remember which (the outcome's honesty).
    let stood: BTreeSet<PathBuf> = tpkg::runtime_store::scan_cached(home, engine)
        .into_iter()
        .map(|c| c.dir)
        .collect();
    let rt = tebako_shim::runtime_own::engine_resolve(engine, &ctx, true).map_err(map_shim)?;
    let status = if stood.contains(&rt.dir) {
        InstallStatus::Hit
    } else {
        InstallStatus::Installed
    };
    journal(
        home,
        &format!(
            "event=runtime-own-install engine={engine} lang_version={} tebako_version={}",
            rt.lang_version, rt.tebako_version
        ),
    );
    let image = rt
        .image_handoff_path()
        .expect("engine_resolve post-asserts the env image");
    // tebako#843: a LAZY_SEEDING entry has no image file until the seal
    // commits (spec 39 §4), so the manifest read below would fail with
    // ENOENT and surface as the format-mismatch refusal (exit 255) with
    // the pair correctly installed. `tebako install <engine>` is an
    // explicit pre-stage act, so the seal is synchronous here — fill the
    // missing groups and commit, exactly as `tebako cache seal` does.
    if rt.lazy.is_some() {
        let mut prog = tebako_term::Progress::stderr();
        crate::seal_one(&rt, tebako_resolve::cache::offline(), &mut prog)?;
    }
    // The env image's own declarations, read through the install path's
    // FFI seam (the image mounts, never extracts): the spawn surface (the
    // embedded manifest's entrypoints) + the default entry
    // (layout.interpreter).
    let manifest_text = image_manifest::read_embedded_manifest(&image)?;
    let layout_text =
        image_manifest::read_embedded_file(&image, &format!("/{}", tpkg::LAYOUT_IMAGE_PATH))?;
    let declared = runtime_entrypoints(&image, manifest_text.as_deref())?;
    let interpreter = layout_text.as_deref().and_then(layout_interpreter);
    let (command, token) = match &erf.command {
        Some(command) => {
            let entrypoints = declared.as_deref().ok_or_else(|| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "the {engine} runtime image {} carries no embedded manifest — the command form cannot be verified against the runtime's declared spawn surface",
                        image.display()
                    ),
                )
            })?;
            if !entrypoints.iter().any(|e| &e.name == command) {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "the {engine} runtime {} declares no entrypoint \"{command}\" (declared: {}) — the command form names one of the declared set",
                        rt.lang_version,
                        entrypoints
                            .iter()
                            .map(|e| e.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                ));
            }
            (command.clone(), command.clone())
        }
        None => {
            // The default entry's name: the declared entrypoint whose
            // path IS the interpreter (java/node/bun), else the engine
            // name itself (the linked pattern — ruby).
            let name = interpreter
                .as_deref()
                .zip(declared.as_deref())
                .and_then(|(interp, entrypoints)| entrypoints.iter().find(|e| e.path == interp))
                .map(|e| e.name.clone())
                .unwrap_or_else(|| engine.to_string());
            (name, "self".to_string())
        }
    };
    // The derived name's collision check (the bare form's name is known
    // only now).
    if erf.command.is_none() {
        refuse_payload_claim(home, engine, &command)?;
    }
    // tebako#1004 §2: the selection gates the PATH claim only — the
    // runtime-own record (dispatch bookkeeping) stands regardless, so
    // `tebako run <command>` works after a --no-shims install.
    let (claim, selection_notes) = select_shims(home, std::slice::from_ref(&command), selection)?;
    for note in selection_notes {
        journal(
            home,
            &format!("event=shim-selection engine={engine} note={note}"),
        );
    }
    // A stale runtime-own claim of ours is replaced silently — link_shims'
    // displacement note is for the payload-wins direction only.
    tebako_shim::runtime_own::remove(home, &command).map_err(map_shim)?;
    let (links, mut notes) = if claim.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        let binary = resolve_shim_binary(shim_binary)?;
        manage::link_shims(home, &binary, std::slice::from_ref(&command)).map_err(map_shim)?
    };
    tebako_shim::runtime_own::record(home, &command, engine, &token).map_err(map_shim)?;
    if !claim.is_empty() {
        journal(
            home,
            &format!("event=runtime-own-shim command={command} engine={engine} entry={token}"),
        );
    }
    // tebako#996: name the shadow the registration casts, if one stands
    // (meaningful only when the link actually landed).
    let shadow = if claim.is_empty() {
        None
    } else {
        existing_resolution(&ctx.env, home, &command)
    };
    if let Some(shadow) = shadow {
        let (relation, existing) = match &shadow {
            Shadow::Shadows(existing) => ("shadows", existing),
            Shadow::Trails(existing) => ("trails", existing),
            Shadow::NotOnPath(existing) => ("not-on-path", existing),
        };
        journal(
            home,
            &format!(
                "event=runtime-own-shadow command={command} relation={relation} existing={}",
                existing.display()
            ),
        );
        notes.push(match shadow {
            Shadow::Shadows(existing) => format!(
                "\"{command}\" is already provided by {} — the tebako shim shadows it (the shims dir leads your PATH). `tebako uninstall {command}` removes the claim",
                existing.display()
            ),
            Shadow::Trails(existing) => format!(
                "\"{command}\" is already provided by {}, which wins today (the shims dir trails your PATH); a shell setup that prepends the shims dir flips the shadow to the tebako shim",
                existing.display()
            ),
            Shadow::NotOnPath(existing) => format!(
                "\"{command}\" is already provided by {}; the shims dir is not on your PATH yet — `tebako install-shell` prepends it, and then the tebako shim shadows {}",
                existing.display(),
                existing.display()
            ),
        });
    }
    Ok(InstallOutcome {
        name: engine.to_string(),
        version: rt.lang_version.clone(),
        status,
        path: rt.dir.clone(),
        sha256: String::new(),
        commands: vec![command],
        shims: links,
        signer: None,
        notes,
    })
}

/// A reference carries a scheme; a nickname never does.
fn looks_like_reference(target: &str) -> bool {
    target.contains("://") || target.starts_with("tfs:")
}

// ---- the local-package form ----------------------------

/// The exit code for a refused or impossible package install (spec 06 §4).
const EX_TEBAKO_INSTALL: i32 = 76;

/// True when `path` is a pressed tebako package (a readable tpkg
/// trailer) — the local-install discriminator (sniff the trailer, never
/// guess by extension).
pub fn is_tpkg_package(path: &Path) -> bool {
    std::fs::File::open(path)
        .map(|mut f| tpkg::read_from(&mut f).is_ok())
        .unwrap_or(false)
}

/// One installed slice of a local package.
#[derive(Debug)]
pub struct LocalInstalled {
    pub name: String,
    pub version: String,
    pub status: InstallStatus,
    pub path: PathBuf,
    pub sha256: String,
    pub commands: Vec<String>,
}

/// The local-package install report (a package may carry several payload
/// slices).
#[derive(Debug)]
pub struct LocalInstallOutcome {
    pub installed: Vec<LocalInstalled>,
    pub shims: Vec<PathBuf>,
    pub notes: Vec<String>,
}

/// `tebako install <path>`: install every payload slice
/// of a local pressed package (fat or lean) into the store. Trust
/// anchors: the signed trailer's per-slot digest for v2 packages, the
/// computed digest for unsigned ones — exactly the run's own
/// enforcement strength, never upgraded (spec 06 §3's honesty).
/// Shims link only when explicitly asked (`--shims`) — a one-off
/// install never claims PATH names (the owner rule).
pub fn install_local(
    home: &Path,
    path: &Path,
    link_shims: bool,
    shim_binary: Option<&Path>,
) -> Result<LocalInstallOutcome, TebakoError> {
    install_local_with_policy(home, path, link_shims, shim_binary, &ConflictPolicy::Fail)
}

/// [`install_local`] carrying the spec 07 §1a collision policy.
pub fn install_local_with_policy(
    home: &Path,
    path: &Path,
    link_shims: bool,
    shim_binary: Option<&Path>,
    policy: &ConflictPolicy,
) -> Result<LocalInstallOutcome, TebakoError> {
    let mut f = std::fs::File::open(path)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot open {}: {e}", path.display())))?;
    let m = tpkg::read_from(&mut f).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "corrupt tebako manifest trailer in {} ({})",
                path.display(),
                tpkg::strerror(e.code())
            ),
        )
    })?;
    if m.package_flags & tpkg::TPKG_FLAG_NO_INSTALL != 0 {
        return Err(err(
            EX_TEBAKO_INSTALL,
            format!(
                "{} was built non-installable (TPKG_FLAG_NO_INSTALL — the publisher froze it); it runs standalone",
                path.display()
            ),
        ));
    }
    let abs = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    // The two-slot era (spec 19 §6.1 / spec 23 §13): the lock's runtime
    // artifacts (exe / env image / windows dll) are not payload slices —
    // they seed the runtime cache on first run, never the payload store.
    let pm = m.package_manifest().map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "invalid package manifest (extension block type 2) in {}: {e}",
                path.display()
            ),
        )
    })?;
    let runtime_slots: BTreeSet<usize> = pm
        .and_then(|pm| pm.lock)
        .and_then(|lock| lock.runtime)
        .map(|runtime| {
            [&runtime.exe, &runtime.image, &runtime.dll]
                .into_iter()
                .flatten()
                .map(|a| a.slot as usize)
                .collect()
        })
        .unwrap_or_default();
    let cache = PayloadCache::with_root(home);
    let mut outcome = LocalInstallOutcome {
        installed: Vec::new(),
        shims: Vec::new(),
        notes: Vec::new(),
    };
    // The staging dir must be unique per CALL, not per clock tick: macOS's
    // SystemTime granularity is coarse enough that two parallel callers
    // land on the same nanosecond, and a shared slot-0.tfs let one
    // package's bytes masquerade as another's (the identity came from the
    // embedded manifest of whichever extract wrote last). tempfile gives
    // a guaranteed-unique dir and removes it on drop.
    let tmp_root = tempfile::tempdir()
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot create a staging dir: {e}")))?;
    let result = (|| {
        for (i, slot) in m.slots.iter().enumerate() {
            if slot.format_id == tpkg::TPKG_FORMAT_RUNTIME {
                outcome.notes.push(
                    "the runtime slot is not store-installed; it resolves into the runtime cache on first run (unchanged)"
                        .to_string(),
                );
                continue;
            }
            if runtime_slots.contains(&i) {
                outcome.notes.push(
                    "the carried runtime artifacts seed the runtime cache on first run — not store-installed"
                        .to_string(),
                );
                continue;
            }
            let slice = install_local_slot(
                home,
                &cache,
                &abs,
                &m,
                i,
                slot,
                tmp_root.path(),
                &mut outcome.notes,
            )?;
            outcome.installed.push(slice);
        }
        Ok::<(), TebakoError>(())
    })();
    result?;

    // Shims: an explicit ask only.
    if link_shims {
        let env: BTreeMap<String, String> = std::env::vars().collect();
        let slices: Vec<(String, String)> = outcome
            .installed
            .iter()
            .map(|s| (s.name.clone(), s.version.clone()))
            .collect();
        let mut all_links: LinkPairs = Vec::new();
        for (name, version) in &slices {
            let record = manifest::payload_record(home, name, version);
            let m = Manifest::load(&record.manifest_mirror).map_err(map_shim)?;
            let claims = LinkClaim::from_manifest(&m, true);
            let names: Vec<String> = claims.iter().map(|c| c.shim_name.clone()).collect();
            let (selected, notes) = select_shims(home, &names, &ShimSelection::Declared)?;
            outcome.notes.extend(notes);
            let selected_claims: Vec<LinkClaim> = claims
                .into_iter()
                .filter(|c| selected.iter().any(|n| n == &c.shim_name))
                .collect();
            if selected_claims.is_empty() {
                continue;
            }
            let (links, notes) =
                resolve_install_links(home, name, version, &selected_claims, policy, &env)?;
            outcome.notes.extend(notes);
            for link in links {
                if !all_links.iter().any(|(n, _)| n == &link.0) {
                    all_links.push(link);
                }
            }
        }
        if !all_links.is_empty() {
            let commands: Vec<String> = all_links.iter().map(|(n, _)| n.clone()).collect();
            let binary = resolve_shim_binary(shim_binary)?;
            let (shims, shim_notes) =
                manage::link_shims(home, &binary, &commands).map_err(map_shim)?;
            outcome.shims = shims;
            outcome.notes.extend(shim_notes);
        }
    }
    // The store budget's automatic pass (spec 05 §3.2, tebako#1449).
    crate::store_ops::auto_evict(home);
    Ok(outcome)
}

#[allow(clippy::too_many_arguments)]
fn install_local_slot(
    home: &Path,
    cache: &PayloadCache,
    abs_pkg: &Path,
    m: &tpkg::Manifest,
    index: usize,
    slot: &tpkg::Slot,
    tmp_root: &Path,
    notes: &mut Vec<String>,
) -> Result<LocalInstalled, TebakoError> {
    // 1. the slot bytes, out of the package
    let tmp = tmp_root.join(format!("slot-{index}.tfs"));
    extract_file_region(abs_pkg, slot.offset, slot.size, &tmp)?;

    // 2. identity from the embedded manifest (authoritative, spec 03 §1)
    let text = image_manifest::read_embedded_manifest(&tmp)?.ok_or_else(|| {
        err(
            EX_TEBAKO_INSTALL,
            format!(
                "slot {index} of {} carries no embedded manifest (/__tpkg__/manifest.yaml) — cannot derive the payload identity; press the payload with a manifest",
                abs_pkg.display()
            ),
        )
    })?;
    let embedded = tpkg::PayloadManifest::from_yaml(&text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "the embedded manifest of slot {index} in {} does not parse: {e}",
                abs_pkg.display()
            ),
        )
    })?;
    let name = embedded.identity.name.clone();
    let version = embedded.identity.version.clone();
    manifest::check_path_component("payload name", &name).map_err(map_shim)?;
    manifest::check_path_component("payload version", &version).map_err(map_shim)?;

    // 3. the trust anchor
    let computed = sha256_file(&tmp)?;
    let (expected, signed_by) = match &m.v2 {
        Some(v2) => (
            v2.slot_digest(index).map(|d| hex_lower(d)),
            Some(v2.signer_keyid_hex()),
        ),
        None => (None, None),
    };

    // 4. the drift rule: same name+version → same content skips
    // silently; DIFFERENT content never overwrites (loud note, doctor
    // surfaces it). The Hit still reports the mirror's commands — an
    // explicit --shims after a plain install must link, not no-op.
    if let Some(entry) = cache.get(&name, &version).map_err(map_resolve)? {
        if entry.sha256.eq_ignore_ascii_case(&computed) {
            notes.push(format!(
                "{name} {version} is already installed ({}); skipping",
                entry.path.display()
            ));
        } else {
            notes.push(format!(
                "WARNING: {name} {version} is already installed with DIFFERENT content\n  installed: {}\n  this package: {}\n  keeping the installed one — inspect with `tebako doctor`",
                entry.sha256, computed
            ));
        }
        let record: PayloadRecord = manifest::payload_record(home, &name, &version);
        let commands = Manifest::load(&record.manifest_mirror)
            .map(|m| {
                m.entry_exposures()
                    .into_iter()
                    .filter(|e| e.active)
                    .map(|e| e.shim_name)
                    .collect()
            })
            .unwrap_or_default();
        return Ok(LocalInstalled {
            name,
            version,
            status: InstallStatus::Hit,
            path: entry.path,
            sha256: entry.sha256,
            commands,
        });
    }

    // 5. install into the store (provenance rides the origin marker)
    let origin = match &signed_by {
        Some(keyid) => format!(
            "payload={} slot={index} signed_by={keyid}",
            abs_pkg.display()
        ),
        None => format!("payload={} slot={index}", abs_pkg.display()),
    };
    let bytes = std::fs::read(&tmp)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read {}: {e}", tmp.display())))?;
    let sha_for_closure = computed.clone();
    let (entry, status) = cache
        .install(&name, &version, expected.as_deref(), || {
            Ok(FetchedPayload {
                bytes,
                origin: origin.clone(),
                sha256: sha_for_closure,
            })
        })
        .map_err(map_resolve)?;

    // 6. the manifest mirror (the embedded manifest IS the authoritative
    // record — spec 03 §4 tier 1)
    let mirror = Manifest::from_payload_manifest(embedded);
    let record: PayloadRecord = manifest::payload_record(home, &name, &version);
    mirror.save(&record.manifest_mirror).map_err(map_shim)?;
    let commands: Vec<String> = mirror
        .entry_exposures()
        .into_iter()
        .filter(|e| e.active)
        .map(|e| e.shim_name)
        .collect();

    journal(
        home,
        &format!(
            "event=payload-installed name={name} version={version} sha256={} origin={origin}",
            entry.sha256
        ),
    );
    Ok(LocalInstalled {
        name,
        version,
        status,
        path: entry.path,
        sha256: entry.sha256,
        commands,
    })
}

fn extract_file_region(src: &Path, offset: u64, size: u64, dst: &Path) -> Result<(), TebakoError> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let mut f = std::fs::File::open(src)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot open {}: {e}", src.display())))?;
    f.seek(SeekFrom::Start(offset))
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot seek {}: {e}", src.display())))?;
    let mut limited = f.take(size);
    let mut out = std::fs::File::create(dst).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", dst.display()),
        )
    })?;
    std::io::copy(&mut limited, &mut out).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot extract to {}: {e}", dst.display()),
        )
    })?;
    out.flush()
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot write {}: {e}", dst.display())))
}

fn sha256_file(path: &Path) -> Result<String, TebakoError> {
    use sha2::Digest as _;
    let mut f = std::fs::File::open(path)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot open {}: {e}", path.display())))?;
    let mut h = sha2::Sha256::new();
    std::io::copy(&mut f, &mut h)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot hash {}: {e}", path.display())))?;
    Ok(hex_lower(&h.finalize()))
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---- the ref form -----------------------------------------------------

fn plan_from_reference(target: &str) -> Result<InstallPlan, TebakoError> {
    let reference = Reference::parse(target).map_err(|e| err(EX_USAGE, e.to_string()))?;
    // A pressed package (an executable with a tpkg trailer) is not a
    // payload slice: refuse it by name BEFORE any fetch or cache write —
    // the whole-package form installs by path (`tebako install ./pkg`),
    // never through a reference (tebako#736).
    if let Reference::File { path, .. } = &reference {
        let local = Path::new(path);
        if local.is_file() && is_tpkg_package(local) {
            return Err(err(
                EX_TEBAKO_INSTALL,
                format!(
                    "{path} is a pressed tebako package (an executable with a package trailer), not a payload slice — install it by path: tebako install {path}"
                ),
            ));
        }
    }
    let (name, version) = reference_identity(&reference)?;
    manifest::check_path_component("payload name", &name).map_err(map_shim)?;
    manifest::check_path_component("version", &version).map_err(map_shim)?;
    Ok(InstallPlan {
        name,
        version,
        kind: tpkg::PayloadKind::App,
        reference,
        mirrors: Vec::new(),
        expected_sha256: None,
        signature: None,
        pqc_signature: None,
        require_signed: None,
        origin_registry: None,
        registry_alias: None,
        entrypoints: Vec::new(),
        runtime_requirement: None,
        strict_identity: false,
    })
}

/// Where a direct reference gets its `<name>/<version>` cache key from.
/// Service releases name both; git refs name the version via `@ref`;
/// verbatim https/file artifacts are content-addressed by their pin
/// (spec 16 §3.3's `?sha256=` form).
fn reference_identity(reference: &Reference) -> Result<(String, String), TebakoError> {
    match reference {
        Reference::Service { repo, version, .. } => Ok((repo.clone(), version.clone())),
        Reference::Git {
            url,
            git_ref: Some(r),
            ..
        } => Ok((stem_of(url), r.clone())),
        Reference::Git { url, .. } => Err(err(
            EX_USAGE,
            format!(
                "tfs+git://{url} names a repository, not a versioned payload — add @<ref> (and #path when the repo holds several images)"
            ),
        )),
        Reference::Https { url, sha256 } => Ok((
            stem_of(url),
            pinned_version(url, sha256.as_deref())?,
        )),
        Reference::File { path, sha256 } => Ok((
            stem_of(path),
            pinned_version(path, sha256.as_deref())?,
        )),
        Reference::Oci {
            repo,
            tag,
            digest,
            sha256,
            ..
        } => Ok((
            stem_of(repo),
            match (tag, digest, sha256) {
                (Some(tag), _, _) => tag.clone(),
                (_, Some(digest), _) => digest.clone(),
                _ => pinned_version(&reference.to_string(), sha256.as_deref())?,
            },
        )),
    }
}

/// `<stem>[.tfs]` of the last path segment (query already excluded for
/// https urls by the parser, stripped here for safety).
fn stem_of(path_or_url: &str) -> String {
    let base = path_or_url.rsplit('/').next().unwrap_or(path_or_url);
    let base = base.split('?').next().unwrap_or(base);
    let base = base.strip_suffix(".git").unwrap_or(base);
    base.strip_suffix(".tfs").unwrap_or(base).to_string()
}

/// The content address of a verbatim artifact: the `?sha256=` pin IS the
/// version (spec 16 §3.3's example form). Unpinned https/file references
/// carry no version at all — a named error, never a guess.
fn pinned_version(origin: &str, sha256: Option<&str>) -> Result<String, TebakoError> {
    sha256.map(str::to_string).ok_or_else(|| {
        err(
            EX_USAGE,
            format!(
                "{origin} carries no version — pin it (?sha256=<64 hex>, its content address), or install it through a registry (tebako add-registry <ref>)"
            ),
        )
    })
}

// ---- the nickname form --------------------------------------------------

fn parse_nickname(target: &str) -> Result<(Option<String>, String, Option<String>), TebakoError> {
    // The qualified form (spec 37 §3): `alias/name[@version]` scopes
    // resolution to the one registry whose alias is `alias`. Payload
    // names never contain '/', so a single leading segment is
    // unambiguously the scope.
    let (scope, rest) = match target.split_once('/') {
        Some((alias, name)) if !alias.is_empty() && !name.is_empty() && !name.contains('/') => {
            if !tebako_shim::config::valid_registry_alias(alias) {
                return Err(err(
                    EX_USAGE,
                    format!(
                        "invalid registry alias in '{target}' — the alias grammar is [a-z][a-z0-9-]* (spec 37 §2)"
                    ),
                ));
            }
            (Some(alias.to_string()), name)
        }
        Some(_) => {
            return Err(err(
                EX_USAGE,
                format!(
                    "invalid qualified name '{target}' — the form is <alias>/<name>[@<version>] with one '/'"
                ),
            ));
        }
        None => (None, target),
    };
    let (name, version) = match rest.split_once('@') {
        Some((n, v)) => (n.to_string(), Some(v.to_string())),
        None => (rest.to_string(), None),
    };
    manifest::check_path_component("payload name", &name).map_err(map_shim)?;
    if name.contains(':') {
        return Err(err(
            EX_USAGE,
            format!("'{target}' is neither a reference (tfs:…, tfs+…, https://…, file://…) nor a payload name"),
        ));
    }
    if let Some(v) = &version {
        manifest::check_path_component("version", v).map_err(map_shim)?;
        if v.contains(':') {
            return Err(err(
                EX_USAGE,
                format!("invalid version in '{target}' — the form is <name>@<version>"),
            ));
        }
    }
    Ok((scope, name, version))
}

/// Search the REGISTERED registries for the payload, select version +
/// host entry, and build the plan (spec 04 §2, spec 16 §3.3 — nicknames
/// are EXPLICIT ONLY: zero defaults, zero global namespaces).
fn plan_from_nickname<T: Transport>(
    home: &Path,
    fetcher: &Fetcher<T>,
    target: &str,
    host: Option<Platform>,
    env: &BTreeMap<String, String>,
) -> Result<InstallPlan, TebakoError> {
    let (scope, name, version_req) = parse_nickname(target)?;
    let (mut found, chases) = find_in_registries(home, fetcher, &name, scope.as_deref())?;
    match found.len() {
        0 => {
            let registries = registered_registries_listing(home)?;
            let chased = chased_listing(&chases);
            let chased = if chased.is_empty() {
                chased
            } else {
                format!("\n{chased}")
            };
            Err(err(
                EX_TEBAKO_MANIFEST,
                match &scope {
                    Some(alias) => format!(
                        "registry '{alias}' carries no payload named '{name}'\n  registered registries:\n{registries}{chased}"
                    ),
                    None => format!(
                        "no registered registry carries a payload named '{name}'\n  registered registries:\n{registries}{chased}\n  register one with: tebako add-registry <ref>"
                    ),
                },
            ))
        }
        1 => {
            let hit = found.pop().expect("len == 1 checked");
            plan_from_registry_entry(&hit, version_req.as_deref(), host, home, env)
        }
        n => Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "payload '{name}' is listed by {n} registered registries (AmbiguousRegistries):\n{}\n  disambiguate with the full reference: tebako install tfs:<service>:owner/repo:version[#artifact]",
                found
                    .iter()
                    .map(hit_listing)
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
        )),
    }
}

/// One hit's line in the AmbiguousRegistries listing — a chased hit
/// names both the registered registry and the packages: row it came
/// through (spec 04 §2a). pub(crate): compose and spawn render the
/// same listing.
pub(crate) fn hit_listing(hit: &RegistryHit) -> String {
    match &hit.chased {
        Some(chased) => format!("    - {} (via {chased})", hit.reference),
        None => format!("    - {}", hit.reference),
    }
}

/// One registered registry's hit for a payload name: the row, the
/// registry's canonical reference, the book entry's policy (spec 37
/// §2.2 — `require_signed` carries the name the policy errors render:
/// the alias when the entry has one, else the reference), the book
/// entry's computed alias (spec 37 §5's tier-1 credential key), and the
/// book entry's channel declaration (spec 38 §11 — `channel: oci`
/// routes rows through their `oci:` mirror field).
pub(crate) struct RegistryHit {
    pub(crate) reference: String,
    pub(crate) require_signed: Option<String>,
    pub(crate) alias: Option<String>,
    pub(crate) channel_oci: bool,
    /// tebako#1100 (spec 04 §2a): `Some(chased ref)` when the hit came
    /// through the chase — the packages: row's registry reference.
    /// `reference` stays the REGISTERED registry: the book entry's
    /// policy and spec 37 §7's origin binding record the registered
    /// registry, never the chased one.
    pub(crate) chased: Option<String>,
    pub(crate) payload: RegistryPayload,
}

/// Every registered registry carrying `name` — the one search both the
/// nickname form and dependency edges run (spec 04 §2: the registered
/// set is the whole namespace). `scope` (spec 37 §3's qualified form)
/// narrows the set to the one registry the alias names; an unknown
/// alias is `UnknownRegistryAlias`.
///
/// A miss in a registry carrying `packages:` rows runs the chase (spec
/// 04 §2a, tebako#1100): each row's `registry:` ref resolves exactly one
/// bounded hop through the same fetcher, and a chased hit joins the
/// found set with `chased` set — the book entry's policy and the origin
/// binding still ride the REGISTERED registry. The returned reports (one
/// per chasing registry) feed the miss errors' chased listing; every
/// hop is journaled by the chase itself.
/// The chase reports of one [`find_in_registries`] walk: (the chasing
/// registry's canonical reference, its report) per registered registry
/// that chased (spec 04 §2a) — the miss errors' chased-listing input.
pub(crate) type ChaseReports = Vec<(String, ChaseReport)>;

pub(crate) fn find_in_registries<T: Transport>(
    home: &Path,
    fetcher: &Fetcher<T>,
    name: &str,
    scope: Option<&str>,
) -> Result<(Vec<RegistryHit>, ChaseReports), TebakoError> {
    let cfg = config::load_config(home).map_err(map_shim)?;
    // Spec 37 §7's origin binding: an UNSCOPED search for a payload whose
    // installed versions are bound consults the origin registry set only
    // — a same-named row anywhere else is never a silent upgrade (the
    // confusion attack priority-based ecosystems leak). The qualified
    // form (scope = Some) is the explicit switch act and bypasses the
    // binding; the rebind lands in `finish_install`'s marker rewrite.
    let bound = if scope.is_none() {
        PayloadCache::with_root(home).bound_registries(name)
    } else {
        Vec::new()
    };
    let mut found = Vec::new();
    let mut chases = Vec::new();
    for row in cfg.registry_book_scoped(scope).map_err(map_shim)? {
        let reg_ref = row.entry.reference();
        if !bound.is_empty() && !bound.iter().any(|b| b == reg_ref) {
            continue;
        }
        let r = RegistryRef::parse(reg_ref).map_err(|e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!("registered registry '{reg_ref}' is invalid: {e}"),
            )
        })?;
        // Spec 41 §10's signed index mirror: when the book entry carries
        // `mirror_index:` (or TEBAKO_MIRROR selects one), the mirror is
        // tried first (a fast, cacheable enumeration surface); an outage
        // falls back to the registry's own ref, while a tamper/replay is
        // named in the journal and on stderr before the fallback.
        let registry = match crate::registry_index::mirror_base_for(row.entry) {
            Some(base) => match crate::registry_index::resolve_registry_via_mirror(
                home,
                fetcher,
                &base,
                reg_ref,
                row.entry.require_signed,
                row.entry.signing_fingerprint.as_deref(),
            ) {
                Ok((_bytes, registry)) => {
                    journal(
                        home,
                        &format!("event=index-mirror-resolved registry={reg_ref} mirror={base}"),
                    );
                    registry
                }
                Err(mirror_err) => {
                    let first_line = mirror_err.message.lines().next().unwrap_or("").to_string();
                    journal(
                        home,
                        &format!(
                            "event=index-mirror-refused registry={reg_ref} mirror={base} code={} reason={first_line}",
                            mirror_err.code
                        ),
                    );
                    eprintln!(
                        "tebako: note: the index mirror for {reg_ref} was not used: {first_line}"
                    );
                    match fetcher.resolve_registry(&r) {
                        Ok(registry) => {
                            journal(
                                home,
                                &format!(
                                    "event=index-mirror-fallback registry={reg_ref} source=primary"
                                ),
                            );
                            registry
                        }
                        Err(primary_err) => {
                            let primary = map_resolve(primary_err);
                            return Err(err(
                                primary.code,
                                format!(
                                    "{}; the index mirror {base} also failed: {}",
                                    primary.message, mirror_err.message
                                ),
                            ));
                        }
                    }
                }
            },
            None => fetcher.resolve_registry(&r).map_err(map_resolve)?,
        };
        // registry MINOR 13: a signed registry's status declarations
        // verify against the head key (and the book's pin) before any
        // row is used — fail closed like every signed row.
        registry_status::verify_registry_status_signatures(
            &registry,
            row.entry.signing_fingerprint.as_deref(),
        )
        .map_err(map_registry_status)?;
        let policy = || {
            row.entry
                .require_signed
                .then(|| row.alias.clone().unwrap_or_else(|| reg_ref.to_string()))
        };
        if let Some(payload) = registry.payload(name) {
            found.push(RegistryHit {
                reference: reg_ref.to_string(),
                require_signed: policy(),
                alias: row.alias.clone(),
                channel_oci: row.entry.channel == Some(config::BookChannel::Oci),
                chased: None,
                payload: payload.clone(),
            });
            continue;
        }
        if registry.packages.is_empty() {
            continue;
        }
        // The chase (spec 04 §2a): hop failures are soft inside the
        // report; a self-naming row is the hard ChaseCycle refusal.
        let report = chase_packages(reg_ref, &registry, name, |chased_ref| {
            let parsed = RegistryRef::parse(chased_ref).map_err(|e| e.to_string())?;
            let chased = fetcher
                .resolve_registry(&parsed)
                .map_err(|e| e.to_string())?;
            // A chased document's status declarations verify the same way
            // (its own head key; the book pin binds the registered ref).
            registry_status::verify_registry_status_signatures(&chased, None)
                .map_err(|e| e.to_string())?;
            Ok(chased)
        })
        .map_err(map_resolve)?;
        for line in report.journal_lines(reg_ref, name) {
            journal(home, &line);
        }
        for (chased_ref, payload) in report.hits() {
            found.push(RegistryHit {
                reference: reg_ref.to_string(),
                require_signed: policy(),
                alias: row.alias.clone(),
                channel_oci: row.entry.channel == Some(config::BookChannel::Oci),
                chased: Some(chased_ref.to_string()),
                payload: payload.clone(),
            });
        }
        chases.push((reg_ref.to_string(), report));
    }
    Ok((found, chases))
}

/// The chased registries' listing for the not-found errors (spec 04
/// §2a): every registry the chase probed, grouped under the registered
/// registry that chased it, each failed hop with its reason. Empty when
/// no registered registry carried `packages:` rows.
pub(crate) fn chased_listing(chases: &ChaseReports) -> String {
    let mut lines = Vec::new();
    for (primary, report) in chases {
        if report.is_empty() {
            continue;
        }
        lines.push(format!("  chased from {primary}:"));
        lines.push(report.chased_listing());
    }
    lines.join("\n")
}

/// The registered-registries listing for the not-found errors (spec 37
/// §2.1: the `default:` entry renders first, config order otherwise).
fn registered_registries_listing(home: &Path) -> Result<String, TebakoError> {
    let cfg = config::load_config(home).map_err(map_shim)?;
    Ok(if cfg.registries.is_empty() {
        "    (none)".to_string()
    } else {
        let mut refs: Vec<&str> = cfg.registries.iter().map(|e| e.reference()).collect();
        refs.sort_by_key(|r| {
            !cfg.registries
                .iter()
                .any(|e| e.default && e.reference() == *r)
        });
        refs.iter()
            .map(|r| format!("    - {r}"))
            .collect::<Vec<_>>()
            .join("\n")
    })
}

/// The plan for one `requires:` edge (spec 03 §2.3): the edge's
/// constraint — not the registry default — selects the version, newest
/// satisfying. The consumer's identity heads the errors so the user
/// knows which payload declared the edge. `scope` is the edge's
/// optional `registry:` pin (spec 37 §3): the registry walk narrows to
/// the one book entry the alias names.
#[allow(clippy::too_many_arguments)]
fn plan_from_dependency_edge<T: Transport>(
    home: &Path,
    fetcher: &Fetcher<T>,
    consumer: &Manifest,
    kind: &str,
    name: &str,
    constraint: &tpkg::Constraint,
    scope: Option<&str>,
    env: &BTreeMap<String, String>,
) -> Result<InstallPlan, TebakoError> {
    let (mut found, chases) = find_in_registries(home, fetcher, name, scope)?;
    let declares = || {
        format!(
            "{} {} requires {kind} {name} ({constraint})",
            consumer.name(),
            consumer.version()
        )
    };
    match found.len() {
        0 => {
            let registries = registered_registries_listing(home)?;
            let chased = chased_listing(&chases);
            let chased = if chased.is_empty() {
                chased
            } else {
                format!("\n{chased}")
            };
            Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{} but no registered registry carries it\n  registered registries:\n{registries}{chased}\n  register one with: tebako add-registry <ref>",
                    declares()
                ),
            ))
        }
        1 => {
            let hit = found.pop().expect("len == 1 checked");
            // registry MINOR 13: status-aware selection — yanked and
            // quarantined rows are skipped when a healthy alternative
            // satisfies the edge; the plan builder below applies the
            // override policy and the named refusal.
            let selection = hit
                .payload
                .select_version(VersionRequest::Constraint(constraint.as_str()));
            let version = match selection.outcome {
                SelectionOutcome::Healthy(row)
                | SelectionOutcome::Withdrawn(row)
                | SelectionOutcome::Blocked(row) => row.version.clone(),
                SelectionOutcome::None => {
                    return Err(err(
                        EX_TEBAKO_MANIFEST,
                        format!(
                            "{} but registry {} offers no satisfying version (available: {})",
                            declares(),
                            hit.reference,
                            hit.payload
                                .versions
                                .iter()
                                .map(|v| v.version.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    ))
                }
            };
            for skipped in &selection.skipped {
                eprintln!(
                    "{}",
                    registry_status::skip_note(&hit.payload.name, skipped, &version)
                );
            }
            for line in registry_status::skip_lines(&hit.reference, &hit.payload.name, &selection.skipped) {
                journal(home, &line);
            }
            plan_from_registry_entry(&hit, Some(&version), None, home, env)
        }
        n => Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{} and it is listed by {n} registered registries (AmbiguousRegistries):\n{}\n  install the dependency explicitly first: tebako install {name}@<version>",
                declares(),
                found
                    .iter()
                    .map(hit_listing)
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
        )),
    }
}

/// The plan for one registry hit: the SELECTED version row resolves to
/// the payload reference + the per-triplet sha anchor, and the hit's
/// book policy (spec 37 §2.2) rides the plan to the fetch boundary.
pub(crate) fn plan_from_registry_entry(
    hit: &RegistryHit,
    version_req: Option<&str>,
    host: Option<Platform>,
    home: &Path,
    env: &BTreeMap<String, String>,
) -> Result<InstallPlan, TebakoError> {
    let reg_ref = &hit.reference;
    let payload = &hit.payload;
    let name = &payload.name;
    let available = || {
        payload
            .versions
            .iter()
            .map(|v| v.version.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let allow_yanked = registry_status::allow_yanked_map(env).map_err(map_registry_status)?;
    let request = match version_req {
        Some(v) => VersionRequest::Exact(v),
        None => VersionRequest::Any,
    };
    let selection = payload.select_version(request);
    let (entry, skipped, bypass): (&RegistryVersion, Vec<&RegistryVersion>, bool) =
        match selection.outcome {
            SelectionOutcome::None => {
                return Err(match version_req {
                    Some(v) => err(
                        EX_TEBAKO_MANIFEST,
                        format!(
                            "registry {reg_ref} has no version '{v}' of '{name}' — available: {}",
                            available()
                        ),
                    ),
                    None => err(
                        EX_TEBAKO_MANIFEST,
                        format!(
                            "registry {reg_ref} pins no default for '{name}' — pick a version: tebako install {name}@<version> (available: {})",
                            available()
                        ),
                    ),
                })
            }
            SelectionOutcome::Healthy(row) => (row, selection.skipped, false),
            SelectionOutcome::Withdrawn(row) => {
                for line in registry_status::refusal_lines(reg_ref, name, row) {
                    journal(home, &line);
                }
                return Err(err(
                    EX_TEBAKO_UNAVAILABLE,
                    RegistryError::Withdrawn {
                        payload: name.clone(),
                        version: row.version.clone(),
                    }
                    .to_string(),
                ));
            }
            SelectionOutcome::Blocked(row) => {
                if allow_yanked {
                    eprintln!("{}", registry_status::bypass_warning(name, row));
                    journal(home, &registry_status::bypass_line(reg_ref, name, row));
                    (row, selection.skipped, true)
                } else {
                    for line in registry_status::refusal_lines(reg_ref, name, row) {
                        journal(home, &line);
                    }
                    return Err(map_registry_status(
                        row.refusal_error(name)
                            .expect("a blocked row carries a refusal"),
                    ));
                }
            }
        };
    for skipped_row in &skipped {
        eprintln!(
            "{}",
            registry_status::skip_note(name, skipped_row, &entry.version)
        );
    }
    for line in registry_status::skip_lines(reg_ref, name, &skipped) {
        journal(home, &line);
    }
    let _ = bypass;

    // tebako#672: a `kind: runtime` entry is never payload-store
    // installable — runtimes resolve through the runtime cache (an app's
    // runtime_requirement, or an explicit `tebako use --runtime`), never
    // through `tebako install`. Refuse BEFORE any download, naming the
    // remedy.
    if payload.kind == tpkg::PayloadKind::Runtime {
        let use_form = match payload.engine.as_deref() {
            Some(engine) => format!("tebako use --runtime {engine}@<langver>[:<tebako>]"),
            None => "tebako use --runtime <engine>@<langver>[:<tebako>]".to_string(),
        };
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "'{name}' is a runtime (kind: runtime) — runtimes resolve via the runtime cache, not the payload store (RuntimeKindNotInstallable): install the app that needs it (`tebako install <app>` — its runtime_requirement resolves the runtime), or pin the runtime with `{use_form}`"
            ),
        ));
    }

    // The declarative host-triplet selection (spec 04 §2), scoped to the
    // no-selector variant pick (spec 28 §4 rule 1): the payload's declared
    // default_variant, else the newest requirement line.
    let view = entry
        .resolve_variant(payload.default_variant.as_deref())
        .map_err(|e| err(EX_TEBAKO_MANIFEST, e.to_string()))?;
    let host = match host {
        Some(h) => h,
        None => host_platform()?,
    };
    let (reference, expected_sha256, mirrors) =
        resolve_row_reference(reg_ref, payload, entry, &view, host, hit.channel_oci)?;

    Ok(InstallPlan {
        name: name.clone(),
        version: entry.version.clone(),
        kind: payload.kind,
        reference,
        mirrors,
        expected_sha256,
        signature: entry.signature.clone(),
        pqc_signature: entry.pqc_signature.clone(),
        require_signed: hit.require_signed.clone(),
        origin_registry: Some(hit.reference.clone()),
        registry_alias: hit.alias.clone(),
        entrypoints: entry.entrypoints.clone(),
        runtime_requirement: view.runtime_requirement.map(|r| {
            (
                r.engine.clone(),
                r.constraint.clone(),
                r.implementation.clone(),
                r.abi.clone(),
            )
        }),
        strict_identity: true,
    })
}

/// The reference a registry row resolves to for `host` — the ONE row
/// resolver `tebako install` and `tebako registry doctor` share
/// (spec 04 §2's host selection, spec 38 §11's declared OCI channel,
/// tebako#711's per-row shard ref). Returns the reference, the row's
/// sha256 pin, and the row's ordered fallback locators (spec 04 §2,
/// MINOR 10); the universal arm pins only through the ref's `?sha256=`,
/// which the producer gate requires when the arm declares mirrors.
pub(crate) fn resolve_row_reference(
    reg_ref: &str,
    payload: &RegistryPayload,
    entry: &RegistryVersion,
    view: &VariantView<'_>,
    host: Platform,
    channel_oci: bool,
) -> Result<(Reference, Option<String>, Vec<Reference>), TebakoError> {
    let name = &payload.name;
    let reference = Reference::parse(&entry.release.r#ref)
        .map_err(|e| err(EX_TEBAKO_MANIFEST, e.to_string()))?;
    Ok(match view.select(host) {
        Some(PlatformSelection::Universal) => {
            if channel_oci {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "registry {reg_ref} declares channel: oci but its row for {name} {} is universal — the `oci:` mirror exists per-triplet only (spec 38 §7); the channel declaration cannot resolve this row",
                        entry.version
                    ),
                ));
            }
            let mirrors = parse_mirrors(reg_ref, name, &entry.version, entry.mirrors.as_deref())?;
            (reference, None, mirrors)
        }
        Some(PlatformSelection::Selected {
            artifact,
            sha256,
            oci,
            release: row_release,
            mirrors: row_mirrors,
            // The platform-ABI line (MINOR 11) is the runtime download
            // pick's exclusion key (tebako-shim's walk) — the payload
            // install path never filters on it.
            abi: _,
        }) => {
            if channel_oci {
                // spec 38 §11: the channel is DECLARED, never probed —
                // the row's `oci:` field resolves; a row lacking one is
                // a named error naming the row (fail-closed, never a
                // fallback to the primary release.ref). The sha256 pin
                // binds both channels (a mirror serving different bytes
                // is a 70).
                let Some(locator) = oci else {
                    return Err(err(
                        EX_TEBAKO_MANIFEST,
                        format!(
                            "registry {reg_ref} declares channel: oci but its row for {name} {} [{host}] carries no `oci:` locator (spec 38 §11) — publish the row's mirror field or drop the channel declaration; never a silent fallback to release.ref",
                            entry.version
                        ),
                    ));
                };
                let reference = Reference::parse(locator)
                    .map_err(|e| err(EX_TEBAKO_MANIFEST, e.to_string()))?;
                let mirrors = parse_mirrors(reg_ref, name, &entry.version, row_mirrors)?;
                (reference, Some(sha256.to_string()), mirrors)
            } else {
                // tebako#711 (registry MINOR 6): the row's additive
                // `release.ref` names the shard tag carrying THIS row's
                // bytes when a version line unions per-platform shard
                // releases — it wins over the version-level ref (the asc
                // derivation rides plan.reference, so shard-local
                // signatures follow automatically).
                let mut reference = match row_release {
                    Some(row_ref) => Reference::parse(row_ref)
                        .map_err(|e| err(EX_TEBAKO_MANIFEST, e.to_string()))?,
                    None => reference,
                };
                match &mut reference {
                    Reference::Service { artifact: slot, .. } => {
                        *slot = Some(artifact.to_string());
                    }
                    // spec 38 §3: the per-triplet OCI tag derives —
                    // <version>-<triplet>, the registry's declarative
                    // selection (the ref itself names the bare repo).
                    Reference::Oci { tag, digest, .. } => {
                        *tag = Some(tebako_resolve::payload_tag(
                            &entry.version,
                            Some(host.as_triplet()),
                        ));
                        *digest = None;
                    }
                    _ => {}
                }
                let mirrors = parse_mirrors(reg_ref, name, &entry.version, row_mirrors)?;
                (reference, Some(sha256.to_string()), mirrors)
            }
        }
        None => {
            let published = view
                .published_triplets()
                .iter()
                .map(|p| p.as_triplet())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(err(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "{name} {} is not published for the host triplet {host} — published: {published}",
                    entry.version
                ),
            ));
        }
    })
}

/// The row's ordered fallback locators, parsed (spec 04 §2, registry
/// MINOR 10). Validation already refused an unparsable member; the parse
/// here is the plan's own gate (a row that reached the resolver without
/// validation still fails by name, never by losing a fallback silently).
fn parse_mirrors(
    reg_ref: &str,
    name: &str,
    version: &str,
    mirrors: Option<&[String]>,
) -> Result<Vec<Reference>, TebakoError> {
    let Some(mirrors) = mirrors else {
        return Ok(Vec::new());
    };
    mirrors
        .iter()
        .enumerate()
        .map(|(i, mirror)| {
            Reference::parse(mirror).map_err(|e| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "registry {reg_ref} row {name} {version} mirrors[{i}] '{mirror}' does not parse: {e}"
                    ),
                )
            })
        })
        .collect()
}

/// The host platform as a tpkg [`Platform`] (spec 03 §3: ONE type owns
/// the mapping — the CLI's host form is the release-asset name).
pub(crate) fn host_platform() -> Result<Platform, TebakoError> {
    let host = crate::options::host_platform()?;
    Platform::from_release_asset_name(&host).ok_or_else(|| {
        err(
            EX_TEBAKO_UNAVAILABLE,
            format!("the host platform '{host}' is not on the supported platform-triplet axis"),
        )
    })
}

// ---- the shared tail: fetch → verify → cache(stage) → closure → land ----

/// The payload plan commit's report channel (the commit closure runs on
/// the pipeline's worker thread): the installed entry, the verified
/// signer, and the FIRST precise named error — the pipeline's own
/// [`ResolveError`] is only the cancel marker; this error's exit code
/// rides back verbatim.
#[derive(Default)]
struct InstallSink {
    entry: Mutex<Option<(CacheEntry, InstallStatus)>>,
    signer: Mutex<Option<String>>,
    error: Mutex<Option<TebakoError>>,
}

impl InstallSink {
    fn add_entry(&self, installed: (CacheEntry, InstallStatus)) {
        *self.entry.lock().unwrap_or_else(|e| e.into_inner()) = Some(installed);
    }

    fn add_signer(&self, signer: String) {
        *self.signer.lock().unwrap_or_else(|e| e.into_inner()) = Some(signer);
    }

    /// Record the precise named error (first wins) and answer the
    /// pipeline's cancel marker.
    fn fail(&self, e: TebakoError) -> ResolveError {
        let mut slot = self.error.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(e);
        }
        drop(slot);
        ResolveError::Commit {
            reason: "the payload's install commit failed".to_string(),
        }
    }

    fn take_error(&self) -> Option<TebakoError> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    fn take_entry(&self) -> Option<(CacheEntry, InstallStatus)> {
        self.entry.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    fn take_signer(&self) -> Option<String> {
        self.signer.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

/// `chain` is the dependency path from the top-level install down to
/// this plan (spec 18 §5.6 S32): the closure walk pushes each payload's
/// name before walking its edges and pops after — a `requires:` edge
/// naming a payload already on the path is a dependency CYCLE, a named
/// error instead of the cache check's silent short-circuit.
#[allow(clippy::too_many_arguments)] // the install plumbing + the selection + the tree view
fn finish_install<T: Transport + Sync>(
    home: &Path,
    fetcher: &Fetcher<T>,
    plan: InstallPlan,
    shim_binary: Option<&Path>,
    selection: &ShimSelection,
    chain: &mut Vec<String>,
    tree: &mut ClosureTree,
    depth: usize,
    env: &BTreeMap<String, String>,
    policy: &ConflictPolicy,
) -> Result<InstallOutcome, TebakoError> {
    let cache = PayloadCache::with_root(home);
    let mut notes = Vec::new();
    // Set when a mirror served the bytes (spec 04 §2's chain, MINOR 10):
    // the record names the locator afterwards.
    let mut served_by_mirror: Option<Reference> = None;
    // The closure tree (arc 03 §5): the root prints the header, every
    // node prints its row BEFORE its own bytes move, and the root prints
    // the tally on the way out.
    let is_root = depth == 0;
    if is_root {
        eprintln!("{}", tree.header());
    }
    let cached_now = cache
        .get(&plan.name, &plan.version)
        .map_err(map_resolve)?
        .is_some();
    let node = tree.push(TreeNode {
        depth,
        name: plan.name.clone(),
        version: plan.version.clone(),
        kind: plan.kind,
        edge_from: (depth > 0).then(|| chain.last().cloned().unwrap_or_default()),
        size_hint: None,
        state: if cached_now {
            NodeState::Cached
        } else {
            NodeState::Fetching
        },
        skip_reason: None,
    });
    if let Some(line) = tree.line(node) {
        eprintln!("{line}");
    }

    // Cache hit ⇒ the trust anchor stands (spec 05 §4 — verified at
    // install, never re-verified per run); a miss streams through the
    // fetch pipeline (spec 05 §6), verifies the signature BEFORE
    // anything enters the cache, then installs.
    let (entry, status, signer) = match cache.get(&plan.name, &plan.version).map_err(map_resolve)? {
        Some(entry) => (entry, InstallStatus::Hit, None),
        None => {
            if tebako_resolve::cache::offline() {
                return Err(map_resolve(ResolveError::Offline {
                    what: format!("payload {}@{}", plan.name, plan.version),
                }));
            }
            // The row's ordered locators (spec 04 §2, registry MINOR 10):
            // the primary first, each mirror afterwards. Every attempt is
            // verified against the SAME pin — the row's sha256, or the
            // reference's own `?sha256=` on a universal row — so a mirror
            // can only serve those bytes or fail by name.
            let mut attempts: Vec<Reference> = Vec::with_capacity(1 + plan.mirrors.len());
            attempts.push(plan.reference.clone());
            attempts.extend(plan.mirrors.iter().cloned());
            let total = attempts.len();
            // The row's anchor, computed ONCE from the primary: the
            // registry pin, else the primary's own `?sha256=` (a
            // universal row pins only there). Every attempt — mirror
            // included — is held to it; a mirror's own ref can never
            // weaken or replace the row's digest.
            let anchor: Option<String> = plan
                .expected_sha256
                .clone()
                .or_else(|| plan.reference.sha256().map(str::to_string));
            let jobs = crate::resolve::fetch_jobs(home)?;
            let progress = ProgressSet::stderr();
            let title = format!("payload {}@{}", plan.name, plan.version);
            let mut failures: Vec<(i32, String)> = Vec::new();
            let mut landed: Option<(CacheEntry, InstallStatus, Option<String>)> = None;
            for reference in &attempts {
                let sink = InstallSink::default();
                let item = FetchItem {
                    display: title.clone(),
                    reference: reference.clone(),
                    // The declared signature verifies BEFORE the sha pin
                    // (spec 09 §4's order); `install_staged` re-checks the
                    // pin against the caller's anchor inside the commit.
                    // The item ALSO carries the anchor so the stream can
                    // verify inline (spec 05 §6) and, with it, resume an
                    // interrupted pull (a join needs something to verify).
                    sha256_pin: anchor.clone(),
                    resume: None,
                    size_hint: None,
                    tmp_dir: cache.root().join("tmp"),
                    registry_alias: plan.registry_alias.clone(),
                    oci_class: OciClass::Payload,
                    lazy: false,
                    commit: Box::new(|staged: &StagedArtifact| {
                        match verify_signature_staged(home, fetcher, staged, &plan, reference) {
                            Ok(Some(signer)) => sink.add_signer(signer),
                            Ok(None) => {}
                            Err(e) => return Err(sink.fail(e)),
                        }
                        // The embedded manifest, read once — the store
                        // identity's source (spec 03 §1: the in-image
                        // manifest is authoritative).
                        let embedded = match image_manifest::read_embedded_manifest(staged.tmp) {
                            Ok(Some(text)) => Some(tpkg::PayloadManifest::from_yaml(&text).map_err(|e| {
                                sink.fail(err(
                                    EX_TEBAKO_MANIFEST,
                                    format!(
                                        "the embedded manifest of the incoming {} {} does not parse: {e}",
                                        plan.name, plan.version
                                    )),
                                )
                            })?),
                            Ok(None) => None,
                            Err(e) => return Err(sink.fail(e)),
                        };
                        // The identity gate runs BEFORE the commit (tebako#872):
                        // a refusal after placement leaves the payload plus its
                        // trust anchor in the store, so the retry becomes a
                        // cache HIT on bytes the install just refused. Reading
                        // the staged image's embedded manifest here keeps the
                        // store clean — a mismatch places nothing.
                        if plan.strict_identity {
                            if let Some(embedded) = &embedded {
                                if embedded.identity.name != plan.name
                                    || embedded.identity.version != plan.version
                                {
                                    return Err(sink.fail(err(
                                        EX_TEBAKO_MANIFEST,
                                        format!(
                                            "the embedded manifest declares {} {} but the install named {} {} — the registry entry is inconsistent with the payload it names",
                                            embedded.identity.name,
                                            embedded.identity.version,
                                            plan.name,
                                            plan.version
                                        ),
                                    )));
                                }
                                // The payload's own merkle root (tebako#916
                                // defect 3): a manifest that declares one —
                                // and the all-zero placeholder is not a claim
                                // — must match the image it arrived in. A
                                // backend that cannot enumerate the tree
                                // (special files) says so and the registry
                                // pin stays the only anchor.
                                let declared = embedded.identity.digest.tree_hash.trim();
                                let placeholder =
                                    declared.strip_prefix("sha256:").is_some_and(|hex| {
                                        !hex.is_empty() && hex.chars().all(|c| c == '0')
                                    });
                                if !placeholder {
                                    match tebako_info::verify::check_tree_hash(
                                        staged.tmp,
                                        declared,
                                    ) {
                                        tebako_info::verify::TreeHashCheck::Match => {}
                                        tebako_info::verify::TreeHashCheck::Mismatch {
                                            declared,
                                            actual,
                                        } => {
                                            return Err(sink.fail(err(
                                                EX_TEBAKO_MANIFEST,
                                                format!(
                                                    "the embedded manifest of the incoming {} {} declares tree_hash {declared}, but the image's merkle root is {actual} — the payload does not describe itself, so nothing was placed",
                                                    plan.name, plan.version
                                                ),
                                            )))
                                        }
                                        // A tree this backend cannot
                                        // enumerate (an older image
                                        // format, special files, or a
                                        // fixture that is not an image
                                        // at all) is not a verdict: the
                                        // registry pin already bounds
                                        // the bytes, and a payload that
                                        // cannot mount fails by name at
                                        // run time. Staying quiet here
                                        // keeps install's output to the
                                        // lines it earns.
                                        tebako_info::verify::TreeHashCheck::Unavailable(
                                            _,
                                        ) => {}
                                    }
                                }
                            }
                        }
                        // The store identity: the manifest's when the image
                        // carries one (embedded wins — spec 03 §1); the
                        // plan's pin-derived identity (the content address,
                        // spec 16 §3.3) when it carries none. A bare-pin
                        // install of an entrypoint-bearing payload adopts
                        // the manifest's name+version — never the split of
                        // tebako#999 (the bytes under the pin, the
                        // tree+mirror under the manifest's name).
                        let (store_name, store_version) = match &embedded {
                            Some(m) => (m.identity.name.clone(), m.identity.version.clone()),
                            None => (plan.name.clone(), plan.version.clone()),
                        };
                        match cache.install_staged(
                            &store_name,
                            &store_version,
                            // The registry pin or — a verbatim `?sha256=`
                            // reference — the content address itself (spec 16
                            // §3.3); checked AFTER the signature (spec 09 §4).
                            anchor.as_deref(),
                            staged.tmp,
                            staged.sha256,
                            staged.origin,
                        ) {
                            Ok(installed) => {
                                sink.add_entry(installed);
                                // A mirror-served install says so: the report
                                // names the locator that actually served
                                // (spec 04 §2's chain, MINOR 10).
                                let line = (reference != &plan.reference).then(|| {
                                    format!(
                                        "installed {} ({} B) — served by mirror {reference}",
                                        staged.display, staged.size
                                    )
                                });
                                Ok(CommitReport { line })
                            }
                            Err(e) => Err(sink.fail(map_resolve(e))),
                        }
                    }),
                };
                let result = execute_plan(
                    fetcher.transport(),
                    FetchPlan::new(title.clone(), vec![item]),
                    jobs,
                    Some(&progress),
                );
                if let Some(e) = sink.take_error() {
                    failures.push((e.code, format!("{reference}: {e}")));
                    continue;
                }
                if let Err(e) = result {
                    // A transport-level failure (a 404, a dead mirror)
                    // never reaches the commit closure — it still names
                    // THIS locator and advances the chain.
                    let e = map_resolve(e);
                    failures.push((e.code, format!("{reference}: {e}")));
                    continue;
                }
                let entry = sink.take_entry().ok_or_else(|| {
                    err(EX_TEBAKO_INSTALL, "the fetch plan ended without a commit")
                })?;
                if reference != &plan.reference {
                    served_by_mirror = Some(reference.clone());
                }
                landed = Some((entry.0, entry.1, sink.take_signer()));
                break;
            }
            let Some((entry, status, signer)) = landed else {
                // One locator: the error is the attempt's own — same
                // class, same wording as a no-mirrors row. Several: a
                // named aggregate listing every attempt, with the most
                // specific failure class (a trust refusal outranks a
                // plain unavailability).
                if failures.len() == 1 {
                    let (code, line) = &failures[0];
                    return Err(err(*code, line.clone()));
                }
                let code = failures
                    .iter()
                    .map(|(c, _)| *c)
                    .find(|c| *c != EX_TEBAKO_UNAVAILABLE)
                    .unwrap_or(EX_TEBAKO_UNAVAILABLE);
                let lines = failures
                    .iter()
                    .map(|(_, line)| format!("    - {line}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                return Err(err(
                    code,
                    format!(
                        "{} {} could not be fetched from any of its {total} locators (the primary and its mirrors):\n{lines}",
                        plan.name, plan.version
                    ),
                ));
            };
            (entry, status, signer)
        }
    };

    tree.set_state(
        node,
        if cached_now {
            NodeState::Cached
        } else {
            NodeState::Fetched
        },
    );

    // A mirror-served install stays visible in the record, not only in
    // the console line: the note names the locator, and the journal entry
    // makes the chain's use auditable.
    if let Some(mirror) = &served_by_mirror {
        notes.push(format!(
            "{} {} was served by its mirror {mirror} — the primary {} failed",
            plan.name, plan.version, plan.reference
        ));
        journal(
            home,
            &format!(
                "event=payload-mirror-served name={} version={} mirror={mirror} primary={}",
                plan.name, plan.version, plan.reference
            ),
        );
    }

    // Spec 37 §7's origin binding: a registry-resolved plan binds the
    // entry to the registry that resolved it (canonical ref, never the
    // alias). A cache hit bound ELSEWHERE is the explicit rebind —
    // `tebako install <alias>/<name>` — the bytes already stand verified
    // against their trust anchor, so the marker rewrites in place and the
    // journal records the switch; a miss binds at placement.
    if let Some(registry) = &plan.origin_registry {
        // The rebind act must never misattribute bytes: the cache never
        // overwrites a standing entry, so when the NEW registry's own
        // anchor disagrees with the cached bytes the rebind is the named
        // Sha256Mismatch (exit 70) — uninstall first, never a silent
        // re-tag of bytes the registry never published.
        if entry.registry.as_deref() != Some(registry.as_str()) {
            let anchor = plan
                .expected_sha256
                .as_deref()
                .or_else(|| plan.reference.sha256());
            if let Some(expected) = anchor {
                if !expected.eq_ignore_ascii_case(&entry.sha256) {
                    return Err(err(
                        EX_TEBAKO_SHA,
                        format!(
                            "rebinding {} {} to {registry} is refused (Sha256Mismatch): the cached bytes have sha256 {} but the registry declares {expected}\n  uninstall first (`tebako uninstall {}`), then install from the new registry",
                            plan.name, plan.version, entry.sha256, plan.name
                        ),
                    ));
                }
            }
        }
        if let Some(previous) = cache
            .mark_registry(&entry.name, &entry.version, registry)
            .map_err(map_resolve)?
        {
            journal(
                home,
                &format!(
                    "event=origin-rebind name={} version={} from={previous} to={registry}",
                    entry.name, entry.version
                ),
            );
        }
    }

    // The manifest mirror, IN MEMORY for now (the dispatcher-visible
    // record, spec 07 §0): the embedded manifest when the image carries
    // one (tier 1, authoritative), else the registry's tier-3 mirror
    // fields. The closure walk below reads this object; the record file
    // itself is saved only after the closure completes — the save is
    // the install's commit point.
    let mirror = build_mirror(&entry, &plan, &mut notes)?;
    let record: PayloadRecord = manifest::payload_record(home, &entry.name, &entry.version);

    // The dependency closure (spec 03 §2.3): the mirror's toolkit/data
    // edges resolve to cached-or-registry installs, recursively. The
    // closure walks BEFORE this payload's own landing (mirror save,
    // materialize, shims, journal): the cache entry above is the
    // STAGING — bytes + trust anchor, dispatch-invisible — and the
    // manifest mirror is the commit point (spec 05 §3: a partial
    // install is invisible). A closure failure aborts the install with
    // nothing but the staged bytes behind: no mirror, no shims, no
    // journal line, and a retry resumes from the cache hit — never a
    // half-installed payload masquerading as standing. Every payload
    // is cached BEFORE its own edges walk, so a re-encountered name
    // short-circuits on the cache check — the chain guard (S32) turns
    // a true cycle into the named error first.
    chain.push(plan.name.clone());
    let closure = install_dependency_closure(
        home,
        fetcher,
        &mirror,
        shim_binary,
        selection,
        chain,
        tree,
        depth,
        env,
        policy,
    );
    chain.pop();
    closure?;

    // The payload's own entrypoint runtimes (spec 07 §2's
    // runtime_requirement axis): install is the explicit pre-stage verb
    // — a store that installs and goes dark must dispatch without a
    // network read (spec 16 §3.3/§6). The root payload only; spawned
    // edges warm their own runtimes in the closure above.
    if is_root {
        for rt in warm_entrypoint_runtimes(home, &mirror, env)? {
            journal(
                home,
                &format!(
                    "event=runtime-warm engine={} lang_version={} tebako_version={}",
                    rt.engine, rt.lang_version, rt.tebako_version
                ),
            );
        }
    }

    // The landing tail, in commit order: the zero-runtime tree (the
    // last failure-prone producer), then the mirror — the record's
    // commit point — then the PATH surface, then the journal line.
    materialize_zero_runtime(home, &entry, &mirror)?;
    mirror.save(&record.manifest_mirror).map_err(map_shim)?;
    // spec 07 §1a: the default exposure of the payload's own entrypoints
    // — the primary bare, every secondary namespaced
    // `<primary>.<secondary>` (exactly once).
    let claims_all = LinkClaim::from_manifest(&mirror, true);
    let declared: Vec<String> = claims_all.iter().map(|c| c.shim_name.clone()).collect();
    // tebako#1004 §2: the PATH-claim selection (hidden names stay freed;
    // --only-shims narrows; --no-shims claims nothing).
    let (selected_names, selection_notes) = select_shims(home, &declared, selection)?;
    notes.extend(selection_notes);
    let selected_claims: Vec<LinkClaim> = claims_all
        .into_iter()
        .filter(|c| selected_names.iter().any(|n| n == &c.shim_name))
        .collect();
    let (links, link_notes) = if selected_claims.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        resolve_install_links(
            home,
            &plan.name,
            &plan.version,
            &selected_claims,
            policy,
            env,
        )?
    };
    notes.extend(link_notes);
    let commands: Vec<String> = links.iter().map(|(n, _)| n.clone()).collect();
    let shims = if commands.is_empty() {
        Vec::new()
    } else {
        let binary = resolve_shim_binary(shim_binary)?;
        let (shims, shim_notes) = manage::link_shims(home, &binary, &commands).map_err(map_shim)?;
        notes.extend(shim_notes);
        shims
    };

    journal(
        home,
        &format!(
            "event=payload-installed name={} version={} sha256={} origin={}",
            plan.name,
            plan.version,
            entry.sha256,
            entry.origin.as_deref().unwrap_or("")
        ),
    );

    if is_root {
        eprintln!("{}", tree.summary());
    }

    Ok(InstallOutcome {
        name: plan.name,
        version: plan.version,
        status,
        path: entry.path,
        sha256: entry.sha256,
        commands,
        shims,
        signer,
        notes,
    })
}

/// Versions of `name` whose install LANDED — image + trust anchor +
/// manifest mirror (the record's commit point, spec 05 §3). The
/// closure walk short-circuits on this, never on the bare image list:
/// a cached image whose mirror never saved is an aborted install —
/// staged bytes, dispatch-invisible — and the edge re-runs the full
/// tail (the cache hit keeps the bytes, the closure retries, the
/// mirror lands). `installed_versions` alone would treat the aborted
/// record as standing and skip its closure forever.
fn landed_versions(home: &Path, name: &str) -> Result<Vec<String>, TebakoError> {
    let installed = tebako_shim::resolve::installed_versions(home, name).map_err(map_shim)?;
    Ok(installed
        .into_iter()
        .filter(|v| {
            manifest::payload_record(home, name, v)
                .manifest_mirror
                .is_file()
        })
        .collect())
}

/// Resolve and pre-stage an app payload's own entrypoint runtimes (the
/// spec 07 §2 `runtime_requirement` axis). `tebako install` is the
/// explicit pre-stage verb (spec 16 §3.3/§6): a store that installs and
/// goes dark must dispatch without a network read — the entrypoint
/// runtime resolves here exactly as dispatch would (the shim's resolver
/// against this home), downloading on a cache miss. A LAZY_SEEDING
/// result is sealed synchronously (the explicit-pre-stage rule, spec 39
/// §4 — `tebako install <engine>`'s own rule). `env` is the caller's
/// environment view (production: the process env; bundle: its injected
/// map).
fn warm_entrypoint_runtimes(
    home: &Path,
    mirror: &Manifest,
    env: &BTreeMap<String, String>,
) -> Result<Vec<tpkg::runtime_store::CachedRuntime>, TebakoError> {
    let ctx = tebako_shim::Ctx {
        home: home.to_path_buf(),
        cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        env: env.clone(),
    };
    let mut warmed = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for ep in mirror.entrypoints() {
        let Some(reqs) = &ep.runtime_requirement else {
            continue;
        };
        let key = reqs.to_string();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        match tebako_shim::runtime::resolve_runtime(
            Some(reqs),
            mirror.min_runtime_tebako(),
            true,
            &ctx,
        )
        .map_err(map_shim)?
        {
            RuntimeResolution::Ready(rt) => {
                if rt.lazy.is_some() {
                    let mut prog = tebako_term::Progress::stderr();
                    crate::seal_one(&rt, tebako_resolve::cache::offline(), &mut prog)?;
                }
                warmed.push(*rt);
            }
            RuntimeResolution::Zero => {}
        }
    }
    Ok(warmed)
}

/// Install the dependency closure a mirror declares (spec 03 §2.3):
/// every toolkit/data `requires:` edge resolves to the newest CACHED
/// satisfying version (a no-op — the pin the user installed stands) or,
/// failing that, the newest registry version satisfying the edge's
/// constraint, installed through the same fetch → verify → cache → walk
/// tail. `kind: language` edges are the runtime axis — the dispatcher
/// resolves them at run time, never here; `kind: executable` edges
/// (spec 32) resolve their PROVIDER payload through the same tail plus
/// the expose-axis cross-check and shim registration
/// ([`install_executable_edge`]). An edge naming a payload
/// already on `chain` is a requires CYCLE (spec 18 §5.6 S32) — a named
/// error, never the cache check's silent short-circuit.
#[allow(clippy::too_many_arguments)] // the install plumbing + the tree view
fn install_dependency_closure<T: Transport + Sync>(
    home: &Path,
    fetcher: &Fetcher<T>,
    mirror: &Manifest,
    shim_binary: Option<&Path>,
    selection: &ShimSelection,
    chain: &mut Vec<String>,
    tree: &mut ClosureTree,
    depth: usize,
    env: &BTreeMap<String, String>,
    policy: &ConflictPolicy,
) -> Result<(), TebakoError> {
    let host = tpkg::Platform::host();
    for req in mirror.requires() {
        // spec 03 §2.3 (schema_minor 9): an edge whose triplets: list
        // does not cover this host is SKIPPED — no resolve, no fetch, no
        // install row, no shim registration; the skip is loud (journal +
        // stderr), never an error.
        if !req.covers_host(host) {
            journal(home, &req.platform_skip_journal(host));
            let (skip_name, skip_constraint, skip_kind) = match req {
                tpkg::Requirement::Toolkit {
                    name, constraint, ..
                } => (
                    name.as_str(),
                    constraint.to_string(),
                    tpkg::PayloadKind::Toolkit,
                ),
                tpkg::Requirement::Data {
                    name, constraint, ..
                } => (
                    name.as_str(),
                    constraint.to_string(),
                    tpkg::PayloadKind::Data,
                ),
                tpkg::Requirement::Executable { name, .. } => {
                    (name.as_str(), String::new(), tpkg::PayloadKind::Toolkit)
                }
                tpkg::Requirement::Runtime {
                    engine, constraint, ..
                } => (
                    engine.as_str(),
                    constraint.to_string(),
                    tpkg::PayloadKind::Runtime,
                ),
                tpkg::Requirement::Language { .. } => {
                    ("language", String::new(), tpkg::PayloadKind::Language)
                }
            };
            let skip = tree.push(TreeNode {
                depth: depth + 1,
                name: skip_name.to_string(),
                version: skip_constraint,
                kind: skip_kind,
                edge_from: Some(mirror.name().to_string()),
                size_hint: None,
                state: NodeState::Skipped,
                skip_reason: Some(req.platform_skip_note(host)),
            });
            if let Some(line) = tree.line(skip) {
                eprintln!("{line}");
            }
            continue;
        }
        // spec 30 §1/§3: a spawned-runtime edge installs the RUNTIME into
        // the store (never a payload in the closure walk), verifies the
        // expose list against the runtime's own spawn surface, and
        // registers one shim per exposed name.
        if let tpkg::Requirement::Runtime {
            engine,
            implementation,
            constraint,
            expose,
            registry,
            ..
        } = req
        {
            install_runtime_edge(
                home,
                mirror,
                engine,
                implementation.as_deref(),
                constraint,
                registry.as_deref(),
                mirror.min_runtime_tebako(),
                expose,
                shim_binary,
                selection,
                env,
                policy,
            )?;
            continue;
        }
        // spec 32 §1/§3/§7: an executable-capability edge resolves the
        // PROVIDER payload into the store (both axes), cross-checks the
        // expose list against the installed provider's mirror, pre-stages
        // the provider's runtime, and registers one shim per exposed name.
        if let tpkg::Requirement::Executable {
            name,
            payload,
            constraint,
            expose,
            registry,
            ..
        } = req
        {
            install_executable_edge(
                home,
                fetcher,
                mirror,
                name,
                payload.as_deref(),
                constraint,
                registry.as_deref(),
                expose,
                shim_binary,
                selection,
                chain,
                tree,
                depth,
                env,
                policy,
            )?;
            continue;
        }
        let (kind, name, constraint, scope) = match req {
            tpkg::Requirement::Language { .. } => continue,
            tpkg::Requirement::Runtime { .. } => {
                unreachable!("runtime edges install above the tuple match")
            }
            tpkg::Requirement::Executable { .. } => {
                unreachable!("executable edges install above the tuple match")
            }
            tpkg::Requirement::Toolkit {
                name,
                constraint,
                registry,
                ..
            } => ("toolkit", name, constraint, registry.as_deref()),
            tpkg::Requirement::Data {
                name,
                constraint,
                registry,
                ..
            } => ("data", name, constraint, registry.as_deref()),
        };
        // The tree row comes BEFORE the node's bytes: a landed version
        // is a cached node (no fetch), anything else is about to fetch.
        let landed_cached = {
            let eval = versions::from_validated(constraint);
            let installed = landed_versions(home, name)?;
            installed.iter().any(|v| eval.matches(v))
        };
        let kind_enum = if kind == "toolkit" {
            tpkg::PayloadKind::Toolkit
        } else {
            tpkg::PayloadKind::Data
        };
        let node = tree.push(TreeNode {
            depth: depth + 1,
            name: name.clone(),
            version: constraint.to_string(),
            kind: kind_enum,
            edge_from: Some(mirror.name().to_string()),
            size_hint: None,
            state: if landed_cached {
                NodeState::Cached
            } else {
                NodeState::Fetching
            },
            skip_reason: None,
        });
        if let Some(line) = tree.line(node) {
            eprintln!("{line}");
        }
        if landed_cached {
            continue;
        }
        if chain.iter().any(|n| n == name) {
            let start = chain
                .iter()
                .position(|n| n == name)
                .expect("membership checked");
            let mut cycle: Vec<String> = chain[start..].to_vec();
            cycle.push(name.clone());
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "dependency cycle: {} — break the cycle in the payloads' requires: declarations",
                    cycle.join(" → ")
                ),
            ));
        }
        let plan =
            plan_from_dependency_edge(home, fetcher, mirror, kind, name, constraint, scope, env)?;
        finish_install(
            home,
            fetcher,
            plan,
            shim_binary,
            selection,
            chain,
            tree,
            depth + 1,
            env,
            policy,
        )?;
        tree.set_state(node, NodeState::Fetched);
    }
    Ok(())
}

/// Install one spawned-runtime edge (spec 30 §1/§3): resolve + download
/// the RUNTIME into the store's runtimes/ area (never a payload in the
/// closure walk), then — when the edge exposes names — verify the list
/// against the runtime's own spawn surface (the embedded manifest's
/// entrypoints; the install-time cross-check class of spec 26 §5, since
/// the shim layer deliberately cannot read images) and register one shim
/// per exposed name (spec 07's argv0 model; the runtime entrypoint's
/// `active` flag applies).
#[allow(clippy::too_many_arguments)] // the edge fields + the floor + install plumbing
fn install_runtime_edge(
    home: &Path,
    consumer: &Manifest,
    engine: &str,
    implementation: Option<&str>,
    constraint: &tpkg::Constraint,
    registry: Option<&str>,
    min_runtime_tebako: Option<&str>,
    expose: &[String],
    shim_binary: Option<&Path>,
    selection: &ShimSelection,
    env: &BTreeMap<String, String>,
    policy: &ConflictPolicy,
) -> Result<(), TebakoError> {
    let ctx = tebako_shim::Ctx {
        home: home.to_path_buf(),
        // A deleted cwd (the detached-seed sweep) must not kill the
        // dispatch: `/` anchors relative resolution instead of an error.
        cwd: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("/")),
        env: env.clone(),
    };
    // Pre-staging the runtime IS install's job (the dispatch would
    // download it otherwise); expose only drives the cross-check + shims.
    // The edge's `registry:` pin (spec 37 §3) scopes the download's
    // registry walk to the one named book entry.
    let rt = tebako_shim::runtime::resolve_runtime_edge(
        engine,
        implementation,
        constraint,
        registry,
        min_runtime_tebako,
        true,
        &ctx,
    )
    .map_err(map_shim)?;
    journal(
        home,
        &format!(
            "event=runtime-edge-resolved engine={engine} lang_version={} tebako_version={}",
            rt.lang_version, rt.tebako_version
        ),
    );
    if expose.is_empty() {
        return Ok(());
    }
    // tebako#843's class on the payload edge: a LAZY_SEEDING runtime has
    // no image file until a seal commits (spec 39 §4), and the expose
    // cross-check below reads the runtime's embedded manifest. `install`
    // is the explicit pre-stage act, so the seal is synchronous here —
    // fill the missing groups and commit, exactly as the engine install
    // and `tebako cache seal` do.
    if rt.lazy.is_some() {
        let mut prog = tebako_term::Progress::stderr();
        crate::seal_one(&rt, tebako_resolve::cache::offline(), &mut prog)?;
    }
    let image = rt
        .image_handoff_path()
        .expect("edge resolution post-asserts the env image");
    let text = image_manifest::read_embedded_manifest(&image)?.ok_or_else(|| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "the {engine} runtime image {} carries no embedded manifest — the expose list cannot be verified",
                image.display()
            ),
        )
    })?;
    let manifest = tpkg::PayloadManifest::from_yaml(&text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "the embedded manifest of {} does not parse: {e}",
                image.display()
            ),
        )
    })?;
    let tpkg::Provides::Runtime(rt_provides) = &manifest.provides else {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{} is not a runtime payload — a spawn edge can only expose a runtime's entrypoints",
                image.display()
            ),
        ));
    };
    let consumer_primary = consumer
        .primary_shim_name()
        .unwrap_or_else(|| consumer.name().to_string());
    let mut claims: Vec<LinkClaim> = Vec::new();
    for name in expose {
        let Some(ep) = rt_provides.entrypoints.iter().find(|e| &e.name == name) else {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "expose: the {engine} runtime {} declares no entrypoint \"{name}\" (declared: {}) — fix the payload's expose list or the runtime's spawn surface",
                    rt.lang_version,
                    rt_provides
                        .entrypoints
                        .iter()
                        .map(|e| e.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        };
        if ep.is_active() {
            let is_primary = consumer.expose_primary_names_for(name);
            let namespaced = format!("{consumer_primary}.{name}");
            claims.push(LinkClaim {
                shim_name: if is_primary {
                    name.clone()
                } else {
                    namespaced.clone()
                },
                entry: name.clone(),
                namespaced: is_primary.then_some(namespaced),
            });
        }
    }
    let names: Vec<String> = claims.iter().map(|c| c.shim_name.clone()).collect();
    // tebako#1004 §2: the selection gates the spawn surface's PATH
    // claims too (hidden names stay freed; --only-shims narrows).
    let (selected, selection_notes) = select_shims(home, &names, selection)?;
    for note in selection_notes {
        journal(
            home,
            &format!("event=shim-selection engine={engine} note={note}"),
        );
    }
    let selected_claims: Vec<LinkClaim> = claims
        .into_iter()
        .filter(|c| selected.iter().any(|n| n == &c.shim_name))
        .collect();
    if selected_claims.is_empty() {
        return Ok(());
    }
    let (links, link_notes) = resolve_install_links(
        home,
        consumer.name(),
        consumer.version(),
        &selected_claims,
        policy,
        env,
    )?;
    for note in link_notes {
        journal(
            home,
            &format!("event=spawn-shim-note engine={engine} note={note}"),
        );
    }
    if links.is_empty() {
        return Ok(());
    }
    let link_names: Vec<String> = links.iter().map(|(n, _)| n.clone()).collect();
    let binary = resolve_shim_binary(shim_binary)?;
    let (_links, shim_notes) = manage::link_shims(home, &binary, &link_names).map_err(map_shim)?;
    for note in shim_notes {
        journal(
            home,
            &format!("event=spawn-shim-note engine={engine} note={note}"),
        );
    }
    Ok(())
}

/// Install one executable-capability edge (spec 32 §1/§3/§7): BOTH axes
/// resolve the provider payload into the store — the newest CACHED
/// satisfying version stands (the pin the user installed), else the
/// newest registry version satisfying the edge's constraint through the
/// same fetch → verify → cache → walk tail as toolkit/data edges. The
/// `expose` axis additionally cross-checks every exposed name against the
/// INSTALLED provider's manifest mirror (a declared entrypoint carrying
/// `runtime_requirement` — the spec 26 §5 install-time cross-check
/// class), pre-stages the provider's language runtime into runtimes/
/// (dispatch would download it otherwise), and registers one shim per
/// ACTIVE exposed name (spec 07's argv0 model). Without the `payload:`
/// pin the CAPABILITY scan answers ([`capability_provider`]); the edge
/// joins the cycle chain like any toolkit/data edge (spec 18 §5.6 S32).
#[allow(clippy::too_many_arguments)] // the edge fields + the install plumbing + the tree
fn install_executable_edge<T: Transport + Sync>(
    home: &Path,
    fetcher: &Fetcher<T>,
    consumer: &Manifest,
    name: &str,
    pin: Option<&str>,
    constraint: &tpkg::Constraint,
    registry: Option<&str>,
    expose: &[String],
    shim_binary: Option<&Path>,
    selection: &ShimSelection,
    chain: &mut Vec<String>,
    tree: &mut ClosureTree,
    depth: usize,
    env: &BTreeMap<String, String>,
    policy: &ConflictPolicy,
) -> Result<(), TebakoError> {
    let eval = versions::from_validated(constraint);
    let provider = match pin {
        Some(p) => p.to_string(),
        None => capability_provider(home, fetcher, consumer, name, constraint, registry)?,
    };
    if chain.iter().any(|n| n == &provider) {
        let start = chain
            .iter()
            .position(|n| n == &provider)
            .expect("membership checked");
        let mut cycle: Vec<String> = chain[start..].to_vec();
        cycle.push(provider.clone());
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "dependency cycle: {} — break the cycle in the payloads' requires: declarations",
                cycle.join(" → ")
            ),
        ));
    }
    // The newest LANDED satisfying version stands (the pin the user
    // installed); an aborted attempt's staged bytes re-run the tail.
    let installed = landed_versions(home, &provider)?;
    let version = installed
        .iter()
        .filter(|v| eval.matches(v))
        .max_by(|a, b| versions::compare(a, b))
        .cloned();
    let version = match version {
        Some(v) => v,
        None => {
            let plan = plan_from_dependency_edge(
                home,
                fetcher,
                consumer,
                "executable",
                &provider,
                constraint,
                registry,
                env,
            )?;
            finish_install(
                home,
                fetcher,
                plan,
                shim_binary,
                selection,
                chain,
                tree,
                depth + 1,
                env,
                policy,
            )?
            .version
        }
    };
    journal(
        home,
        &format!(
            "event=executable-edge-resolved consumer={} capability={name} provider={provider} version={version}",
            consumer.name()
        ),
    );
    if expose.is_empty() {
        return Ok(());
    }

    // The expose axis (spec 32 §7): the cross-check reads the INSTALLED
    // provider's mirror — never the image (install keeps no image reader
    // on this path; the mirror is the dispatcher-visible record, spec 07
    // §0, written by the shared tail above).
    let record = manifest::payload_record(home, &provider, &version);
    let provider_mirror = Manifest::load(&record.manifest_mirror).map_err(map_shim)?;
    let ctx = tebako_shim::Ctx {
        home: home.to_path_buf(),
        // A deleted cwd (the detached-seed sweep) must not kill the
        // dispatch: `/` anchors relative resolution instead of an error.
        cwd: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("/")),
        env: env.clone(),
    };
    let consumer_primary = consumer
        .primary_shim_name()
        .unwrap_or_else(|| consumer.name().to_string());
    let mut claims: Vec<LinkClaim> = Vec::new();
    for exposed in expose {
        let Some(ep) = provider_mirror
            .entrypoints()
            .iter()
            .find(|e| &e.name == exposed)
        else {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{} {} requires executable {name} and exposes \"{exposed}\" but the provider payload {provider} {version} declares no such entrypoint (declared: {}) — fix the expose list or the provider's manifest",
                    consumer.name(),
                    consumer.version(),
                    provider_mirror
                        .entrypoints()
                        .iter()
                        .map(|e| e.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        };
        let Some(reqs) = &ep.runtime_requirement else {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{} {} requires executable {name}: the provider's entrypoint \"{exposed}\" carries no runtime_requirement — a runtime-less entry has no spawn form, its surface is the exec tier",
                    consumer.name(),
                    consumer.version()
                ),
            ));
        };
        // Pre-staging the provider's runtime IS install's job (the
        // dispatch would download it otherwise) — the same posture as
        // install_runtime_edge. An any_of requirement pre-stages by its
        // FIRST entry (the L3 mirror's convention, spec 28 §8); the
        // dispatch's own any-of resolution covers the rest. The
        // entrypoint's runtime_requirement carries no registry pin —
        // the pre-stage walks the whole book.
        let req = &reqs.entries()[0];
        let rt = tebako_shim::runtime::resolve_runtime_edge(
            &req.engine,
            req.implementation.as_deref(),
            &req.constraint,
            None,
            provider_mirror.min_runtime_tebako(),
            true,
            &ctx,
        )
        .map_err(map_shim)?;
        journal(
            home,
            &format!(
                "event=provider-runtime-resolved provider={provider} entrypoint={exposed} engine={} lang_version={} tebako_version={}",
                req.engine, rt.lang_version, rt.tebako_version
            ),
        );
        if ep.is_active() {
            let is_primary = consumer.expose_primary_names_for(exposed);
            let namespaced = format!("{consumer_primary}.{exposed}");
            claims.push(LinkClaim {
                shim_name: if is_primary {
                    exposed.clone()
                } else {
                    namespaced.clone()
                },
                entry: exposed.clone(),
                namespaced: is_primary.then_some(namespaced),
            });
        }
    }
    let names: Vec<String> = claims.iter().map(|c| c.shim_name.clone()).collect();
    // tebako#1004 §2: the same selection gates a spawned runtime's
    // exposed commands (the java-class shadower).
    let (selected, selection_notes) = select_shims(home, &names, selection)?;
    for note in selection_notes {
        journal(
            home,
            &format!("event=shim-selection provider={provider} note={note}"),
        );
    }
    let selected_claims: Vec<LinkClaim> = claims
        .into_iter()
        .filter(|c| selected.iter().any(|n| n == &c.shim_name))
        .collect();
    if selected_claims.is_empty() {
        return Ok(());
    }
    let (links, link_notes) = resolve_install_links(
        home,
        consumer.name(),
        consumer.version(),
        &selected_claims,
        policy,
        env,
    )?;
    for note in link_notes {
        journal(
            home,
            &format!("event=spawn-shim-note provider={provider} note={note}"),
        );
    }
    if links.is_empty() {
        return Ok(());
    }
    let link_names: Vec<String> = links.iter().map(|(n, _)| n.clone()).collect();
    let binary = resolve_shim_binary(shim_binary)?;
    let (_links, shim_notes) = manage::link_shims(home, &binary, &link_names).map_err(map_shim)?;
    for note in shim_notes {
        journal(
            home,
            &format!("event=spawn-shim-note provider={provider} note={note}"),
        );
    }
    Ok(())
}

/// The provider NAME of an unpinned executable edge (spec 32 §1, spec 03
/// §8): the installed mirrors' capability scan first (the pin the user
/// installed stands), then the registered registries — the L3 mirror
/// carries ENTRYPOINTS, not the executables list, so the registry scan
/// matches the capability against `entrypoints[]`. More than one
/// provider — cached or registry-listed — is AmbiguousProvider (pin the
/// provider with `payload:`); zero is the named not-found listing the
/// registries.
fn capability_provider<T: Transport>(
    home: &Path,
    fetcher: &Fetcher<T>,
    consumer: &Manifest,
    name: &str,
    constraint: &tpkg::Constraint,
    scope: Option<&str>,
) -> Result<String, TebakoError> {
    let declares = || {
        format!(
            "{} {} requires executable {name} ({constraint})",
            consumer.name(),
            consumer.version()
        )
    };
    let candidates = tpkg::payload_store::find_capability_providers(home, name, constraint)
        .map_err(|e| err(EX_TEBAKO_MANIFEST, e))?;
    let mut names: Vec<String> = candidates.iter().map(|p| p.name.clone()).collect();
    names.sort();
    names.dedup();
    match names.len() {
        1 => return Ok(names.pop().expect("len == 1 checked")),
        n if n > 1 => {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{} and it is provided by more than one installed payload ({}) (AmbiguousProvider)\n  pin the provider with `payload:` on the edge",
                    declares(),
                    names.join(", ")
                ),
            ));
        }
        _ => {}
    }
    let eval = versions::from_validated(constraint);
    let mut found: Vec<String> = Vec::new();
    // The edge's `registry:` pin (spec 37 §3) scopes the scan to the one
    // named book entry; an unknown alias is the named UnknownRegistryAlias.
    let cfg = config::load_config(home).map_err(map_shim)?;
    for row in cfg.registry_book_scoped(scope).map_err(map_shim)? {
        let reg_ref = row.entry.reference();
        let r = RegistryRef::parse(reg_ref).map_err(|e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!("registered registry '{reg_ref}' is invalid: {e}"),
            )
        })?;
        let registry = fetcher.resolve_registry(&r).map_err(map_resolve)?;
        for payload in &registry.payloads {
            let provides = payload
                .versions
                .iter()
                .any(|v| eval.matches(&v.version) && v.entrypoints.iter().any(|e| e == name));
            if provides {
                found.push(payload.name.clone());
            }
        }
    }
    found.sort();
    found.dedup();
    match found.len() {
        0 => {
            let registries = registered_registries_listing(home)?;
            Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{} but no installed payload or registered registry provides it (DependencyNotFound)\n  registered registries:\n{registries}\n  register one with: tebako add-registry <ref>, or pin the provider with `payload:` on the edge",
                    declares()
                ),
            ))
        }
        1 => Ok(found.pop().expect("len == 1 checked")),
        _ => Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{} and it is provided by more than one registry payload ({}) (AmbiguousProvider)\n  pin the provider with `payload:` on the edge",
                declares(),
                found.join(", ")
            ),
        )),
    }
}

/// Materialize every zero-runtime entrypoint (no `runtime_requirement`)
/// into the payload's store tree (`<version>.tree/<in-image path>`):
/// the native program plus its Mach-O/ELF dependency closure, so the
/// dispatcher execs it without linking tfs (spec 07 §2 — install is
/// the materialization verb; a run never extracts).
///
/// A payload declaring a home layout (`annotations.home`, or the shipped
/// `java_home` alias — the
/// root IS a runtime home: a JRE's bin/java probes lib/jvm.cfg relative
/// to its own real path) materializes WHOLE: the closure walk only
/// ever sees linked binaries, never the home's data files (the openjdk
/// jvm.cfg miss, dogfood-found 2026-08-10).
fn materialize_zero_runtime(
    home: &Path,
    entry: &CacheEntry,
    mirror: &Manifest,
) -> Result<(), TebakoError> {
    let zero: Vec<String> = mirror
        .dispatchables()
        .iter()
        .filter(|e| e.runtime_requirement.is_none())
        .map(|e| e.path.clone())
        .collect();
    if zero.is_empty() {
        return Ok(());
    }
    let whole_tree = mirror.home_layout().is_some();
    let record: PayloadRecord = manifest::payload_record(home, mirror.name(), mirror.version());
    image_manifest::with_image_mounted(&entry.path, || {
        if whole_tree {
            return tfs::context::context()
                .write()
                .unwrap()
                .extract_all(&record.tree)
                .map(|_| ())
                .map_err(|e| {
                    err(
                        EX_TEBAKO_UNAVAILABLE,
                        format!(
                            "cannot materialize the home-layout payload {}: {}",
                            entry.path.display(),
                            tfs::errno::strerror_text(e)
                        ),
                    )
                });
        }
        for path in &zero {
            tfs::context::context()
                .write()
                .unwrap()
                .extract_exec_closure(path, &record.tree)
                .map_err(|e| {
                    err(
                        EX_TEBAKO_UNAVAILABLE,
                        format!(
                            "cannot materialize the zero-runtime entrypoint {path} of {}: {}",
                            entry.path.display(),
                            tfs::errno::strerror_text(e)
                        ),
                    )
                })?;
        }
        Ok(())
    })
}

/// The manifest mirror for the payload record (spec 03 §4 tier 3 — the
/// unified [`tpkg::PayloadManifest`], item 40). The embedded manifest is
/// authoritative and mirrored as parsed; the name form cross-checks it
/// against the registry (the registry is the trust source — a mismatch
/// means it lied). Without an embedded manifest the mirror is synthesized
/// from the registry's tier-3 fields (ref form: the payload name) with
/// the `/<command>` entry-path convention — LOUD, never silent.
fn build_mirror(
    entry: &CacheEntry,
    plan: &InstallPlan,
    notes: &mut Vec<String>,
) -> Result<Manifest, TebakoError> {
    if let Some(text) = image_manifest::read_embedded_manifest(&entry.path)? {
        let embedded = tpkg::PayloadManifest::from_yaml(&text).map_err(|e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "the embedded manifest of {} does not parse: {e}",
                    entry.path.display()
                ),
            )
        })?;
        if embedded.identity.name != plan.name || embedded.identity.version != plan.version {
            let msg = format!(
                "the embedded manifest declares {} {} — the install rides the manifest's identity (embedded wins, spec 03 §1), not the reference's {} {}",
                embedded.identity.name, embedded.identity.version, plan.name, plan.version
            );
            if plan.strict_identity {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!("{msg} — the registry entry is inconsistent with the payload it names"),
                ));
            }
            notes.push(msg);
        }
        return Ok(Manifest::from_payload_manifest(embedded));
    }
    notes.push(
        "the image carries no embedded manifest (/__tpkg__/manifest.yaml); \
         the mirror is synthesized with the /<command> entry-path convention"
            .to_string(),
    );
    Ok(Manifest::from_payload_manifest(synthesize_manifest(
        entry, plan,
    )?))
}

/// The synthesized mirror (no embedded manifest): a minimal valid
/// [`tpkg::PayloadManifest`] from the plan's tier-3 fields. `created` is
/// the install time (the model never interprets it); `tree_hash` is a
/// placeholder — the fixed-point rule (spec 03 §7) keeps real digests one
/// tier out, and `blob_sha256` carries the payload's verified digest.
fn synthesize_manifest(
    entry: &CacheEntry,
    plan: &InstallPlan,
) -> Result<tpkg::PayloadManifest, TebakoError> {
    let requirement = match &plan.runtime_requirement {
        Some((engine, constraint, implementation, abi)) => {
            Some(tpkg::RuntimeRequirements::one(tpkg::RuntimeRequirement {
                engine: engine.clone(),
                constraint: tpkg::Constraint::new(constraint).map_err(|e| {
                    err(
                        EX_TEBAKO_MANIFEST,
                        format!("the registry's runtime_requirement constraint is invalid: {e}"),
                    )
                })?,
                implementation: implementation.clone(),
                abi: abi.clone(),
            }))
        }
        None => None,
    };
    let provides = match plan.kind {
        tpkg::PayloadKind::App => {
            let names = if plan.entrypoints.is_empty() {
                vec![plan.name.clone()]
            } else {
                plan.entrypoints.clone()
            };
            tpkg::Provides::App(tpkg::AppProvides {
                entrypoints: names
                    .into_iter()
                    .map(|n| tpkg::Entrypoint {
                        path: format!("/{n}"),
                        name: n,
                        args_default: Vec::new(),
                        runtime_requirement: requirement.clone(),
                        active: None,
                    })
                    .collect(),
                platforms: tpkg::Platforms::Universal,
                // The mirror is identity-only (spec 05 §3.0a): extension
                // points and the gems inventory live in the embedded
                // manifest only.
                extension_points: Vec::new(),
                gems: None,
                capabilities: tpkg::Capabilities {
                    exec: true,
                    read: true,
                    runtime: None,
                    host: None,
                },
            })
        }
        // Non-app kinds declare no entrypoints (never a shim); the
        // consumer declares the mount (MOUNT RULE), the suggested "/" is
        // the bare-image convention (spec 07 §0).
        tpkg::PayloadKind::Data => tpkg::Provides::Data(tpkg::DataProvides {
            mount_semantics: tpkg::MountSemantics {
                suggested: "/".to_string(),
            },
            consumers: Vec::new(),
            gems: None,
            capabilities: tpkg::Capabilities {
                exec: false,
                read: true,
                runtime: None,
                host: None,
            },
        }),
        other => {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "cannot synthesize a manifest mirror for a {other:?} payload without an embedded manifest — press the payload with an embedded /__tpkg__/manifest.yaml"
                ),
            ))
        }
    };
    Ok(tpkg::PayloadManifest {
        identity: tpkg::Identity {
            schema_version: tpkg::PAYLOAD_SCHEMA_VERSION,
            kind: plan.kind,
            name: plan.name.clone(),
            version: plan.version.clone(),
            producer: tpkg::Producer {
                tool: "tebako-cli".to_string(),
                tool_version: env!("CARGO_PKG_VERSION").to_string(),
            },
            created: rfc3339_utc(now_unix()),
            source: None,
            sbom: None,
            era: None,
            digest: tpkg::Digest {
                tree_hash: format!("sha256:{}", "0".repeat(64)),
                blob_sha256: entry.sha256.clone(),
            },
            signing: tpkg::Signing {
                state: tpkg::SigningState::Unsigned,
                keyid: None,
                mechanism: None,
            },
            encryption: tpkg::Encryption {
                state: tpkg::EncryptionState::None,
                parts: Vec::new(),
            },
            annotations: Default::default(),
        },
        provides,
        requires: Vec::new(),
        // …and no augments edge (spec 03 §2.8 — the same mirror rule: the
        // store layout gives the embedded manifest the win; the mirror is
        // synthesized LOUDLY and carries identity only).
        augments: Vec::new(),
        // A synthesized mirror declares nothing to materialize — only an
        // embedded manifest can (the store layout: the embedded manifest
        // wins; the mirror is synthesized LOUDLY).
        materialize: Vec::new(),
        // …and no materialize_dirs subtrees (spec 03 §2.4a — the same
        // mirror rule: declarations live in the embedded manifest only).
        materialize_dirs: Vec::new(),
        // …and no library aliases (spec 03 §2.5 — the same mirror rule:
        // declarations live in the embedded manifest only).
        library_aliases: Vec::new(),
        // …and no checks (spec 26 §1 — the same mirror rule).
        checks: Default::default(),
        // …and no min-runtime floor (spec 03 §2.9 — the same mirror
        // rule: the floor is an authored declaration of the embedded
        // manifest; a synthesized mirror never invents one).
        min_runtime_tebako: None,
        // …and no interpreter-option defaults (spec 03 §2.7 — the same
        // mirror rule).
        interp_env: Default::default(),
        env_pass: Vec::new(),
    })
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Unix seconds → "YYYY-MM-DDTHH:MM:SSZ" (RFC 3339, UTC). The manifest's
/// `created` is a string the model never interprets; no time crate rides
/// along for one rendering.
pub(crate) fn rfc3339_utc(secs: u64) -> String {
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (hour, min, sec) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // civil-from-days (Howard Hinnant's algorithm, days-from-civil inverse).
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

/// The dispatcher binary the shims link to: the explicit override >
/// $TEBAKO_SHIM_BINARY > the `tebako-shim` sibling of the tebako binary
/// (the same sibling convention as tebako-bootstrap).
fn resolve_shim_binary(explicit: Option<&Path>) -> Result<PathBuf, TebakoError> {
    if let Some(p) = explicit {
        return Ok(p.to_path_buf());
    }
    if let Ok(env) = std::env::var("TEBAKO_SHIM_BINARY") {
        if !env.is_empty() {
            return Ok(PathBuf::from(env));
        }
    }
    let exe = std::env::current_exe().map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot determine the tebako binary: {e}"),
        )
    })?;
    let name = if cfg!(windows) {
        "tebako-shim.exe"
    } else {
        "tebako-shim"
    };
    Ok(exe
        .parent()
        .map(|d| d.join(name))
        .unwrap_or_else(|| PathBuf::from(name)))
}

// ---------------------------------------------------------------------
// signature verification (spec 09 — strict when the entry is signed,
// v1-legacy warn when it is not)
// ---------------------------------------------------------------------

/// The context one payload verification shares across its declared arms.
struct SignatureContext<'a, T: Transport> {
    home: &'a Path,
    fetcher: &'a Fetcher<T>,
    fetched: &'a FetchedPayload,
    plan: &'a InstallPlan,
    release: &'a Reference,
}

/// Verify the fetched payload against the registry entry's declared
/// signature arms (spec 09 §5 / §5b). Returns the verified signer keyid.
/// No declared arm → spec 37 §2.2's per-registry fail-closed rule first
/// (`UnsignedRegistryPayload`, exit 70, when the resolving registry's
/// book entry carries `require_signed: true`), then the spec 09 §3
/// v1-legacy rule (loud warn + audit line; `TEBAKO_REQUIRE_SIGNED=1`
/// hard-fails).
///
/// The ONE consumer-side policy point for registry payload fetches
/// (spec 09 §4): `finish_install` runs it at install time; the press
/// paths (compose.rs's closure, spawn.rs's provider fetch) run it before
/// the bytes enter the cache and before the lock pins their digest.
///
/// `release` is the reference the bytes actually came from — the
/// plan's primary, or one of its mirrors (spec 04 §2, MINOR 10). The
/// `.asc` derives from THIS ref, so a mirror serves the signature beside
/// the bytes it mirrors.
pub(crate) fn verify_signature<T: Transport>(
    home: &Path,
    fetcher: &Fetcher<T>,
    fetched: &FetchedPayload,
    plan: &InstallPlan,
    release: &Reference,
) -> Result<Option<String>, TebakoError> {
    use tebako_signer::pqc::{self, Arm, ArmVerdict, Capability, DeclaredArms, HybridOutcome};
    let declared = DeclaredArms {
        classical: plan.signature.is_some(),
        pqc: plan.pqc_signature.is_some(),
    };
    if !declared.classical && !declared.pqc {
        if let Some(registry) = &plan.require_signed {
            return Err(err(
                EX_TEBAKO_SHA,
                format!(
                    "{} is unsigned but registry '{registry}' requires signed rows (UnsignedRegistryPayload) — refusing to install; nothing was cached",
                    fetched.origin
                ),
            ));
        }
        if require_signed() {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "{} is unsigned and TEBAKO_REQUIRE_SIGNED=1 is set — refusing to install",
                    fetched.origin
                ),
            ));
        }
        eprintln!(
            "tebako: WARNING: {} is unsigned\n  — accepted for compatibility (the registry entry carries no signature); ask the publisher to sign the release",
            fetched.origin
        );
        journal(
            home,
            &format!("event=legacy-unsigned-accepted origin={}", fetched.origin),
        );
        return Ok(None);
    }

    // spec 09 §9's zero-interaction rule: the verification keyring is the
    // user's trusted keyring PLUS the embedded tamatebako root public key
    // (and the TEBAKO_TRUSTED_ROOT dev override's bundled key) — a
    // first-party signature verifies Trusted on a fresh machine.
    let context = SignatureContext {
        home,
        fetcher,
        fetched,
        plan,
        release,
    };
    let capability = pqc::capability();
    let mut keyring =
        tebako_signer::verification_keyring(home).map_err(|e| err(EX_TEBAKO_IO, e.to_string()))?;
    let classical = match &plan.signature {
        Some(sig) => Some(verify_arm(&context, sig, Arm::Classical, &mut keyring)?),
        None => None,
    };
    let pqc_arm = match &plan.pqc_signature {
        Some(sig) if matches!(capability, Capability::Enabled) => {
            Some(verify_arm(&context, sig, Arm::Pqc, &mut keyring)?)
        }
        _ => None,
    };
    match pqc::adjudicate(&declared, &(classical.clone(), pqc_arm.clone()), capability) {
        HybridOutcome::AuthenticatedClassical {
            keyid,
            pqc_arm_unverified,
        } => {
            if pqc_arm_unverified {
                eprintln!(
                    "tebako: WARNING: {} declares a pqc signature but this build cannot verify it (pqc capability missing) — the classical arm authenticated it",
                    fetched.origin
                );
                journal(
                    home,
                    &format!("event=pqc-arm-unverified origin={}", fetched.origin),
                );
            }
            journal(
                home,
                &format!(
                    "event=payload-signature-trusted origin={} signer={keyid}",
                    fetched.origin
                ),
            );
            Ok(Some(keyid))
        }
        HybridOutcome::AuthenticatedHybrid { keyid } => {
            if let Some(ArmVerdict::Trusted(classical_keyid)) = &classical {
                journal(
                    home,
                    &format!(
                        "event=payload-signature-trusted origin={} arm=classical signer={classical_keyid}",
                        fetched.origin
                    ),
                );
            }
            if let Some(ArmVerdict::Trusted(pqc_keyid)) = &pqc_arm {
                journal(
                    home,
                    &format!(
                        "event=payload-signature-trusted origin={} arm=pqc signer={pqc_keyid}",
                        fetched.origin
                    ),
                );
            }
            Ok(Some(keyid))
        }
        HybridOutcome::AuthenticatedPqc { keyid } => {
            journal(
                home,
                &format!(
                    "event=payload-signature-trusted origin={} arm=pqc signer={keyid}",
                    fetched.origin
                ),
            );
            Ok(Some(keyid))
        }
        HybridOutcome::InvalidArm { arm, keyid } => Err(err(
            EX_TEBAKO_SIGNATURE,
            format!(
                "signature verification failed for {} ({} arm, signer {}) — the payload or its signature is corrupt; nothing was cached",
                fetched.origin,
                arm.name(),
                keyid.unwrap_or_else(|| "unknown".to_string())
            ),
        )),
        HybridOutcome::UntrustedSigner { keyid } => Err(untrusted_signer(&fetched.origin, &keyid)),
        HybridOutcome::UnverifiedPqcCapabilityMissing => {
            if require_signed() {
                return Err(err(
                    EX_TEBAKO_SIGNATURE,
                    format!(
                        "{} declares only a pqc signature and this build cannot verify it — refusing under TEBAKO_REQUIRE_SIGNED=1",
                        fetched.origin
                    ),
                ));
            }
            eprintln!(
                "tebako: WARNING: {} declares only a pqc signature, which this build cannot verify (pqc capability missing)\n  — accepted for compatibility (sha256 integrity only); a pqc-capable toolchain verifies the arm",
                fetched.origin
            );
            journal(
                home,
                &format!("event=pqc-unverified-capability origin={}", fetched.origin),
            );
            Ok(None)
        }
        HybridOutcome::UnsignedArtifact => unreachable!("at least one arm is declared"),
    }
}

/// Verify one declared arm (spec 09 §5b) against the fetched bytes:
/// fetch the arm's `.asc` locator from the same release ref under the
/// same credential scope, verify strict, and check the registry pin
/// against the verified issuer (the primary-vs-subkey rule). A pin
/// mismatch is the SignerKeyChanged trust class (72) on the spot; the
/// Trusted/Untrusted/Invalid verdict is data for the declared-arms
/// adjudication.
fn verify_arm<T: Transport>(
    context: &SignatureContext<'_, T>,
    sig: &SignaturePin,
    arm: tebako_signer::pqc::Arm,
    keyring: &mut Vec<u8>,
) -> Result<tebako_signer::pqc::ArmVerdict, TebakoError> {
    use tebako_signer::pqc::ArmVerdict;
    let SignatureContext {
        home,
        fetcher,
        fetched,
        plan,
        release,
    } = context;
    let asc_ref = signature_reference(sig, release, &fetched.sha256, arm)?;
    // The `.asc` rides the same credential scope as the payload it
    // signs (spec 37 §5 — the registry row directed both fetches).
    let asc = fetcher
        .fetch_scoped(&asc_ref, plan.registry_alias.as_deref())
        .map_err(|e| {
            // A declared arm whose `.asc` does not fetch is the invalid
            // signing state (spec 09 §5b's declared-arms rule): exit 71
            // naming the arm, never a skip and never a downgrade.
            err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "{} declares a {} signature arm but its {} did not fetch ({e}) — the declared arm is missing; refusing to install; nothing was cached",
                    fetched.origin,
                    arm.name(),
                    asc_ref
                ),
            )
        })?;
    let mut retrieved = false;
    let issuer = loop {
        let outcome = tebako_signer::verify_detached_full(keyring, &fetched.bytes, &asc.bytes)
            .map_err(|e| err(EX_TEBAKO_SIGNATURE, e.to_string()))?;
        match outcome {
            tebako_signer::VerifyOutcome::Trusted(keyid) => {
                break trusted_issuer_keyid(keyid, &asc.bytes)
            }
            tebako_signer::VerifyOutcome::Untrusted(keyid) if !retrieved => {
                retrieved = true;
                // spec 09 §10: a signer ON THE TAMATEBAKO ROOT CHAIN is
                // retrieved from the trust-anchor channel and admitted
                // through the chain (never TOFU) — then the verification
                // re-runs against the widened keyring.
                match retrieve_payload_signer(home, sig)? {
                    Some(retrieval) => {
                        journal(
                            home,
                            &format!(
                                "event=key-retrieval keyid={} fingerprint={} source={} basis={}",
                                retrieval.keyid,
                                retrieval.fingerprint,
                                retrieval.source_url,
                                retrieval.basis.journal_label()
                            ),
                        );
                        *keyring = tebako_signer::verification_keyring(home)
                            .map_err(|e| err(EX_TEBAKO_IO, e.to_string()))?;
                    }
                    None => return Ok(ArmVerdict::Untrusted(keyid)),
                }
            }
            tebako_signer::VerifyOutcome::Untrusted(keyid) => {
                return Ok(ArmVerdict::Untrusted(keyid))
            }
            tebako_signer::VerifyOutcome::Invalid(keyid) => return Ok(ArmVerdict::Invalid(keyid)),
        }
    };
    // The pin names the signing key's PRIMARY keyid (the identity,
    // spec 09 §9); the signature may issue from a signing subkey —
    // resolve the issuer to its primary through the keyring before
    // comparing, so a subkey rotation never invalidates the pin.
    let issuer = issuer.to_ascii_lowercase();
    let pin = sig.keyid.to_ascii_lowercase();
    let primary = tebako_signer::primary_keyid_of(keyring, &issuer)
        .map_err(|e| err(EX_TEBAKO_SIGNATURE, e.to_string()))?;
    if issuer != pin && primary.as_deref() != Some(pin.as_str()) {
        let primary_note = primary
            .as_deref()
            .map_or_else(String::new, |p| format!(" (primary {p})"));
        let arm_note = match arm {
            tebako_signer::pqc::Arm::Classical => String::new(),
            tebako_signer::pqc::Arm::Pqc => " (pqc arm)".to_string(),
        };
        return Err(err(
            EX_TEBAKO_TRUST,
            format!(
                "{} is signed by {issuer}{primary_note} but the registry pins {pin}{arm_note} — the signer key changed (SignerKeyChanged); refusing to install; nothing was cached",
                fetched.origin
            ),
        ));
    }
    Ok(ArmVerdict::Trusted(issuer))
}

/// The verified issuer keyid from a Trusted outcome. librnp reports an
/// all-zero keyid for a v6 signature's `keyid()`; the issuer FINGERPRINT
/// subpacket carries the identity, and `keyid_bytes_from_fingerprint`
/// owns the v4-low / v6-high derivation (spec 09 §9).
fn trusted_issuer_keyid(keyid: String, signature: &[u8]) -> String {
    if keyid.is_empty() || keyid.bytes().all(|b| b == b'0') {
        tebako_signer::signature_issuer_fingerprint(signature)
            .ok()
            .and_then(|fp| tebako_signer::keyid_bytes_from_fingerprint(&fp).ok())
            .map(|bytes| tebako_signer::hex_lower(&bytes))
            .unwrap_or_else(|| keyid.to_ascii_lowercase())
    } else {
        keyid.to_ascii_lowercase()
    }
}

/// The named untrusted-signer error (exit 72) — spec 09 §4's shape; the
/// wording is the signer's single owner (the slice-fetch and
/// runtime-fetch sites print the same remediation).
fn untrusted_signer(origin: &str, keyid: &str) -> TebakoError {
    err(
        EX_TEBAKO_TRUST,
        tebako_signer::untrusted_signer_message(origin, keyid),
    )
}

/// The spec 09 §10 ceremony for a registry payload's pinned signer:
/// fetch the key from the trust-anchor channel, admit it ONLY through
/// the tamatebako root chain (never TOFU), and register it into the
/// trusted keyring. `Ok(None)` = offline (the pre-ceremony untrusted
/// outcome stands); the named `KeyRetrieval` failure journals
/// `event=key-retrieval-failed` and exits 72 (the trust class).
fn retrieve_payload_signer(
    home: &Path,
    sig: &SignaturePin,
) -> Result<Option<tebako_signer::KeyRetrieval>, TebakoError> {
    let fetch = |url: &str| crate::fetch::fetch_bytes(url).map_err(|e| e.to_string());
    match tebako_signer::retrieve_signer_key(
        home,
        &sig.keyid,
        tebako_resolve::cache::offline(),
        &fetch,
    ) {
        Ok(retrieval) => Ok(retrieval),
        Err(e) => {
            journal(
                home,
                &format!("event=key-retrieval-failed keyid={} reason={e}", sig.keyid),
            );
            Err(err(EX_TEBAKO_TRUST, e.to_string()))
        }
    }
}

/// [`verify_signature`] over the pipeline's staged tmp file (spec 05
/// §6): the bytes streamed to disk with the sha256 computed inline; the
/// signature pass reads the staged file once — never after the rename.
/// An unsigned plan reads nothing (the v1-legacy warn path needs no
/// bytes).
fn verify_signature_staged<T: Transport>(
    home: &Path,
    fetcher: &Fetcher<T>,
    staged: &StagedArtifact,
    plan: &InstallPlan,
    release: &Reference,
) -> Result<Option<String>, TebakoError> {
    let bytes = if plan.signature.is_some() || plan.pqc_signature.is_some() {
        std::fs::read(staged.tmp).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!(
                    "cannot read the staged {} for the signature check: {e}",
                    staged.tmp.display()
                ),
            )
        })?
    } else {
        Vec::new()
    };
    let fetched = FetchedPayload {
        bytes,
        origin: staged.origin.to_string(),
        sha256: staged.sha256.to_string(),
    };
    verify_signature(home, fetcher, &fetched, plan, release)
}

/// The `.asc` of a signature pin: a full reference, or an asset name
/// within the same release (the common case — the `.asc` rides the
/// release next to the artifact it signs).
///
/// One detached signature covers exactly ONE artifact's bytes, so a
/// release carrying N artifacts carries N ascs by convention:
/// `<artifact>.asc`. When the install already selected an artifact
/// (per-triplet registry entries, explicit `#artifact` forms), the asc
/// follows the SELECTED artifact — `sig.asc` is read as the exact name
/// only when no selection happened (universal payloads), which is also
/// the shape the registry's spec example documents. On a `tfs+oci:`
/// release there is no authored asc: the locator DERIVES from the signed
/// blob's digest (spec 38 §3's `sha256-<hex>.asc` sibling tag).
pub(crate) fn signature_reference(
    sig: &SignaturePin,
    release: &Reference,
    signed_blob_sha256: &str,
    arm: tebako_signer::pqc::Arm,
) -> Result<Reference, TebakoError> {
    if let Reference::Oci { host, repo, .. } = release {
        let tag = match arm {
            tebako_signer::pqc::Arm::Classical => tebako_resolve::signature_tag(signed_blob_sha256),
            tebako_signer::pqc::Arm::Pqc => tebako_resolve::pqc_signature_tag(signed_blob_sha256),
        };
        return Ok(Reference::Oci {
            host: host.clone(),
            repo: repo.clone(),
            tag: Some(tag),
            digest: None,
            sha256: None,
        });
    }
    let Some(asc) = &sig.asc else {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            "signature.asc is absent on a non-OCI release ref — the registry row is malformed (validation refuses this shape)",
        ));
    };
    if looks_like_reference(asc) {
        return Reference::parse(asc).map_err(|e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!("signature.asc does not parse: {e}"),
            )
        });
    }
    let mut reference = release.clone();
    match &mut reference {
        Reference::Service {
            artifact, sha256, ..
        } => {
            // The payload's own pin must not leak onto the signature asset.
            *sha256 = None;
            *artifact = Some(match artifact {
                Some(selected) => match arm {
                    tebako_signer::pqc::Arm::Classical => format!("{selected}.asc"),
                    tebako_signer::pqc::Arm::Pqc => format!("{selected}.pqc.asc"),
                },
                None => asc.clone(),
            });
            Ok(reference)
        }
        _ => Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "signature.asc '{asc}' is an asset name but the release is not a service release — name a full reference instead"
            ),
        )),
    }
}

/// `TEBAKO_REQUIRE_SIGNED` truthiness (mirrors the bootstrap's rule:
/// set and not "0"). pub(crate): the runtime resolver (resolve.rs)
/// applies the same rule to the runtime fetch (spec 09 §4 G1).
pub fn require_signed() -> bool {
    std::env::var("TEBAKO_REQUIRE_SIGNED").is_ok_and(|v| !v.is_empty() && v != "0")
}

/// Append one line to the audit journal (<home>/journal.log), mirroring
/// the bootstrap's convention. Best-effort: journaling never fails the
/// install. pub(crate): the runtime resolver journals the runtime
/// fetch's trust outcomes through the same line (spec 09 §4 G1).
pub(crate) fn journal(home: &Path, line: &str) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(home);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(home.join("journal.log"))
    {
        let _ = writeln!(f, "{now} {line}");
    }
}

// ---------------------------------------------------------------------
// uninstall
// ---------------------------------------------------------------------

/// What an uninstall removed.
#[derive(Debug)]
pub struct UninstallOutcome {
    pub name: String,
    pub versions: Vec<String>,
    pub shims_removed: Vec<PathBuf>,
    /// The engine class when the removal was a runtime-own claim rather
    /// than a payload (tebako#997) — `None` for the payload form.
    pub runtime_own: Option<String>,
    /// True when `--keep-cache` left the payload's cached image behind.
    pub kept_cache: bool,
}

/// What a full `tebako uninstall --all` run removed and kept.
#[derive(Debug)]
pub struct UninstallAllOutcome {
    pub removed: Vec<PathBuf>,
    pub kept: Vec<PathBuf>,
}

/// `tebako uninstall <name>`: remove the payload's shims and its cache
/// entry (`payloads/<name>/`). The trust-anchor digests are journaled
/// BEFORE removal — the audit line is where the markers survive.
///
/// The name's owner decides the form: installed payload versions take the
/// payload path (the collision rule's winner); with no payload versions,
/// a runtime-own claim (tebako#997) takes its own — the exact reverse of
/// the engine install's registration: the claim record AND the shim link,
/// journaled. Neither present is the named not-installed error.
pub fn uninstall(home: &Path, name: &str) -> Result<UninstallOutcome, TebakoError> {
    uninstall_with(home, name, false)
}

/// `tebako uninstall <name> --keep-cache`: remove the payload's shims and
/// claims while leaving `payloads/<name>/` in place.
pub fn uninstall_with(
    home: &Path,
    name: &str,
    keep_cache: bool,
) -> Result<UninstallOutcome, TebakoError> {
    manifest::check_path_component("payload name", name).map_err(map_shim)?;
    let versions = tebako_shim::resolve::installed_versions(home, name).map_err(map_shim)?;
    if versions.is_empty() {
        if let Some(claim) = tebako_shim::runtime_own::claim_for(home, name).map_err(map_shim)? {
            tebako_shim::runtime_own::remove(home, name).map_err(map_shim)?;
            let shims_removed = manage::unlink_shims(home, std::slice::from_ref(&name.to_string()))
                .map_err(map_shim)?;
            journal(
                home,
                &format!(
                    "event=runtime-own-uninstall command={name} engine={}",
                    claim.engine
                ),
            );
            return Ok(UninstallOutcome {
                name: name.to_string(),
                versions,
                shims_removed,
                runtime_own: Some(claim.engine),
                kept_cache: false,
            });
        }
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "'{name}' is not installed ({} has no versions, and no runtime-own claim stands)",
                home.join("payloads").join(name).display()
            ),
        ));
    }

    // Every command the payload provides, across all installed versions;
    // the payload name itself covers the simple-app convention.
    let mut commands = BTreeSet::from([name.to_string()]);
    let mut anchors: Vec<(String, String)> = Vec::new();
    for v in &versions {
        let record = manifest::payload_record(home, name, v);
        if let Ok(m) = Manifest::load(&record.manifest_mirror) {
            for e in m.all_shim_name_candidates() {
                commands.insert(e);
            }
        }
        if let Ok(text) = std::fs::read_to_string(&record.sha_marker) {
            if let Some(sha) = text.split_whitespace().next() {
                anchors.push((v.clone(), sha.to_string()));
            }
        }
    }

    let mut aliases = config::load_aliases(home).map_err(map_shim)?;
    let alias_names: Vec<String> = aliases
        .iter()
        .filter(|(_, target)| {
            matches!(target, config::AliasTarget::Payload { payload, .. } if payload == name)
        })
        .map(|(alias, _)| alias.clone())
        .collect();
    if !alias_names.is_empty() {
        aliases.retain(|_, target| {
            !matches!(target, config::AliasTarget::Payload { payload, .. } if payload == name)
        });
        config::save_aliases(home, &aliases).map_err(map_shim)?;
        commands.extend(alias_names);
    }
    let commands: Vec<String> = commands.into_iter().collect();
    let shims_removed = manage::unlink_shims(home, &commands).map_err(map_shim)?;
    let mut owners = config::load_link_owners(home).map_err(map_shim)?;
    owners.retain(|_, owner| owner.payload.as_str() != name);
    config::save_link_owners(home, &owners).map_err(map_shim)?;

    let dir = home.join("payloads").join(name);
    if keep_cache {
        journal(
            home,
            &format!(
                "event=payload-cache-kept name={name} versions={}",
                versions.join(",")
            ),
        );
    } else {
        std::fs::remove_dir_all(&dir).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot remove {}: {e}", dir.display()),
            )
        })?;
    }

    for (v, sha) in &anchors {
        journal(
            home,
            &format!("event=payload-uninstalled name={name} version={v} sha256={sha}"),
        );
    }
    Ok(UninstallOutcome {
        name: name.to_string(),
        versions,
        shims_removed,
        runtime_own: None,
        kept_cache: keep_cache,
    })
}

/// `tebako uninstall --all [--keep-cache]`: clean removal of every entry
/// under the tebako home; `--keep-cache` leaves the payload and runtime
/// caches (`payloads/`, `runtimes/`) in place. Reports every removed and
/// kept path.
pub fn uninstall_all(home: &Path, keep_cache: bool) -> Result<UninstallAllOutcome, TebakoError> {
    let mut removed = Vec::new();
    let mut kept = Vec::new();
    let rd = match std::fs::read_dir(home) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(UninstallAllOutcome { removed, kept })
        }
        Err(e) => {
            return Err(err(
                EX_TEBAKO_IO,
                format!("cannot read {}: {e}", home.display()),
            ))
        }
    };
    let mut entries: Vec<(String, PathBuf)> = rd
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, path) in entries {
        if keep_cache && (name == "payloads" || name == "runtimes") {
            kept.push(path);
            continue;
        }
        let result = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        result.map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot remove {}: {e}", path.display()),
            )
        })?;
        removed.push(path);
    }
    if !keep_cache && home.is_dir() {
        let empty = std::fs::read_dir(home)
            .map(|mut rd| rd.next().is_none())
            .unwrap_or(false);
        if empty {
            let _ = std::fs::remove_dir(home);
            removed.push(home.to_path_buf());
        }
    }
    Ok(UninstallAllOutcome { removed, kept })
}

/// The TOFU prompt's acceptance grammar: an explicit y/yes, nothing
/// else — a blank line, EOF, or any other answer declines (the default
/// answer is fail-closed).
fn consent_answered_yes(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

#[cfg(test)]
mod tests {
    /// tebako#996: the PATH order relation the shadow note keys on —
    /// shims leading, trailing, absent, and a non-executable file never
    /// resolving. POSIX exec-bit form; Windows rides the PATHEXT arm of
    /// the same helper (covered by the leg there).
    #[cfg(unix)]
    #[test]
    fn existing_resolution_orders_the_shims_dir_and_the_provider() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!("tebako-shadow-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let shims = home.join("shims");
        let mise = root.join("mise");
        let system = root.join("system");
        for dir in [&shims, &mise, &system] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let provider = mise.join("ruby");
        std::fs::write(&provider, b"#!").unwrap();
        std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o755)).unwrap();
        // a non-executable namesake is not a resolution
        std::fs::write(system.join("ruby"), b"not-exec").unwrap();

        let env_with = |path: String| super::BTreeMap::from([("PATH".to_string(), path)]);

        let env = env_with(format!("{}:{}", shims.display(), mise.display()));
        assert_eq!(
            super::existing_resolution(&env, &home, "ruby"),
            Some(super::Shadow::Shadows(provider.clone()))
        );
        let env = env_with(format!("{}:{}", mise.display(), shims.display()));
        assert_eq!(
            super::existing_resolution(&env, &home, "ruby"),
            Some(super::Shadow::Trails(provider.clone()))
        );
        let env = env_with(mise.display().to_string());
        assert_eq!(
            super::existing_resolution(&env, &home, "ruby"),
            Some(super::Shadow::NotOnPath(provider.clone()))
        );
        let env = env_with(format!("{}:{}", shims.display(), system.display()));
        assert_eq!(super::existing_resolution(&env, &home, "ruby"), None);
        // no PATH in the env at all → no resolution
        assert_eq!(
            super::existing_resolution(&super::BTreeMap::new(), &home, "ruby"),
            None
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_tofu_answer_grammar_accepts_only_an_explicit_yes() {
        for yes in ["y", "Y", "yes", "YES", "  Yes  \n"] {
            assert!(super::consent_answered_yes(yes), "{yes:?}");
        }
        for no in ["", "\n", "n", "no", "nope", "ye", "yes please", "y y"] {
            assert!(!super::consent_answered_yes(no), "{no:?}");
        }
    }
}
