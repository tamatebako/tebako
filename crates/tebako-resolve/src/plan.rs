//! The fetch pipeline (spec 05 §6, locked 2026-09-18): a `FetchPlan` of
//! artifacts executed by a std::thread worker pool — concurrent artifact
//! streams, per-artifact progress through tebako-term v2, integrity
//! checked INLINE (streaming sha256 into the tmp file, one pass,
//! constant memory), the commit closure (signature verification, the
//! store's lock + rename + markers) running per artifact right after ITS
//! download completes, overlapped with the plan's remaining streams.
//!
//! The failure law: any artifact's transport/hash/commit failure cancels
//! the plan — in-flight streams abort at the next chunk, queued items
//! never start, the pool joins, every tmp file is dropped, and the FIRST
//! named error surfaces. A partial install never appears in the store
//! (tmp+rename makes the bytes invisible; the cancel path removes the
//! tmp files — test-proven, [`tests`]).
//!
//! The pipeline fetches ARTIFACTS. Release-index reads (shards,
//! monoliths, sums, registry YAML) stay small buffered GETs elsewhere.

use std::collections::VecDeque;
// The trait is in scope for HashWriter's impl without the import; the
// import serves the git arm's `write_all` (and the test rendezvous) —
// under default-features = false (tebako-bootstrap) an ungated import
// is the one unused-import warning.
#[cfg(any(feature = "git", test))]
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use sha2::Digest as _;
use tebako_http::FetchError;
use tebako_term::set::ProgressSet;

use crate::error::ResolveError;
use crate::reference::{Reference, Service};
use crate::transport::{Transport, DOWNLOAD_ATTEMPTS};

/// The default worker count (spec 05 §6 — docker's number).
pub const DEFAULT_FETCH_JOBS: usize = 3;
/// The `TEBAKO_FETCH_JOBS` env knob (over the config's `fetch_jobs`).
pub const FETCH_JOBS_ENV: &str = "TEBAKO_FETCH_JOBS";

/// Resolve the worker count: `TEBAKO_FETCH_JOBS` over the config's
/// `fetch_jobs` over [`DEFAULT_FETCH_JOBS`]. An unparseable or zero
/// value is a NAMED error (spec 05 §6), never a silent clamp.
pub fn resolve_fetch_jobs(env: Option<String>, config: Option<u32>) -> Result<usize, ResolveError> {
    let value = match (env, config) {
        (Some(v), _) => v,
        (None, Some(c)) => c.to_string(),
        (None, None) => return Ok(DEFAULT_FETCH_JOBS),
    };
    let trimmed = value.trim();
    match trimmed.parse::<usize>() {
        Ok(n) if n >= 1 => Ok(n),
        _ => Err(ResolveError::InvalidFetchJobs {
            value: value.clone(),
        }),
    }
}

/// One artifact of a plan: what to fetch, the trust pin, where the tmp
/// lands, and the commit closure owning the install semantics
/// (signature verification + the store's lock/rename/markers).
///
/// The `'plan` lifetime lets commit closures borrow the caller's state
/// (the resolver, the journal sink) — sound because [`execute_plan`]
/// joins its scoped worker threads before returning.
/// The commit closure's type — install the verified staged bytes (see
/// [`FetchItem::commit`]). Aliased because the bare `Box<dyn …>`
/// spelling trips clippy's type_complexity, and the name reads better
/// at every use site.
pub type CommitClosure<'plan> =
    Box<dyn FnOnce(&StagedArtifact<'_>) -> Result<CommitReport, ResolveError> + Send + 'plan>;

/// The OCI artifact class a `Reference::Oci` plan item's manifest must
/// resolve as (spec 38 §3's shape law): the payload lane serves payload
/// artifacts, the runtime lane (spec 38 §5.4) serves spec-36 runtime
/// bundles. This is the plan's feature-ungated dispatch hint — the
/// mapping onto tebako-oci's class vocabulary lives at the ONE stream
/// site in `stream_once`, so the bootstrap build (oci off) compiles the
/// same item shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OciClass {
    /// A payload image (`ArtifactClass::Payload` — the payload lane).
    #[default]
    Payload,
    /// A spec-36 runtime bundle (`ArtifactClass::RuntimeBundle` — spec
    /// 38 §5.4's runtime lane).
    RuntimeBundle,
}

/// The resume anchor of an item whose digest check lives in its commit
/// closure rather than in the pipeline's inline pin (spec 05 §6, spec 09
/// §4's signature-before-digest order): the expected digest that names
/// and bounds the resume part, plus the stable directory the part lives
/// in across attempts and runs. The anchor changes only what is FETCHED;
/// the joined object is re-digested over its full length and verified at
/// the commit exactly as a cold fetch is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumeAnchor {
    /// The expected digest (the part's pin prefix and the join's bound).
    pub pin: String,
    /// Where the part survives across attempts and runs — outside a
    /// per-process staging directory that the caller drops on failure.
    pub dir: PathBuf,
}

pub struct FetchItem<'plan> {
    /// The asset name, for progress lines and errors.
    pub display: String,
    /// What to fetch (https / file / service release / git blob).
    pub reference: Reference,
    /// The sha256 pin — verified INLINE at end-of-stream; a mismatch is
    /// the named [`ResolveError::Sha256Mismatch`] and cancels the plan.
    pub sha256_pin: Option<String>,
    /// The resume anchor (see [`ResumeAnchor`]): when set, the resume
    /// gate uses its digest and directory; the pipeline's inline pin stays
    /// the authoritative one when both are present. An item with an
    /// anchor and no inline pin verifies the join at its commit, and a
    /// commit refusal discards the part instead of preserving it — the
    /// refused bytes may be exactly what the commit refused.
    pub resume: Option<ResumeAnchor>,
    /// The registry/index size hint (the plan header's total; the live
    /// bar rides the transport's content-length).
    pub size_hint: Option<u64>,
    /// The directory the in-flight `<display>.<pid>.<idx>.part` lands in
    /// (the entry's store tmp dir — rename stays on one filesystem).
    pub tmp_dir: PathBuf,
    /// The alias of the registry whose row directed this fetch (spec 37
    /// §5's tier-1 credential key); None for the anonymous scope
    /// (runtime fetches, direct references).
    pub registry_alias: Option<String>,
    /// The OCI class a `Reference::Oci` item's manifest must resolve as
    /// (spec 38 §3's shape law) — Payload everywhere but the spec 38
    /// §5.4 runtime lane, whose one item is the runtime bundle. Inert
    /// for every non-OCI reference.
    pub oci_class: OciClass,
    /// The LAZY_SEEDING arm (spec 39 §7/§9): when true the item streams
    /// NOTHING — no tmp file, no inline pin pass. The commit closure
    /// runs immediately on a synthesized [`StagedArtifact`] whose `tmp`
    /// names a path that never exists (the closure must not consume
    /// it), whose `sha256` carries the item's pin (a lazy item MUST set
    /// `sha256_pin` — it is the descriptor's whole-image pin), whose
    /// `origin` is the reference's concrete spelling, and whose `size`
    /// is the size hint. The closure's job: write the entry's seed
    /// record (the prefetched blksum cache, then the seed descriptor —
    /// §3's cached-blksum arm) into the staging dir. The plan's offline
    /// gate applies verbatim (the descriptor records a fetch the run
    /// would owe).
    pub lazy: bool,
    /// Install the verified staged bytes; runs on the worker right after
    /// THIS artifact's download (overlapped with the other streams).
    /// Receives the tmp path + the computed sha256 + the concrete
    /// origin; owns signature verification and the atomic place, and
    /// CONSUMES the tmp file on success (rename into place — on its
    /// error the pipeline removes the tmp).
    pub commit: CommitClosure<'plan>,
}

/// The commit closure's view of a staged artifact.
pub struct StagedArtifact<'a> {
    /// [`FetchItem::display`].
    pub display: &'a str,
    /// [`FetchItem::reference`].
    pub reference: &'a Reference,
    /// The staged tmp file (verified against the pin already).
    pub tmp: &'a Path,
    /// Lowercase sha256 of the staged bytes (the streaming hash).
    pub sha256: &'a str,
    /// The concrete origin (download URL / file path / git coordinates)
    /// — the `.origin` marker's content.
    pub origin: &'a str,
    /// The staged byte count.
    pub size: u64,
}

/// What a commit closure reports back.
pub struct CommitReport {
    /// The plain-mode done line (None → `installed <asset> (<size>)`).
    pub line: Option<String>,
}

/// A fetch plan: the subject line (the progress header) plus the
/// artifacts, in plan order (slot indexes are this order).
pub struct FetchPlan<'plan> {
    /// The header's subject — e.g. `runtime ruby 3.3.12`.
    pub title: String,
    pub items: Vec<FetchItem<'plan>>,
}

impl<'plan> FetchPlan<'plan> {
    pub fn new(title: impl Into<String>, items: Vec<FetchItem<'plan>>) -> FetchPlan<'plan> {
        FetchPlan {
            title: title.into(),
            items,
        }
    }

    /// The header's total: the sum of the known size hints (None when
    /// no item knows its size).
    pub fn total_hint(&self) -> Option<u64> {
        let mut sum = 0u64;
        let mut any = false;
        for item in &self.items {
            if let Some(hint) = item.size_hint {
                sum = sum.saturating_add(hint);
                any = true;
            }
        }
        any.then_some(sum)
    }
}

/// A writer that hashes what flows through it (the inline integrity
/// pass): the response body streams to the tmp file AND the sha256 in
/// one pass, constant memory.
struct HashWriter {
    file: std::fs::File,
    hasher: sha2::Sha256,
}

impl std::io::Write for HashWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.file.write(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// A per-item failure: a transport answer (retryable per the schedule)
/// or a terminal named error.
pub(crate) enum ItemFail {
    Transport(FetchError),
    Named(ResolveError),
}

/// The tmp path of item `idx` (unique per plan execution — a retry
/// truncates the same path; concurrent plans of one process ride the
/// sequence, foreign processes the pid).
fn tmp_path(item: &FetchItem<'_>, idx: usize, plan_seq: usize) -> PathBuf {
    let safe: String = item
        .display
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    item.tmp_dir.join(format!(
        "{safe}.{}.{plan_seq}.{idx}.part",
        std::process::id()
    ))
}

/// Per-process plan counter for tmp-name uniqueness.
static PLAN_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Resolve a service reference to its asset descriptor (the same
/// selection rule as [`crate::fetch::Fetcher::fetch_service`], spec 04
/// §1) so the artifact BYTES stream; the index reads stay buffered.
/// `host` is the explicit host of the `tfs+<svc>://host/…` form (spec 37
/// §4) — the adapter's base-URL parameter.
fn select_service_asset<T: Transport>(
    transport: &T,
    service: Service,
    host: Option<&str>,
    owner: &str,
    repo: &str,
    version: &str,
    artifact: Option<&str>,
) -> Result<crate::adapters::Asset, ResolveError> {
    let adapter = crate::adapters::adapter_for_host(service, host)?;
    match artifact {
        Some(name) => adapter
            .asset_named(transport, owner, repo, version, name)?
            .ok_or_else(|| ResolveError::AssetNotFound {
                service,
                owner: owner.to_string(),
                repo: repo.to_string(),
                version: version.to_string(),
                artifact: Some(name.to_string()),
            }),
        None => {
            let assets = adapter.assets(transport, owner, repo, version)?;
            crate::adapters::select_candidate(service, owner, repo, version, assets)
        }
    }
}

/// The resume decision for one item (spec 05 §6's resume law): whether
/// this pull continues a part left by an interrupted attempt, and how.
/// `Fresh` runs the plain stream — no part, nothing held, resume off,
/// or a part the decision discarded by name.
enum ResumeStep {
    Fresh,
    /// The part IS the whole object (`have` == the published total):
    /// digest it and land it — no fetch. The offset rides only on
    /// `Continue`: the completed case's ask (the OCI arm's, which still
    /// resolves the manifest for the digest-pinned origin) re-reads the
    /// part's length.
    Complete {
        part: PathBuf,
    },
    /// Continue the part from `have` (the open ask `bytes=<have>-`; the
    /// bounded form was computed for the decision when the item knows
    /// the total, and the 206's Content-Range states it when not).
    Continue {
        part: PathBuf,
        have: u64,
    },
}

/// The item's resume part, when the shared gate admits one: the anchor's
/// digest and directory for the signature-before-digest items, else the
/// pipeline pin and the item's tmp dir (spec 05 §6).
fn resume_part(item: &FetchItem<'_>) -> Option<PathBuf> {
    let (dir, pin) = match (&item.resume, &item.sha256_pin) {
        (Some(anchor), _) => (anchor.dir.as_path(), Some(anchor.pin.as_str())),
        (None, Some(pin)) => (item.tmp_dir.as_path(), Some(pin.as_str())),
        (None, None) => return None,
    };
    crate::resume::part_for(&item.reference, dir, &item.display, pin)
}

/// The one resume decision, shared by the range-capable arms: the part
/// gate (opt-in + pin + class, [`crate::resume::part_for`]) feeds
/// [`crate::resume::resume_range`]'s bounded computation. An item with
/// no size hint cannot bound the ask — the named
/// [`crate::resume::ResumeRangeError::UnboundedAsk`] routes to the open
/// seam, whose 206 states the total. An overshot part (longer than the
/// published object) is corrupt: discarded by name, and the pull
/// restarts from zero — loudly, never a silent fallback.
fn resume_step(item: &FetchItem<'_>) -> ResumeStep {
    let Some(part) = resume_part(item) else {
        return ResumeStep::Fresh;
    };
    let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    match crate::resume::resume_range(have, item.size_hint) {
        Ok(crate::resume::ResumeRange::Restart) => ResumeStep::Fresh,
        Ok(crate::resume::ResumeRange::Complete) => ResumeStep::Complete { part },
        Ok(crate::resume::ResumeRange::Tail(_)) => ResumeStep::Continue { part, have },
        Err(crate::resume::ResumeRangeError::UnboundedAsk { .. }) => {
            ResumeStep::Continue { part, have }
        }
        Err(e @ crate::resume::ResumeRangeError::Overshot { .. }) => {
            eprintln!("tebako: {e}");
            crate::resume::discard(&part);
            ResumeStep::Fresh
        }
    }
}

/// The resume arm's landing: the completed part is digested over its
/// whole length (the prefix re-enters the hash — a resumed pull verifies
/// against the pin exactly as a cold fetch does) and renamed onto the
/// staged tmp the commit consumes.
fn land_part(part: &Path, tmp: &Path) -> Result<(String, u64), ItemFail> {
    let (sha, size) = crate::resume::digest_file(part).map_err(|e| {
        ItemFail::Named(ResolveError::CacheIo {
            op: "reading the resume part",
            path: part.to_path_buf(),
            reason: e.to_string(),
        })
    })?;
    // The commit consumes `tmp` as it always has; moving the completed
    // part into place keeps the rest of the pipeline untouched.
    std::fs::rename(part, tmp).map_err(|e| {
        ItemFail::Named(ResolveError::CacheIo {
            op: "landing the resumed part",
            path: part.to_path_buf(),
            reason: e.to_string(),
        })
    })?;
    Ok((sha, size))
}

/// The write half of the resume law (spec 05 §6): when the pull can
/// resume at all (the same gate the stream arm reads), a failed
/// attempt's interrupted bytes become the item's resume part instead of
/// being deleted, so the next attempt — or a later run — continues from
/// them. A byte-bearing tmp replaces a shorter part (both are prefixes
/// of the same pinned object, so the longer is never the worse); an
/// empty or shorter tmp leaves the part standing. Every other item's
/// tmp is removed exactly as before.
fn preserve_or_remove(item: &FetchItem<'_>, tmp: &Path) {
    let part = resume_part(item);
    preserve_or_remove_part(part.as_deref(), tmp);
}

/// [`preserve_or_remove`] with the part already decided — the
/// post-commit arm's form, where the commit closure has consumed the
/// item.
fn preserve_or_remove_part(part: Option<&Path>, tmp: &Path) {
    let Some(part) = part else {
        let _ = std::fs::remove_file(tmp);
        return;
    };
    let tmp_len = std::fs::metadata(tmp).map(|m| m.len()).unwrap_or(0);
    let part_len = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    if tmp_len == 0 || part_len >= tmp_len {
        let _ = std::fs::remove_file(tmp);
        return;
    }
    if let Some(dir) = part.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::remove_file(part);
    let _ = std::fs::rename(tmp, part);
}

/// One stream attempt: the reference's bytes flow into the tmp file
/// through the hashing writer, ticking progress per chunk and aborting
/// on plan cancel. Returns the sha256, the byte count, and the concrete
/// origin.
fn stream_once<T: Transport, W: std::io::Write + Send>(
    transport: &T,
    item: &FetchItem<'_>,
    tmp: &Path,
    idx: usize,
    progress: Option<&ProgressSet<W>>,
    cancel: &AtomicBool,
) -> Result<(String, u64, String), ItemFail> {
    let mut out = HashWriter {
        file: std::fs::File::create(tmp).map_err(|e| {
            ItemFail::Named(ResolveError::CacheIo {
                op: "creating",
                path: tmp.to_path_buf(),
                reason: e.to_string(),
            })
        })?,
        hasher: sha2::Sha256::new(),
    };
    let mut tick = |so_far: u64, total: Option<u64>| {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        if let Some(p) = progress {
            p.download_tick(idx, so_far, total);
        }
        true
    };
    let written = match &item.reference {
        Reference::Https { url, .. } => {
            let scoped = crate::fetch::CredTransport::new(
                transport,
                crate::credentials::book(),
                item.registry_alias.clone(),
                None,
                None,
            );
            // The resume arm (spec 05 §6's resume law): a part left by
            // an interrupted pull continues instead of restarting. The
            // join re-verifies the whole object against the pin, so a
            // resumed fetch is held to exactly the cold fetch's anchor.
            match resume_step(item) {
                ResumeStep::Fresh => {}
                ResumeStep::Complete { part } => {
                    return land_part(&part, tmp).map(|(sha, size)| (sha, size, url.clone()));
                }
                ResumeStep::Continue { part, have } => {
                    match scoped.stream_range_to(url, None, have, &part, Some(&mut tick)) {
                        Ok(_) => {
                            return land_part(&part, tmp)
                                .map(|(sha, size)| (sha, size, url.clone()));
                        }
                        // The host states the object is SHORTER than the
                        // part: the part is corrupt (a splice or a fs
                        // fault), never a prefix. Discard it by name and
                        // fall to the plain stream — this attempt still
                        // fetches the object.
                        Err(FetchError::RangeUnsatisfiable { .. }) => {
                            eprintln!(
                                "tebako: the resume part {} is corrupt (longer than the object it claims to prefix) — discarding it and refetching from zero",
                                part.display()
                            );
                            crate::resume::discard(&part);
                        }
                        // A range failure keeps the part: the pipeline's
                        // retry re-attempts the resume, and a later run
                        // picks it up.
                        Err(e) => return Err(ItemFail::Transport(e)),
                    }
                }
            }
            let r = scoped.stream(url, &mut out, Some(&mut tick));
            (r, url.clone())
        }
        Reference::File { path, .. } => {
            let url = tebako_http::file_url(Path::new(path));
            let scoped = crate::fetch::CredTransport::new(
                transport,
                crate::credentials::book(),
                item.registry_alias.clone(),
                None,
                None,
            );
            let r = scoped.stream(&url, &mut out, Some(&mut tick));
            (r, url)
        }
        Reference::Service {
            service,
            host,
            owner,
            repo,
            version,
            artifact,
            ..
        } => {
            let scoped = crate::fetch::CredTransport::new(
                transport,
                crate::credentials::book(),
                item.registry_alias.clone(),
                Some(*service),
                host.clone(),
            );
            let asset = select_service_asset(
                &scoped,
                *service,
                host.as_deref(),
                owner,
                repo,
                version,
                artifact.as_deref(),
            )
            .map_err(ItemFail::Named)?;
            let r = scoped.stream_asset(
                &asset.url,
                asset.accept.as_deref(),
                asset.authenticate,
                &mut out,
                Some(&mut tick),
            );
            (r, asset.url)
        }
        Reference::Git {
            url, git_ref, path, ..
        } => {
            // The git adapter yields blobs in memory (small payloads);
            // honor the pipeline's shape by writing them as one chunk.
            let Some(path) = path else {
                return Err(ItemFail::Named(ResolveError::GitPathRequired {
                    url: url.clone(),
                }));
            };
            #[cfg(feature = "git")]
            {
                let bytes = crate::git::fetch_blob(url, git_ref.as_deref(), path)
                    .map_err(ItemFail::Named)?;
                let len = bytes.len() as u64;
                let origin = item.reference.to_string();
                (
                    out.write_all(&bytes)
                        .map(|_| len)
                        .map_err(|e| FetchError::DownloadFailed(format!("{e} writing {url}"))),
                    origin,
                )
            }
            #[cfg(not(feature = "git"))]
            {
                let _ = (git_ref, path);
                return Err(ItemFail::Named(ResolveError::GitAdapterDisabled {
                    url: url.clone(),
                }));
            }
        }
        Reference::Oci { .. } => {
            #[cfg(feature = "oci")]
            {
                // spec 38 §3's shape law, per lane: the item's class
                // hint maps onto tebako-oci's vocabulary here — the ONE
                // mapping site (a payload item refuses a bundle-class
                // manifest and vice versa, malformed by name).
                let expect = match item.oci_class {
                    OciClass::Payload => {
                        tebako_oci::ShapeExpectation::Class(tebako_oci::ArtifactClass::Payload)
                    }
                    OciClass::RuntimeBundle => tebako_oci::ShapeExpectation::Class(
                        tebako_oci::ArtifactClass::RuntimeBundle,
                    ),
                };
                // The resume arm, as on the https branch: a part left by
                // an interrupted pull continues, and the completed file is
                // digested and renamed onto the staged path so the commit
                // and its integrity checks are untouched. The manifest
                // still resolves (the origin's digest-pinned form and the
                // layer check ride it), so a part that already holds the
                // whole blob costs the one manifest GET and a 416's
                // empty window, never a wedge.
                match resume_step(item) {
                    ResumeStep::Fresh => {}
                    ResumeStep::Complete { part } | ResumeStep::Continue { part, .. } => {
                        // The ask offset: the part's current length. The
                        // Complete variant carries no `have` (only the
                        // https arm consumes the decision's), so both
                        // cases read it here — one stat per resumed pull.
                        let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
                        match crate::oci::stream_artifact_from(
                            transport,
                            &item.reference,
                            item.registry_alias.as_deref(),
                            expect,
                            have,
                            &part,
                            &mut tick,
                        ) {
                            Ok(_) => {
                                return land_part(&part, tmp)
                                    .map(|(sha, size)| (sha, size, item.reference.to_string()));
                            }
                            // The corrupt-part answer (the part is longer
                            // than the blob): discard by name, refetch
                            // from zero on the plain arm below.
                            Err(ItemFail::Transport(FetchError::RangeUnsatisfiable { .. })) => {
                                eprintln!(
                                    "tebako: the resume part {} is corrupt (longer than the object it claims to prefix) — discarding it and refetching from zero",
                                    part.display()
                                );
                                crate::resume::discard(&part);
                            }
                            Err(fail) => return Err(fail),
                        }
                    }
                }
                match crate::oci::stream_artifact(
                    transport,
                    &item.reference,
                    item.registry_alias.as_deref(),
                    expect,
                    &mut out,
                    &mut tick,
                ) {
                    Ok((n, origin)) => (Ok(n), origin),
                    Err(fail) => return Err(fail),
                }
            }
            #[cfg(not(feature = "oci"))]
            {
                return Err(ItemFail::Named(ResolveError::OciAdapterDisabled {
                    reference: item.reference.to_string(),
                }));
            }
        }
    };
    let (result, origin) = written;
    let size = result.map_err(ItemFail::Transport)?;
    let sha256 = crate::fetch::hex_digest(&out.hasher.finalize());
    Ok((sha256, size, origin))
}

/// The per-item pipeline: stream (with the per-worker retry/throttle
/// discipline) → inline pin check → commit. Errors clean the tmp.
#[allow(clippy::too_many_arguments)]
fn run_item<T: Transport, W: std::io::Write + Send>(
    transport: &T,
    item: FetchItem<'_>,
    idx: usize,
    progress: Option<&ProgressSet<W>>,
    cancel: &AtomicBool,
    offline: bool,
    plan_seq: usize,
) -> Result<(), ResolveError> {
    if let Some(p) = progress {
        p.download_begin(idx, &item.display);
    }
    if item.lazy {
        // The LAZY_SEEDING arm (spec 39 §7/§9): nothing streams — the
        // commit closure writes the seed descriptor on a synthesized
        // staged artifact. The offline gate applies verbatim (the
        // descriptor records a fetch this run would owe the network).
        if offline {
            return Err(ResolveError::Offline {
                what: item.display.clone(),
            });
        }
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let sha256 = item.sha256_pin.clone().unwrap_or_default();
        let origin = item.reference.to_string();
        let size = item.size_hint.unwrap_or(0);
        let tmp = tmp_path(&item, idx, plan_seq); // never created
        if let Some(p) = progress {
            p.verifying(idx);
        }
        let staged = StagedArtifact {
            display: &item.display,
            reference: &item.reference,
            tmp: &tmp,
            sha256: &sha256,
            origin: &origin,
            size,
        };
        return match (item.commit)(&staged) {
            Ok(report) => {
                if let Some(p) = progress {
                    p.installed(idx, size, report.line.as_deref());
                }
                Ok(())
            }
            Err(e) => Err(e),
        };
    }
    let tmp = tmp_path(&item, idx, plan_seq);
    if let Some(dir) = tmp.parent() {
        std::fs::create_dir_all(dir).map_err(|e| ResolveError::CacheIo {
            op: "creating",
            path: dir.to_path_buf(),
            reason: e.to_string(),
        })?;
    }
    if offline {
        return Err(ResolveError::Offline {
            what: item.display.clone(),
        });
    }
    let mut attempts = 0;
    let mut throttles = 0;
    let (sha256, size, origin) = loop {
        if cancel.load(Ordering::Relaxed) {
            preserve_or_remove(&item, &tmp);
            return Ok(());
        }
        match stream_once(transport, &item, &tmp, idx, progress, cancel) {
            Ok(done) => break done,
            Err(ItemFail::Named(e)) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(e);
            }
            Err(ItemFail::Transport(FetchError::Cancelled(_))) => {
                preserve_or_remove(&item, &tmp);
                return Ok(());
            }
            // The credential refusal (spec 37 §5) is terminal — the
            // named error rides out verbatim, never retried.
            Err(ItemFail::Transport(FetchError::CredentialRequired {
                registry,
                host,
                looked_for,
            })) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(ResolveError::CredentialRequired {
                    registry,
                    host,
                    looked_for,
                });
            }
            Err(ItemFail::Transport(FetchError::AuthRejected { .. })) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(ResolveError::CredentialRequired {
                    registry: None,
                    host: item.reference.to_string(),
                    looked_for: None,
                });
            }
            Err(ItemFail::Transport(FetchError::IndexUnavailable(msg))) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(ResolveError::NotFound { origin: msg });
            }
            Err(ItemFail::Transport(FetchError::Throttled {
                retry_after,
                status,
                ..
            })) => {
                throttles += 1;
                if throttles >= tebako_http::THROTTLE_ROUNDS {
                    preserve_or_remove(&item, &tmp);
                    return Err(ResolveError::DownloadFailed {
                        origin: item.display.clone(),
                        reason: format!(
                            "still throttled after {} backoff rounds ({status})",
                            tebako_http::THROTTLE_ROUNDS
                        ),
                    });
                }
                let wait = tebako_http::throttle_backoff(throttles, retry_after);
                eprintln!(
                    "{}",
                    tebako_http::throttle_wait_message(&item.display, wait, throttles)
                );
                // The partial body stays fetchable: the attempt after
                // the wait resumes from it rather than restarting.
                preserve_or_remove(&item, &tmp);
                std::thread::sleep(wait);
            }
            Err(ItemFail::Transport(FetchError::DownloadFailed(msg))) => {
                attempts += 1;
                // A mid-stream failure keeps its bytes as the resume
                // part (spec 05 §6's resume law): the next attempt — or
                // a later run — continues from them instead of
                // restarting from zero. A non-resumable item's tmp is
                // removed exactly as before.
                preserve_or_remove(&item, &tmp);
                if attempts >= DOWNLOAD_ATTEMPTS {
                    return Err(ResolveError::DownloadFailed {
                        origin: item.reference.to_string(),
                        reason: format!(
                            "failed to download after {DOWNLOAD_ATTEMPTS} attempts: {msg}"
                        ),
                    });
                }
                std::thread::sleep(tebako_http::fetch_backoff(attempts));
            }
            // Only the resume seam produces this answer and both range
            // arms catch it (discard + refetch); a future caller must
            // still never leak it as an anonymous failure.
            Err(ItemFail::Transport(FetchError::RangeUnsatisfiable { have, total })) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(ResolveError::DownloadFailed {
                    origin: item.display.clone(),
                    reason: format!(
                        "the resume part holds {have} bytes but the object is {total} — the part is corrupt; discard it and refetch from zero"
                    ),
                });
            }
            Err(ItemFail::Transport(
                e @ (FetchError::ProxyAuthRequired(_)
                | FetchError::NetworkingCompiledOut(_)
                | FetchError::AirgapDenied(_)),
            )) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(ResolveError::DownloadFailed {
                    origin: item.reference.to_string(),
                    reason: e.to_string(),
                });
            }
            #[cfg(feature = "network")]
            Err(ItemFail::Transport(e @ FetchError::NetConfig(_))) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(ResolveError::DownloadFailed {
                    origin: item.reference.to_string(),
                    reason: e.to_string(),
                });
            }
        }
        // A mid-stream failure with resume off retries FROM ZERO (the
        // tmp truncates on the next attempt's create, the hasher is
        // fresh); with resume on, the attempt just preserved its bytes
        // as the part and the next attempt continues from them.
        if let Some(p) = progress {
            p.download_begin(idx, &item.display);
        }
    };

    // The inline pin check (spec 05 §6): a mismatch deletes the
    // download, caches nothing, cancels the plan.
    if let Some(expected) = &item.sha256_pin {
        let expected = expected.to_ascii_lowercase();
        if sha256 != expected {
            let _ = std::fs::remove_file(&tmp);
            return Err(ResolveError::Sha256Mismatch {
                origin,
                expected,
                actual: sha256,
            });
        }
    }

    if let Some(p) = progress {
        p.verifying(idx);
    }
    // The commit closure consumes the item (FnOnce): the resume part's
    // gate is decided BEFORE it, so a commit refusal can still preserve
    // the verified bytes.
    let anchor_part = resume_part(&item);
    let staged = StagedArtifact {
        display: &item.display,
        reference: &item.reference,
        tmp: &tmp,
        sha256: &sha256,
        origin: &origin,
        size,
    };
    match (item.commit)(&staged) {
        Ok(report) => {
            if let Some(p) = progress {
                p.installed(idx, size, report.line.as_deref());
            }
            Ok(())
        }
        Err(e) => {
            if item.sha256_pin.is_some() {
                // The bytes passed the pipeline's pin — a commit refusal
                // is not a reason to re-download them, so a resumable
                // item keeps them as the part (the next run's
                // complete-part arm lands them without a fetch).
                preserve_or_remove_part(anchor_part.as_deref(), &tmp);
            } else {
                // The verification lives in the commit (the
                // signature-before-digest items): the refused bytes may
                // be exactly what the commit refused, so keeping them as
                // a part would wedge the next run on the same refusal.
                // Drop the tmp and the part together.
                let _ = std::fs::remove_file(&tmp);
                if let Some(part) = anchor_part.as_deref() {
                    crate::resume::discard(part);
                }
            }
            Err(e)
        }
    }
}

/// Execute a plan over the worker pool (spec 05 §6): `jobs` concurrent
/// artifact streams, first failure cancels, results identical to a
/// sequential run. `jobs` clamps to the item count; `0`/garbage was
/// refused at [`resolve_fetch_jobs`].
pub fn execute_plan<T, W>(
    transport: &T,
    plan: FetchPlan<'_>,
    jobs: usize,
    progress: Option<&ProgressSet<W>>,
) -> Result<(), ResolveError>
where
    T: Transport + Sync,
    W: std::io::Write + Send,
{
    let n = plan.items.len();
    if n == 0 {
        return Ok(());
    }
    if let Some(p) = progress {
        p.begin(&plan.title, n, plan.total_hint());
    }
    let offline = crate::cache::offline();
    let queue: Mutex<VecDeque<(usize, FetchItem<'_>)>> =
        Mutex::new(plan.items.into_iter().enumerate().collect());
    let cancel = AtomicBool::new(false);
    let failure: Mutex<Option<ResolveError>> = Mutex::new(None);
    let workers = jobs.clamp(1, n);
    let plan_seq = PLAN_SEQ.fetch_add(1, Ordering::Relaxed);

    std::thread::scope(|scope| {
        for _ in 0..workers {
            let queue = &queue;
            let cancel = &cancel;
            let failure = &failure;
            scope.spawn(move || loop {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                let Some((idx, item)) = next else { return };
                match run_item(transport, item, idx, progress, cancel, offline, plan_seq) {
                    Ok(()) => {
                        if cancel.load(Ordering::Relaxed) {
                            // This item aborted mid-stream because the
                            // plan is already failing.
                            if let Some(p) = progress {
                                p.failed(idx);
                            }
                        }
                    }
                    Err(e) => {
                        cancel.store(true, Ordering::Relaxed);
                        let mut slot = failure.lock().unwrap_or_else(|e| e.into_inner());
                        if slot.is_none() {
                            *slot = Some(e);
                        }
                        drop(slot);
                        if let Some(p) = progress {
                            p.failed(idx);
                        }
                    }
                }
            });
        }
    });

    let failed = failure.lock().unwrap_or_else(|e| e.into_inner()).take();
    match failed {
        Some(e) => {
            if let Some(p) = progress {
                p.abort();
            }
            Err(e)
        }
        None => {
            if let Some(p) = progress {
                p.finish();
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn scratch(tag: &str) -> PathBuf {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "tebako-resolve-plan-{}-{}-{}",
            tag,
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn file_item(
        dir: &Path,
        name: &str,
        bytes: &[u8],
        pinned: bool,
    ) -> (FetchItem<'static>, PathBuf) {
        let src = dir.join(format!("src-{name}"));
        std::fs::write(&src, bytes).unwrap();
        let dest = dir.join(format!("out-{name}"));
        let dest2 = dest.clone();
        let origin_note = dir.join(format!("origin-{name}"));
        (
            FetchItem {
                display: name.to_string(),
                reference: Reference::File {
                    path: src.to_string_lossy().into_owned(),
                    sha256: None,
                },
                sha256_pin: pinned.then(|| crate::fetch::sha256_hex(bytes)),
                resume: None,
                size_hint: Some(bytes.len() as u64),
                tmp_dir: dir.join("tmp"),
                registry_alias: None,
                oci_class: OciClass::Payload,
                lazy: false,
                commit: Box::new(move |staged| {
                    std::fs::rename(staged.tmp, &dest2).unwrap();
                    std::fs::write(&origin_note, staged.origin).unwrap();
                    Ok(CommitReport { line: None })
                }),
            },
            dest,
        )
    }

    fn run_plan(
        _dir: &Path,
        items: Vec<FetchItem<'static>>,
        jobs: usize,
    ) -> Result<(), ResolveError> {
        let t = crate::transport::HttpTransport;
        let sink = ProgressSet::new(Vec::new(), false);
        execute_plan(&t, FetchPlan::new("test plan", items), jobs, Some(&sink))
    }

    /// The same plan over an injected transport (the resume arm's mock).
    fn run_plan_with_transport<T: Transport + Sync>(
        _dir: &Path,
        items: Vec<FetchItem<'static>>,
        jobs: usize,
        transport: T,
    ) -> Result<(), ResolveError> {
        let sink = ProgressSet::new(Vec::new(), false);
        execute_plan(
            &transport,
            FetchPlan::new("test plan", items),
            jobs,
            Some(&sink),
        )
    }

    /// The engine reads the process-wide TEBAKO_OFFLINE gate; every plan
    /// test serializes on the crate-wide env mutex so the offline test
    /// never races a sibling's fetch.
    fn env_guard() -> std::sync::MutexGuard<'static, ()> {
        crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn streaming_hash_matches_the_post_hoc_hash() {
        let _guard = env_guard();
        let dir = scratch("hash");
        // property shape over a spread of sizes incl. > one 64 KiB chunk
        for (i, size) in [0usize, 1, 65_536, 150_001, 1_048_576].iter().enumerate() {
            let bytes: Vec<u8> = (0..*size as u32).map(|j| (j % 251) as u8).collect();
            let (item, dest) = file_item(&dir, &format!("f{i}"), &bytes, true);
            run_plan(&dir, vec![item], 1).unwrap();
            assert_eq!(std::fs::read(&dest).unwrap(), bytes, "size {size}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parallel_matches_sequential_and_overlaps() {
        let _guard = env_guard();
        let dir = scratch("par");
        let bytes: Vec<Vec<u8>> = (0..4).map(|i| vec![i as u8; 200_000 + i * 13]).collect();
        let mk = |dir: &Path, tag: &str| {
            bytes
                .iter()
                .enumerate()
                .map(|(i, b)| file_item(dir, &format!("{tag}{i}"), b, true))
                .collect::<Vec<_>>()
        };
        // sequential
        let (items, dests_seq): (Vec<_>, Vec<_>) = mk(&dir, "s").into_iter().unzip();
        run_plan(&dir, items, 1).unwrap();
        // parallel
        let (items, dests_par): (Vec<_>, Vec<_>) = mk(&dir, "p").into_iter().unzip();
        run_plan(&dir, items, 4).unwrap();
        for ((b, s), p) in bytes.iter().zip(dests_seq).zip(dests_par) {
            assert_eq!(std::fs::read(s).unwrap(), *b);
            assert_eq!(std::fs::read(p).unwrap(), *b);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A transport whose streams stall until a sibling is in flight —
    /// the overlap proof: with jobs ≥ 2 both must be in flight together
    /// or the rendezvous deadlocks (bounded by a timeout).
    struct RendezvousTransport {
        bytes: HashMap<String, Vec<u8>>,
        in_flight: std::sync::atomic::AtomicUsize,
        high_water: std::sync::atomic::AtomicUsize,
    }

    impl Transport for RendezvousTransport {
        fn get(&self, url: &str) -> Result<Vec<u8>, FetchError> {
            self.bytes
                .get(url)
                .cloned()
                .ok_or_else(|| FetchError::IndexUnavailable(url.to_string()))
        }

        fn stream(
            &self,
            url: &str,
            writer: &mut dyn std::io::Write,
            on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
        ) -> Result<u64, FetchError> {
            let bytes = self
                .bytes
                .get(url)
                .cloned()
                .ok_or_else(|| FetchError::IndexUnavailable(url.to_string()))?;
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.high_water.fetch_max(now, Ordering::SeqCst);
            // rendezvous: wait (bounded) for a second stream to arrive
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while self.in_flight.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < deadline
            {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            writer
                .write_all(&bytes)
                .map_err(|e| FetchError::DownloadFailed(e.to_string()))?;
            if let Some(cb) = on_progress {
                if !cb(bytes.len() as u64, Some(bytes.len() as u64)) {
                    self.in_flight.fetch_sub(1, Ordering::SeqCst);
                    return Err(FetchError::Cancelled(url.to_string()));
                }
            }
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            Ok(bytes.len() as u64)
        }
    }

    fn https_item(dir: &Path, name: &str, url: &str, pin: Option<String>) -> FetchItem<'static> {
        let dest = dir.join(format!("out-{name}"));
        FetchItem {
            display: name.to_string(),
            reference: Reference::Https {
                url: url.to_string(),
                sha256: None,
            },
            sha256_pin: pin,
            resume: None,
            size_hint: None,
            tmp_dir: dir.join("tmp"),
            registry_alias: None,
            oci_class: OciClass::Payload,
            lazy: false,
            commit: Box::new(move |staged| {
                std::fs::rename(staged.tmp, &dest).unwrap();
                Ok(CommitReport { line: None })
            }),
        }
    }

    #[test]
    fn two_workers_really_run_concurrently() {
        let _guard = env_guard();
        let dir = scratch("rendezvous");
        let t = RendezvousTransport {
            bytes: [
                ("https://cdn/a".to_string(), vec![b'a'; 1000]),
                ("https://cdn/b".to_string(), vec![b'b'; 2000]),
            ]
            .into_iter()
            .collect(),
            in_flight: std::sync::atomic::AtomicUsize::new(0),
            high_water: std::sync::atomic::AtomicUsize::new(0),
        };
        let items = vec![
            https_item(
                &dir,
                "a",
                "https://cdn/a",
                Some(crate::fetch::sha256_hex(&vec![b'a'; 1000])),
            ),
            https_item(
                &dir,
                "b",
                "https://cdn/b",
                Some(crate::fetch::sha256_hex(&vec![b'b'; 2000])),
            ),
        ];
        let sink = ProgressSet::new(Vec::new(), false);
        execute_plan(&t, FetchPlan::new("rendezvous", items), 2, Some(&sink)).unwrap();
        assert!(t.high_water.load(Ordering::SeqCst) >= 2, "no overlap");
        assert_eq!(std::fs::read(dir.join("out-a")).unwrap(), vec![b'a'; 1000]);
        assert_eq!(std::fs::read(dir.join("out-b")).unwrap(), vec![b'b'; 2000]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pin_mismatch_cancels_the_plan_and_cleans_tmps() {
        let _guard = env_guard();
        let dir = scratch("cancel");
        let t = RendezvousTransport {
            bytes: [
                ("https://cdn/good".to_string(), vec![b'g'; 500]),
                ("https://cdn/bad".to_string(), vec![b'x'; 500]),
            ]
            .into_iter()
            .collect(),
            in_flight: std::sync::atomic::AtomicUsize::new(0),
            high_water: std::sync::atomic::AtomicUsize::new(0),
        };
        let items = vec![
            https_item(
                &dir,
                "good",
                "https://cdn/good",
                Some(crate::fetch::sha256_hex(&vec![b'g'; 500])),
            ),
            // the pin lies — the streamed hash mismatches
            https_item(&dir, "bad", "https://cdn/bad", Some("0".repeat(64))),
        ];
        let sink = ProgressSet::new(Vec::new(), false);
        let err = execute_plan(&t, FetchPlan::new("cancel", items), 2, Some(&sink)).unwrap_err();
        assert!(
            matches!(err, ResolveError::Sha256Mismatch { .. }),
            "{err:?}"
        );
        // every tmp of the plan is gone
        let tmp_dir = dir.join("tmp");
        let leftovers = std::fs::read_dir(&tmp_dir).map(|d| d.count()).unwrap_or(0);
        assert_eq!(leftovers, 0, "tmp files left behind");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_artifact_is_the_named_not_found() {
        let _guard = env_guard();
        let dir = scratch("nf");
        let t = RendezvousTransport {
            bytes: HashMap::new(),
            in_flight: std::sync::atomic::AtomicUsize::new(0),
            high_water: std::sync::atomic::AtomicUsize::new(0),
        };
        let items = vec![https_item(&dir, "gone", "https://cdn/gone", None)];
        let sink = ProgressSet::new(Vec::new(), false);
        let err = execute_plan(&t, FetchPlan::new("nf", items), 1, Some(&sink)).unwrap_err();
        assert!(matches!(err, ResolveError::NotFound { .. }), "{err:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_commit_failure_cancels_and_drops_the_tmp() {
        let _guard = env_guard();
        let dir = scratch("commit");
        let bytes = b"payload".to_vec();
        let (mut item, _dest) = file_item(&dir, "c", &bytes, true);
        item.commit = Box::new(|_staged| {
            Err(ResolveError::DownloadFailed {
                origin: "test".to_string(),
                reason: "commit boom".to_string(),
            })
        });
        let err = run_plan(&dir, vec![item], 1).unwrap_err();
        assert!(err.to_string().contains("commit boom"), "{err}");
        let leftovers = std::fs::read_dir(dir.join("tmp"))
            .map(|d| d.count())
            .unwrap_or(0);
        assert_eq!(leftovers, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fetch_jobs_resolution() {
        assert_eq!(resolve_fetch_jobs(None, None).unwrap(), 3);
        assert_eq!(resolve_fetch_jobs(Some("5".into()), None).unwrap(), 5);
        // env over config
        assert_eq!(resolve_fetch_jobs(Some("2".into()), Some(8)).unwrap(), 2);
        assert_eq!(resolve_fetch_jobs(None, Some(1)).unwrap(), 1);
        assert!(matches!(
            resolve_fetch_jobs(Some("lots".into()), None),
            Err(ResolveError::InvalidFetchJobs { .. })
        ));
        assert!(matches!(
            resolve_fetch_jobs(Some("0".into()), None),
            Err(ResolveError::InvalidFetchJobs { .. })
        ));
    }

    #[test]
    fn offline_items_are_the_named_error() {
        let _guard = env_guard();
        std::env::set_var("TEBAKO_OFFLINE", "1");
        let dir = scratch("offline");
        let (item, _dest) = file_item(&dir, "o", b"bytes", true);
        let err = run_plan(&dir, vec![item], 1).unwrap_err();
        std::env::remove_var("TEBAKO_OFFLINE");
        assert!(matches!(err, ResolveError::Offline { .. }), "{err:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -------------------------------------------------------------
    // the resume arm (spec 05 §6's interrupted-transfer case)
    // -------------------------------------------------------------

    /// A transport whose whole GET serves the object and whose range seam
    /// serves the tail from the offset it was handed — and records that
    /// offset, which is the property under test.
    struct RangeMock {
        whole: Vec<u8>,
        seen_offset: std::sync::Arc<std::sync::atomic::AtomicU64>,
    }

    impl Transport for RangeMock {
        fn get(&self, _url: &str) -> Result<Vec<u8>, FetchError> {
            Ok(self.whole.clone())
        }

        fn stream(
            &self,
            _url: &str,
            writer: &mut dyn std::io::Write,
            on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
        ) -> Result<u64, FetchError> {
            writer.write_all(&self.whole).unwrap();
            if let Some(cb) = on_progress {
                cb(self.whole.len() as u64, Some(self.whole.len() as u64));
            }
            Ok(self.whole.len() as u64)
        }

        fn stream_range_to(
            &self,
            _url: &str,
            _header: Option<(&str, &str)>,
            have: u64,
            path: &Path,
            on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
        ) -> Result<crate::transport::RangeStream, FetchError> {
            self.seen_offset
                .store(have, std::sync::atomic::Ordering::SeqCst);
            use std::io::Write as _;
            let tail = &self.whole[have as usize..];
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .unwrap();
            file.write_all(tail).unwrap();
            if let Some(cb) = on_progress {
                cb(tail.len() as u64, Some(self.whole.len() as u64));
            }
            Ok(crate::transport::RangeStream::Partial {
                written: tail.len() as u64,
            })
        }
    }

    #[test]
    fn a_part_left_by_an_interrupted_pull_is_continued_not_restarted() {
        let _guard = env_guard();
        std::env::set_var("TEBAKO_RESUME", "1");
        let dir = scratch("resume");
        std::fs::create_dir_all(dir.join("tmp")).unwrap();
        let whole = b"0123456789abcdef".to_vec();
        let pin = crate::fetch::sha256_hex(&whole);
        // The interrupted attempt left six bytes behind, named for the
        // artifact and its pin.
        let part = crate::resume::part_path(dir.join("tmp").as_path(), "resumed", &pin);
        std::fs::write(&part, &whole[..6]).unwrap();

        let dest = dir.join("out-resumed");
        let item = https_item(
            &dir,
            "resumed",
            "https://example.invalid/blob.bin",
            Some(pin),
        );
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let transport = RangeMock {
            whole: whole.clone(),
            seen_offset: std::sync::Arc::clone(&seen),
        };
        run_plan_with_transport(&dir, vec![item], 1, transport).unwrap();
        std::env::remove_var("TEBAKO_RESUME");

        assert_eq!(
            seen.load(std::sync::atomic::Ordering::SeqCst),
            6,
            "the range asked for the remainder, not the object"
        );
        assert_eq!(std::fs::read(&dest).unwrap(), whole);
        assert!(!part.exists(), "the part is consumed by the commit");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_the_opt_in_the_pull_restarts_from_zero() {
        let _guard = env_guard();
        std::env::remove_var("TEBAKO_RESUME");
        let dir = scratch("noresume");
        std::fs::create_dir_all(dir.join("tmp")).unwrap();
        let whole = b"0123456789abcdef".to_vec();
        let pin = crate::fetch::sha256_hex(&whole);
        let part = crate::resume::part_path(dir.join("tmp").as_path(), "resumed", &pin);
        std::fs::write(&part, &whole[..6]).unwrap();

        let dest = dir.join("out-resumed");
        let item = https_item(
            &dir,
            "resumed",
            "https://example.invalid/blob.bin",
            Some(pin),
        );
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let transport = RangeMock {
            whole: whole.clone(),
            seen_offset: std::sync::Arc::clone(&seen),
        };
        run_plan_with_transport(&dir, vec![item], 1, transport).unwrap();

        assert_eq!(
            seen.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "the range seam was never asked"
        );
        assert_eq!(std::fs::read(&dest).unwrap(), whole);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The interruptible transport: the whole GET's stream dies after
    /// `fail_after` bytes (the dropped-connection injection), the range
    /// seam serves the tail from the offset it is handed, and every leg
    /// counts the bytes it put on the wire — the harness the <10%
    /// re-download claim is measured with.
    struct FlakyRangeMock {
        whole: Vec<u8>,
        fail_after: u64,
        whole_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        range_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        served: std::sync::Arc<std::sync::atomic::AtomicU64>,
        seen_offset: std::sync::Arc<std::sync::atomic::AtomicU64>,
    }

    impl FlakyRangeMock {
        fn new(whole: Vec<u8>, fail_after: u64) -> FlakyRangeMock {
            FlakyRangeMock {
                whole,
                fail_after,
                whole_calls: Default::default(),
                range_calls: Default::default(),
                served: Default::default(),
                seen_offset: Default::default(),
            }
        }
    }

    impl Transport for FlakyRangeMock {
        fn get(&self, _url: &str) -> Result<Vec<u8>, FetchError> {
            Ok(self.whole.clone())
        }

        fn stream(
            &self,
            _url: &str,
            writer: &mut dyn std::io::Write,
            on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
        ) -> Result<u64, FetchError> {
            self.whole_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let prefix = &self.whole[..self.fail_after as usize];
            writer.write_all(prefix).unwrap();
            self.served
                .fetch_add(prefix.len() as u64, std::sync::atomic::Ordering::SeqCst);
            if let Some(cb) = on_progress {
                cb(prefix.len() as u64, Some(self.whole.len() as u64));
            }
            // The interruption: the connection dies mid-stream.
            Err(FetchError::DownloadFailed(
                "connection dropped mid-stream".to_string(),
            ))
        }

        fn stream_range_to(
            &self,
            _url: &str,
            _header: Option<(&str, &str)>,
            have: u64,
            path: &Path,
            on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
        ) -> Result<crate::transport::RangeStream, FetchError> {
            use std::io::Write as _;
            self.range_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.seen_offset
                .store(have, std::sync::atomic::Ordering::SeqCst);
            let tail = &self.whole[have as usize..];
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .unwrap();
            file.write_all(tail).unwrap();
            self.served
                .fetch_add(tail.len() as u64, std::sync::atomic::Ordering::SeqCst);
            if let Some(cb) = on_progress {
                cb(tail.len() as u64, Some(self.whole.len() as u64));
            }
            Ok(crate::transport::RangeStream::Partial {
                written: tail.len() as u64,
            })
        }
    }

    fn https_item_sized(
        dir: &Path,
        name: &str,
        url: &str,
        pin: Option<String>,
        size_hint: Option<u64>,
    ) -> (FetchItem<'static>, PathBuf) {
        let dest = dir.join(format!("out-{name}"));
        let item = FetchItem {
            display: name.to_string(),
            reference: Reference::Https {
                url: url.to_string(),
                sha256: None,
            },
            sha256_pin: pin,
            resume: None,
            size_hint,
            tmp_dir: dir.join("tmp"),
            registry_alias: None,
            oci_class: OciClass::Payload,
            lazy: false,
            commit: Box::new(move |staged| {
                std::fs::rename(staged.tmp, &dest).unwrap();
                Ok(CommitReport { line: None })
            }),
        };
        (item, dir.join(format!("out-{name}")))
    }

    /// The acceptance, byte-measured: a fetch interrupted at 95% resumes
    /// within the run, and the resume leg moves less than 10% of the
    /// artifact (no byte moves twice).
    #[test]
    fn an_interrupted_fetch_resumes_and_moves_under_ten_percent() {
        let _guard = env_guard();
        std::env::set_var("TEBAKO_RESUME", "1");
        let dir = scratch("resume10");
        let whole: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
        let pin = crate::fetch::sha256_hex(&whole);
        let fail_after = 950_000u64;
        let transport = FlakyRangeMock::new(whole.clone(), fail_after);
        let (served, range_calls, seen_offset) = (
            std::sync::Arc::clone(&transport.served),
            std::sync::Arc::clone(&transport.range_calls),
            std::sync::Arc::clone(&transport.seen_offset),
        );
        let (item, dest) = https_item_sized(
            &dir,
            "big",
            "https://example.invalid/big.bin",
            Some(pin.clone()),
            Some(whole.len() as u64),
        );
        run_plan_with_transport(&dir, vec![item], 1, transport).unwrap();
        std::env::remove_var("TEBAKO_RESUME");

        let total = whole.len() as u64;
        let on_the_wire = served.load(std::sync::atomic::Ordering::SeqCst);
        let resumed_leg = total - fail_after;
        eprintln!(
            "resume measurement: artifact={total}B interrupted_at={fail_after}B \
             resumed_leg={resumed_leg}B ({:.1}%) wire_total={on_the_wire}B",
            resumed_leg as f64 * 100.0 / total as f64
        );
        assert_eq!(
            seen_offset.load(std::sync::atomic::Ordering::SeqCst),
            fail_after,
            "the resume asked for the remainder, not the object"
        );
        assert_eq!(
            range_calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one range ask"
        );
        assert_eq!(
            on_the_wire, total,
            "no byte moved twice: 950k + 50k == the artifact"
        );
        assert!(
            resumed_leg * 10 < total,
            "the resume leg moved {:.1}% of the artifact — the acceptance is <10%",
            resumed_leg as f64 * 100.0 / total as f64
        );
        assert_eq!(std::fs::read(&dest).unwrap(), whole, "the join verifies");
        let leftovers = std::fs::read_dir(dir.join("tmp"))
            .map(|d| d.count())
            .unwrap_or(0);
        assert_eq!(leftovers, 0, "the part is consumed by the commit");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The cross-run half of the acceptance: a killed pull leaves the
    /// part; the next run moves only the tail.
    #[test]
    fn a_killed_pulls_part_survives_and_the_next_run_moves_only_the_tail() {
        let _guard = env_guard();
        std::env::set_var("TEBAKO_RESUME", "1");
        let dir = scratch("resume2runs");
        let whole: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
        let pin = crate::fetch::sha256_hex(&whole);
        let fail_after = 950_000u64;
        let url = "https://example.invalid/big.bin";

        // Run 1 dies mid-stream (the mock's Cancelled is the kill — the
        // one failure that skips the retry schedule entirely).
        struct KillAt {
            whole: Vec<u8>,
            fail_after: u64,
        }
        impl Transport for KillAt {
            fn get(&self, _url: &str) -> Result<Vec<u8>, FetchError> {
                Ok(self.whole.clone())
            }
            fn stream(
                &self,
                _url: &str,
                writer: &mut dyn std::io::Write,
                _on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
            ) -> Result<u64, FetchError> {
                writer
                    .write_all(&self.whole[..self.fail_after as usize])
                    .unwrap();
                Err(FetchError::Cancelled("killed".to_string()))
            }
        }
        let (item, _dest) = https_item_sized(&dir, "big", url, Some(pin.clone()), None);
        let killed = KillAt {
            whole: whole.clone(),
            fail_after,
        };
        run_plan_with_transport(&dir, vec![item], 1, killed).unwrap();

        let part = crate::resume::part_path(dir.join("tmp").as_path(), "big", &pin);
        assert_eq!(
            std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0),
            fail_after,
            "the killed pull's bytes survived as the resume part"
        );
        assert!(!dir.join("out-big").exists(), "nothing committed yet");

        // Run 2: the healthy transport resumes from the part.
        let transport = FlakyRangeMock::new(whole.clone(), 0);
        let (served, whole_calls, range_calls) = (
            std::sync::Arc::clone(&transport.served),
            std::sync::Arc::clone(&transport.whole_calls),
            std::sync::Arc::clone(&transport.range_calls),
        );
        let (item, dest) = https_item_sized(&dir, "big", url, Some(pin.clone()), None);
        run_plan_with_transport(&dir, vec![item], 1, transport).unwrap();
        std::env::remove_var("TEBAKO_RESUME");

        let total = whole.len() as u64;
        let second_run = served.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            whole_calls.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "the second run never restarted the whole fetch"
        );
        assert_eq!(
            range_calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one range ask"
        );
        assert_eq!(second_run, total - fail_after);
        assert!(
            second_run * 10 < total,
            "the second run moved {:.1}% of the artifact — the acceptance is <10%",
            second_run as f64 * 100.0 / total as f64
        );
        assert_eq!(std::fs::read(&dest).unwrap(), whole);
        assert!(!part.exists(), "the part is consumed by the commit");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A part with a corrupted byte can never join: the joined object
    /// fails the pin by name, the part is gone with the tmp, and the
    /// next run refetches from zero.
    #[test]
    fn a_corrupt_part_fails_named_and_the_next_run_refetches_from_zero() {
        let _guard = env_guard();
        std::env::set_var("TEBAKO_RESUME", "1");
        let dir = scratch("corrupt");
        std::fs::create_dir_all(dir.join("tmp")).unwrap();
        let whole = b"0123456789abcdef".to_vec();
        let pin = crate::fetch::sha256_hex(&whole);
        let url = "https://example.invalid/blob.bin";
        let part = crate::resume::part_path(dir.join("tmp").as_path(), "resumed", &pin);
        let mut bad_prefix = whole[..6].to_vec();
        bad_prefix[2] ^= 0xff; // the corrupted byte
        std::fs::write(&part, &bad_prefix).unwrap();

        let transport = RangeMock {
            whole: whole.clone(),
            seen_offset: Default::default(),
        };
        let (item, _dest) = https_item_sized(&dir, "resumed", url, Some(pin.clone()), None);
        let err = run_plan_with_transport(&dir, vec![item], 1, transport).unwrap_err();
        assert!(
            matches!(err, ResolveError::Sha256Mismatch { .. }),
            "the corrupt join fails by name: {err:?}"
        );
        assert!(!part.exists(), "the corrupt part went with the tmp");

        // The next run refetches from zero: the range seam is never
        // asked, the whole object moves.
        let transport = RangeMock {
            whole: whole.clone(),
            seen_offset: Default::default(),
        };
        let seen = std::sync::Arc::clone(&transport.seen_offset);
        let (item, dest) = https_item_sized(&dir, "resumed", url, Some(pin.clone()), None);
        run_plan_with_transport(&dir, vec![item], 1, transport).unwrap();
        std::env::remove_var("TEBAKO_RESUME");
        assert_eq!(
            seen.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "no part survived — the refetch is whole"
        );
        assert_eq!(std::fs::read(&dest).unwrap(), whole);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The bounded decision's corrupt arm: a part LONGER than the
    /// published object is discarded by name and the pull restarts from
    /// zero (the range seam is never asked).
    #[test]
    fn an_overshot_part_is_discarded_by_name_and_the_pull_restarts() {
        let _guard = env_guard();
        std::env::set_var("TEBAKO_RESUME", "1");
        let dir = scratch("overshot");
        std::fs::create_dir_all(dir.join("tmp")).unwrap();
        let whole = b"0123456789abcdef".to_vec();
        let pin = crate::fetch::sha256_hex(&whole);
        let url = "https://example.invalid/blob.bin";
        let part = crate::resume::part_path(dir.join("tmp").as_path(), "resumed", &pin);
        std::fs::write(&part, b"0123456789abcdefXXXX").unwrap(); // 20 > 16

        let transport = RangeMock {
            whole: whole.clone(),
            seen_offset: Default::default(),
        };
        let seen = std::sync::Arc::clone(&transport.seen_offset);
        let (item, dest) = https_item_sized(
            &dir,
            "resumed",
            url,
            Some(pin.clone()),
            Some(whole.len() as u64),
        );
        run_plan_with_transport(&dir, vec![item], 1, transport).unwrap();
        std::env::remove_var("TEBAKO_RESUME");

        assert_eq!(
            seen.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "the range seam was never asked — the restart is whole"
        );
        assert_eq!(std::fs::read(&dest).unwrap(), whole);
        assert!(!part.exists(), "the corrupt part was discarded");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A resume anchor (spec 05 §6): an item whose digest verification
    /// lives in its commit closure (no pipeline pin) still resumes through
    /// the anchor — the part lives in the anchor's stable directory, not
    /// the per-process staging dir the caller drops on failure. The run
    /// moves only the tail and the commit verifies the joined digest.
    #[test]
    fn a_resume_anchor_resumes_without_an_inline_pin_and_survives_the_staging_drop() {
        let _guard = env_guard();
        std::env::set_var("TEBAKO_RESUME", "1");
        let dir = scratch("anchor");
        let staging = dir.join("staging");
        let resume = dir.join("resume");
        let dest = dir.join("out-anchored");
        let whole: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
        let pin = crate::fetch::sha256_hex(&whole);
        let fail_after = 950_000u64;
        let url = "https://example.invalid/big.bin";
        let anchor = ResumeAnchor {
            pin: pin.clone(),
            dir: resume.clone(),
        };

        fn anchored_item(
            dir: &Path,
            staging: &Path,
            anchor: ResumeAnchor,
            dest: PathBuf,
            pin: String,
            url: &str,
        ) -> FetchItem<'static> {
            let _ = dir;
            FetchItem {
                display: "anchored".to_string(),
                reference: Reference::Https {
                    url: url.to_string(),
                    sha256: None,
                },
                // Signature-before-digest items carry no inline pin.
                sha256_pin: None,
                resume: Some(anchor),
                size_hint: None,
                tmp_dir: staging.to_path_buf(),
                registry_alias: None,
                oci_class: OciClass::Payload,
                lazy: false,
                commit: Box::new(move |staged| {
                    if staged.sha256 != pin {
                        return Err(ResolveError::Sha256Mismatch {
                            origin: staged.origin.to_string(),
                            expected: pin.clone(),
                            actual: staged.sha256.to_string(),
                        });
                    }
                    std::fs::rename(staged.tmp, &dest).map_err(|e| ResolveError::Commit {
                        reason: format!("rename: {e}"),
                    })?;
                    Ok(CommitReport { line: None })
                }),
            }
        }

        struct KillAfter {
            whole: Vec<u8>,
            fail_after: u64,
        }
        impl Transport for KillAfter {
            fn get(&self, _url: &str) -> Result<Vec<u8>, FetchError> {
                Ok(self.whole.clone())
            }
            fn stream(
                &self,
                _url: &str,
                writer: &mut dyn std::io::Write,
                _on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
            ) -> Result<u64, FetchError> {
                writer
                    .write_all(&self.whole[..self.fail_after as usize])
                    .unwrap();
                Err(FetchError::Cancelled("killed".to_string()))
            }
        }

        // Run 1: killed mid-stream; the part lands in the stable dir.
        let item = anchored_item(
            &dir,
            &staging,
            anchor.clone(),
            dest.clone(),
            pin.clone(),
            url,
        );
        run_plan_with_transport(
            &dir,
            vec![item],
            1,
            KillAfter {
                whole: whole.clone(),
                fail_after,
            },
        )
        .unwrap();
        let part = crate::resume::part_path(&resume, "anchored", &pin);
        assert_eq!(
            std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0),
            fail_after,
            "the killed attempt's bytes survived in the anchor's stable dir"
        );
        assert!(!dest.exists());
        // The caller drops its per-process staging dir on failure — the
        // part is outside it and survives.
        let _ = std::fs::remove_dir_all(&staging);

        // Run 2: resumes from the part; the whole stream is never used.
        let transport = FlakyRangeMock::new(whole.clone(), 0);
        let (served, whole_calls, range_calls, seen_offset) = (
            std::sync::Arc::clone(&transport.served),
            std::sync::Arc::clone(&transport.whole_calls),
            std::sync::Arc::clone(&transport.range_calls),
            std::sync::Arc::clone(&transport.seen_offset),
        );
        // FlakyRangeMock::stream always fails; range serves the tail.
        let item = anchored_item(&dir, &staging, anchor, dest.clone(), pin, url);
        run_plan_with_transport(&dir, vec![item], 1, transport).unwrap();
        std::env::remove_var("TEBAKO_RESUME");

        let total = whole.len() as u64;
        assert_eq!(whole_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(range_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            seen_offset.load(std::sync::atomic::Ordering::SeqCst),
            fail_after
        );
        assert_eq!(
            served.load(std::sync::atomic::Ordering::SeqCst),
            total - fail_after
        );
        assert!((total - fail_after) * 10 < total);
        assert_eq!(std::fs::read(&dest).unwrap(), whole);
        assert!(!part.exists(), "the part is consumed by the commit");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An anchored item's commit refusal discards its part instead of
    /// preserving it: without a pipeline pin the kept bytes may be exactly
    /// what the commit refused, and keeping them would wedge the next run.
    #[test]
    fn a_commit_refusal_discards_an_anchored_part_and_the_next_run_fetches_whole() {
        let _guard = env_guard();
        std::env::set_var("TEBAKO_RESUME", "1");
        let dir = scratch("anchor-refuse");
        let staging = dir.join("staging");
        let resume = dir.join("resume");
        let dest = dir.join("out-anchored");
        let whole = b"0123456789abcdef".to_vec();
        let pin = crate::fetch::sha256_hex(&whole);
        let url = "https://example.invalid/blob.bin";
        let anchor = ResumeAnchor {
            pin: pin.clone(),
            dir: resume.clone(),
        };
        let part = crate::resume::part_path(&resume, "anchored", &pin);
        std::fs::create_dir_all(&resume).unwrap();
        std::fs::write(&part, &whole[..6]).unwrap();

        fn item_with(
            staging: &Path,
            anchor: ResumeAnchor,
            url: &str,
            refuse: bool,
            dest: PathBuf,
        ) -> FetchItem<'static> {
            FetchItem {
                display: "anchored".to_string(),
                reference: Reference::Https {
                    url: url.to_string(),
                    sha256: None,
                },
                sha256_pin: None,
                resume: Some(anchor),
                size_hint: Some(16),
                tmp_dir: staging.to_path_buf(),
                registry_alias: None,
                oci_class: OciClass::Payload,
                lazy: false,
                commit: Box::new(move |staged| {
                    if refuse {
                        return Err(ResolveError::Commit {
                            reason: "the commit refused the bytes".to_string(),
                        });
                    }
                    std::fs::rename(staged.tmp, &dest).map_err(|e| ResolveError::Commit {
                        reason: format!("rename: {e}"),
                    })?;
                    Ok(CommitReport { line: None })
                }),
            }
        }

        // Run 1: the part resumes to the full object, the commit refuses.
        let transport = RangeMock {
            whole: whole.clone(),
            seen_offset: Default::default(),
        };
        let item = item_with(&staging, anchor.clone(), url, true, dest.clone());
        let err = run_plan_with_transport(&dir, vec![item], 1, transport).unwrap_err();
        assert!(matches!(err, ResolveError::Commit { .. }), "{err:?}");
        assert!(
            !part.exists(),
            "the refused bytes must not be kept as a part"
        );
        assert!(!dest.exists());

        // Run 2: no part survives, so the whole object moves and lands.
        struct WholeOnly {
            whole: Vec<u8>,
            streams: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        }
        impl Transport for WholeOnly {
            fn get(&self, _url: &str) -> Result<Vec<u8>, FetchError> {
                Ok(self.whole.clone())
            }
            fn stream(
                &self,
                _url: &str,
                writer: &mut dyn std::io::Write,
                _on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
            ) -> Result<u64, FetchError> {
                self.streams
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                writer.write_all(&self.whole).unwrap();
                Ok(self.whole.len() as u64)
            }
        }
        let streams = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let item = item_with(&staging, anchor, url, false, dest.clone());
        run_plan_with_transport(
            &dir,
            vec![item],
            1,
            WholeOnly {
                whole: whole.clone(),
                streams: std::sync::Arc::clone(&streams),
            },
        )
        .unwrap();
        std::env::remove_var("TEBAKO_RESUME");
        assert_eq!(streams.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(std::fs::read(&dest).unwrap(), whole);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A pull interrupted between the last byte and the rename holds a
    /// complete part: the bounded decision lands it with NO fetch at all.
    #[test]
    fn a_complete_part_lands_without_a_fetch() {
        let _guard = env_guard();
        std::env::set_var("TEBAKO_RESUME", "1");
        let dir = scratch("complete");
        std::fs::create_dir_all(dir.join("tmp")).unwrap();
        let whole = b"0123456789abcdef".to_vec();
        let pin = crate::fetch::sha256_hex(&whole);
        let url = "https://example.invalid/blob.bin";
        let part = crate::resume::part_path(dir.join("tmp").as_path(), "resumed", &pin);
        std::fs::write(&part, &whole).unwrap();

        struct NeverServed;
        impl Transport for NeverServed {
            fn get(&self, url: &str) -> Result<Vec<u8>, FetchError> {
                panic!("no fetch may happen for a complete part ({url})");
            }
            fn stream(
                &self,
                url: &str,
                _writer: &mut dyn std::io::Write,
                _on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
            ) -> Result<u64, FetchError> {
                panic!("no fetch may happen for a complete part ({url})");
            }
        }
        let (item, dest) = https_item_sized(
            &dir,
            "resumed",
            url,
            Some(pin.clone()),
            Some(whole.len() as u64),
        );
        run_plan_with_transport(&dir, vec![item], 1, NeverServed).unwrap();
        std::env::remove_var("TEBAKO_RESUME");
        assert_eq!(std::fs::read(&dest).unwrap(), whole);
        assert!(!part.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -------------------------------------------------------------
    // the LAZY_SEEDING arm (spec 39 §7/§9)
    // -------------------------------------------------------------

    /// A lazy item: its reference names a source that DOES NOT EXIST —
    /// if the pipeline streamed it, the plan would fail.
    fn lazy_item(dir: &Path, name: &str) -> (FetchItem<'static>, PathBuf) {
        let note = dir.join(format!("lazy-note-{name}"));
        let note2 = note.clone();
        let name = name.to_string();
        (
            FetchItem {
                display: name.to_string(),
                reference: Reference::File {
                    path: dir.join("no-such-source").to_string_lossy().into_owned(),
                    sha256: None,
                },
                sha256_pin: Some("a".repeat(64)),
                resume: None,
                size_hint: Some(4_194_304),
                tmp_dir: dir.join("tmp"),
                registry_alias: None,
                oci_class: OciClass::Payload,
                lazy: true,
                commit: Box::new(move |staged| {
                    // The synthesized artifact: the pin, the size, a tmp
                    // that never existed.
                    assert_eq!(staged.sha256, "a".repeat(64));
                    assert_eq!(staged.size, 4_194_304);
                    assert!(!staged.tmp.exists());
                    std::fs::write(&note2, staged.origin).unwrap();
                    Ok(CommitReport {
                        line: Some(format!(
                            "runtime env image {name} (4194304) — lazy: seeding on demand, sealing in background"
                        )),
                    })
                }),
            },
            note,
        )
    }

    #[test]
    fn lazy_items_stream_nothing_and_commit_the_descriptor() {
        let _guard = env_guard();
        let dir = scratch("lazy");
        let (item, note) = lazy_item(&dir, "img.tfs");
        run_plan(&dir, vec![item], 1).unwrap();
        // The commit ran on the synthesized artifact; no tmp was ever
        // created (the pipeline's tmp dir does not even exist).
        assert!(note.is_file());
        assert!(!dir.join("tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lazy_items_are_the_named_offline_error_too() {
        let _guard = env_guard();
        std::env::set_var("TEBAKO_OFFLINE", "1");
        let dir = scratch("lazy-offline");
        let (item, note) = lazy_item(&dir, "img.tfs");
        let err = run_plan(&dir, vec![item], 1).unwrap_err();
        std::env::remove_var("TEBAKO_OFFLINE");
        assert!(matches!(err, ResolveError::Offline { .. }), "{err:?}");
        assert!(!note.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
