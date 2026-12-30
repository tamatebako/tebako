//! The dispatch-time registry cache (spec 04 §2 + spec 05 §4 discipline,
//!): the shim's registry-default chain link resolves EVERY
//! registry form through tebako-resolve — service contents API, pinned
//! release artifact, git blob, `file://` — and remote registries ride a
//! per-ref cache so dispatch never blocks on the network twice in a row:
//!
//! ```text
//! ~/.tebako/registries/<sha256-of-canonical-ref>.yaml        # the registry bytes
//! ~/.tebako/registries/<sha256-of-canonical-ref>.fetched-at  # unix seconds
//! ```
//!
//! Semantics (locked with the item):
//!
//! - fresh cache (age < [`REGISTRY_TTL`], 24 h) → read the cache, no fetch;
//! - stale/missing cache, online → fetch through tebako-resolve, publish
//!   tmp + rename, then read;
//! - stale cache + fetch FAILED → serve the stale cache LOUD (stderr +
//!   journal `event=stale-registry-serve`; spec 05 §4,) —
//!   the trust anchor is the artifact's `.sha256`/`.asc` at fetch time,
//!   never the registry's freshness; a MISSING cache + fetch failed
//!   stays the named error;
//! - `TEBAKO_OFFLINE` → the cache (ANY age) or a named error — never a
//!   fetch attempt;
//! - `file://` refs (and hand-authored plain paths) read directly, no
//!   cache at all;
//! - `tfs+oci:` refs (spec 38 §4): a DIGEST-pulled ref is
//!   pinned-immutable — cached forever, never re-fetched, TTL
//!   inapplicable; a TAG-pulled ref rides the 24 h TTL, but a stale
//!   cache whose manifest digest still matches the registry's (the
//!   `<sha>.oci-manifest` sidecar recorded at fetch time) re-serves
//!   WITHOUT the blob pull — the fetched-at marker is touched;
//! - `tebako update-registries` ([`refresh`]) force-renews the cache;
//!   `tebako add-registry` primes it with the bytes it already fetched;
//! - the chase (spec 04 §2a, tebako#1100 — [`chase`]) rides this cache
//!   per hop: a chased registry is just another dispatch-time read.

use std::path::{Path, PathBuf};

use tebako_resolve::registry::RegistryRef;
use tebako_resolve::{Fetcher, Registry, ResolveError, Transport};

use crate::{fail, Ctx, ShimError, EX_TEBAKO_IO, EX_TEBAKO_MANIFEST, EX_TEBAKO_UNAVAILABLE};

/// Dispatch-cache freshness window: 24 hours.
pub const REGISTRY_TTL_SECS: u64 = 24 * 3600;

/// The directory the per-ref cache lives in (`~/.tebako/registries`).
pub fn registries_dir(home: &Path) -> PathBuf {
    home.join("registries")
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn offline(ctx: &Ctx) -> bool {
    let offline = ctx
        .env_get("TEBAKO_OFFLINE")
        .is_some_and(|v| !v.is_empty() && v != "0");
    let airgap =
        tpkg::jail::airgap_from_env(|k| ctx.env_get(k).map(str::to_string)).unwrap_or(false);
    offline || airgap
}

/// `file://` refs and hand-authored plain paths read directly (the
/// lenient read side — `tebako add-registry` only ever WRITES canonical
/// refs, but a hand-maintained config.yaml may carry a path).
fn local_registry_path(reg_ref: &str) -> Option<PathBuf> {
    if let Some(rest) = reg_ref.strip_prefix("file://") {
        // RFC 8089 drive-path recovery (file:///C:/x → C:/x on Windows),
        // the same rule tebako-http's reader applies.
        return Some(PathBuf::from(tebako_http::file_path_from_url(rest)));
    }
    // A plain absolute path (`/x`, `C:\x`) or an explicit relative one —
    // never a bare name (that is a registry ref's grammar, not a path).
    if Path::new(reg_ref).is_absolute()
        || reg_ref.starts_with("./")
        || reg_ref.starts_with("../")
        || reg_ref.starts_with(".\\")
        || reg_ref.starts_with("..\\")
    {
        Some(PathBuf::from(reg_ref))
    } else {
        None
    }
}

fn cache_key(canonical_ref: &str) -> String {
    tebako_resolve::sha256_hex(canonical_ref.as_bytes())
}

fn cache_file(home: &Path, canonical_ref: &str) -> PathBuf {
    registries_dir(home).join(format!("{}.yaml", cache_key(canonical_ref)))
}

fn fetched_at_file(home: &Path, canonical_ref: &str) -> PathBuf {
    registries_dir(home).join(format!("{}.fetched-at", cache_key(canonical_ref)))
}

fn read_fetched_at(home: &Path, canonical_ref: &str) -> Option<u64> {
    std::fs::read_to_string(fetched_at_file(home, canonical_ref))
        .ok()
        .and_then(|t| t.trim().parse().ok())
}

/// The spec 38 §4 sidecar: the manifest digest a tag-pulled OCI
/// registry's cached bytes were pulled under (`<sha>.oci-manifest`).
fn oci_manifest_file(home: &Path, canonical_ref: &str) -> PathBuf {
    registries_dir(home).join(format!("{}.oci-manifest", cache_key(canonical_ref)))
}

fn read_oci_manifest(home: &Path, canonical_ref: &str) -> Option<String> {
    std::fs::read_to_string(oci_manifest_file(home, canonical_ref))
        .ok()
        .map(|t| t.trim().to_string())
}

/// Renew the freshness marker without re-caching the bytes (the OCI
/// digest re-serve: the cached bytes are current by proof).
fn touch_fetched_at(home: &Path, canonical_ref: &str) -> Result<(), ShimError> {
    std::fs::write(
        fetched_at_file(home, canonical_ref),
        format!("{}\n", now_unix()),
    )
    .map_err(|e| {
        ShimError::new(
            EX_TEBAKO_IO,
            format!("cannot write the fetched-at marker: {e}"),
        )
    })
}

/// Write the cache (tmp + rename, like every cache-managed file). An
/// OCI manifest digest, when the pull supplied one, lands in the
/// `<sha>.oci-manifest` sidecar (spec 38 §4).
fn prime_unchecked(
    home: &Path,
    canonical_ref: &str,
    bytes: &[u8],
    oci_manifest: Option<&str>,
) -> Result<(), ShimError> {
    let dir = registries_dir(home);
    std::fs::create_dir_all(&dir).map_err(|e| {
        ShimError::new(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", dir.display()),
        )
    })?;
    let file = cache_file(home, canonical_ref);
    let tmp = dir.join(format!(
        ".{}.{}.tmp",
        file.file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default(),
        std::process::id()
    ));
    std::fs::write(&tmp, bytes).map_err(|e| {
        ShimError::new(EX_TEBAKO_IO, format!("cannot write {}: {e}", tmp.display()))
    })?;
    std::fs::rename(&tmp, &file).map_err(|e| {
        ShimError::new(
            EX_TEBAKO_IO,
            format!("cannot install {}: {e}", file.display()),
        )
    })?;
    if let Some(digest) = oci_manifest {
        std::fs::write(
            oci_manifest_file(home, canonical_ref),
            format!("{digest}\n"),
        )
        .map_err(|e| {
            ShimError::new(
                EX_TEBAKO_IO,
                format!("cannot write the oci-manifest sidecar: {e}"),
            )
        })?;
    }
    std::fs::write(
        fetched_at_file(home, canonical_ref),
        format!("{}\n", now_unix()),
    )
    .map_err(|e| {
        ShimError::new(
            EX_TEBAKO_IO,
            format!("cannot write the fetched-at marker: {e}"),
        )
    })
}

/// Prime the cache with already-fetched bytes (the `tebako add-registry`
/// flow fetched the registry once to validate it — those bytes ARE the
/// first cache entry). No-op for `file://` refs (they read directly).
pub fn prime(home: &Path, canonical_ref: &str, bytes: &[u8]) -> Result<(), ShimError> {
    prime_with_oci_digest(home, canonical_ref, bytes, None)
}

/// [`prime`] plus the OCI manifest digest the bytes were pulled under
/// (spec 38 §4's sidecar; `None` for non-OCI refs and digest-pulled
/// refs, which never consult it).
pub fn prime_with_oci_digest(
    home: &Path,
    canonical_ref: &str,
    bytes: &[u8],
    oci_manifest: Option<&str>,
) -> Result<(), ShimError> {
    if local_registry_path(canonical_ref).is_some() {
        return Ok(());
    }
    let parsed = RegistryRef::parse(canonical_ref).map_err(|e| {
        ShimError::new(
            EX_TEBAKO_MANIFEST,
            format!("cannot prime the registry cache for '{canonical_ref}': {e}"),
        )
    })?;
    if !parsed.is_remote() {
        return Ok(());
    }
    prime_unchecked(home, &parsed.as_canonical_string(), bytes, oci_manifest)
}

fn parse_registry(bytes: &[u8], origin: &str) -> Result<Registry, ShimError> {
    let text = String::from_utf8(bytes.to_vec()).map_err(|e| {
        ShimError::new(
            EX_TEBAKO_MANIFEST,
            format!("the registry from {origin} is not UTF-8: {e}"),
        )
    })?;
    Registry::from_yaml(&text).map_err(|e| {
        ShimError::new(
            EX_TEBAKO_MANIFEST,
            format!("cannot parse the registry from {origin}: {e}"),
        )
    })
}

fn map_resolve(home: &Path, reg_ref: &str, e: ResolveError) -> ShimError {
    let code = match &e {
        ResolveError::Sha256Mismatch { .. } => crate::EX_TEBAKO_SHA,
        ResolveError::LockTimeout { .. } | ResolveError::CacheIo { .. } => EX_TEBAKO_IO,
        ResolveError::Registry(_)
        | ResolveError::Reference(_)
        | ResolveError::OciInsecureTransport { .. }
        | ResolveError::OciLoopbackSchemeInvalid { .. }
        | ResolveError::DockerConfigMalformed { .. }
        | ResolveError::DockerCredentialHelperUnsupported { .. } => EX_TEBAKO_MANIFEST,
        _ => EX_TEBAKO_UNAVAILABLE,
    };
    ShimError::new(
        code,
        format!(
            "cannot resolve registry \"{reg_ref}\" at dispatch time: {e}\n  retry, or run `tebako update-registries`; the dispatch cache lives in {}",
            registries_dir(home).display()
        ),
    )
}

/// Read + parse the cached registry bytes.
fn serve_cached(cache: &Path) -> Result<Registry, ShimError> {
    let bytes = std::fs::read(cache).map_err(|e| {
        ShimError::new(
            EX_TEBAKO_IO,
            format!("cannot read the cached registry {}: {e}", cache.display()),
        )
    })?;
    parse_registry(&bytes, &format!("the dispatch cache {}", cache.display()))
}

/// The CACHE-ONLY read of a registry (spec 04 §2, MINOR 13's
/// installed-artifact warning): the local `file://`/plain path directly,
/// else the existing dispatch-cache bytes — NEVER a fetch. `None` when
/// the registry is not cached or does not parse.
pub fn cached_registry(home: &Path, reg_ref: &str) -> Option<Registry> {
    if let Some(path) = local_registry_path(reg_ref) {
        let bytes = std::fs::read(&path).ok()?;
        return parse_registry(&bytes, &path.display().to_string()).ok();
    }
    let parsed = RegistryRef::parse(reg_ref).ok()?;
    let canonical = parsed.as_canonical_string();
    let cache = cache_file(home, &canonical);
    if !cache.is_file() {
        return None;
    }
    serve_cached(&cache).ok()
}

/// Resolve the registry `reg_ref` names for the dispatch-time chain:
/// `file://`/plain paths directly, remote refs cache-first (fresh cache,
/// else fetch + prime; `TEBAKO_OFFLINE` = cache-or-named-error).
pub fn registry_for(home: &Path, reg_ref: &str, ctx: &Ctx) -> Result<Registry, ShimError> {
    registry_for_with(home, reg_ref, &Fetcher::new(), offline(ctx), now_unix())
}

/// The transport/clock-injected half of [`registry_for`] (tests).
pub fn registry_for_with<T: Transport>(
    home: &Path,
    reg_ref: &str,
    fetcher: &Fetcher<T>,
    offline: bool,
    now: u64,
) -> Result<Registry, ShimError> {
    // Local forms read directly, no cache (and no fetch).
    if let Some(path) = local_registry_path(reg_ref) {
        let bytes = std::fs::read_to_string(&path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                ShimError::new(
                    EX_TEBAKO_MANIFEST,
                    format!("registry file {} does not exist", path.display()),
                )
            } else {
                ShimError::new(
                    EX_TEBAKO_IO,
                    format!("cannot read registry {}: {e}", path.display()),
                )
            }
        })?;
        return parse_registry(bytes.as_bytes(), &path.display().to_string());
    }
    let parsed = RegistryRef::parse(reg_ref).map_err(|e| {
        ShimError::new(
            EX_TEBAKO_MANIFEST,
            format!("registry ref \"{reg_ref}\" is invalid: {e}"),
        )
    })?;
    let canonical = parsed.as_canonical_string();
    let cache = cache_file(home, &canonical);
    let age = read_fetched_at(home, &canonical).map(|t| now.saturating_sub(t));

    if offline {
        if cache.is_file() {
            return serve_cached(&cache);
        }
        return fail(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "registry \"{canonical}\" is not in the dispatch cache ({}) and TEBAKO_OFFLINE is set\n  run `tebako update-registries` while online",
                registries_dir(home).display()
            ),
        );
    }

    // spec 38 §4's TTL mapping: a DIGEST-pulled OCI registry is the
    // pinned-immutable form — cached forever, never re-fetched; a
    // tag-pulled one rides the ordinary TTL.
    let oci_tag_pulled = matches!(&parsed, RegistryRef::Oci(_)) && !parsed.is_digest_pinned();
    let oci_digest_pulled = parsed.is_digest_pinned();

    if cache.is_file() && (oci_digest_pulled || age.is_some_and(|a| a < REGISTRY_TTL_SECS)) {
        return serve_cached(&cache);
    }

    // A STALE tag-pulled OCI cache whose manifest digest still matches
    // the registry's re-serves without the blob pull (spec 38 §4): the
    // sidecar recorded at fetch time is the comparison anchor. A failed
    // digest check falls through to the full fetch, whose own failure
    // the stale-serve below then covers.
    if oci_tag_pulled && cache.is_file() {
        if let Ok(Some(digest)) = fetcher.oci_manifest_digest(&parsed) {
            if read_oci_manifest(home, &canonical).as_deref() == Some(digest.as_str()) {
                touch_fetched_at(home, &canonical)?;
                return serve_cached(&cache);
            }
        }
    }

    // Stale or missing: fetch, publish, read. A PRESENT-but-stale cache
    // whose refresh failed serves LOUD (spec 05 §4's stale-serve,
    //); a MISSING cache keeps the named error.
    // spec 06 §5a's wiring rule: the network read renders through
    // tebako-term — a one-shot quiet-gated line (an index read, not an
    // artifact stream — no bar).
    tebako_term::set::ProgressSet::stderr().line(&format!("fetching registry {canonical}"));
    match fetcher.fetch_registry_with_oci_digest(&parsed) {
        Ok((bytes, oci_manifest)) => {
            prime_unchecked(home, &canonical, &bytes, oci_manifest.as_deref())?;
            parse_registry(&bytes, &canonical)
        }
        Err(e) if cache.is_file() => {
            // spec 05 §4 (locked): NOT a silent fallback — the trust
            // anchor is the artifact's .sha256/.asc verified at fetch
            // time, never the registry's freshness.
            eprintln!(
                "tebako-shim: warning: serving stale registry {canonical} — fetch failed: {e}"
            );
            crate::runtime::journal(
                home,
                &format!("event=stale-registry-serve ref={canonical} error={e}"),
            );
            serve_cached(&cache)
        }
        Err(e) => Err(map_resolve(home, &canonical, e)),
    }
}

/// The chase at dispatch time (spec 04 §2a, tebako#1100): a payload-name
/// miss in a registry carrying `packages:` rows chases each row's
/// `registry:` exactly ONE bounded hop, fetched through THIS cache —
/// 24 h TTL, stale-serve, and `TEBAKO_OFFLINE` cache-or-named-error
/// apply per hop exactly as they apply to any dispatch-time registry
/// read. Every hop is journaled (`event=registry-chase`); a row naming
/// the chasing registry itself is the hard `ChaseCycle` refusal (the
/// manifest class — a malformation of the chasing document, not a miss).
pub fn chase(
    home: &Path,
    primary_ref: &str,
    primary: &Registry,
    name: &str,
    ctx: &Ctx,
) -> Result<tebako_resolve::ChaseReport, ShimError> {
    let report = tebako_resolve::chase_packages(primary_ref, primary, name, |chased_ref| {
        registry_for(home, chased_ref, ctx).map_err(|e| e.message)
    })
    // The engine's one hard refusal is ChaseCycle (spec 04 §2a) — the
    // chasing document's malformation, the manifest class (65).
    .map_err(|e| ShimError::new(EX_TEBAKO_MANIFEST, e.to_string()))?;
    for line in report.journal_lines(primary_ref, name) {
        crate::runtime::journal(home, &line);
    }
    Ok(report)
}

/// What [`refresh`] did with one registry ref.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshOutcome {
    /// `file://`/plain path: reads directly, nothing to cache.
    LocalSkipped,
    /// Fetched and (re-)published into the dispatch cache.
    Refreshed,
}

/// Force-renew one registry's dispatch cache (`tebako update-registries`).
pub fn refresh(home: &Path, reg_ref: &str) -> Result<RefreshOutcome, ShimError> {
    refresh_with(home, reg_ref, &Fetcher::new())
}

/// The transport-injected half of [`refresh`] (tests).
pub fn refresh_with<T: Transport>(
    home: &Path,
    reg_ref: &str,
    fetcher: &Fetcher<T>,
) -> Result<RefreshOutcome, ShimError> {
    if local_registry_path(reg_ref).is_some() {
        return Ok(RefreshOutcome::LocalSkipped);
    }
    let parsed = RegistryRef::parse(reg_ref).map_err(|e| {
        ShimError::new(
            EX_TEBAKO_MANIFEST,
            format!("registry ref \"{reg_ref}\" is invalid: {e}"),
        )
    })?;
    let canonical = parsed.as_canonical_string();
    // spec 06 §5a's wiring rule: the network read renders through
    // tebako-term — a one-shot quiet-gated line (an index read, not an
    // artifact stream — no bar).
    tebako_term::set::ProgressSet::stderr().line(&format!("fetching registry {canonical}"));
    let (bytes, oci_manifest) = fetcher
        .fetch_registry_with_oci_digest(&parsed)
        .map_err(|e| map_resolve(home, &canonical, e))?;
    // refresh proves the registry still parses before caching it
    parse_registry(&bytes, &canonical)?;
    prime_unchecked(home, &canonical, &bytes, oci_manifest.as_deref())?;
    Ok(RefreshOutcome::Refreshed)
}

/// The dispatch-cache state of one registered registry (doctor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryFreshness {
    /// `file://`/plain path: no cache involved (the file's existence is
    /// the doctor's separate check).
    Local,
    /// Cached, age below the TTL (seconds).
    Fresh(u64),
    /// Cached but older than the TTL (seconds) — the next dispatch
    /// refreshes it; offline dispatch still resolves from it.
    Stale(u64),
    /// Remote and not cached: online dispatch fetches on demand, offline
    /// dispatch fails — `tebako update-registries` fixes it ahead of time.
    Missing,
    /// The configured ref does not parse.
    BadRef(String),
}

/// The freshness of one registered registry's dispatch cache.
pub fn freshness(home: &Path, reg_ref: &str) -> RegistryFreshness {
    freshness_at(home, reg_ref, now_unix())
}

/// The clock-injected half of [`freshness`] (tests).
pub fn freshness_at(home: &Path, reg_ref: &str, now: u64) -> RegistryFreshness {
    if local_registry_path(reg_ref).is_some() {
        return RegistryFreshness::Local;
    }
    let Ok(parsed) = RegistryRef::parse(reg_ref) else {
        return RegistryFreshness::BadRef(reg_ref.to_string());
    };
    let canonical = parsed.as_canonical_string();
    if !cache_file(home, &canonical).is_file() {
        return RegistryFreshness::Missing;
    }
    match read_fetched_at(home, &canonical) {
        Some(t) => {
            let age = now.saturating_sub(t);
            // spec 38 §4: a digest-pulled OCI registry is
            // pinned-immutable — TTL inapplicable, never stale.
            if parsed.is_digest_pinned() || age < REGISTRY_TTL_SECS {
                RegistryFreshness::Fresh(age)
            } else {
                RegistryFreshness::Stale(age)
            }
        }
        None => RegistryFreshness::Missing,
    }
}
