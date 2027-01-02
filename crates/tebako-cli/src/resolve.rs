//! Port of the gem's RuntimeManager (lib/tebako/runtime_manager.rb):
//! resolution, download, verification and machine-wide caching of the
//! prebuilt tebako runtime packages.
//!
//! Cache layout (rooted at $TEBAKO_HOME or ~/.tebako), identical to the gem:
//!   runtimes/ruby-<ruby-version>-<tebakoabi>-<platform>/
//!     tebako-runtime-<tebakoabi>-<ruby-version>-<platform>[.exe]
//!     sha256    -- digest the installed file was verified against
//!     origin    -- URL the package was downloaded from
//!
//! tebako#716's era law: the exe/image spellings inside an entry are
//! whatever the release index's `filename` / `image.filename` declared,
//! flowed verbatim — era-agnostic (the post-#716 grammar inserts the
//! engine: `tebako-runtime-<tebakoabi>-ruby-<ruby-version>-<platform>`;
//! the immutable ≤ v0.16.32 lines keep the engine-less spelling forever).
//! Only the index-LESS fallback synthesis (a fat/carried install never
//! fetched an index) composes a spelling itself, and it deliberately
//! stays the pre-#716 one — every entry it serves is pre-#716-shaped by
//! construction.
//!
//! Installs are serialized per entry with a flock'd lockfile; packages are
//! downloaded to tmp/, SHA256-verified against the release index and moved
//! into place with an atomic rename, so partial downloads never poison the
//! cache.
//!
//! G1 (spec 09 §4/§5): the fetch is signature-verified at the index
//! boundary whenever the release carries detached `.asc` siblings (the
//! per-package shard's, manifest.json's, or SHA256SUMS.txt's — the first
//! TRUSTED form wins; a verified form beats an unsigned one regardless of
//! the index's preference order), and a `signature:` block declared on
//! the entry or a facet (spec 13 §2a) verifies against the downloaded
//! bytes BEFORE the sha256 check. An unverifiable fetch is accepted
//! LOUDLY (stderr + audit journal); TEBAKO_REQUIRE_SIGNED=1 refuses it
//! (exit 71) before any asset downloads. An invalid signature exits 71;
//! an untrusted signer or a changed signer key exits 72.
//!
//! The gem's BootstrapManager half is ported for the RUST bootstrap only
//! (spec 19 §4): [`BootstrapResolver`] resolves the per-triplet
//! tebako-bootstrap published with the product's own releases
//! (tamatebako/tebako — the CLI's own version) into
//!   bootstraps/<version>-<triplet>/
//!     tebako-bootstrap-<version>-<triplet>[.exe]
//!     sha256    -- digest the installed file was verified against
//!     origin    -- URL the asset was downloaded from
//! with the runtime cache's exact discipline (release-index sha256
//! verification, tmp + rename, per-entry flock). The v1 C++
//! tebako-bootstrap download the gem's BootstrapManager fetched stays
//! retired: its argv0-verbatim handoff is rejected by the image-era
//! runtime driver, so the fallback produced silently-broken packages.

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use sha2::Digest;

use tebako_pkg::{json_parse, JsonValue};
use tebako_resolve::plan::{
    execute_plan, resolve_fetch_jobs, CommitReport, FetchItem, FetchPlan, OciClass, StagedArtifact,
    FETCH_JOBS_ENV,
};
use tebako_resolve::{HttpTransport, Reference, ResolveError};
use tebako_term::set::ProgressSet;
use tpkg::runtime_store::EntrySignature;

use crate::error::{packaging_error, TebakoError};
use crate::fetch::{fetch_bytes, fetch_text, FetchError};
use crate::runner::run_with_capture_v;
use crate::runtime_bundle;

const TMP_DIR: &str = "tmp";
const LOCK_FILE: &str = ".install.lock";
const SHA256_FILE: &str = "sha256";
const ORIGIN_FILE: &str = "origin";
const LOCK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

/// The tebako-runtime-ruby release mirror (TEBAKO_RUNTIME_MIRROR
/// overrides).
const DEFAULT_MIRROR: &str = "https://github.com/tamatebako/tebako-runtime-ruby/releases/download";
const MIRROR_ENV_VAR: &str = "TEBAKO_RUNTIME_MIRROR";
/// The cache subdirectory and release identity this resolver consumes.
const CACHE_SUBDIR: &str = "runtimes";
const RELEASE_NAME: &str = "tebako-runtime-ruby";
/// The release index's DERIVED monoliths, in preference order — the
/// fallback chain behind the per-package shard (`<stem>.manifest.json`,
/// tebako#493), consulted for pre-shard releases and kept forever
/// (invariant 7).
const INDEX_FILES: &[&str] = &["manifest.json", "SHA256SUMS.txt"];

/// `$TEBAKO_HOME` or the platform default — the grammar's single owner
/// is `tpkg::runtime_store::tebako_home` (spec 00 §8/§10; spec 05 §3.1's
/// bundle-sibling tier included). The `./.tebako` fallback preserves the
/// degenerate nothing-resolveable spelling.
pub fn default_cache_root() -> PathBuf {
    tpkg::runtime_store::tebako_home(|k| std::env::var(k).ok())
        .unwrap_or_else(|_| PathBuf::from(".").join(".tebako"))
}

#[derive(Debug, Clone)]
pub struct IndexEntry {
    pub ruby_version: Option<String>,
    pub platform: Option<String>,
    pub filename: String,
    pub sha256: String,
    /// The entry's declared detached-signature block (spec 13 §2a):
    /// the signer pin + the `.asc` asset name within the same release.
    /// Absent on the pre-signing keep-forever line and on any
    /// SHA256SUMS-derived entry (the sums form carries no signatures).
    pub signature: Option<EntrySignature>,
    /// The runtime image sibling (item 30b): `<asset>.tfs` from the
    /// manifest's additive `image` key or the SHA256SUMS line.
    pub image: Option<ImageRef>,
    /// The windows ruby DLL sibling (tebako-runtime-ruby#40): `<asset>.dll`
    /// from the manifest's additive `dll` key or the SHA256SUMS line.
    pub dll: Option<DllRef>,
    /// The additive `bundle` block (spec 36 §3): one `<stem>.tar.gz`
    /// carrying the leg's bytes. Present ⇒ the bundle fetch path (spec 36
    /// §4); absent ⇒ the per-file path, forever. Shard-only (the sums
    /// form carries no bundle).
    pub bundle: Option<BundleRef>,
}

/// A shard's additive `bundle` block (spec 36 §3): the bundle asset's
/// served spelling, its sha256 pin (re-anchored to the served bytes at
/// publish — the per-member sha fields keep pinning the UNPACKED
/// members), the size hint, and the declared signature block when the
/// line is signing-enabled (spec 09 §5: the bundle is one of the three
/// served names per leg).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleRef {
    pub filename: String,
    pub sha256: String,
    pub size_bytes: Option<u64>,
    pub signature: Option<EntrySignature>,
}

/// A resolved runtime image reference (filename + expected sha256 +
/// the declared signature block when the manifest carries one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRef {
    pub filename: String,
    pub sha256: String,
    pub signature: Option<EntrySignature>,
}

/// A resolved ruby DLL reference (tebako-runtime-ruby#40): the release
/// asset (`filename` — unique per leg), the PE name it installs under
/// (`install_as` — two same-ABI legs share it; the SHA256SUMS index form
/// carries no PE name, so a sums-derived ref cannot be installed), and the
/// expected sha256 (+ the declared signature block when the manifest
/// carries one — the sums form carries none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DllRef {
    pub filename: String,
    pub install_as: Option<String>,
    pub sha256: String,
    pub signature: Option<EntrySignature>,
}

/// The release index plus its raw card text — the entries and, when the
/// index parsed from a JSON card (the per-package shard or the
/// monolithic manifest.json), the card the spec 18 contract gate reads
/// (tebako#493).
type IndexAndCard = (Vec<IndexEntry>, Option<String>);

/// Whether the consumed release-index form was signature-verified at the
/// fetch boundary (spec 09 §4/§5, G1): the detached `.asc`
/// sibling of the shard / manifest.json / SHA256SUMS.txt verified
/// TRUSTED against the keyring (the signer's resolved PRIMARY keyid
/// rides along for the audit journal), or no form carried a verifiable
/// signature.
#[derive(Debug)]
enum IndexTrust {
    Unverified,
    Verified { signer: String },
}

impl IndexTrust {
    fn signer(&self) -> Option<&str> {
        match self {
            IndexTrust::Unverified => None,
            IndexTrust::Verified { signer } => Some(signer),
        }
    }
}

/// The ruby distribution line of a version request — `4.0.7` → `4.0`,
/// `3.3.12` → `3.3`: the `<lang><line>` segment of the spec 36 §6
/// sharded release tag (`v0.17.0-ruby4.0`).
fn ruby_line(ruby_version: &str) -> &str {
    let mut parts = ruby_version.splitn(3, '.');
    let major = parts.next().unwrap_or(ruby_version);
    match parts.next() {
        Some(minor) => &ruby_version[..major.len() + 1 + minor.len()],
        None => major,
    }
}

/// The fetched release index: the entries, the raw card when the form
/// was a JSON card (the contract gate reads it), the form's trust
/// outcome (G1), and the release base the winning form came from (the
/// asset downloads ride the same base — spec 36 §6's sharded tags and
/// the immutable monolithic ones differ).
struct FetchedIndex {
    entries: Vec<IndexEntry>,
    card: Option<String>,
    trust: IndexTrust,
    release: String,
}

/// One release-index form's parse outcome: the form cannot serve the
/// request (fall through to the next form — the pre-G1 IndexUnavailable
/// semantics), or it carries a TORN `signature` block (spec 13 §2a —
/// FATAL, exit 65: an index lying about its trust anchors never falls
/// through to an unsigned form, spec 00 §9).
#[derive(Debug)]
enum ParseFail {
    Unavailable(String),
    Torn(String),
}

/// The outcome of resolving a runtime: the interpreter plus, when the
/// release is image-era, its runtime image reference.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub executable: PathBuf,
    pub image: Option<ImageRef>,
}

/// The resolved windows dll facet of a runtime entry
/// (tebako-runtime-ruby#40): the installed path, its PE name
/// (`install_as`), and the verified sha256 — the pin a press lock
/// carries.
#[derive(Debug, Clone)]
pub struct ResolvedDll {
    pub path: PathBuf,
    pub install_as: String,
    pub sha256: String,
}

#[derive(Debug)]
pub struct Resolver {
    pub cache_root: PathBuf,
    pub mirror: String,
    pub lock_timeout: std::time::Duration,
}

pub struct CacheEntry {
    pub name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub installed_at: std::time::SystemTime,
}

impl Default for Resolver {
    fn default() -> Self {
        Self::new()
    }
}

impl Resolver {
    pub fn new() -> Self {
        let mirror = std::env::var(MIRROR_ENV_VAR)
            .ok()
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| DEFAULT_MIRROR.to_string());
        Resolver {
            cache_root: default_cache_root(),
            mirror: mirror.trim_end_matches('/').to_string(),
            lock_timeout: LOCK_TIMEOUT,
        }
    }

    /// Resolve a runtime for press (item 30b): the interpreter plus, when
    /// the release index carries an image entry, the runtime image —
    /// downloaded, verified and marked into the same cache entry the
    /// bootstrap consumes at first run. On a cache hit the image metadata
    /// comes from the entry's trusted marker; an entry whose marker is
    /// missing (installed before the image era, or partially wiped) has
    /// its image backfilled from the release index. A windows release
    /// (tebako-runtime-ruby#40) additionally carries the ruby DLL facet:
    /// it installs next to the executable under its PE name (`install_as`)
    /// whenever the index is in hand (the fresh install and the backfill
    /// alike); a contract-complete entry with no `dll` key installs the
    /// executable alone (every POSIX release).
    pub fn resolve_runtime(
        &self,
        ruby_version: &str,
        platform: &str,
        tebako_version: &str,
    ) -> Result<Resolved, TebakoError> {
        let dir = self.entry_dir(ruby_version, platform, tebako_version);
        // The entry's own cached index flows the asset spelling verbatim
        // when it names this runtime (spec 05 §2 SSOT; tebako#456 — the
        // factory publishes windows exe assets SUFFIX-LESS, and the
        // bootstrap/shim install them under that spelling); the
        // pre-identity fallback synthesizes `{name}[.exe]`.
        let executable =
            dir.join(self.cached_exe_name(&dir, ruby_version, platform, tebako_version));
        let image_marker = || self.read_image_marker(&dir, ruby_version, platform, tebako_version);
        if executable.is_file() && image_marker().is_some() {
            return Ok(Resolved {
                executable,
                image: image_marker(),
            });
        }
        let entry_ref = self.entry_ref(ruby_version, platform, tebako_version);
        self.with_entry_lock(&dir, &entry_ref, || {
            if !executable.is_file() {
                let (_entry, trust, mut signers) =
                    self.install(&dir, ruby_version, platform, tebako_version)?;
                if let Some(signer) = trust.signer() {
                    signers.push(signer.to_string());
                }
                self.journal_verified(&entry_ref, &signers);
                return Ok(());
            }
            // The exe is cached but its image marker is missing (an
            // entry installed before the image era, or a partial
            // wipe): backfill the image from the release index so the
            // entry is complete again.
            if image_marker().is_none() {
                self.offline_check(&entry_ref, ruby_version, tebako_version)?;
                let fetched = self.fetch_index(ruby_version, platform, tebako_version)?;
                let entry =
                    self.find_entry(&fetched.entries, ruby_version, platform, tebako_version)?;
                contract_gate(&entry_ref, fetched.card.as_deref(), &entry.filename)?;
                if matches!(fetched.trust, IndexTrust::Unverified) {
                    // The backfill fetches only the facets — the
                    // unsigned rule keys on THEIR declared
                    // signatures (the exe is already cached); a
                    // bundle-era shard's one artifact is the bundle.
                    let declared = entry
                        .image
                        .as_ref()
                        .and_then(|i| i.signature.as_ref())
                        .is_some()
                        || entry
                            .dll
                            .as_ref()
                            .and_then(|d| d.signature.as_ref())
                            .is_some()
                        || entry
                            .bundle
                            .as_ref()
                            .and_then(|b| b.signature.as_ref())
                            .is_some();
                    self.unsigned_gate(&entry_ref, declared, crate::install::require_signed())?;
                }
                let sink = CommitSink::default();
                // spec 36 §4: a bundle-era shard has no per-file facet
                // assets — the ONE bundle fetch restores the whole
                // entry (the exe re-lands pin-identical).
                let items = if let Some(bundle) = &entry.bundle {
                    vec![self.bundle_item(&dir, entry, bundle, &fetched.release, &sink)?]
                } else {
                    let mut items = Vec::new();
                    if let Some(image) = &entry.image {
                        items.extend(self.image_item(&dir, image, &fetched.release, &sink)?);
                    }
                    if let Some(dll) = &entry.dll {
                        items.extend(self.dll_item(&dir, dll, &fetched.release, &sink)?);
                    }
                    items
                };
                self.run_fetch_plan(&format!("runtime {entry_ref} facets"), items, &sink)?;
                let mut signers: Vec<String> = fetched
                    .trust
                    .signer()
                    .map(|s| s.to_string())
                    .into_iter()
                    .collect();
                signers.extend(sink.signers());
                self.journal_verified(&entry_ref, &signers);
            }
            Ok(())
        })?;
        // The store budget's automatic pass (spec 05 §3.2, tebako#1449):
        // the entry landed (or was backfilled) — enforce `store.max_size`
        // best-effort. The cache-hit path returned above and never pays
        // for the scan.
        crate::store_ops::auto_evict(&self.cache_root);
        // The install placed the exe under the index spelling and the
        // index rode into the entry — the name flows from it now.
        let executable =
            dir.join(self.cached_exe_name(&dir, ruby_version, platform, tebako_version));
        Ok(Resolved {
            executable,
            image: image_marker(),
        })
    }

    /// The dll facet of an ALREADY-RESOLVED runtime entry (windows,
    /// tebako-runtime-ruby#40), for press's lock: the installed path
    /// (under the PE name), the `install_as`, and the pin — the entry
    /// marker's first token (the verified sha of the installed file),
    /// else the index facet's sha256. `None` for every POSIX entry, for
    /// entries without the facet, and for a facet that never
    /// materialized (a sums-derived ref carries no PE name).
    pub fn resolved_dll(
        &self,
        ruby_version: &str,
        platform: &str,
        tebako_version: &str,
    ) -> Option<ResolvedDll> {
        let dir = self.entry_dir(ruby_version, platform, tebako_version);
        let dll = self
            .cached_index_entry(&dir, ruby_version, platform, tebako_version)?
            .dll?;
        let install_as = dll.install_as?;
        let path = dir.join(&install_as);
        if !path.is_file() {
            return None;
        }
        let sha256 = fs::read_to_string(dir.join(format!("{install_as}.sha256")))
            .ok()
            .and_then(|body| body.split_whitespace().next().map(str::to_string))
            .filter(|s| !s.is_empty())
            .unwrap_or(dll.sha256);
        Some(ResolvedDll {
            path,
            install_as,
            sha256,
        })
    }

    /// The image's expected filename in a cache entry
    /// (`<asset-minus-exe-suffix>.tfs`). Rides `filename()`'s
    /// deliberately pre-tebako#716 spelling (era law rule 4): this is
    /// the synthesized fallback for index-less cache entries, all of
    /// which predate the grammar change by construction.
    fn image_filename(&self, ruby_version: &str, platform: &str, tebako_version: &str) -> String {
        let asset = self.filename(ruby_version, platform, tebako_version);
        let base = asset.strip_suffix(".exe").unwrap_or(&asset);
        format!("{base}.tfs")
    }

    /// Read the entry's trusted image marker (`<image>.sha256`):
    /// Some only when both the image and its marker exist.
    fn read_image_marker(
        &self,
        dir: &Path,
        ruby_version: &str,
        platform: &str,
        tebako_version: &str,
    ) -> Option<ImageRef> {
        let filename = self.cached_image_name(dir, ruby_version, platform, tebako_version);
        if !dir.join(&filename).is_file() {
            return None;
        }
        let marker = fs::read_to_string(dir.join(format!("{filename}.sha256"))).ok()?;
        let sha256 = marker.split_whitespace().next()?.to_string();
        if sha256.len() == 64 {
            // The trusted marker proves the sha256 gate passed at install
            // — the declared-signature check ran then, never per run.
            Some(ImageRef {
                filename,
                sha256,
                signature: None,
            })
        } else {
            None
        }
    }

    /// The plan item for the runtime image facet (0444 + trusted
    /// markers), sharing the bootstrap's cache layout (item 30b). A
    /// declared `signature:` block verifies against the staged bytes
    /// BEFORE the sha256 comparison (G1, spec 09 §4 — signed items
    /// carry no inline pin; the streamed hash compares inside the
    /// commit); the verified signer rides back for the audit journal.
    /// `Ok(None)` when the facet is already installed.
    fn image_item<'a>(
        &'a self,
        dir: &Path,
        image: &ImageRef,
        release: &str,
        sink: &'a CommitSink,
    ) -> Result<Option<FetchItem<'a>>, TebakoError> {
        let image_path = dir.join(&image.filename);
        let marker = dir.join(format!("{}.sha256", image.filename));
        if image_path.is_file() && marker.is_file() {
            return Ok(None);
        }
        let url = Self::package_url_at(release, &image.filename);
        Ok(Some(self.facet_item(
            dir,
            &image.filename,
            &image.filename,
            &image.sha256,
            image.signature.clone(),
            &url,
            release,
            sink,
        )?))
    }

    /// The plan item for the windows ruby DLL
    /// (tebako-runtime-ruby#40), installed next to the executable AS
    /// `install_as` — the PE name the exe and the extension .so's
    /// import (never the asset name) — the image's exact discipline.
    /// A ref without an `install_as` (the SHA256SUMS index form
    /// carries no PE name) is not installable: the dll facet is
    /// manifest-keyed. `Ok(None)` when the facet is absent or already
    /// installed.
    fn dll_item<'a>(
        &'a self,
        dir: &Path,
        dll: &DllRef,
        release: &str,
        sink: &'a CommitSink,
    ) -> Result<Option<FetchItem<'a>>, TebakoError> {
        let Some(install_as) = dll.install_as.as_deref() else {
            return Ok(None);
        };
        // The PE name writes a file into the cache entry — a separator
        // would escape it; refuse by name, never install.
        if install_as.contains('/') || install_as.contains('\\') {
            return Err(packaging_error(
                122,
                Some(&format!(
                    "release index dll facet for {} carries an unusable install_as (\"{install_as}\") — the PE name must be a bare file name",
                    dll.filename
                )),
            ));
        }
        let dll_path = dir.join(install_as);
        let marker = dir.join(format!("{install_as}.sha256"));
        if dll_path.is_file() && marker.is_file() {
            return Ok(None);
        }
        let url = Self::package_url_at(release, &dll.filename);
        Ok(Some(self.facet_item(
            dir,
            &dll.filename,
            install_as,
            &dll.sha256,
            dll.signature.clone(),
            &url,
            release,
            sink,
        )?))
    }

    /// One facet's (image / dll) plan item: stream to the store's tmp
    /// dir, verify, land read-only with the trusted markers
    /// (`<name>.sha256` two-column + `<name>.origin`).
    #[allow(clippy::too_many_arguments)]
    fn facet_item<'a>(
        &'a self,
        dir: &Path,
        display: &str,
        install_as: &str,
        sha256: &str,
        signature: Option<EntrySignature>,
        url: &str,
        release: &str,
        sink: &'a CommitSink,
    ) -> Result<FetchItem<'a>, TebakoError> {
        let reference =
            Reference::parse(url).map_err(|e| packaging_error(122, Some(&e.to_string())))?;
        let signed = signature.is_some();
        let dir = dir.to_path_buf();
        let install_as = install_as.to_string();
        let display = display.to_string();
        let expected = sha256.to_ascii_lowercase();
        let release = release.to_string();
        let commit_display = display.clone();
        let commit_expected = expected.clone();
        let commit = move |staged: &StagedArtifact| {
            if let Some(sig) = &signature {
                match self.verify_declared_file(staged.tmp, &commit_display, sig, &release) {
                    Ok(signer) => sink.add_signer(signer),
                    Err(e) => return Err(sink.fail(e)),
                }
            }
            if let Err(e) = check_staged_sha(staged, &commit_expected, &commit_display) {
                return Err(sink.fail(e));
            }
            place_facet(
                &dir,
                staged.tmp,
                &install_as,
                &commit_expected,
                staged.origin,
            )
            .map_err(|e| sink.fail(e))?;
            Ok(CommitReport { line: None })
        };
        Ok(FetchItem {
            display,
            reference,
            // Signed items verify the signature FIRST (spec 09 §4) —
            // the pin then compares inside the commit. Unsigned items
            // get the pipeline's inline pin (spec 05 §6).
            sha256_pin: (!signed).then_some(expected),
            resume: None,
            size_hint: None,
            tmp_dir: self.cache_root.join(TMP_DIR),
            registry_alias: None,
            oci_class: OciClass::Payload,
            lazy: false,
            commit: Box::new(commit),
        })
    }

    /// The plan item for the interpreter exe: executable + the
    /// entry-level `sha256` / `origin` markers (spec 05 §2 SSOT — the
    /// exe installs under the index entry's `filename` verbatim).
    fn exe_item<'a>(
        &'a self,
        dir: &Path,
        entry: &IndexEntry,
        release: &str,
        sink: &'a CommitSink,
    ) -> Result<FetchItem<'a>, TebakoError> {
        let url = Self::package_url_at(release, &entry.filename);
        let reference =
            Reference::parse(&url).map_err(|e| packaging_error(122, Some(&e.to_string())))?;
        let signed = entry.signature.is_some();
        let entry = entry.clone();
        let dir = dir.to_path_buf();
        let release = release.to_string();
        let filename = entry.filename.clone();
        let sha256 = entry.sha256.clone();
        let commit = move |staged: &StagedArtifact| {
            if let Some(sig) = &entry.signature {
                match self.verify_declared_file(staged.tmp, &entry.filename, sig, &release) {
                    Ok(signer) => sink.add_signer(signer),
                    Err(e) => return Err(sink.fail(e)),
                }
            }
            if let Err(e) = check_staged_sha(staged, &entry.sha256, &entry.filename) {
                return Err(sink.fail(e));
            }
            place_exe(&dir, staged.tmp, &entry, staged.origin).map_err(|e| sink.fail(e))?;
            Ok(CommitReport { line: None })
        };
        Ok(FetchItem {
            display: filename,
            reference,
            sha256_pin: (!signed).then_some(sha256),
            resume: None,
            size_hint: None,
            tmp_dir: self.cache_root.join(TMP_DIR),
            registry_alias: None,
            oci_class: OciClass::Payload,
            lazy: false,
            commit: Box::new(commit),
        })
    }

    /// The plan item for a bundle-era shard (spec 36 §4): ONE fetch —
    /// the `<stem>.tar.gz` — whose commit verifies the declared
    /// signature FIRST (spec 09 §4's runtime-fetch point, always
    /// strict), then the bundle's sha256 against its sidecar AND the
    /// shard pin, then unpacks in-process with the §2 member-grammar
    /// validation and installs the spec 05 §3 layout exactly as the
    /// per-file path (exe 0755 + entry markers; image/dll 0444 with
    /// their trusted markers from the member pins) — the store result
    /// is indistinguishable from a per-file install.
    fn bundle_item<'a>(
        &'a self,
        dir: &Path,
        entry: &IndexEntry,
        bundle: &BundleRef,
        release: &str,
        sink: &'a CommitSink,
    ) -> Result<FetchItem<'a>, TebakoError> {
        let url = Self::package_url_at(release, &bundle.filename);
        let reference =
            Reference::parse(&url).map_err(|e| packaging_error(122, Some(&e.to_string())))?;
        let signed = bundle.signature.is_some();
        // The expected member set flows from the shard's declarations
        // (spec 36 §4): the exe, the env image, the dll when declared.
        let mut members = vec![runtime_bundle::ExpectedMember {
            name: entry.filename.clone(),
            sha256: entry.sha256.clone(),
        }];
        if let Some(image) = &entry.image {
            members.push(runtime_bundle::ExpectedMember {
                name: image.filename.clone(),
                sha256: image.sha256.clone(),
            });
        }
        // A bundle-era shard declaring a dll must name its PE install
        // spelling — the bundle carries the member, the shard must be
        // able to install it (an incomplete facet is an invalid publish,
        // refused by name, never a skipped member).
        let dll_install_as = match &entry.dll {
            Some(dll) => {
                let install_as = dll.install_as.clone().ok_or_else(|| {
                    packaging_error(
                        122,
                        Some(&format!(
                            "release index dll facet for {} carries no install_as — a bundle-era shard must declare the PE name",
                            dll.filename
                        )),
                    )
                })?;
                if install_as.contains('/') || install_as.contains('\\') {
                    return Err(packaging_error(
                        122,
                        Some(&format!(
                            "release index dll facet for {} carries an unusable install_as (\"{install_as}\") — the PE name must be a bare file name",
                            dll.filename
                        )),
                    ));
                }
                members.push(runtime_bundle::ExpectedMember {
                    name: dll.filename.clone(),
                    sha256: dll.sha256.clone(),
                });
                Some(install_as)
            }
            None => None,
        };
        let entry = entry.clone();
        let bundle = bundle.clone();
        let dir = dir.to_path_buf();
        let release = release.to_string();
        let sidecar_url = format!("{url}.sha256");
        let display = bundle.filename.clone();
        let pin = bundle.sha256.clone();
        let size_hint = bundle.size_bytes;
        let commit = move |staged: &StagedArtifact| {
            // 1. The declared signature verifies FIRST (spec 09 §4).
            if let Some(sig) = &bundle.signature {
                match self.verify_declared_file(staged.tmp, &bundle.filename, sig, &release) {
                    Ok(signer) => sink.add_signer(signer),
                    Err(e) => return Err(sink.fail(e)),
                }
            }
            // 2. The per-asset sidecar must agree with the shard's pin.
            if let Err(e) = check_bundle_sidecar(&sidecar_url, &bundle.filename, &bundle.sha256) {
                return Err(sink.fail(e));
            }
            // 3. Signed items carry no inline pin — the streamed hash
            //    compares here (spec 09 §4's order).
            if signed {
                if let Err(e) = check_staged_sha(staged, &bundle.sha256, &bundle.filename) {
                    return Err(sink.fail(e));
                }
            }
            // 4. Unpack in-process: grammar + exact member set +
            //    per-member pins + the closing SHA256SUMS cross-check.
            let scratch = staged
                .tmp
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.cache_root.join(TMP_DIR));
            let unpacked = match runtime_bundle::unpack_bundle(
                staged.tmp,
                &bundle.filename,
                &members,
                &scratch,
            ) {
                Ok(u) => u,
                Err(e) => return Err(sink.fail(e)),
            };
            // 5. Place the verified members exactly as the per-file
            //    path does (the same helpers, the same markers).
            for member in &unpacked {
                let placed = if member.name == entry.filename {
                    place_exe(&dir, &member.path, &entry, staged.origin)
                } else if let Some(image) =
                    entry.image.as_ref().filter(|i| i.filename == member.name)
                {
                    place_facet(
                        &dir,
                        &member.path,
                        &image.filename,
                        &image.sha256,
                        staged.origin,
                    )
                } else if let Some(dll) = entry.dll.as_ref().filter(|d| d.filename == member.name) {
                    let install_as = dll_install_as
                        .clone()
                        .unwrap_or_else(|| dll.filename.clone());
                    place_facet(&dir, &member.path, &install_as, &dll.sha256, staged.origin)
                } else {
                    continue;
                };
                if let Err(e) = placed {
                    return Err(sink.fail(e));
                }
            }
            Ok(CommitReport { line: None })
        };
        Ok(FetchItem {
            display,
            reference,
            // Signed items verify the signature FIRST (spec 09 §4) — the
            // pin then compares inside the commit. Unsigned items get the
            // pipeline's inline pin (spec 05 §6).
            sha256_pin: (!signed).then_some(pin),
            resume: None,
            size_hint,
            tmp_dir: self.cache_root.join(TMP_DIR),
            registry_alias: None,
            oci_class: OciClass::Payload,
            lazy: false,
            commit: Box::new(commit),
        })
    }

    /// Run one fetch plan (spec 05 §6) through the pipeline: concurrent
    /// streams, tebako-term v2 progress, plan-cancel on the first
    /// failure. The commit sink's precise named error (its exit code
    /// rides back verbatim) beats the pipeline's cancel marker.
    fn run_fetch_plan(
        &self,
        title: &str,
        items: Vec<FetchItem<'_>>,
        sink: &CommitSink,
    ) -> Result<(), TebakoError> {
        if items.is_empty() {
            return Ok(());
        }
        let jobs = self.fetch_jobs()?;
        let transport = HttpTransport;
        let progress = ProgressSet::stderr();
        let result = execute_plan(
            &transport,
            FetchPlan::new(title, items),
            jobs,
            Some(&progress),
        );
        if let Some(e) = sink.take_error() {
            return Err(e);
        }
        result.map_err(|e| self.plan_error(&e))
    }

    /// The plan's worker count (spec 05 §6): `TEBAKO_FETCH_JOBS` over
    /// `fetch_jobs:` in config.yaml over the default 3 — an
    /// unparseable or zero value is a named error, never a clamp.
    fn fetch_jobs(&self) -> Result<usize, TebakoError> {
        fetch_jobs(&self.cache_root)
    }

    /// Map the pipeline's named error onto this table's codes (the
    /// gem's PACKAGING_ERRORS rows 121/122/123).
    fn plan_error(&self, e: &ResolveError) -> TebakoError {
        match e {
            ResolveError::Sha256Mismatch {
                origin,
                expected,
                actual,
            } => packaging_error(
                121,
                Some(&format!(
                    "{origin}: expected {expected}, got {actual}; download deleted"
                )),
            ),
            ResolveError::NotFound { origin } => {
                packaging_error(122, Some(&format!("{origin}: not found")))
            }
            ResolveError::Offline { what } => packaging_error(123, Some(what)),
            _ => packaging_error(122, Some(&e.to_string())),
        }
    }

    /// Extract the runtime package's filesystem layout next to the cached
    /// package (idempotent) and return the layout root.
    pub fn layout(&self, runtime_path: &Path, verbose: bool) -> Result<PathBuf, TebakoError> {
        let layout_dir = runtime_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("layout");
        // The layout is derived from ONE image. The entry directory is
        // per-version and its bytes are digest-pinned, but a re-install can
        // replace the image under a reused directory, so the derivation
        // records what it was made from: a matching marker short-circuits,
        // a missing or different one rebuilds.
        let image = runtime_image_beside(runtime_path);
        // The marker sits BESIDE the layout, never inside it: the press copies
        // the layout wholesale into its staging tree, so a file in there would
        // ship inside every pressed payload (it did, until this was seen).
        let marker = layout_dir
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(".layout-source-sha256");
        let provenance = image
            .as_ref()
            .and_then(|p| sha256_file_hex(p))
            .unwrap_or_default();
        if layout_dir.join("lib").is_dir() {
            let recorded = fs::read_to_string(&marker).unwrap_or_default();
            if recorded.trim() == provenance || (provenance.is_empty() && recorded.is_empty()) {
                return Ok(layout_dir);
            }
            // Stale derivation: rebuild it rather than serve another image's
            // files.
            let _ = fs::remove_dir_all(&layout_dir);
        }
        fs::create_dir_all(&layout_dir).map_err(|e| {
            crate::error::plain_error(format!("cannot create {}: {e}", layout_dir.display()))
        })?;
        // Image-era pairs keep their files in the env image beside the
        // executable, and their driver leaves `--tebako-extract` to the
        // interpreter, which does not answer it in a linked build. Mount
        // the image in-process instead (the same tfs C ABI the press uses
        // to seed its staging tree). An era-1 package has no image and
        // keeps the interpreter's own extract mode.
        if let Some(image) = image {
            crate::packager::extract_runtime_image(&image, &layout_dir)?;
            // The marker goes in LAST: an interrupted extraction leaves no
            // marker, so the next press rebuilds instead of trusting a
            // half-written tree.
            let _ = fs::write(&marker, format!("{provenance}\n"));
            return Ok(layout_dir);
        }
        run_with_capture_v(
            runtime_path,
            &[
                "--tebako-extract".to_string(),
                layout_dir.to_string_lossy().into_owned(),
            ],
            &[],
            verbose,
        )?;
        Ok(layout_dir)
    }

    /// Cached entries (newest-dir listing like the gem's `entries`).
    pub fn entries(&self) -> Vec<CacheEntry> {
        let base = self.cache_root.join(CACHE_SUBDIR);
        let mut out = Vec::new();
        let Ok(children) = fs::read_dir(&base) else {
            return out;
        };
        let mut names: Vec<String> = children
            .filter_map(|c| c.ok())
            .filter(|c| c.path().is_dir())
            .map(|c| c.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for name in names {
            let path = base.join(&name);
            let installed_at = fs::metadata(&path)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            out.push(CacheEntry {
                name,
                size_bytes: dir_size(&path),
                path,
                installed_at,
            });
        }
        out
    }

    /// Remove cached entries; returns the removed entry names.
    pub fn prune(
        &self,
        all: bool,
        older_than_days: Option<u64>,
    ) -> Result<Vec<String>, TebakoError> {
        if !all && older_than_days.is_none() {
            return Err(crate::error::plain_error(
                "prune requires :all or :older_than_days",
            ));
        }
        let cutoff = older_than_days
            .map(|d| std::time::SystemTime::now() - std::time::Duration::from_secs(d * 86_400));
        let mut removed = Vec::new();
        for entry in self.entries() {
            let drop_it = all || cutoff.is_some_and(|c| entry.installed_at < c);
            if drop_it {
                let _ = fs::remove_dir_all(&entry.path);
                removed.push(entry.name);
            }
        }
        Ok(removed)
    }

    /// Remove the named cached runtime entries — the store budget's
    /// eviction (spec 05 §3.2, tebako#1449). A name that is not a cached
    /// entry is skipped; returns the removed names in input order. The
    /// caller has already decided the victims (the budget plan); this is
    /// the one removal path for runtimes, shared with [`Resolver::prune`].
    pub fn prune_entries(&self, names: &[String]) -> Vec<String> {
        let mut removed = Vec::new();
        for name in names {
            if name.is_empty()
                || name.contains('/')
                || name.contains('\\')
                || name == "."
                || name == ".."
            {
                continue;
            }
            let path = self.cache_root.join(CACHE_SUBDIR).join(name);
            if path.is_dir() && fs::remove_dir_all(&path).is_ok() {
                removed.push(name.clone());
            }
        }
        removed
    }

    // ---- entry naming ----------------------------------------------------

    fn entry_dir(&self, ruby_version: &str, platform: &str, tebako_version: &str) -> PathBuf {
        self.cache_root
            .join(CACHE_SUBDIR)
            .join(format!("ruby-{ruby_version}-{tebako_version}-{platform}"))
    }

    /// The exe's expected filename in a cache entry — the SYNTHESIZED
    /// fallback spelling, deliberately pre-tebako#716 (engine-less; era
    /// law rule 4): it fires only for entries with no cached release
    /// index (fat/carried installs, pre-identity releases), all
    /// pre-#716-shaped by construction. An entry WITH a cached index
    /// flows the index's declared `filename` verbatim, era-agnostic.
    fn filename(&self, ruby_version: &str, platform: &str, tebako_version: &str) -> String {
        let suffix = if platform.starts_with("windows") {
            ".exe"
        } else {
            ""
        };
        format!("tebako-runtime-{tebako_version}-{ruby_version}-{platform}{suffix}")
    }

    /// The entry of the cache's own copy of the release index
    /// (`manifest.json`) matching this (ruby, platform) — `None` when the
    /// entry predates the cached index or never carried one (the
    /// SHA256SUMS-era fallback spells the names instead, spec 05 §2).
    fn cached_index_entry(
        &self,
        dir: &Path,
        ruby_version: &str,
        platform: &str,
        tebako_version: &str,
    ) -> Option<IndexEntry> {
        let body = fs::read_to_string(dir.join("manifest.json")).ok()?;
        let index = self.parse_manifest(&body, tebako_version).ok()?;
        index.into_iter().find(|c| {
            c.ruby_version.as_deref() == Some(ruby_version)
                && c.platform.as_deref() == Some(platform)
        })
    }

    /// The exe asset name of a cache entry: the cached release index's
    /// `filename` flowed verbatim when the entry carries its index
    /// (spec 05 §2 SSOT; tebako#456 — the factory publishes windows exe
    /// assets SUFFIX-LESS), else the synthesized fallback.
    fn cached_exe_name(
        &self,
        dir: &Path,
        ruby_version: &str,
        platform: &str,
        tebako_version: &str,
    ) -> String {
        self.cached_index_entry(dir, ruby_version, platform, tebako_version)
            .map(|e| e.filename)
            .filter(|f| !f.is_empty())
            .unwrap_or_else(|| self.filename(ruby_version, platform, tebako_version))
    }

    /// Same for the env image: the cached entry's `image.filename`
    /// flowed verbatim, else the synthesized `<asset-minus-suffix>.tfs`.
    fn cached_image_name(
        &self,
        dir: &Path,
        ruby_version: &str,
        platform: &str,
        tebako_version: &str,
    ) -> String {
        self.cached_index_entry(dir, ruby_version, platform, tebako_version)
            .and_then(|e| e.image)
            .map(|i| i.filename)
            .filter(|f| !f.is_empty())
            .unwrap_or_else(|| self.image_filename(ruby_version, platform, tebako_version))
    }

    fn entry_ref(&self, ruby_version: &str, platform: &str, tebako_version: &str) -> String {
        format!("ruby@{ruby_version} (tebako {tebako_version}, {platform})")
    }

    // ---- install pipeline ------------------------------------------------

    fn install(
        &self,
        dir: &Path,
        ruby_version: &str,
        platform: &str,
        tebako_version: &str,
    ) -> Result<(IndexEntry, IndexTrust, Vec<String>), TebakoError> {
        let entry_ref = self.entry_ref(ruby_version, platform, tebako_version);
        self.offline_check(&entry_ref, ruby_version, tebako_version)?;
        let fetched = self.fetch_index(ruby_version, platform, tebako_version)?;
        let entry = self
            .find_entry(&fetched.entries, ruby_version, platform, tebako_version)?
            .clone();
        // spec 18 C2: the release card gates BEFORE the runtime download.
        contract_gate(&entry_ref, fetched.card.as_deref(), &entry.filename)?;
        // G1 (spec 09 §4): the unsigned rule decides BEFORE any asset
        // downloads — a declared signature on any artifact this run
        // installs counts as signed coverage (the bundle's included,
        // spec 36 §3).
        if matches!(fetched.trust, IndexTrust::Unverified) {
            let declared = entry.signature.is_some()
                || entry
                    .image
                    .as_ref()
                    .and_then(|i| i.signature.as_ref())
                    .is_some()
                || entry
                    .dll
                    .as_ref()
                    .and_then(|d| d.signature.as_ref())
                    .is_some()
                || entry
                    .bundle
                    .as_ref()
                    .and_then(|b| b.signature.as_ref())
                    .is_some();
            self.unsigned_gate(&entry_ref, declared, crate::install::require_signed())?;
        }
        // The fetch pipeline (spec 05 §6): the artifacts stream
        // concurrently through one plan, each committing right after ITS
        // download completes; any failure cancels the plan and drops
        // every tmp. The era branch is per-release (spec 36 §4): a shard
        // carrying the additive `bundle` block is ONE fetch — the bundle
        // verified, unpacked in-process, every member pinned — while a
        // shard without it takes the per-file path (exe + image + dll),
        // forever.
        let sink = CommitSink::default();
        let items = if let Some(bundle) = &entry.bundle {
            vec![self.bundle_item(dir, &entry, bundle, &fetched.release, &sink)?]
        } else {
            let mut items = vec![self.exe_item(dir, &entry, &fetched.release, &sink)?];
            if let Some(image) = &entry.image {
                items.extend(self.image_item(dir, image, &fetched.release, &sink)?);
            }
            if let Some(dll) = &entry.dll {
                items.extend(self.dll_item(dir, dll, &fetched.release, &sink)?);
            }
            items
        };
        self.run_fetch_plan(&format!("runtime {entry_ref}"), items, &sink)?;
        // The index rides into the cache entry so every consumer flows
        // the asset spellings from it (spec 05 §2 SSOT; tebako#456).
        if let Some(card) = &fetched.card {
            let card_path = dir.join("manifest.json");
            fs::write(&card_path, card).map_err(|e| {
                crate::error::plain_error(format!("{e} installing {}", card_path.display()))
            })?;
        }
        Ok((entry, fetched.trust, sink.signers()))
    }

    fn offline(&self) -> bool {
        offline_env()
    }

    fn offline_check(
        &self,
        entry_ref: &str,
        ruby_version: &str,
        tebako_version: &str,
    ) -> Result<(), TebakoError> {
        if !self.offline() {
            return Ok(());
        }
        Err(packaging_error(
            123,
            Some(&format!(
                "{} is not cached and downloads are disabled (release index: {}; {}={})",
                entry_ref,
                self.release_urls(ruby_version, tebako_version).join(", "),
                MIRROR_ENV_VAR,
                self.mirror
            )),
        ))
    }

    fn find_entry<'a>(
        &self,
        index: &'a [IndexEntry],
        ruby_version: &str,
        platform: &str,
        tebako_version: &str,
    ) -> Result<&'a IndexEntry, TebakoError> {
        if let Some(entry) = index.iter().find(|c| {
            c.ruby_version.as_deref() == Some(ruby_version)
                && c.platform.as_deref() == Some(platform)
        }) {
            return Ok(entry);
        }
        let combos: Vec<String> = index
            .iter()
            .map(|c| {
                format!(
                    "{}/{}",
                    c.ruby_version.as_deref().unwrap_or("?"),
                    c.platform.as_deref().unwrap_or("?")
                )
            })
            .collect();
        Err(packaging_error(
            120,
            Some(&format!(
                "no package for ruby {ruby_version} on {platform} (tebako {tebako_version}). Available: {}. Use --build-runtime to build the runtime from source instead.",
                combos.join(", ")
            )),
        ))
    }

    /// The release index plus, when it parsed from a JSON card (the
    /// per-package shard or the monolithic manifest.json), the raw card
    /// text (the spec 18 contract gate reads it ahead of the download —
    /// no second fetch of the index), plus the form's trust outcome.
    ///
    /// G1 (spec 09 §4/§5) runs as a trust scan FIRST
    /// ([`Self::fetch_verified_index`]): every index form's detached
    /// `.asc` sibling is probed in the index's preference order and the
    /// first form whose signature verifies TRUSTED is the consumed form
    /// — a verified form beats an unsigned one regardless of preference
    /// order. Only when NO form carries a verifiable signature does the
    /// legacy chain run (the per-package shard `<stem>.manifest.json` —
    /// the sidecar-era authority, one small object carrying exactly this
    /// triple's entry — then the derived monoliths `manifest.json`, then
    /// `SHA256SUMS.txt`; tebako#493, spec 05 §2), and its outcome is
    /// Unverified: the caller applies the unsigned rule. The fallbacks
    /// stay forever: pre-shard releases are immutable and remain
    /// installable (invariant 7).
    fn fetch_index(
        &self,
        ruby_version: &str,
        platform: &str,
        tebako_version: &str,
    ) -> Result<FetchedIndex, TebakoError> {
        let mut tried: Vec<String> = Vec::new();
        // tebako#716: the era-ordered tag candidates (per-platform
        // shard, per-line shard, the immutable monolith) are all probed
        // — the form chain runs per base, the first base serving a
        // usable form wins, and the asset downloads ride that same base.
        for release in self.release_urls(ruby_version, tebako_version) {
            if let Some(verified) = self.fetch_verified_index(
                &release,
                ruby_version,
                platform,
                tebako_version,
                &mut tried,
            )? {
                return Ok(verified);
            }
            if let Some((entries, card)) =
                self.fetch_shard(&release, ruby_version, platform, tebako_version, &mut tried)?
            {
                return Ok(FetchedIndex {
                    entries,
                    card,
                    trust: IndexTrust::Unverified,
                    release,
                });
            }
            for name in INDEX_FILES {
                let url = Self::index_url_at(&release, name);
                match fetch_text(&url) {
                    Ok(body) => match self.parse_index(name, &body, tebako_version) {
                        Ok(entries) => {
                            let card = (*name == "manifest.json").then_some(body);
                            return Ok(FetchedIndex {
                                entries,
                                card,
                                trust: IndexTrust::Unverified,
                                release,
                            });
                        }
                        Err(ParseFail::Unavailable(msg)) => tried.push(format!("{url} ({msg})")),
                        Err(ParseFail::Torn(msg)) => return Err(TebakoError::new(msg, 65)),
                    },
                    Err(FetchError::IndexUnavailable(_)) => tried.push(url),
                    Err(e @ FetchError::Throttled { .. }) => {
                        return Err(packaging_error(122, Some(&e.to_string())));
                    }
                    Err(FetchError::DownloadFailed(msg)) => {
                        return Err(packaging_error(122, Some(&msg)))
                    }
                    Err(e) => return Err(packaging_error(122, Some(&e.to_string()))),
                }
            }
        }
        Err(packaging_error(
            124,
            Some(&format!(
                "{} release v{} provides no usable package index (tried: {})",
                RELEASE_NAME,
                tebako_version,
                tried.join(", ")
            )),
        ))
    }

    /// The G1 trust scan (spec 09 §4/§5): each index form's detached
    /// `.asc` sibling is probed in the index's preference order (the
    /// per-package shard, then INDEX_FILES); the FIRST form whose
    /// signature verifies TRUSTED against the keyring is the consumed
    /// form — entries AND the contract card come from those verified
    /// bytes. The shard's stem is dual-era (tebako#716's era law): the
    /// release's grammar era is unknowable before the card is read, so
    /// the new-era spelling probes first and the immutable old-era one
    /// follows. A present `.asc` that does not verify is a hard 71 (the
    /// signed bytes are corrupt or tampered); one whose signer is not
    /// in the keyring first runs the spec 09 §10 retrieval ceremony
    /// (the trust-anchor channel, root-chain admission, never TOFU) and
    /// a still-unknown signer is a hard 72; neither falls through to an
    /// unsigned form. A form without an `.asc` is skipped here and left
    /// for the legacy chain. `Ok(None)` = nothing verifiable.
    fn fetch_verified_index(
        &self,
        release: &str,
        ruby_version: &str,
        platform: &str,
        tebako_version: &str,
        tried: &mut Vec<String>,
    ) -> Result<Option<FetchedIndex>, TebakoError> {
        // tebako#716: the new-era shard spelling first, then the
        // immutable old-era one.
        let shards = [
            format!("tebako-runtime-{tebako_version}-ruby-{ruby_version}-{platform}.manifest.json"),
            format!("tebako-runtime-{tebako_version}-{ruby_version}-{platform}.manifest.json"),
        ];
        let mut forms: Vec<&str> = shards.iter().map(String::as_str).collect();
        forms.extend(INDEX_FILES);
        let mut keyring: Option<Vec<u8>> = None;
        for name in forms {
            let asc_url = Self::index_url_at(release, &format!("{name}.asc"));
            let asc = match fetch_bytes(&asc_url) {
                Ok(bytes) => bytes,
                Err(FetchError::IndexUnavailable(_)) => continue,
                Err(e @ FetchError::Throttled { .. }) => {
                    return Err(packaging_error(122, Some(&e.to_string())));
                }
                Err(FetchError::DownloadFailed(msg)) => {
                    return Err(packaging_error(122, Some(&msg)));
                }
                Err(e) => return Err(packaging_error(122, Some(&e.to_string()))),
            };
            let url = Self::index_url_at(release, name);
            let body = match fetch_text(&url) {
                Ok(body) => body,
                Err(FetchError::IndexUnavailable(_)) => {
                    tried.push(url);
                    continue;
                }
                Err(e @ FetchError::Throttled { .. }) => {
                    return Err(packaging_error(122, Some(&e.to_string())));
                }
                Err(FetchError::DownloadFailed(msg)) => {
                    return Err(packaging_error(122, Some(&msg)));
                }
                Err(e) => return Err(packaging_error(122, Some(&e.to_string()))),
            };
            let signer = self.verify_index_form(&mut keyring, name, tebako_version, &body, &asc)?;
            let parsed: Result<IndexAndCard, ParseFail> =
                if shards.iter().any(|s| s.as_str() == name) {
                    self.parse_shard(&body, ruby_version, platform, tebako_version)
                        .map(|entry| (vec![entry], Some(format!("[{body}]"))))
                } else {
                    self.parse_index(name, &body, tebako_version)
                        .map(|entries| (entries, (name == "manifest.json").then_some(body)))
                };
            match parsed {
                Ok((entries, card)) => {
                    crate::install::journal(
                        &self.cache_root,
                        &format!("event=runtime-index-verified form={name} signer={signer}"),
                    );
                    return Ok(Some(FetchedIndex {
                        entries,
                        card,
                        trust: IndexTrust::Verified { signer },
                        release: release.to_string(),
                    }));
                }
                // A verified form that cannot serve this request (the
                // shard declares another triple) falls through like any
                // unusable form — a later form may still verify.
                Err(ParseFail::Unavailable(msg)) => {
                    tried.push(format!("{url} ({msg})"));
                    continue;
                }
                Err(ParseFail::Torn(msg)) => return Err(TebakoError::new(msg, 65)),
            }
        }
        Ok(None)
    }

    /// Verify one index form's detached `.asc` against the fetch keyring
    /// (built lazily, rebuilt after a retrieval widened it), running the
    /// spec 09 §10 retrieval ceremony when the signer is unknown: the
    /// index forms carry no declared pin, so the signature's ISSUER
    /// keyid names the key to retrieve — admitted ONLY through the root
    /// chain (never TOFU), then the verification re-runs. Strict (spec
    /// 09 §4): Invalid → 71, a still-untrusted signer → 72. Returns the
    /// resolved PRIMARY keyid of the verified signer.
    fn verify_index_form(
        &self,
        keyring: &mut Option<Vec<u8>>,
        name: &str,
        tebako_version: &str,
        body: &str,
        asc: &[u8],
    ) -> Result<String, TebakoError> {
        if keyring.is_none() {
            *keyring = Some(self.keyring()?);
        }
        let mut retrieved = false;
        loop {
            let outcome = tebako_signer::verify_detached_full(
                keyring.as_deref().expect("built above"),
                body.as_bytes(),
                asc,
            );
            match outcome {
                Ok(tebako_signer::VerifyOutcome::Trusted(signer)) => {
                    // The signature may issue from a signing subkey —
                    // the identity that journals is the resolved
                    // PRIMARY keyid (spec 09 §9).
                    let signer = signer.to_ascii_lowercase();
                    let ring = keyring.as_deref().expect("built above");
                    return tebako_signer::primary_keyid_of(ring, &signer)
                        .map_err(|e| TebakoError::new(format!("{name}.asc: {e}"), 71))
                        .map(|primary| primary.unwrap_or(signer));
                }
                Ok(tebako_signer::VerifyOutcome::Untrusted(keyid)) if !retrieved => {
                    retrieved = true;
                    match self.retrieve_signer_keyid(&keyid)? {
                        Some(retrieval) => {
                            crate::install::journal(
                                &self.cache_root,
                                &format!(
                                    "event=key-retrieval keyid={} fingerprint={} source={} basis={}",
                                    retrieval.keyid,
                                    retrieval.fingerprint,
                                    retrieval.source_url,
                                    retrieval.basis.journal_label()
                                ),
                            );
                            *keyring = Some(self.keyring()?);
                        }
                        // Offline: the pre-ceremony outcome stands.
                        None => return Err(untrusted_index_signer(name, tebako_version, &keyid)),
                    }
                }
                Ok(tebako_signer::VerifyOutcome::Untrusted(keyid)) => {
                    return Err(untrusted_index_signer(name, tebako_version, &keyid));
                }
                Ok(tebako_signer::VerifyOutcome::Invalid(keyid)) => {
                    return Err(TebakoError::new(
                        format!(
                            "the {RELEASE_NAME} release index {name} (v{tebako_version}) carries a signature that does not verify (signer {}) — the index or its signature is corrupt; nothing was cached",
                            keyid.unwrap_or_else(|| "unknown".to_string())
                        ),
                        71,
                    ));
                }
                Err(e) => {
                    return Err(TebakoError::new(
                        format!("cannot verify the release index signature {name}.asc: {e}"),
                        71,
                    ));
                }
            }
        }
    }

    fn parse_index(
        &self,
        name: &str,
        body: &str,
        tebako_version: &str,
    ) -> Result<Vec<IndexEntry>, ParseFail> {
        if name == "manifest.json" {
            self.parse_manifest(body, tebako_version)
        } else {
            Ok(self.parse_sha256sums(body, tebako_version))
        }
    }

    /// The tebako-runtime-ruby manifest.json is an array of
    /// {tebako_version, ruby_version, platform, filename, sha256, ...}.
    fn parse_manifest(
        &self,
        body: &str,
        tebako_version: &str,
    ) -> Result<Vec<IndexEntry>, ParseFail> {
        let data = json_parse(body)
            .map_err(|_| ParseFail::Unavailable("manifest.json is not valid JSON".to_string()))?;
        let JsonValue::Array(items) = data else {
            return Err(ParseFail::Unavailable(
                "manifest.json is not an array".to_string(),
            ));
        };
        let mut out = Vec::new();
        for e in items.iter().filter(|e| {
            e.find("tebako_version")
                .and_then(|v| v.as_string())
                .as_deref()
                == Some(tebako_version)
        }) {
            if let Some(entry) = entry_from_json(e)? {
                out.push(entry);
            }
        }
        Ok(out)
    }

    /// Preference 1 of the sidecar era (tebako#493): the per-package
    /// shard `<stem>.manifest.json`, the stem being the exe asset name
    /// — dual-era (tebako#716's era law): the new-era
    /// `tebako-runtime-<tv>-ruby-<rv>-<platform>` spelling probes first,
    /// then the immutable old-era `tebako-runtime-<tv>-<rv>-<platform>`
    /// (suffix-less, the factory spelling locked by tebako#456, on
    /// windows too); the remote release's grammar era is unknowable
    /// before the card is read. `Ok(None)` when
    /// the release carries no usable shard for the triple (a pre-shard
    /// release, or a shard that cannot serve it) — the caller falls
    /// through to the monoliths with the shard URLs recorded in `tried`.
    fn fetch_shard(
        &self,
        release: &str,
        ruby_version: &str,
        platform: &str,
        tebako_version: &str,
        tried: &mut Vec<String>,
    ) -> Result<Option<IndexAndCard>, TebakoError> {
        // tebako#716: the new-era spelling first, then the immutable
        // old-era one.
        let stems = [
            format!("tebako-runtime-{tebako_version}-ruby-{ruby_version}-{platform}"),
            format!("tebako-runtime-{tebako_version}-{ruby_version}-{platform}"),
        ];
        for stem in &stems {
            let url = Self::index_url_at(release, &format!("{stem}.manifest.json"));
            let body = match fetch_text(&url) {
                Ok(body) => body,
                Err(FetchError::IndexUnavailable(_)) => {
                    tried.push(url);
                    continue;
                }
                Err(e @ FetchError::Throttled { .. }) => {
                    return Err(packaging_error(122, Some(&e.to_string())));
                }
                Err(FetchError::DownloadFailed(msg)) => {
                    return Err(packaging_error(122, Some(&msg)));
                }
                Err(e) => {
                    return Err(packaging_error(122, Some(&e.to_string())));
                }
            };
            match self.parse_shard(&body, ruby_version, platform, tebako_version) {
                Ok(entry) => {
                    // The card the contract gate reads: the shard normalized
                    // to the manifest.json array shape — tebako-resolve owns
                    // the release-card reader semantics and expects the
                    // array (spec 05 §2: the shard is the same entry, served
                    // standalone).
                    let card = format!("[{body}]");
                    return Ok(Some((vec![entry], Some(card))));
                }
                // A shard that cannot serve this triple is not this
                // package's card under EITHER era's spelling — the next
                // spelling (then the monoliths) is still probed.
                Err(ParseFail::Unavailable(msg)) => {
                    tried.push(format!("{url} ({msg})"));
                    continue;
                }
                Err(ParseFail::Torn(msg)) => return Err(TebakoError::new(msg, 65)),
            }
        }
        Ok(None)
    }

    /// A per-package shard is ONE manifest-entry object (the owning
    /// platform's publish serves its own entry as its own asset, spec 13
    /// §3). The shard was fetched under the name derived from the
    /// requested triple — a shard declaring a different triple cannot
    /// serve this request (IndexUnavailable: fall through to the
    /// monoliths with the URL recorded).
    fn parse_shard(
        &self,
        body: &str,
        ruby_version: &str,
        platform: &str,
        tebako_version: &str,
    ) -> Result<IndexEntry, ParseFail> {
        let data = json_parse(body).map_err(|_| {
            ParseFail::Unavailable("the package shard is not valid JSON".to_string())
        })?;
        if !matches!(data, JsonValue::Object(_)) {
            return Err(ParseFail::Unavailable(
                "the package shard is not an object".to_string(),
            ));
        }
        let declares = |key: &str| data.find(key).and_then(|v| v.as_string());
        if declares("tebako_version").as_deref() != Some(tebako_version)
            || declares("ruby_version").as_deref() != Some(ruby_version)
            || declares("platform").as_deref() != Some(platform)
        {
            return Err(ParseFail::Unavailable(format!(
                "the package shard declares {}/{}/{} — requested {}/{}/{}",
                declares("tebako_version").as_deref().unwrap_or("?"),
                declares("ruby_version").as_deref().unwrap_or("?"),
                declares("platform").as_deref().unwrap_or("?"),
                tebako_version,
                ruby_version,
                platform
            )));
        }
        entry_from_json(&data)?.ok_or_else(|| {
            ParseFail::Unavailable("the package shard carries no filename/sha256".to_string())
        })
    }

    /// `<sha256>  <filename>` lines; filenames may carry a `*` prefix.
    /// Runtime lines may name the image sibling (`<asset>.tfs`, item
    /// 30b) or the windows ruby DLL sibling (`<asset>.dll`,
    /// tebako-runtime-ruby#40): they attach to the matching runtime entry
    /// as its `image` / `dll`. The sums form carries no PE name, so a
    /// sums-derived dll ref has no `install_as` (not installable — the
    /// dll facet is manifest-keyed).
    fn parse_sha256sums(&self, body: &str, tebako_version: &str) -> Vec<IndexEntry> {
        let mut out: Vec<IndexEntry> = Vec::new();
        let mut images: Vec<(String, String, String)> = Vec::new(); // (rv, platform, ImageRef parts)
        let mut dlls: Vec<(String, String, String)> = Vec::new(); // (rv, platform, DllRef parts)
        for line in body.lines() {
            let mut parts = line.trim().splitn(2, char::is_whitespace);
            let (Some(sha256), Some(file)) = (parts.next(), parts.next()) else {
                continue;
            };
            let file = file.trim().trim_start_matches('*');
            let prefix = format!("tebako-runtime-{tebako_version}-");
            let Some(rest) = file.strip_prefix(&prefix) else {
                continue;
            };
            // The image sibling: strip .tfs instead of .exe and
            // record for the second pass.
            if let Some(rest) = rest.strip_suffix(".tfs") {
                if let Some((ruby_version, platform)) = split_ruby_platform(rest) {
                    images.push((ruby_version, platform, format!("{file}|{sha256}")));
                }
                continue;
            }
            // The ruby DLL sibling (tebako-runtime-ruby#40): the
            // same treatment.
            if let Some(rest) = rest.strip_suffix(".dll") {
                if let Some((ruby_version, platform)) = split_ruby_platform(rest) {
                    dlls.push((ruby_version, platform, format!("{file}|{sha256}")));
                }
                continue;
            }
            let rest = rest.strip_suffix(".exe").unwrap_or(rest);
            let Some((ruby_version, platform)) = split_ruby_platform(rest) else {
                continue;
            };
            out.push(IndexEntry {
                ruby_version: Some(ruby_version),
                platform: Some(platform),
                filename: file.to_string(),
                sha256: sha256.to_ascii_lowercase(),
                signature: None,
                image: None,
                dll: None,
                bundle: None,
            });
        }
        for (ruby_version, platform, parts) in images {
            let Some((filename, sha256)) = parts.split_once('|') else {
                continue;
            };
            if let Some(entry) = out.iter_mut().find(|e| {
                e.ruby_version.as_deref() == Some(ruby_version.as_str())
                    && e.platform.as_deref() == Some(platform.as_str())
            }) {
                entry.image = Some(ImageRef {
                    filename: filename.to_string(),
                    sha256: sha256.to_ascii_lowercase(),
                    signature: None,
                });
            }
        }
        for (ruby_version, platform, parts) in dlls {
            let Some((filename, sha256)) = parts.split_once('|') else {
                continue;
            };
            if let Some(entry) = out.iter_mut().find(|e| {
                e.ruby_version.as_deref() == Some(ruby_version.as_str())
                    && e.platform.as_deref() == Some(platform.as_str())
            }) {
                entry.dll = Some(DllRef {
                    filename: filename.to_string(),
                    install_as: None,
                    sha256: sha256.to_ascii_lowercase(),
                    signature: None,
                });
            }
        }
        out
    }

    // ---- trust (spec 09 §4/§5, G1) ------------------------

    /// The spec 09 §9 zero-interaction keyring: the user's trusted
    /// keyring plus the embedded tamatebako root (and the
    /// TEBAKO_TRUSTED_ROOT dev override). Built lazily: an unsigned
    /// release never touches it.
    fn keyring(&self) -> Result<Vec<u8>, TebakoError> {
        tebako_signer::verification_keyring(&self.cache_root).map_err(|e| {
            TebakoError::new(format!("cannot build the verification keyring: {e}"), 74)
        })
    }

    /// [`Self::verify_declared`] over the pipeline's staged tmp file:
    /// the download streamed with its sha256 computed inline; the
    /// signature pass reads the staged bytes once (spec 05 §6 — never
    /// after the rename).
    fn verify_declared_file(
        &self,
        tmp: &Path,
        asset: &str,
        sig: &EntrySignature,
        release: &str,
    ) -> Result<String, TebakoError> {
        let bytes = fs::read(tmp).map_err(|e| {
            TebakoError::new(
                format!(
                    "cannot read the staged {} for the signature check: {e}",
                    tmp.display()
                ),
                74,
            )
        })?;
        self.verify_declared(&bytes, asset, sig, release)
    }

    /// Verify one artifact's declared `signature:` block (spec 13 §2a)
    /// against its downloaded bytes BEFORE the sha256 check: the `.asc`
    /// fetches from the same release, the signer must be in the keyring
    /// AND be the pinned key (a signing subkey pins by its resolved
    /// PRIMARY keyid, spec 09 §9). An unknown pinned keyid runs the
    /// trust-anchor key-retrieval ceremony first (spec 09 §10 — admitted
    /// through the root chain, never TOFU) and re-verifies against the
    /// widened keyring. Returns the primary keyid that verified (the
    /// audit journal's signer identity).
    fn verify_declared(
        &self,
        bytes: &[u8],
        asset: &str,
        sig: &EntrySignature,
        release: &str,
    ) -> Result<String, TebakoError> {
        // The asc names a sibling asset of the same release — a
        // separator would escape it; refuse by name, never fetch.
        if sig.asc.contains('/') || sig.asc.contains('\\') {
            return Err(TebakoError::new(
                format!(
                    "{asset} declares a signature asset (\"{}\") that is not a bare file name",
                    sig.asc
                ),
                65,
            ));
        }
        let asc_url = Self::package_url_at(release, &sig.asc);
        let asc = fetch_bytes(&asc_url).map_err(|e| {
            TebakoError::new(
                format!("{asset} declares a signature but {asc_url} did not fetch: {e}"),
                71,
            )
        })?;
        let mut keyring = self.keyring()?;
        let mut retrieved = false;
        let issuer = loop {
            match tebako_signer::verify_detached_full(&keyring, bytes, &asc) {
                Ok(tebako_signer::VerifyOutcome::Trusted(issuer)) => {
                    break issuer.to_ascii_lowercase();
                }
                Ok(tebako_signer::VerifyOutcome::Untrusted(keyid)) if !retrieved => {
                    retrieved = true;
                    match self.retrieve_signer(sig)? {
                        Some(retrieval) => {
                            crate::install::journal(
                                &self.cache_root,
                                &format!(
                                    "event=key-retrieval keyid={} fingerprint={} source={} basis={}",
                                    retrieval.keyid,
                                    retrieval.fingerprint,
                                    retrieval.source_url,
                                    retrieval.basis.journal_label()
                                ),
                            );
                            keyring = self.keyring()?;
                        }
                        None => {
                            return Err(untrusted_signer_error(asset, &keyid));
                        }
                    }
                }
                Ok(tebako_signer::VerifyOutcome::Untrusted(keyid)) => {
                    return Err(untrusted_signer_error(asset, &keyid));
                }
                Ok(tebako_signer::VerifyOutcome::Invalid(keyid)) => {
                    return Err(TebakoError::new(
                        format!(
                            "{asset} carries a signature that does not verify (signer {}) — the download or its signature is corrupt; nothing was cached",
                            keyid.unwrap_or_else(|| "unknown".to_string())
                        ),
                        71,
                    ));
                }
                Err(e) => {
                    return Err(TebakoError::new(
                        format!("cannot verify the declared signature of {asset}: {e}"),
                        71,
                    ));
                }
            }
        };
        // The signature may issue from a signing subkey — the identity
        // the pin names is the resolved PRIMARY keyid (spec 09 §9).
        let primary = tebako_signer::primary_keyid_of(&keyring, &issuer)
            .map_err(|e| TebakoError::new(format!("{asset}: {e}"), 71))?;
        let pin = sig.keyid.to_ascii_lowercase();
        if issuer != pin && primary.as_deref() != Some(pin.as_str()) {
            return Err(TebakoError::new(
                format!(
                    "{asset} declares signer {pin} but was signed by {issuer} — the signer key changed; nothing was cached"
                ),
                72,
            ));
        }
        Ok(primary.unwrap_or(issuer))
    }

    /// The spec 09 §10 ceremony: fetch the pinned signer key from the
    /// trust-anchor channel, admit it ONLY through the tamatebako root
    /// chain (never TOFU), and register it into the trusted keyring.
    /// `Ok(None)` = offline (the pre-ceremony untrusted outcome stands);
    /// the named `KeyRetrieval` failure journals
    /// `event=key-retrieval-failed` and exits 72 (the trust class).
    fn retrieve_signer(
        &self,
        sig: &EntrySignature,
    ) -> Result<Option<tebako_signer::KeyRetrieval>, TebakoError> {
        self.retrieve_signer_keyid(&sig.keyid)
    }

    /// [`retrieve_signer`] by a bare keyid — the release index forms
    /// carry no declared pin, so the signature's ISSUER names the key.
    fn retrieve_signer_keyid(
        &self,
        keyid: &str,
    ) -> Result<Option<tebako_signer::KeyRetrieval>, TebakoError> {
        let fetch = |url: &str| fetch_bytes(url).map_err(|e| e.to_string());
        match tebako_signer::retrieve_signer_key(&self.cache_root, keyid, self.offline(), &fetch) {
            Ok(retrieval) => Ok(retrieval),
            Err(e) => {
                crate::install::journal(
                    &self.cache_root,
                    &format!("event=key-retrieval-failed keyid={keyid} reason={e}"),
                );
                Err(TebakoError::new(e.to_string(), 72))
            }
        }
    }

    /// The spec 09 §5 unsigned rule, applied when the release index
    /// could not be verified and BEFORE any asset downloads: a declared
    /// signature on any artifact this run installs counts as signed
    /// coverage; TEBAKO_REQUIRE_SIGNED=1 refuses the unsigned fetch
    /// (exit 71, nothing cached); otherwise the fetch proceeds LOUDLY
    /// (stderr + the audit journal).
    fn unsigned_gate(
        &self,
        entry_ref: &str,
        declared: bool,
        require_signed: bool,
    ) -> Result<(), TebakoError> {
        if declared {
            return Ok(());
        }
        if require_signed {
            return Err(TebakoError::new(
                format!(
                    "{entry_ref} is unsigned — the release index carries no verifiable signature and no artifact declares one — and TEBAKO_REQUIRE_SIGNED=1 is set — refusing to fetch; nothing was cached"
                ),
                71,
            ));
        }
        eprintln!(
            "tebako: warning: {entry_ref} is unsigned (the release carries no verifiable signature) — installing with sha256 verification only; set TEBAKO_REQUIRE_SIGNED=1 to refuse unsigned runtimes"
        );
        crate::install::journal(
            &self.cache_root,
            &format!(
                "event=unsigned-runtime-fetch runtime_ref={entry_ref} mirror={}",
                self.mirror
            ),
        );
        Ok(())
    }

    /// Journal the verified signers of one runtime fetch (the index
    /// form's plus every declared artifact's), one deduped line.
    fn journal_verified(&self, entry_ref: &str, signers: &[String]) {
        if signers.is_empty() {
            return;
        }
        let mut signers = signers.to_vec();
        signers.sort();
        signers.dedup();
        crate::install::journal(
            &self.cache_root,
            &format!(
                "event=runtime-fetch-verified runtime_ref={entry_ref} mirror={} signer={}",
                self.mirror,
                signers.join(",")
            ),
        );
    }

    // ---- locking ---------------------------------------------------------

    fn with_entry_lock<F>(&self, dir: &Path, entry_ref: &str, f: F) -> Result<(), TebakoError>
    where
        F: FnOnce() -> Result<(), TebakoError>,
    {
        with_install_lock(dir, entry_ref, self.lock_timeout, "runtime", 125, f)
    }

    // ---- urls ------------------------------------------------------------

    /// The release-base candidates, era-ordered (tebako#716, spec 36 §6):
    /// the ≥ 0.17 era publishes per-line shards under
    /// `v<tebako>-ruby<line>` tags, from 0.17.1 as per-platform shards
    /// `v<tebako>-ruby<line>-<platform>`; the ≤ 0.16 era's monolithic
    /// `v<tebako>` tags are immutable. All are always probed — the order
    /// only decides which probe lands first (a `file://` runtime mirror
    /// keeps the flat `v<tebako>` layout for every era, so the monolithic
    /// candidate must never disappear).
    fn release_urls(&self, ruby_version: &str, tebako_version: &str) -> Vec<String> {
        let version = tebako_version.strip_prefix('v').unwrap_or(tebako_version);
        let sharded = format!("{}/v{version}-ruby{}", self.mirror, ruby_line(ruby_version));
        let monolithic = format!("{}/v{version}", self.mirror);
        if tpkg::versions::sharded_release_era(version) {
            let shard = tpkg::shard_tag_append(&sharded, tpkg::Platform::host());
            vec![shard, sharded, monolithic]
        } else {
            vec![monolithic, sharded]
        }
    }

    fn index_url_at(release: &str, name: &str) -> String {
        format!("{release}/{name}")
    }

    fn package_url_at(release: &str, filename: &str) -> String {
        format!("{release}/{filename}")
    }
}

/// One manifest entry's JSON → the resolver's index entry: the exe
/// identity (`filename`, `sha256` — both mandatory, anything less is no
/// entry) plus the additive facets (the env image; the windows ruby DLL,
/// tebako-runtime-ruby#40 — absent on every POSIX entry, ignored by
/// consumers that predate it) and the declared signature blocks (spec 13
/// §2a — a PRESENT but torn block is fatal, never a silent downgrade to
/// unsigned). Shared by the monolithic manifest's array items and the
/// per-package shard (tebako#493).
fn entry_from_json(e: &JsonValue) -> Result<Option<IndexEntry>, ParseFail> {
    let Some(filename) = e.find("filename").and_then(|v| v.as_string()) else {
        return Ok(None);
    };
    let Some(sha256) = e.find("sha256").and_then(|v| v.as_string()) else {
        return Ok(None);
    };
    let image = match e.find("image") {
        Some(img) => {
            let filename = img.find("filename").and_then(|v| v.as_string());
            let sha256 = img.find("sha256").and_then(|v| v.as_string());
            match (filename, sha256) {
                (Some(filename), Some(sha256)) => Some(ImageRef {
                    filename,
                    sha256: sha256.to_ascii_lowercase(),
                    signature: declared_signature(e, Some("image"))?,
                }),
                _ => None,
            }
        }
        None => None,
    };
    let dll = match e.find("dll") {
        Some(d) => {
            let filename = d.find("filename").and_then(|v| v.as_string());
            let sha256 = d.find("sha256").and_then(|v| v.as_string());
            match (filename, sha256) {
                (Some(filename), Some(sha256)) => Some(DllRef {
                    filename,
                    install_as: d.find("install_as").and_then(|v| v.as_string()),
                    sha256: sha256.to_ascii_lowercase(),
                    signature: declared_signature(e, Some("dll"))?,
                }),
                _ => None,
            }
        }
        None => None,
    };
    let bundle = match e.find("bundle") {
        Some(b) => {
            let filename = b.find("filename").and_then(|v| v.as_string());
            let sha256 = b.find("sha256").and_then(|v| v.as_string());
            match (filename, sha256) {
                (Some(filename), Some(sha256)) => Some(BundleRef {
                    filename,
                    sha256: sha256.to_ascii_lowercase(),
                    size_bytes: b.find("size_bytes").and_then(|v| v.as_u64()),
                    signature: declared_signature(e, Some("bundle"))?,
                }),
                // An INCOMPLETE bundle block is no bundle (the image/dll
                // facet rule — never a guess): the per-file path then
                // breaks LOUD on the missing exe asset, spec 36 §4's
                // compat-window failure an invalid publish earns.
                _ => None,
            }
        }
        None => None,
    };
    Ok(Some(IndexEntry {
        ruby_version: e.find("ruby_version").and_then(|v| v.as_string()),
        platform: e.find("platform").and_then(|v| v.as_string()),
        filename,
        sha256: sha256.to_ascii_lowercase(),
        signature: declared_signature(e, None)?,
        image,
        dll,
        bundle,
    }))
}

/// The declared signature block of one entry facet (spec 13 §2a) — the
/// tpkg helper's torn-block error is fatal here (`ParseFail::Torn`).
fn declared_signature(
    entry: &JsonValue,
    facet: Option<&str>,
) -> Result<Option<EntrySignature>, ParseFail> {
    tpkg::runtime_store::entry_signature(entry, facet).map_err(ParseFail::Torn)
}

// ---------------------------------------------------------------------
// The Rust bootstrap store (spec 19 §4)
// ---------------------------------------------------------------------

/// The product's own release mirror — the per-triplet Rust
/// tebako-bootstrap assets publish here (TEBAKO_BOOTSTRAP_MIRROR
/// overrides; tests use file://).
const DEFAULT_BOOTSTRAP_MIRROR: &str = "https://github.com/tamatebako/tebako/releases/download";
const BOOTSTRAP_MIRROR_ENV_VAR: &str = "TEBAKO_BOOTSTRAP_MIRROR";
/// The store subdirectory the bootstrap resolves into
/// (`bootstraps/<version>-<triplet>/`, spec 19 §4).
const BOOTSTRAP_CACHE_SUBDIR: &str = "bootstraps";
/// The product release's DERIVED monoliths, in preference order — the
/// fallback chain behind the per-asset sidecar
/// (`tebako-bootstrap-<version>-<platform>[.exe].sha256`, tebako#493),
/// consulted for pre-sidecar releases and kept forever (invariant 7).
/// The manifest's top-level `assets` array is exactly the bootstrap set
/// and SHA256SUMS carried one line per tool asset. Both were authored by
/// pre-tebako#1323 product releases only: new releases publish neither
/// monolith (the sidecar IS the index), so these stay as the legacy
/// read path for immutable old releases (invariant 7).
const BOOTSTRAP_INDEX_FILES: &[&str] = &["manifest.json", "SHA256SUMS"];

/// One bootstrap asset in the release index (platform + filename +
/// expected sha256).
#[derive(Debug, Clone)]
pub struct BootstrapEntry {
    pub platform: String,
    pub filename: String,
    pub sha256: String,
}

/// Resolves the Rust tebako-bootstrap a press stitches with (spec 19
/// §4): the asset published with the product release matching the CLI's
/// own version (`env!("CARGO_PKG_VERSION")` — the bootstrap and the CLI
/// ship in one release, so the versions never drift). A store hit
/// returns immediately (no lock, no network); a miss downloads the
/// asset sha256-verified against the release index into
/// `bootstraps/<version>-<triplet>/` under the entry lock, tmp + rename
/// so a partial download stays invisible. `TEBAKO_OFFLINE=1` is
/// cache-or-named-error (138).
#[derive(Debug)]
pub struct BootstrapResolver {
    pub cache_root: PathBuf,
    pub mirror: String,
    pub version: String,
    pub offline: bool,
    pub lock_timeout: std::time::Duration,
}

impl Default for BootstrapResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl BootstrapResolver {
    pub fn new() -> Self {
        let mirror = std::env::var(BOOTSTRAP_MIRROR_ENV_VAR)
            .ok()
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| DEFAULT_BOOTSTRAP_MIRROR.to_string());
        BootstrapResolver {
            cache_root: default_cache_root(),
            mirror: mirror.trim_end_matches('/').to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            offline: offline_env(),
            lock_timeout: LOCK_TIMEOUT,
        }
    }

    /// The bootstrap binary for `platform` (a release-asset triplet like
    /// `macos-arm64`): the cached store entry when present, else the
    /// downloaded + verified + installed one. The release's stack SBOM
    /// asset (`tebako-<ver>-stack-<platform>.cdx.json`, spec 15 §8c.6,
    /// tebako#1476) rides the same entry: fetched sha-pinned when the
    /// release publishes it, left absent when it does not (older
    /// releases) — a press without it keeps the pre-existing fallback.
    pub fn resolve(&self, platform: &str) -> Result<PathBuf, TebakoError> {
        let dir = self.entry_dir(platform);
        let binary = dir.join(self.filename(platform));
        if binary.is_file() {
            with_install_lock(
                &dir,
                &self.entry_ref(platform),
                self.lock_timeout,
                "bootstrap",
                142,
                || self.ensure_stack_sbom(platform),
            )?;
            return Ok(binary);
        }
        with_install_lock(
            &dir,
            &self.entry_ref(platform),
            self.lock_timeout,
            "bootstrap",
            142,
            || {
                // Re-check under the lock: a concurrent press may have
                // installed the entry while we waited.
                if !binary.is_file() {
                    self.install(&binary, platform)?;
                }
                self.ensure_stack_sbom(platform)
            },
        )?;
        Ok(binary)
    }

    /// The stack SBOM asset's release name (spec 15 §8c.6, tebako#1476):
    /// `tebako-<ver>-stack-<platform>.cdx.json` — lib/release-counts.sh's
    /// `release_stack_asset` spelling.
    pub fn stack_sbom_name(&self, platform: &str) -> String {
        format!(
            "tebako-{}-stack-{platform}.cdx.json",
            self.version.strip_prefix('v').unwrap_or(&self.version)
        )
    }

    /// The cached stack SBOM beside the bootstrap, when present.
    pub fn stack_sbom_path(&self, platform: &str) -> PathBuf {
        self.entry_dir(platform)
            .join(self.stack_sbom_name(platform))
    }

    /// Fetch the release's stack SBOM asset into the bootstrap entry,
    /// sha256-verified against its own `<asset>.sha256` sidecar (the
    /// release index pin — spec 13 §5a). Additive and best-effort on
    /// absence: a release without the asset (an older release) or an
    /// offline press keeps the current behaviour (no default stack
    /// source); a present asset whose pin disagrees is a NAMED failure
    /// (139), never a silently accepted document.
    fn ensure_stack_sbom(&self, platform: &str) -> Result<(), TebakoError> {
        let dir = self.entry_dir(platform);
        let name = self.stack_sbom_name(platform);
        let target = dir.join(&name);
        let sidecar = dir.join(format!("{name}.sha256"));
        if target.is_file() && sidecar.is_file() {
            return Ok(());
        }
        if self.offline {
            return Ok(());
        }
        let sidecar_url = self.asset_url(&format!("{name}.sha256"));
        let body = match fetch_text(&sidecar_url) {
            Ok(body) => body,
            Err(FetchError::IndexUnavailable(_)) => return Ok(()),
            Err(e @ FetchError::Throttled { .. }) => {
                return Err(packaging_error(140, Some(&e.to_string())))
            }
            Err(FetchError::DownloadFailed(msg)) => return Err(packaging_error(140, Some(&msg))),
            Err(e) => return Err(packaging_error(140, Some(&e.to_string()))),
        };
        let want = self.parse_stack_sidecar(&body, &name)?;
        let url = self.asset_url(&name);
        let tmp = self.download(&url, &name)?;
        let actual = sha256_file_hex(&tmp)
            .ok_or_else(|| packaging_error(139, Some(&format!("cannot hash {}", tmp.display()))))?;
        if actual != want {
            let _ = fs::remove_file(&tmp);
            return Err(packaging_error(
                139,
                Some(&format!(
                    "{name}: expected {want}, got {actual}; download deleted (the release's stack SBOM does not match its sidecar)"
                )),
            ));
        }
        let place_err = |e: std::io::Error| {
            crate::error::plain_error(format!("{e} installing {}", target.display()))
        };
        fs::rename(&tmp, &target).map_err(place_err)?;
        fs::write(&sidecar, &body).map_err(place_err)?;
        fs::write(dir.join(format!("{name}.origin")), format!("{url}\n")).map_err(place_err)?;
        Ok(())
    }

    /// One coreutils sidecar line, `"<sha256>  <filename>"` (a `*` prefix
    /// rides along); the filename must be the stack asset's own name.
    fn parse_stack_sidecar(&self, body: &str, name: &str) -> Result<String, TebakoError> {
        let malformed = |why: &str| {
            packaging_error(
                140,
                Some(&format!(
                    "the release's stack SBOM sidecar {name}.sha256 is not a valid pin: {why}"
                )),
            )
        };
        let mut lines = body.lines().filter(|l| !l.trim().is_empty());
        let (Some(line), None) = (lines.next(), lines.next()) else {
            return Err(malformed(
                "expected exactly one '<sha256>  <filename>' line",
            ));
        };
        let mut parts = line.trim().splitn(2, char::is_whitespace);
        let (Some(sha256), Some(file)) = (parts.next(), parts.next()) else {
            return Err(malformed("expected '<sha256>  <filename>'"));
        };
        let file = file.trim().trim_start_matches('*');
        if file != name {
            return Err(malformed(&format!("names '{file}' — requested {name}")));
        }
        let sha = sha256.to_ascii_lowercase();
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(malformed(&format!("'{sha256}' is not a sha256 hex digest")));
        }
        Ok(sha)
    }

    // ---- entry naming ----------------------------------------------------

    fn entry_dir(&self, platform: &str) -> PathBuf {
        self.cache_root
            .join(BOOTSTRAP_CACHE_SUBDIR)
            .join(format!("{}-{platform}", self.version))
    }

    fn filename(&self, platform: &str) -> String {
        let suffix = if platform.starts_with("windows") {
            ".exe"
        } else {
            ""
        };
        format!("tebako-bootstrap-{}-{platform}{suffix}", self.version)
    }

    fn entry_ref(&self, platform: &str) -> String {
        format!("tebako-bootstrap@{} ({platform})", self.version)
    }

    // ---- install pipeline ------------------------------------------------

    fn install(&self, binary: &Path, platform: &str) -> Result<(), TebakoError> {
        let entry_ref = self.entry_ref(platform);
        self.offline_check(&entry_ref)?;
        let index = self.fetch_index(platform)?;
        let entry = self.find_entry(&index, platform)?;
        let url = self.asset_url(&entry.filename);
        let tmp = self.download(&url, &entry.filename)?;
        self.verify(&tmp, entry)?;
        self.place(&tmp, binary, entry, &url)?;
        Ok(())
    }

    fn offline_check(&self, entry_ref: &str) -> Result<(), TebakoError> {
        if !self.offline {
            return Ok(());
        }
        Err(packaging_error(
            138,
            Some(&format!(
                "{} is not cached and downloads are disabled (release index: {}; {}={})",
                entry_ref,
                self.index_urls().join(", "),
                BOOTSTRAP_MIRROR_ENV_VAR,
                self.mirror
            )),
        ))
    }

    fn find_entry<'a>(
        &self,
        index: &'a [BootstrapEntry],
        platform: &str,
    ) -> Result<&'a BootstrapEntry, TebakoError> {
        if let Some(entry) = index.iter().find(|e| e.platform == platform) {
            return Ok(entry);
        }
        let combos: Vec<String> = index.iter().map(|e| e.platform.clone()).collect();
        Err(packaging_error(
            137,
            Some(&format!(
                "no tebako-bootstrap asset for {platform} (tebako {}). Available: {}. Set --bootstrap or $TEBAKO_BOOTSTRAP to a local Rust tebako-bootstrap instead.",
                self.version,
                combos.join(", ")
            )),
        ))
    }

    fn verify(&self, tmp: &Path, entry: &BootstrapEntry) -> Result<(), TebakoError> {
        let actual = sha256_file_hex(tmp)
            .ok_or_else(|| packaging_error(139, Some(&format!("cannot hash {}", tmp.display()))))?;
        let expected = entry.sha256.to_ascii_lowercase();
        if actual == expected {
            return Ok(());
        }
        let _ = fs::remove_file(tmp);
        Err(packaging_error(
            139,
            Some(&format!(
                "{}: expected {expected}, got {actual}; download deleted",
                entry.filename
            )),
        ))
    }

    fn place(
        &self,
        tmp: &Path,
        binary: &Path,
        entry: &BootstrapEntry,
        url: &str,
    ) -> Result<(), TebakoError> {
        let err = |e: std::io::Error| {
            crate::error::plain_error(format!("{e} installing {}", binary.display()))
        };
        make_executable(tmp).map_err(err)?;
        fs::rename(tmp, binary).map_err(err)?;
        let dir = binary.parent().unwrap_or_else(|| Path::new("."));
        fs::write(dir.join(SHA256_FILE), format!("{}\n", entry.sha256)).map_err(err)?;
        fs::write(dir.join(ORIGIN_FILE), format!("{url}\n")).map_err(err)?;
        Ok(())
    }

    /// The release index for `platform`, in preference order
    /// (tebako#493; spec 05 §2): the per-asset sidecar
    /// `tebako-bootstrap-<version>-<platform>[.exe].sha256` — the
    /// sidecar-era authority, one small file carrying exactly this
    /// platform's pin — then the derived monoliths (`manifest.json`,
    /// then `SHA256SUMS`). The fallbacks stay forever: pre-sidecar
    /// releases are immutable and remain installable (invariant 7).
    fn fetch_index(&self, platform: &str) -> Result<Vec<BootstrapEntry>, TebakoError> {
        let mut tried: Vec<String> = Vec::new();
        if let Some(entry) = self.fetch_sidecar(platform, &mut tried)? {
            return Ok(vec![entry]);
        }
        for name in BOOTSTRAP_INDEX_FILES {
            let url = self.index_url(name);
            match fetch_text(&url) {
                Ok(body) => match self.parse_index(name, &body) {
                    Ok(entries) => return Ok(entries),
                    Err(FetchError::IndexUnavailable(_)) => tried.push(url),
                    Err(e @ FetchError::Throttled { .. }) => {
                        return Err(packaging_error(140, Some(&e.to_string())));
                    }
                    Err(FetchError::DownloadFailed(msg)) => {
                        return Err(packaging_error(140, Some(&msg)));
                    }
                    Err(e) => {
                        return Err(packaging_error(140, Some(&e.to_string())));
                    }
                },
                Err(FetchError::IndexUnavailable(_)) => tried.push(url),
                Err(e @ FetchError::Throttled { .. }) => {
                    return Err(packaging_error(140, Some(&e.to_string())));
                }
                Err(FetchError::DownloadFailed(msg)) => {
                    return Err(packaging_error(140, Some(&msg)))
                }
                Err(e) => return Err(packaging_error(140, Some(&e.to_string()))),
            }
        }
        Err(packaging_error(
            141,
            Some(&format!(
                "the tebako release v{} provides no usable bootstrap index (tried: {})",
                self.version,
                tried.join(", ")
            )),
        ))
    }

    fn parse_index(&self, name: &str, body: &str) -> Result<Vec<BootstrapEntry>, FetchError> {
        if name == "manifest.json" {
            self.parse_manifest(body)
        } else {
            Ok(self.parse_sha256sums(body))
        }
    }

    /// Preference 1 of the sidecar era (tebako#493): the per-asset
    /// sidecar `tebako-bootstrap-<version>-<platform>[.exe].sha256`
    /// (authored by finalize.sh — the same frag sha that feeds
    /// SHA256SUMS). Windows assets carry `.exe` (the product's real
    /// spelling — that candidate goes first there; the suffix-less
    /// variant is the defensive second). `Ok(None)` when the release
    /// carries no usable sidecar for the platform (a pre-sidecar
    /// release, or one that cannot serve it) — the caller falls through
    /// to the monoliths with the sidecar URL recorded in `tried`.
    fn fetch_sidecar(
        &self,
        platform: &str,
        tried: &mut Vec<String>,
    ) -> Result<Option<BootstrapEntry>, TebakoError> {
        let stem = format!("tebako-bootstrap-{}-{platform}", self.version);
        let mut names = vec![format!("{stem}.sha256")];
        if platform.starts_with("windows") {
            names.insert(0, format!("{stem}.exe.sha256"));
        }
        for name in names {
            let url = self.index_url(&name);
            match fetch_text(&url) {
                Ok(body) => match self.parse_sidecar(&body, platform) {
                    Ok(entry) => return Ok(Some(entry)),
                    Err(FetchError::IndexUnavailable(_)) => tried.push(url),
                    Err(e @ FetchError::Throttled { .. }) => {
                        return Err(packaging_error(140, Some(&e.to_string())));
                    }
                    Err(FetchError::DownloadFailed(msg)) => {
                        return Err(packaging_error(140, Some(&msg)));
                    }
                    Err(e) => {
                        return Err(packaging_error(140, Some(&e.to_string())));
                    }
                },
                Err(FetchError::IndexUnavailable(_)) => tried.push(url),
                Err(e @ FetchError::Throttled { .. }) => {
                    return Err(packaging_error(140, Some(&e.to_string())));
                }
                Err(FetchError::DownloadFailed(msg)) => {
                    return Err(packaging_error(140, Some(&msg)));
                }
                Err(e) => return Err(packaging_error(140, Some(&e.to_string()))),
            }
        }
        Ok(None)
    }

    /// A per-asset sidecar is one coreutils line, `"<sha256>
    /// <filename>"` (a `*` prefix rides along). The filename is the
    /// asset's authoritative spelling. The sidecar was fetched under the
    /// name derived from the requested platform — one naming a different
    /// asset or platform cannot serve this request (IndexUnavailable:
    /// fall through to the monoliths with the URL recorded).
    fn parse_sidecar(&self, body: &str, platform: &str) -> Result<BootstrapEntry, FetchError> {
        let unusable = || {
            FetchError::IndexUnavailable(
                "the bootstrap sidecar is not a \"<sha256>  <filename>\" line".to_string(),
            )
        };
        let mut lines = body.lines().filter(|l| !l.trim().is_empty());
        let (Some(line), None) = (lines.next(), lines.next()) else {
            return Err(unusable());
        };
        let mut parts = line.trim().splitn(2, char::is_whitespace);
        let (Some(sha256), Some(file)) = (parts.next(), parts.next()) else {
            return Err(unusable());
        };
        let file = file.trim().trim_start_matches('*');
        let stem = format!("tebako-bootstrap-{}-{platform}", self.version);
        if file != stem && file != format!("{stem}.exe") {
            return Err(FetchError::IndexUnavailable(format!(
                "the bootstrap sidecar names {file} — requested {stem}"
            )));
        };
        Ok(BootstrapEntry {
            platform: platform.to_string(),
            filename: file.to_string(),
            sha256: sha256.to_ascii_lowercase(),
        })
    }

    /// The product release's manifest.json is an object whose top-level
    /// `assets` array is exactly the bootstrap set ({platform, file,
    /// sha256, size_bytes} — authored by finalize.sh; the per-tool
    /// `tools` map never leaks into it).
    fn parse_manifest(&self, body: &str) -> Result<Vec<BootstrapEntry>, FetchError> {
        let data = json_parse(body).map_err(|_| {
            FetchError::IndexUnavailable("manifest.json is not valid JSON".to_string())
        })?;
        let Some(JsonValue::Array(assets)) = data.find("assets").cloned() else {
            return Err(FetchError::IndexUnavailable(
                "manifest.json has no assets array".to_string(),
            ));
        };
        Ok(assets
            .iter()
            .filter(|a| {
                a.find("platform").and_then(|v| v.as_string()).is_some()
                    && a.find("file").and_then(|v| v.as_string()).is_some()
                    && a.find("sha256").and_then(|v| v.as_string()).is_some()
            })
            .map(|a| BootstrapEntry {
                platform: a
                    .find("platform")
                    .and_then(|v| v.as_string())
                    .unwrap_or_default(),
                filename: a
                    .find("file")
                    .and_then(|v| v.as_string())
                    .unwrap_or_default(),
                sha256: a
                    .find("sha256")
                    .and_then(|v| v.as_string())
                    .unwrap_or_default()
                    .to_ascii_lowercase(),
            })
            .collect())
    }

    /// `<sha256>  <filename>` lines; filenames may carry a `*` prefix.
    /// Only the `tebako-bootstrap-<version>-` lines are bootstrap assets
    /// — a legacy product SHA256SUMS carried every tool's lines (tfs,
    /// tebako-pkg, tebako, tebako-shim, the link-unit tarballs).
    fn parse_sha256sums(&self, body: &str) -> Vec<BootstrapEntry> {
        let mut out: Vec<BootstrapEntry> = Vec::new();
        let prefix = format!("tebako-bootstrap-{}-", self.version);
        for line in body.lines() {
            let mut parts = line.trim().splitn(2, char::is_whitespace);
            let (Some(sha256), Some(file)) = (parts.next(), parts.next()) else {
                continue;
            };
            let file = file.trim().trim_start_matches('*');
            let Some(rest) = file.strip_prefix(&prefix) else {
                continue;
            };
            let platform = rest.strip_suffix(".exe").unwrap_or(rest);
            if platform.is_empty() {
                continue;
            }
            out.push(BootstrapEntry {
                platform: platform.to_string(),
                filename: file.to_string(),
                sha256: sha256.to_ascii_lowercase(),
            });
        }
        out
    }

    fn download(&self, url: &str, filename: &str) -> Result<PathBuf, TebakoError> {
        let tmp_dir = self.cache_root.join(TMP_DIR);
        fs::create_dir_all(&tmp_dir).map_err(|e| {
            crate::error::plain_error(format!("{e} creating {}", tmp_dir.display()))
        })?;
        let tmp = tmp_dir.join(format!("{filename}.{}.part", std::process::id()));
        match fetch_bytes(url) {
            Ok(bytes) => {
                if let Err(e) = crate::fetch::write_tmp(&tmp, &bytes) {
                    let _ = fs::remove_file(&tmp);
                    return Err(packaging_error(140, Some(&format!("{e} writing {url}"))));
                }
                Ok(tmp)
            }
            Err(FetchError::IndexUnavailable(_)) => {
                let _ = fs::remove_file(&tmp);
                Err(packaging_error(140, Some(&format!("{url}: not found"))))
            }
            Err(e @ FetchError::Throttled { .. }) => {
                let _ = fs::remove_file(&tmp);
                Err(packaging_error(140, Some(&e.to_string())))
            }
            Err(FetchError::DownloadFailed(msg)) => {
                let _ = fs::remove_file(&tmp);
                Err(packaging_error(140, Some(&msg)))
            }
            Err(e) => {
                let _ = fs::remove_file(&tmp);
                Err(packaging_error(140, Some(&e.to_string())))
            }
        }
    }

    // ---- urls ------------------------------------------------------------

    fn release_url(&self) -> String {
        format!(
            "{}/v{}",
            self.mirror,
            self.version.strip_prefix('v').unwrap_or(&self.version)
        )
    }

    fn index_url(&self, name: &str) -> String {
        format!("{}/{name}", self.release_url())
    }

    fn index_urls(&self) -> Vec<String> {
        BOOTSTRAP_INDEX_FILES
            .iter()
            .map(|n| self.index_url(n))
            .collect()
    }

    fn asset_url(&self, filename: &str) -> String {
        format!("{}/{filename}", self.release_url())
    }
}

/// TEBAKO_OFFLINE (1/true/yes, case-insensitive): every resolution is
/// cache-or-named-error, never a silent fetch.
fn offline_env() -> bool {
    let offline = std::env::var("TEBAKO_OFFLINE")
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);
    let airgap = tpkg::jail::airgap_from_env(|k| std::env::var(k).ok()).unwrap_or(false);
    offline || airgap
}

/// The plan's worker count (spec 05 §6): `TEBAKO_FETCH_JOBS` over
/// `fetch_jobs:` in config.yaml over the default 3 — an unparseable or
/// zero value is a named error, never a silent clamp. pub(crate): the
/// payload install path (install.rs) resolves the same knob.
pub(crate) fn fetch_jobs(home: &Path) -> Result<usize, TebakoError> {
    let config = tebako_shim::config::load_config(home)
        .map_err(|e| TebakoError::new(format!("config.yaml: {}", e.message), 65))?
        .fetch_jobs;
    resolve_fetch_jobs(std::env::var(FETCH_JOBS_ENV).ok(), config)
        .map_err(|e| TebakoError::new(e.to_string(), 65))
}

/// The plan commit closures' report channel (the closures run on the
/// pipeline's worker threads): the verified signers (the audit
/// journal's rows) and the FIRST precise named error — the pipeline's
/// own [`ResolveError`] is only the cancel marker; this error's exit
/// code rides back verbatim.
#[derive(Default)]
struct CommitSink {
    signers: Mutex<Vec<String>>,
    error: Mutex<Option<TebakoError>>,
}

impl CommitSink {
    fn add_signer(&self, signer: String) {
        self.signers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(signer);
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
            reason: "the artifact's install commit failed".to_string(),
        }
    }

    fn signers(&self) -> Vec<String> {
        self.signers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn take_error(&self) -> Option<TebakoError> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

/// The named untrusted-signer error (exit 72) — spec 09 §4's shape; the
/// wording is the signer's single owner (tebako#617 — every boundary
/// spells the same failure + remedy).
fn untrusted_signer_error(asset: &str, keyid: &str) -> TebakoError {
    TebakoError::new(tebako_signer::untrusted_signer_message(asset, keyid), 72)
}

/// The named untrusted-signer refusal for a release index form (exit
/// 72) — spec 09 §4's shape, the shared wording.
fn untrusted_index_signer(name: &str, tebako_version: &str, keyid: &str) -> TebakoError {
    TebakoError::new(
        tebako_signer::untrusted_signer_message(
            &format!("the {RELEASE_NAME} release index {name} (v{tebako_version})"),
            keyid,
        ),
        72,
    )
}

/// The 121-shaped pin comparison for a SIGNED artifact (spec 09 §4's
/// order: the signature verified first — such items carry no inline
/// pin, so the streamed hash compares here, inside the commit).
fn check_staged_sha(
    staged: &StagedArtifact,
    expected: &str,
    display: &str,
) -> Result<(), TebakoError> {
    let expected = expected.to_ascii_lowercase();
    if staged.sha256 == expected {
        return Ok(());
    }
    Err(packaging_error(
        121,
        Some(&format!(
            "{display}: expected {expected}, got {}; download deleted",
            staged.sha256
        )),
    ))
}

/// The bundle's per-asset sidecar (spec 36 §3: `<bundle>.sha256`,
/// coreutils shape) must exist and agree with the shard's pin — a
/// missing sidecar is the not-found/download class (a shard declaring a
/// bundle without its assets is an invalid publish), a disagreement the
/// integrity class (the release is inconsistent), named either way.
fn check_bundle_sidecar(
    sidecar_url: &str,
    bundle_name: &str,
    pin: &str,
) -> Result<(), TebakoError> {
    let body = fetch_text(sidecar_url).map_err(|e| match e {
        FetchError::IndexUnavailable(_) => {
            packaging_error(122, Some(&format!("{sidecar_url}: not found")))
        }
        _ => packaging_error(122, Some(&e.to_string())),
    })?;
    let Some(sidecar) = sidecar_pin(&body, bundle_name) else {
        return Err(packaging_error(
            122,
            Some(&format!(
                "{sidecar_url} carries no pin for {bundle_name} — the release is incomplete"
            )),
        ));
    };
    if sidecar != pin {
        return Err(packaging_error(
            121,
            Some(&format!(
                "{bundle_name}: the sidecar pins {sidecar} but the shard declares {pin} — the release is inconsistent; nothing was cached"
            )),
        ));
    }
    Ok(())
}

/// One coreutils `<sha256>  <file>` line's pin for `name` (a `*`
/// prefix rides along), None when no line names it.
fn sidecar_pin(body: &str, name: &str) -> Option<String> {
    for line in body.lines() {
        let mut parts = line.trim().splitn(2, char::is_whitespace);
        let (Some(sha), Some(file)) = (parts.next(), parts.next()) else {
            continue;
        };
        let file = file.trim().trim_start_matches('*');
        if file == name && sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(sha.to_ascii_lowercase());
        }
    }
    None
}

/// Land the verified interpreter exe: executable + rename + the
/// entry-level `sha256` / `origin` markers.
fn place_exe(dir: &Path, tmp: &Path, entry: &IndexEntry, origin: &str) -> Result<(), TebakoError> {
    let executable = dir.join(&entry.filename);
    let err = |e: std::io::Error| {
        crate::error::plain_error(format!("{e} installing {}", executable.display()))
    };
    make_executable(tmp).map_err(err)?;
    fs::rename(tmp, &executable).map_err(err)?;
    fs::write(dir.join(SHA256_FILE), format!("{}\n", entry.sha256)).map_err(err)?;
    fs::write(dir.join(ORIGIN_FILE), format!("{origin}\n")).map_err(err)?;
    Ok(())
}

/// Land a verified facet (the env image / the windows dll): read-only +
/// rename + the trusted markers (`<name>.sha256` two-column,
/// `<name>.origin`).
fn place_facet(
    dir: &Path,
    tmp: &Path,
    install_as: &str,
    expected: &str,
    origin: &str,
) -> Result<(), TebakoError> {
    let path = dir.join(install_as);
    let err =
        |e: std::io::Error| crate::error::plain_error(format!("{e} installing {}", path.display()));
    make_readonly(tmp).map_err(err)?;
    fs::rename(tmp, &path).map_err(err)?;
    fs::write(
        dir.join(format!("{install_as}.sha256")),
        format!("{expected}  {install_as}\n"),
    )
    .map_err(err)?;
    fs::write(
        dir.join(format!("{install_as}.origin")),
        format!("{origin}\n"),
    )
    .map_err(err)?;
    Ok(())
}

/// The store's per-entry install lock (the `.install.lock` file inside
/// the entry directory): exclusive flock with a bounded wait, then `f`.
/// A contended lock past `timeout` is the named error `code` naming the
/// artifact kind (`noun`) — 125 for runtimes, 142 for bootstraps.
fn with_install_lock<F>(
    dir: &Path,
    entry_ref: &str,
    timeout: std::time::Duration,
    noun: &str,
    code: i32,
    f: F,
) -> Result<(), TebakoError>
where
    F: FnOnce() -> Result<(), TebakoError>,
{
    fs::create_dir_all(dir)
        .map_err(|e| crate::error::plain_error(format!("{e} creating {}", dir.display())))?;
    let lock_path = dir.join(LOCK_FILE);
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| crate::error::plain_error(format!("{e} opening {}", lock_path.display())))?;
    acquire_install_lock(&lock, entry_ref, &lock_path, timeout, noun, code)?;
    let result = f();
    flock(&lock, LOCK_UN);
    result
}

fn acquire_install_lock(
    lock: &fs::File,
    entry_ref: &str,
    lock_path: &Path,
    timeout: std::time::Duration,
    noun: &str,
    code: i32,
) -> Result<(), TebakoError> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if flock(lock, LOCK_EX | LOCK_NB) {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            return Err(packaging_error(
                code,
                Some(&format!(
                    "{entry_ref}: another process is installing this {noun} (no lock after {}s; lockfile: {})",
                    timeout.as_secs(),
                    lock_path.display()
                )),
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// 0755 (installed executable): unix mode bits; a Windows executable
/// needs no bit (PATHEXT makes the .exe runnable), so this is a no-op
/// there. Mirrors tebako-shim's runtime install helpers.
fn make_executable(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// 0444 (read-only artifact): unix mode bits; the Windows form is the
/// readonly attribute (mode bits do not exist there).
fn make_readonly(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(0o444);
        fs::set_permissions(path, perms)
    }
    #[cfg(not(unix))]
    {
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_readonly(true);
        fs::set_permissions(path, perms)
    }
}

/// Lock ops for [`flock`]. The unix values are libc's flock(2) ops; the
/// Windows port re-declares the three the install locks use (EX/NB map
/// onto LockFileEx flags, UN onto UnlockFileEx) — call sites stay
/// platform-free.
#[cfg(unix)]
pub(crate) use libc::{LOCK_EX, LOCK_NB, LOCK_UN};
#[cfg(windows)]
pub(crate) const LOCK_EX: i32 = 2;
#[cfg(windows)]
pub(crate) const LOCK_NB: i32 = 4;
#[cfg(windows)]
pub(crate) const LOCK_UN: i32 = 8;

/// spec 18 C2 pre-download gate (S11/S12): the runtime release's
/// manifest.json entry for the resolved asset must declare its contract
/// set (contract_era / contract_version / mount_root) — anything less is
/// pre-era and refused by name, before a byte of the runtime downloads.
/// tebako-resolve owns the reader semantics; the press surfaces the
/// refusal as exit 75 (the loader family's shared contract code).
fn contract_gate(entry_ref: &str, card: Option<&str>, asset: &str) -> Result<(), TebakoError> {
    let Some(text) = card else {
        return Err(TebakoError::new(
            format!(
                "{entry_ref} is pre-era — the release provides no readable manifest.json (a checksum-only index declares no contract set) — rebuild with the current factory, or pin a runtime that declares its contract"
            ),
            75,
        ));
    };
    match tebako_resolve::contract::gate(text, asset) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(TebakoError::new(
            format!(
                "{entry_ref} is pre-era — its release manifest declares no contract set (no entry for {asset}) — rebuild with the current factory"
            ),
            75,
        )),
        Err(e) => Err(TebakoError::new(format!("{entry_ref}: {e}"), 75)),
    }
}

/// flock(2) wrapper; returns true when the operation succeeded.
/// pub(crate): the RuntimeSdk lock (src/sdk.rs) reuses it — the crate's
/// only lock call sites stay here.
#[cfg(unix)]
pub(crate) fn flock(file: &fs::File, op: i32) -> bool {
    use std::os::unix::io::AsRawFd;
    unsafe { libc::flock(file.as_raw_fd(), op) == 0 }
}

/// Windows: LockFileEx on one byte at offset 0 of the lock file — the
/// same semantics as the unix flock (exclusive/shared, non-blocking on
/// LOCK_NB; the kernel releases a crashed holder's lock when the handle
/// dies). The shape tebako-shim's runtime.rs and tebako-bootstrap's
/// platform.rs already use; the Win32 FFI is quarantined in this
/// function (the crate's lock boundary).
#[cfg(windows)]
pub(crate) fn flock(file: &fs::File, op: i32) -> bool {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, UnlockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    let mut ov = OVERLAPPED::default();
    if op & LOCK_UN != 0 {
        return unsafe { UnlockFileEx(file.as_raw_handle(), 0, 1, 0, &mut ov) != 0 };
    }
    let mut flags = 0;
    if op & LOCK_EX != 0 {
        flags |= LOCKFILE_EXCLUSIVE_LOCK;
    }
    if op & LOCK_NB != 0 {
        flags |= LOCKFILE_FAIL_IMMEDIATELY;
    }
    unsafe { LockFileEx(file.as_raw_handle(), flags, 0, 1, 0, &mut ov) != 0 }
}

/// Split `<x.y.z>-<platform>` (ruby version is exactly three numeric
/// components, the platform is the rest).
fn split_ruby_platform(rest: &str) -> Option<(String, String)> {
    let bytes = rest.as_bytes();
    let mut dots = 0;
    let mut end = 0;
    while end < bytes.len() {
        let c = bytes[end] as char;
        if c.is_ascii_digit() {
            end += 1;
        } else if c == '.' && dots < 2 {
            dots += 1;
            end += 1;
        } else {
            break;
        }
    }
    if dots != 2 || end == 0 || end >= bytes.len() || bytes[end] != b'-' {
        return None;
    }
    let ruby_version = rest[..end].to_string();
    let platform = rest[end + 1..].to_string();
    if platform.is_empty() {
        return None;
    }
    Some((ruby_version, platform))
}

pub fn sha256_file_hex(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let mut hasher = sha2::Sha256::new();
    hasher.update(&bytes);
    Some(hex_lower(&hasher.finalize()))
}

pub fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xf) as usize] as char);
    }
    out
}

fn dir_size(path: &Path) -> u64 {
    let mut total = 0;
    let Ok(children) = fs::read_dir(path) else {
        return 0;
    };
    for child in children.filter_map(|c| c.ok()) {
        let p = child.path();
        if p.is_dir() {
            total += dir_size(&p);
        } else if let Ok(m) = p.metadata() {
            total += m.len();
        }
    }
    total
}

/// The env image a store entry carries beside its executable, when it has
/// one: `<stem>.tfs`, with any `.exe` suffix dropped (the store's naming —
/// the image never carries the executable's extension).
fn runtime_image_beside(runtime_path: &Path) -> Option<PathBuf> {
    let name = runtime_path.file_name()?.to_string_lossy().into_owned();
    let stem = name.strip_suffix(".exe").unwrap_or(&name);
    let image = runtime_path.with_file_name(format!("{stem}.tfs"));
    image.is_file().then_some(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_ruby_platform_parses_runtime_names() {
        assert_eq!(
            split_ruby_platform("3.3.7-macos-arm64"),
            Some(("3.3.7".to_string(), "macos-arm64".to_string()))
        );
        assert_eq!(
            split_ruby_platform("3.1.6-linux-gnu-x86_64"),
            Some(("3.1.6".to_string(), "linux-gnu-x86_64".to_string()))
        );
        assert_eq!(split_ruby_platform("3.3-macos-arm64"), None);
        assert_eq!(split_ruby_platform("3.3.7"), None);
        assert_eq!(split_ruby_platform("3.3.7-"), None);
    }

    #[test]
    fn sha256sums_runtime_entries() {
        let r = Resolver::new();
        let body = "abc123  tebako-runtime-0.15.9-3.3.7-macos-arm64\n\
                    def456  *tebako-runtime-0.15.9-3.1.6-linux-gnu-x86_64\n\
                    000000  tebako-runtime-0.15.8-3.3.7-macos-arm64\n\
                    junk line\n";
        let entries = r.parse_sha256sums(body, "0.15.9");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].ruby_version.as_deref(), Some("3.3.7"));
        assert_eq!(entries[0].platform.as_deref(), Some("macos-arm64"));
        assert_eq!(
            entries[0].filename,
            "tebako-runtime-0.15.9-3.3.7-macos-arm64"
        );
        assert_eq!(
            entries[1].filename,
            "tebako-runtime-0.15.9-3.1.6-linux-gnu-x86_64"
        );
        assert_eq!(entries[1].sha256, "def456");
    }

    #[test]
    fn manifest_runtime_array() {
        let r = Resolver::new();
        let body = r#"[
          {"tebako_version":"0.15.9","ruby_version":"3.3.7","platform":"macos-arm64",
           "filename":"tebako-runtime-0.15.9-3.3.7-macos-arm64","sha256":"ABC","size_bytes":12},
          {"tebako_version":"0.15.8","ruby_version":"3.3.7","platform":"macos-arm64",
           "filename":"old","sha256":"zzz"}
        ]"#;
        let entries = r.parse_manifest(body, "0.15.9").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].sha256, "abc");
    }

    #[test]
    fn manifest_runtime_rejects_object() {
        let r = Resolver::new();
        let err = r.parse_manifest("{\"assets\":[]}", "0.15.9").unwrap_err();
        assert!(matches!(err, ParseFail::Unavailable(_)));
    }

    #[test]
    fn contract_gate_classes() {
        let asset = "tebako-runtime-0.16.1-3.4.2-macos-arm64";
        let card = |contract_bits: &str| {
            format!(
                "[{{{contract_bits}\"filename\":\"{asset}\",\"sha256\":\"604e87a1b1d74a6868b35ecdbb11c4e3db01b23286cea9f078636fdf246172b8\"}}]"
            )
        };
        let full = "\"contract_era\":2,\"contract_version\":2,\"mount_root\":\"/__tfs__\",";
        // accept: the era-2 factory shape
        contract_gate("ruby@3.4.2", Some(&card(full)), asset).unwrap();
        // pre-era: no contract fields (exit 75, named)
        let err = contract_gate("ruby@3.4.2", Some(&card("")), asset).unwrap_err();
        assert_eq!(err.code, 75);
        assert!(err.message.contains("pre-era"), "{}", err.message);
        // pre-era: no readable card at all (a sums-only index)
        let err = contract_gate("ruby@3.4.2", None, asset).unwrap_err();
        assert_eq!(err.code, 75);
        assert!(err.message.contains("pre-era"), "{}", err.message);
        // newer contract_version: both numbers named
        let newer = "\"contract_era\":2,\"contract_version\":3,\"mount_root\":\"/__tfs__\",";
        let err = contract_gate("ruby@3.4.2", Some(&card(newer)), asset).unwrap_err();
        assert_eq!(err.code, 75);
        assert!(
            err.message.contains("contract_version 3"),
            "{}",
            err.message
        );
        assert!(err.message.contains("speaks contract 2"), "{}", err.message);
        // the entry itself missing: pre-era, not a silent pass
        let err = contract_gate("ruby@3.4.2", Some(&card(full)), "nope").unwrap_err();
        assert_eq!(err.code, 75);
        assert!(err.message.contains("pre-era"), "{}", err.message);
    }

    // ---- tebako-runtime-ruby#40: the windows ruby DLL facet -------------

    #[test]
    fn sha256sums_dll_lines_attach_to_the_runtime_entry() {
        let r = Resolver::new();
        let body = "aaa111  tebako-runtime-0.16.3-3.3.12-windows-ucrt64.exe\n\
                    bbb222  tebako-runtime-0.16.3-3.3.12-windows-ucrt64.tfs\n\
                    ccc333  tebako-runtime-0.16.3-3.3.12-windows-ucrt64.dll\n\
                    ddd444  tebako-runtime-0.16.3-3.4.2-macos-arm64\n";
        let entries = r.parse_sha256sums(body, "0.16.3");
        assert_eq!(entries.len(), 2);
        let win = &entries[0];
        assert_eq!(win.platform.as_deref(), Some("windows-ucrt64"));
        assert_eq!(
            win.image.as_ref().map(|i| i.filename.as_str()),
            Some("tebako-runtime-0.16.3-3.3.12-windows-ucrt64.tfs")
        );
        let dll = win.dll.as_ref().expect("the dll line attaches");
        assert_eq!(
            dll.filename,
            "tebako-runtime-0.16.3-3.3.12-windows-ucrt64.dll"
        );
        assert_eq!(dll.sha256, "ccc333");
        // the sums form carries no PE name — not installable from here
        assert_eq!(dll.install_as, None);
        // a POSIX entry carries no facet
        assert_eq!(entries[1].image, None);
        assert_eq!(entries[1].dll, None);
    }

    #[test]
    fn manifest_runtime_dll_facet() {
        let r = Resolver::new();
        let body = r#"[
          {"tebako_version":"0.16.3","ruby_version":"3.3.12","platform":"windows-ucrt64",
           "filename":"tebako-runtime-0.16.3-3.3.12-windows-ucrt64.exe","sha256":"AAA",
           "image":{"filename":"tebako-runtime-0.16.3-3.3.12-windows-ucrt64.tfs","sha256":"BBB","size_bytes":5},
           "dll":{"filename":"tebako-runtime-0.16.3-3.3.12-windows-ucrt64.dll",
                  "install_as":"x64-ucrt-ruby330.dll","sha256":"CCC","size_bytes":7}},
          {"tebako_version":"0.16.3","ruby_version":"3.3.12","platform":"macos-arm64",
           "filename":"tebako-runtime-0.16.3-3.3.12-macos-arm64","sha256":"DDD",
           "image":{"filename":"tebako-runtime-0.16.3-3.3.12-macos-arm64.tfs","sha256":"EEE","size_bytes":5}}
        ]"#;
        let entries = r.parse_manifest(body, "0.16.3").unwrap();
        assert_eq!(entries.len(), 2);
        let dll = entries[0].dll.as_ref().expect("the dll key parses");
        assert_eq!(
            dll.filename,
            "tebako-runtime-0.16.3-3.3.12-windows-ucrt64.dll"
        );
        assert_eq!(dll.install_as.as_deref(), Some("x64-ucrt-ruby330.dll"));
        assert_eq!(dll.sha256, "ccc");
        // the POSIX entry carries no dll facet (the additive-key compat rule)
        assert_eq!(entries[1].dll, None);
    }

    /// A scratch (cache root, release mirror) pair in the factory's
    /// era-2 shape: exe + image (+ optional dll, `tamper_dll` poisons
    /// its declared sha) and a manifest.json declaring the contract set.
    fn dll_mirror(tag: &str, with_dll: bool, tamper_dll: bool) -> (PathBuf, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("tebako-resolve-dll-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("home");
        let release = dir.join("mirror").join("v0.16.3");
        fs::create_dir_all(&release).unwrap();
        let exe = "tebako-runtime-0.16.3-3.3.12-windows-ucrt64.exe";
        let image = "tebako-runtime-0.16.3-3.3.12-windows-ucrt64.tfs";
        let dll = "tebako-runtime-0.16.3-3.3.12-windows-ucrt64.dll";
        fs::write(release.join(exe), b"fake runtime exe\n").unwrap();
        fs::write(release.join(image), b"fake env image\n").unwrap();
        let mut manifest = format!(
            "[{{\"tebako_version\":\"0.16.3\",\"contract_era\":2,\"contract_version\":2,\"mount_root\":\"/__tfs__\",\"ruby_version\":\"3.3.12\",\"platform\":\"windows-ucrt64\",\"filename\":\"{exe}\",\"sha256\":\"{}\",\"image\":{{\"filename\":\"{image}\",\"sha256\":\"{}\"}}",
            sha256_file_hex(&release.join(exe)).unwrap(),
            sha256_file_hex(&release.join(image)).unwrap(),
        );
        if with_dll {
            fs::write(release.join(dll), b"fake ruby dll\n").unwrap();
            let declared = if tamper_dll {
                "f".repeat(64)
            } else {
                sha256_file_hex(&release.join(dll)).unwrap()
            };
            manifest.push_str(&format!(
                ",\"dll\":{{\"filename\":\"{dll}\",\"install_as\":\"x64-ucrt-ruby330.dll\",\"sha256\":\"{declared}\",\"size_bytes\":14}}"
            ));
        }
        manifest.push_str("}]\n");
        fs::write(release.join("manifest.json"), manifest).unwrap();
        (cache, dir.join("mirror"))
    }

    fn dll_resolver(cache: &Path, mirror: &Path) -> Resolver {
        Resolver {
            cache_root: cache.to_path_buf(),
            mirror: tebako_http::file_url(mirror),
            lock_timeout: LOCK_TIMEOUT,
        }
    }

    fn dll_entry_dir(cache: &Path) -> PathBuf {
        cache
            .join("runtimes")
            .join("ruby-3.3.12-0.16.3-windows-ucrt64")
    }

    #[test]
    fn resolve_runtime_installs_the_dll_as_install_as_with_markers() {
        let (cache, mirror) = dll_mirror("install", true, false);
        let r = dll_resolver(&cache, &mirror);
        let resolved = r
            .resolve_runtime("3.3.12", "windows-ucrt64", "0.16.3")
            .unwrap();
        assert!(resolved.executable.is_file());
        let dir = dll_entry_dir(&cache);
        // the env image landed too
        assert!(dir
            .join("tebako-runtime-0.16.3-3.3.12-windows-ucrt64.tfs")
            .is_file());
        // the dll materializes under its PE name — never the asset name
        let dll = dir.join("x64-ucrt-ruby330.dll");
        assert!(dll.is_file(), "{}", dll.display());
        assert!(
            !dir.join("tebako-runtime-0.16.3-3.3.12-windows-ucrt64.dll")
                .exists(),
            "the asset name is not the install name"
        );
        let marker = fs::read_to_string(dir.join("x64-ucrt-ruby330.dll.sha256")).unwrap();
        assert_eq!(
            marker,
            format!("{}  x64-ucrt-ruby330.dll\n", sha256_file_hex(&dll).unwrap())
        );
        let origin = fs::read_to_string(dir.join("x64-ucrt-ruby330.dll.origin")).unwrap();
        assert_eq!(
            origin,
            format!(
                "{}/v0.16.3/tebako-runtime-0.16.3-3.3.12-windows-ucrt64.dll\n",
                tebako_http::file_url(&mirror)
            )
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(dll.metadata().unwrap().permissions().mode() & 0o777, 0o444);
        }
        // a cache hit needs no mirror at all (a run is a run, offline-safe)
        fs::remove_dir_all(&mirror).unwrap();
        r.resolve_runtime("3.3.12", "windows-ucrt64", "0.16.3")
            .unwrap();
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_runtime_flows_the_index_spelling() {
        // tebako#456 (spec 05 §2 SSOT): the exe installs under the index
        // entry's `filename` VERBATIM — the factory publishes the windows
        // exe SUFFIX-LESS — the index rides into the cache entry, and a
        // cache hit (mirror gone) finds the runtime by the flowed
        // spelling again.
        let dir = std::env::temp_dir().join(format!("tebako-resolve-flow-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("home");
        let mirror = dir.join("mirror");
        let release = mirror.join("v0.16.9");
        fs::create_dir_all(&release).unwrap();
        let exe = "tebako-runtime-0.16.9-3.3.12-windows-ucrt64";
        let image = "tebako-runtime-0.16.9-3.3.12-windows-ucrt64.tfs";
        fs::write(release.join(exe), b"fake runtime exe\n").unwrap();
        fs::write(release.join(image), b"fake env image\n").unwrap();
        fs::write(
            release.join("manifest.json"),
            format!(
                "[{{\"tebako_version\":\"0.16.9\",\"contract_era\":2,\"contract_version\":2,\"mount_root\":\"A:/t\",\"ruby_version\":\"3.3.12\",\"platform\":\"windows-ucrt64\",\"filename\":\"{exe}\",\"sha256\":\"{}\",\"image\":{{\"filename\":\"{image}\",\"sha256\":\"{}\"}}}}]\n",
                sha256_file_hex(&release.join(exe)).unwrap(),
                sha256_file_hex(&release.join(image)).unwrap(),
            ),
        )
        .unwrap();
        let r = Resolver {
            cache_root: cache.clone(),
            mirror: tebako_http::file_url(&mirror),
            lock_timeout: LOCK_TIMEOUT,
        };

        let resolved = r
            .resolve_runtime("3.3.12", "windows-ucrt64", "0.16.9")
            .unwrap();
        assert_eq!(
            resolved.executable.file_name().unwrap().to_string_lossy(),
            exe,
            "the cache holds the exe under the index spelling, verbatim"
        );
        let entry_dir = cache
            .join("runtimes")
            .join("ruby-3.3.12-0.16.9-windows-ucrt64");
        assert!(entry_dir.join(exe).is_file());
        assert!(entry_dir.join(image).is_file());
        assert!(
            entry_dir.join("manifest.json").is_file(),
            "the index rides into the cache entry"
        );

        // a cache hit flows the cached index: the mirror is gone, the
        // exe is found under the flowed spelling (no re-download).
        fs::remove_dir_all(&mirror).unwrap();
        let hit = r
            .resolve_runtime("3.3.12", "windows-ucrt64", "0.16.9")
            .unwrap();
        assert_eq!(hit.executable, resolved.executable);
        assert!(hit.image.is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_runtime_without_the_dll_key_installs_the_exe_alone() {
        let (cache, mirror) = dll_mirror("nodll", false, false);
        let r = dll_resolver(&cache, &mirror);
        r.resolve_runtime("3.3.12", "windows-ucrt64", "0.16.3")
            .unwrap();
        let dir = dll_entry_dir(&cache);
        assert!(dir
            .join("tebako-runtime-0.16.3-3.3.12-windows-ucrt64.exe")
            .is_file());
        assert!(!dir.join("x64-ucrt-ruby330.dll").exists());
        assert!(
            !fs::read_dir(&dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .any(|e| e.file_name().to_string_lossy().ends_with(".dll")),
            "no dll facet declared, no dll installed"
        );
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_runtime_wrong_dll_sha_is_a_named_error() {
        let (cache, mirror) = dll_mirror("badsha", true, true);
        let r = dll_resolver(&cache, &mirror);
        let err = r
            .resolve_runtime("3.3.12", "windows-ucrt64", "0.16.3")
            .unwrap_err();
        assert_eq!(err.code, 121);
        assert!(err.message.contains("download deleted"), "{}", err.message);
        let dir = dll_entry_dir(&cache);
        assert!(!dir.join("x64-ucrt-ruby330.dll").exists());
        assert!(
            !fs::read_dir(cache.join(TMP_DIR))
                .unwrap()
                .filter_map(|e| e.ok())
                .any(|e| e.file_name().to_string_lossy().contains(".dll")),
            "the failed download was deleted"
        );
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_runtime_dll_traversal_install_as_is_a_named_error() {
        let (cache, mirror) = dll_mirror("traversal", true, false);
        // poison the facet's PE name: a separator would escape the entry
        let manifest_path = mirror.join("v0.16.3").join("manifest.json");
        let text = fs::read_to_string(&manifest_path)
            .unwrap()
            .replace("x64-ucrt-ruby330.dll", "../evil.dll");
        fs::write(&manifest_path, text).unwrap();
        let r = dll_resolver(&cache, &mirror);
        let err = r
            .resolve_runtime("3.3.12", "windows-ucrt64", "0.16.3")
            .unwrap_err();
        assert_eq!(err.code, 122);
        assert!(err.message.contains("bare file name"), "{}", err.message);
        assert!(!cache.join("runtimes").join("evil.dll").exists());
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    // ---- tebako#493: the sidecar-era index (shard-first) ---------------

    /// A scratch (cache root, release mirror) pair in the sidecar era's
    /// shape: the suffix-less windows exe + image + dll payload assets
    /// and the per-package shard `<stem>.manifest.json` — no monoliths.
    /// `tamper_manifest` additionally writes a derived manifest.json
    /// whose declared exe sha is POISONED (the shard must win).
    fn shard_mirror(tag: &str, tamper_manifest: bool) -> (PathBuf, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("tebako-resolve-shard-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("home");
        let release = dir.join("mirror").join("v0.16.17");
        fs::create_dir_all(&release).unwrap();
        let exe = "tebako-runtime-0.16.17-3.3.12-windows-ucrt64";
        let image = "tebako-runtime-0.16.17-3.3.12-windows-ucrt64.tfs";
        let dll = "tebako-runtime-0.16.17-3.3.12-windows-ucrt64.dll";
        fs::write(release.join(exe), b"fake runtime exe\n").unwrap();
        fs::write(release.join(image), b"fake env image\n").unwrap();
        fs::write(release.join(dll), b"fake ruby dll\n").unwrap();
        let shard = format!(
            "{{\"tebako_version\":\"0.16.17\",\"contract_era\":2,\"contract_version\":2,\"mount_root\":\"A:/t\",\"ruby_version\":\"3.3.12\",\"platform\":\"windows-ucrt64\",\"filename\":\"{exe}\",\"sha256\":\"{}\",\"image\":{{\"filename\":\"{image}\",\"sha256\":\"{}\"}},\"dll\":{{\"filename\":\"{dll}\",\"install_as\":\"x64-ucrt-ruby330.dll\",\"sha256\":\"{}\"}}}}\n",
            sha256_file_hex(&release.join(exe)).unwrap(),
            sha256_file_hex(&release.join(image)).unwrap(),
            sha256_file_hex(&release.join(dll)).unwrap(),
        );
        fs::write(release.join(format!("{exe}.manifest.json")), shard).unwrap();
        if tamper_manifest {
            let manifest = format!(
                "[{{\"tebako_version\":\"0.16.17\",\"contract_era\":2,\"contract_version\":2,\"mount_root\":\"A:/t\",\"ruby_version\":\"3.3.12\",\"platform\":\"windows-ucrt64\",\"filename\":\"{exe}\",\"sha256\":\"{}\"}}]\n",
                "f".repeat(64)
            );
            fs::write(release.join("manifest.json"), manifest).unwrap();
        }
        (cache, dir.join("mirror"))
    }

    fn shard_entry_dir(cache: &Path) -> PathBuf {
        cache
            .join("runtimes")
            .join("ruby-3.3.12-0.16.17-windows-ucrt64")
    }

    #[test]
    fn shard_parses_the_single_entry_object() {
        let r = Resolver::new();
        let body = r#"{"tebako_version":"0.16.17","contract_era":2,"contract_version":2,"mount_root":"A:/t","ruby_version":"3.3.12","platform":"windows-ucrt64","filename":"tebako-runtime-0.16.17-3.3.12-windows-ucrt64","sha256":"ABC","image":{"filename":"i.tfs","sha256":"DEF"},"dll":{"filename":"d.dll","install_as":"x.dll","sha256":"012"}}"#;
        let e = r
            .parse_shard(body, "3.3.12", "windows-ucrt64", "0.16.17")
            .unwrap();
        assert_eq!(e.filename, "tebako-runtime-0.16.17-3.3.12-windows-ucrt64");
        assert_eq!(e.sha256, "abc");
        assert_eq!(e.image.as_ref().map(|i| i.sha256.as_str()), Some("def"));
        assert_eq!(
            e.dll.as_ref().and_then(|d| d.install_as.as_deref()),
            Some("x.dll")
        );
        // an array is the monolith's shape — rejected as a shard
        let err = r
            .parse_shard("[{}]", "3.3.12", "windows-ucrt64", "0.16.17")
            .unwrap_err();
        assert!(matches!(err, ParseFail::Unavailable(_)));
        // a triple mismatch cannot serve the request
        let err = r
            .parse_shard(body, "3.4.10", "windows-ucrt64", "0.16.17")
            .unwrap_err();
        assert!(matches!(err, ParseFail::Unavailable(_)));
        // unparseable
        let err = r
            .parse_shard("{", "3.3.12", "windows-ucrt64", "0.16.17")
            .unwrap_err();
        assert!(matches!(err, ParseFail::Unavailable(_)));
    }

    #[test]
    fn resolve_runtime_installs_from_the_shard_without_a_monolith() {
        let (cache, mirror) = shard_mirror("only", false);
        let r = dll_resolver(&cache, &mirror);
        let resolved = r
            .resolve_runtime("3.3.12", "windows-ucrt64", "0.16.17")
            .unwrap();
        let dir = shard_entry_dir(&cache);
        // the suffix-less exe spelling flows from the shard verbatim
        assert_eq!(
            resolved.executable.file_name().unwrap().to_string_lossy(),
            "tebako-runtime-0.16.17-3.3.12-windows-ucrt64"
        );
        assert!(dir
            .join("tebako-runtime-0.16.17-3.3.12-windows-ucrt64.tfs")
            .is_file());
        assert!(dir.join("x64-ucrt-ruby330.dll").is_file());
        // the wrapped shard rode into the cache entry as the card — the
        // manifest array shape, readable by parse_manifest
        let card = fs::read_to_string(dir.join("manifest.json")).unwrap();
        assert!(
            card.starts_with('['),
            "the cached card is the wrapped shard (the array shape)"
        );
        let entry = r
            .cached_index_entry(&dir, "3.3.12", "windows-ucrt64", "0.16.17")
            .expect("the cached card re-reads");
        assert_eq!(
            entry.filename,
            resolved.executable.file_name().unwrap().to_string_lossy()
        );
        // a cache hit needs no mirror at all (a run is a run)
        fs::remove_dir_all(&mirror).unwrap();
        r.resolve_runtime("3.3.12", "windows-ucrt64", "0.16.17")
            .unwrap();
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_runtime_the_shard_wins_over_a_tampered_monolith() {
        // the monolith's poisoned exe sha would fail the install with
        // 121 — the shard is read FIRST, so the honest sha gates
        let (cache, mirror) = shard_mirror("precedence", true);
        let r = dll_resolver(&cache, &mirror);
        r.resolve_runtime("3.3.12", "windows-ucrt64", "0.16.17")
            .unwrap();
        assert!(shard_entry_dir(&cache)
            .join("tebako-runtime-0.16.17-3.3.12-windows-ucrt64")
            .is_file());
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_runtime_a_mismatched_shard_falls_through_to_the_monolith() {
        let (cache, mirror) = shard_mirror("mismatch", false);
        let release = mirror.join("v0.16.17");
        let exe = "tebako-runtime-0.16.17-3.3.12-windows-ucrt64";
        let shard_path = release.join(format!("{exe}.manifest.json"));
        let text = fs::read_to_string(&shard_path)
            .unwrap()
            .replace("\"ruby_version\":\"3.3.12\"", "\"ruby_version\":\"3.4.10\"");
        fs::write(&shard_path, text).unwrap();
        // the honest derived monolith names the requested triple
        let image = "tebako-runtime-0.16.17-3.3.12-windows-ucrt64.tfs";
        let dll = "tebako-runtime-0.16.17-3.3.12-windows-ucrt64.dll";
        fs::write(
            release.join("manifest.json"),
            format!(
                "[{{\"tebako_version\":\"0.16.17\",\"contract_era\":2,\"contract_version\":2,\"mount_root\":\"A:/t\",\"ruby_version\":\"3.3.12\",\"platform\":\"windows-ucrt64\",\"filename\":\"{exe}\",\"sha256\":\"{}\",\"image\":{{\"filename\":\"{image}\",\"sha256\":\"{}\"}},\"dll\":{{\"filename\":\"{dll}\",\"install_as\":\"x64-ucrt-ruby330.dll\",\"sha256\":\"{}\"}}}}]\n",
                sha256_file_hex(&release.join(exe)).unwrap(),
                sha256_file_hex(&release.join(image)).unwrap(),
                sha256_file_hex(&release.join(dll)).unwrap(),
            ),
        )
        .unwrap();
        let r = dll_resolver(&cache, &mirror);
        r.resolve_runtime("3.3.12", "windows-ucrt64", "0.16.17")
            .unwrap();
        assert!(shard_entry_dir(&cache).join(exe).is_file());
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_runtime_a_corrupt_shard_falls_through_to_the_monolith() {
        let (cache, mirror) = shard_mirror("corrupt", false);
        let release = mirror.join("v0.16.17");
        let exe = "tebako-runtime-0.16.17-3.3.12-windows-ucrt64";
        fs::write(release.join(format!("{exe}.manifest.json")), "{").unwrap();
        let image = "tebako-runtime-0.16.17-3.3.12-windows-ucrt64.tfs";
        fs::write(
            release.join("manifest.json"),
            format!(
                "[{{\"tebako_version\":\"0.16.17\",\"contract_era\":2,\"contract_version\":2,\"mount_root\":\"A:/t\",\"ruby_version\":\"3.3.12\",\"platform\":\"windows-ucrt64\",\"filename\":\"{exe}\",\"sha256\":\"{}\",\"image\":{{\"filename\":\"{image}\",\"sha256\":\"{}\"}}}}]\n",
                sha256_file_hex(&release.join(exe)).unwrap(),
                sha256_file_hex(&release.join(image)).unwrap(),
            ),
        )
        .unwrap();
        let r = dll_resolver(&cache, &mirror);
        r.resolve_runtime("3.3.12", "windows-ucrt64", "0.16.17")
            .unwrap();
        assert!(shard_entry_dir(&cache).join(exe).is_file());
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    /// The new-era (tebako#716 grammar) sibling of `shard_mirror`: the
    /// release carries ONLY the shard spelled
    /// `tebako-runtime-<tv>-ruby-<rv>-<platform>.manifest.json`, with the
    /// assets under the same new-era grammar — no old-era form exists at
    /// all, so the dual-era probe's new-era-first order is what serves.
    fn shard_mirror_new_era(tag: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "tebako-resolve-shard-new-era-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("home");
        let release = dir.join("mirror").join("v0.16.17");
        fs::create_dir_all(&release).unwrap();
        let exe = "tebako-runtime-0.16.17-ruby-3.3.12-windows-ucrt64";
        let image = "tebako-runtime-0.16.17-ruby-3.3.12-windows-ucrt64.tfs";
        fs::write(release.join(exe), b"fake runtime exe\n").unwrap();
        fs::write(release.join(image), b"fake env image\n").unwrap();
        let shard = format!(
            "{{\"tebako_version\":\"0.16.17\",\"contract_era\":2,\"contract_version\":2,\"mount_root\":\"A:/t\",\"ruby_version\":\"3.3.12\",\"platform\":\"windows-ucrt64\",\"filename\":\"{exe}\",\"sha256\":\"{}\",\"image\":{{\"filename\":\"{image}\",\"sha256\":\"{}\"}}}}\n",
            sha256_file_hex(&release.join(exe)).unwrap(),
            sha256_file_hex(&release.join(image)).unwrap(),
        );
        fs::write(release.join(format!("{exe}.manifest.json")), shard).unwrap();
        (cache, dir.join("mirror"))
    }

    #[test]
    fn resolve_runtime_installs_from_the_new_era_shard() {
        // tebako#716 (era law rule 3): the release ships ONLY the new-era
        // shard spelling — the probe serves it, and the flowed asset
        // spellings land verbatim in the cache entry.
        let (cache, mirror) = shard_mirror_new_era("only");
        let r = dll_resolver(&cache, &mirror);
        let exe = "tebako-runtime-0.16.17-ruby-3.3.12-windows-ucrt64";
        let resolved = r
            .resolve_runtime("3.3.12", "windows-ucrt64", "0.16.17")
            .unwrap();
        assert_eq!(
            resolved.executable.file_name().unwrap().to_string_lossy(),
            exe,
            "the new-era exe spelling flowed verbatim from the shard"
        );
        let dir = shard_entry_dir(&cache);
        assert!(dir.join(format!("{exe}.tfs")).is_file());
        // a cache hit needs no mirror at all (a run is a run)
        fs::remove_dir_all(&mirror).unwrap();
        r.resolve_runtime("3.3.12", "windows-ucrt64", "0.16.17")
            .unwrap();
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_runtime_the_old_era_shard_serves_when_no_new_era_exists() {
        // era law rule 3's fallback leg: a release carrying ONLY the
        // immutable old-era shard spelling (every ≤ v0.16.32 line) still
        // resolves — the new-era probe misses, the old-era one serves.
        let (cache, mirror) = shard_mirror("old-era-only", false);
        let r = dll_resolver(&cache, &mirror);
        let resolved = r
            .resolve_runtime("3.3.12", "windows-ucrt64", "0.16.17")
            .unwrap();
        assert_eq!(
            resolved.executable.file_name().unwrap().to_string_lossy(),
            "tebako-runtime-0.16.17-3.3.12-windows-ucrt64"
        );
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    /// The spec 36 §6 sharded-tag mirror: the ≥ 0.17 era's GitHub release
    /// serves its assets under `v<tebako>-ruby<line>/` — NOT the flat
    /// `v<tebako>/` layout a `file://` runtime mirror stages
    /// (stage_runtime's product). `tag_dir` picks the layout the fixture
    /// serves.
    fn sharded_tag_mirror(tag: &str, tag_dir: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "tebako-resolve-sharded-tag-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("home");
        let release = dir.join("mirror").join(tag_dir);
        fs::create_dir_all(&release).unwrap();
        let exe = "tebako-runtime-0.17.0-ruby-4.0.7-macos-arm64";
        let image = "tebako-runtime-0.17.0-ruby-4.0.7-macos-arm64.tfs";
        fs::write(release.join(exe), b"fake runtime exe\n").unwrap();
        fs::write(release.join(image), b"fake env image\n").unwrap();
        let shard = format!(
            "{{\"tebako_version\":\"0.17.0\",\"contract_era\":2,\"contract_version\":2,\"mount_root\":\"/__tfs__\",\"ruby_version\":\"4.0.7\",\"platform\":\"macos-arm64\",\"filename\":\"{exe}\",\"sha256\":\"{}\",\"image\":{{\"filename\":\"{image}\",\"sha256\":\"{}\"}}}}\n",
            sha256_file_hex(&release.join(exe)).unwrap(),
            sha256_file_hex(&release.join(image)).unwrap(),
        );
        fs::write(release.join(format!("{exe}.manifest.json")), shard).unwrap();
        (cache, dir.join("mirror"))
    }

    /// tebako#678's fixture: a ≤ 0.16-era factory release whose ONLY
    /// layout is the per-line shard tag (`v<tebako>-ruby<line>/`) — no
    /// monolithic `v<tebako>/` tag exists. The assets carry the immutable
    /// old-era spellings (`tebako-runtime-<tv>-<rv>-<platform>`, spec 05
    /// §2's era law).
    fn sharded_only_legacy_mirror(tag: &str, tag_dir: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "tebako-resolve-sharded016-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("home");
        let release = dir.join("mirror").join(tag_dir);
        fs::create_dir_all(&release).unwrap();
        let exe = "tebako-runtime-0.16.30-4.0.6-linux-gnu-x86_64";
        let image = "tebako-runtime-0.16.30-4.0.6-linux-gnu-x86_64.tfs";
        fs::write(release.join(exe), b"fake runtime exe\n").unwrap();
        fs::write(release.join(image), b"fake env image\n").unwrap();
        let shard = format!(
            "{{\"tebako_version\":\"0.16.30\",\"contract_era\":2,\"contract_version\":2,\"mount_root\":\"/__tfs__\",\"ruby_version\":\"4.0.6\",\"platform\":\"linux-gnu-x86_64\",\"filename\":\"{exe}\",\"sha256\":\"{}\",\"image\":{{\"filename\":\"{image}\",\"sha256\":\"{}\"}}}}\n",
            sha256_file_hex(&release.join(exe)).unwrap(),
            sha256_file_hex(&release.join(image)).unwrap(),
        );
        fs::write(release.join(format!("{exe}.manifest.json")), shard).unwrap();
        (cache, dir.join("mirror"))
    }

    #[test]
    fn resolve_runtime_installs_from_a_sharded_only_legacy_release() {
        // tebako#678: a ≤ 0.16-era factory release may serve ONLY the
        // per-line shard tag — the monolithic probe misses (ENOENT → the
        // next candidate), the shard tag serves the old-era spellings,
        // and the asset downloads ride that same base (never a 124).
        let (cache, mirror) = sharded_only_legacy_mirror("sharded-only", "v0.16.30-ruby4.0");
        let r = dll_resolver(&cache, &mirror);
        let exe = "tebako-runtime-0.16.30-4.0.6-linux-gnu-x86_64";
        let resolved = r
            .resolve_runtime("4.0.6", "linux-gnu-x86_64", "0.16.30")
            .unwrap();
        assert_eq!(
            resolved.executable.file_name().unwrap().to_string_lossy(),
            exe,
            "the old-era exe spelling flowed verbatim from the shard"
        );
        let dir = cache
            .join("runtimes")
            .join("ruby-4.0.6-0.16.30-linux-gnu-x86_64");
        assert!(dir.join(format!("{exe}.tfs")).is_file());
        let origin = fs::read_to_string(dir.join(ORIGIN_FILE)).unwrap();
        assert!(
            origin.contains("/v0.16.30-ruby4.0/"),
            "every fetched artifact rode the shard tag: {origin}"
        );
        // a cache hit needs no mirror at all (a run is a run)
        fs::remove_dir_all(&mirror).unwrap();
        r.resolve_runtime("4.0.6", "linux-gnu-x86_64", "0.16.30")
            .unwrap();
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_runtime_installs_from_the_sharded_release_tag() {
        // tebako#716's tag grammar (spec 36 §6): the ≥ 0.17 era publishes
        // under `v<tebako>-ruby<line>` — the press-time resolver probes
        // the sharded tag first and the asset downloads ride the same
        // base (the release only serves the sharded layout).
        let (cache, mirror) = sharded_tag_mirror("sharded", "v0.17.0-ruby4.0");
        let r = dll_resolver(&cache, &mirror);
        let exe = "tebako-runtime-0.17.0-ruby-4.0.7-macos-arm64";
        let resolved = r.resolve_runtime("4.0.7", "macos-arm64", "0.17.0").unwrap();
        assert_eq!(
            resolved.executable.file_name().unwrap().to_string_lossy(),
            exe,
            "the new-era exe spelling flowed verbatim from the shard"
        );
        let dir = cache.join("runtimes").join("ruby-4.0.7-0.17.0-macos-arm64");
        assert!(dir.join(format!("{exe}.tfs")).is_file());
        let origin = fs::read_to_string(dir.join(ORIGIN_FILE)).unwrap();
        assert!(
            origin.contains("/v0.17.0-ruby4.0/"),
            "every fetched artifact rode the sharded tag: {origin}"
        );
        // a cache hit needs no mirror at all (a run is a run)
        fs::remove_dir_all(&mirror).unwrap();
        r.resolve_runtime("4.0.7", "macos-arm64", "0.17.0").unwrap();
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_runtime_the_flat_mirror_layout_still_serves_the_new_era() {
        // A `file://` runtime mirror keeps the flat `v<tebako>/` layout
        // for every era — the sharded-tag probe misses (ENOENT → try the
        // next candidate), the monolithic candidate serves.
        let (cache, mirror) = sharded_tag_mirror("flat", "v0.17.0");
        let r = dll_resolver(&cache, &mirror);
        let exe = "tebako-runtime-0.17.0-ruby-4.0.7-macos-arm64";
        let resolved = r.resolve_runtime("4.0.7", "macos-arm64", "0.17.0").unwrap();
        assert!(resolved.executable.is_file());
        assert_eq!(
            resolved.executable.file_name().unwrap().to_string_lossy(),
            exe
        );
        let dir = cache.join("runtimes").join("ruby-4.0.7-0.17.0-macos-arm64");
        let origin = fs::read_to_string(dir.join(ORIGIN_FILE)).unwrap();
        assert!(
            origin.contains("/v0.17.0/"),
            "the flat mirror served the new-era runtime: {origin}"
        );
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn release_urls_order_the_eras_and_spell_the_line() {
        let r = dll_resolver(Path::new("/unused"), Path::new("/m"));
        // the ≥ 0.17 era probes the per-platform shard tag first, the
        // per-line tag next, the monolith last
        let host_segment = tpkg::Platform::host().shard_tag_segment();
        let urls = r.release_urls("4.0.7", "0.17.0");
        assert_eq!(urls.len(), 3);
        assert!(
            urls[0].ends_with(&format!("/v0.17.0-ruby4.0-{host_segment}")),
            "{}",
            urls[0]
        );
        assert!(urls[1].ends_with("/v0.17.0-ruby4.0"), "{}", urls[1]);
        assert!(urls[2].ends_with("/v0.17.0"), "{}", urls[2]);
        // a pre-release suffix rides its numeric line
        let urls = r.release_urls("3.3.12", "0.17.0-rc1");
        assert!(
            urls[0].ends_with(&format!("/v0.17.0-rc1-ruby3.3-{host_segment}")),
            "{}",
            urls[0]
        );
        assert!(urls[1].ends_with("/v0.17.0-rc1-ruby3.3"), "{}", urls[1]);
        // the ≤ 0.16 era probes the immutable monolithic tag first
        let urls = r.release_urls("3.3.12", "0.16.32");
        assert!(urls[0].ends_with("/v0.16.32"), "{}", urls[0]);
        assert!(urls[1].ends_with("/v0.16.32-ruby3.3"), "{}", urls[1]);
        assert_eq!(urls.len(), 2);
        // the ruby line grammar
        assert_eq!(ruby_line("4.0.7"), "4.0");
        assert_eq!(ruby_line("3.3.12"), "3.3");
        assert_eq!(ruby_line("4.0"), "4.0");
        assert!(tpkg::versions::sharded_release_era("0.17.0"));
        assert!(tpkg::versions::sharded_release_era("0.17.0-rc1"));
        assert!(!tpkg::versions::sharded_release_era("0.16.32"));
    }

    #[test]
    fn resolve_runtime_without_any_index_names_every_tried_url() {
        let (cache, mirror) = shard_mirror("noindex", false);
        let release = mirror.join("v0.16.17");
        let exe = "tebako-runtime-0.16.17-3.3.12-windows-ucrt64";
        fs::remove_file(release.join(format!("{exe}.manifest.json"))).unwrap();
        let r = dll_resolver(&cache, &mirror);
        let err = r
            .resolve_runtime("3.3.12", "windows-ucrt64", "0.16.17")
            .unwrap_err();
        assert_eq!(err.code, 124);
        // the dual-era shard URLs are named first — the new-era spelling
        // (tebako#716) before the immutable old-era one — then the
        // monoliths
        let new_era = "tebako-runtime-0.16.17-ruby-3.3.12-windows-ucrt64.manifest.json";
        let old_era = "tebako-runtime-0.16.17-3.3.12-windows-ucrt64.manifest.json";
        assert!(err.message.contains(new_era), "{}", err.message);
        assert!(err.message.contains(old_era), "{}", err.message);
        assert!(
            err.message.find(new_era).unwrap() < err.message.find(old_era).unwrap(),
            "the new-era spelling probes first: {}",
            err.message
        );
        assert!(err.message.contains("manifest.json"), "{}", err.message);
        assert!(err.message.contains("SHA256SUMS.txt"), "{}", err.message);
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    // ---- spec 36: the bundle-era fetch --------------------------------

    /// sha256 of in-memory bytes (the fixture builder's pin source).
    fn sha256_bytes_hex(bytes: &[u8]) -> String {
        let mut hasher = sha2::Sha256::new();
        hasher.update(bytes);
        hex_lower(&hasher.finalize())
    }

    /// Build a fixture bundle in-test (spec 36 §2's shape): the given
    /// members in order (name, bytes, mode), then the closing
    /// SHA256SUMS (auto-computed unless `sums_override`). The mode
    /// sentinel 0o777000 writes a SYMLINK (the grammar-violation case);
    /// a name starting with '!' is written raw into the header's name
    /// field (a spelling the tar crate itself refuses, e.g. the `..`
    /// grammar violation). `raw` writes `members[0]`'s bytes without
    /// any tar/gzip framing (the undecodable-stream case).
    fn write_bundle(
        path: &Path,
        members: &[(&str, &[u8], u32)],
        sums_override: Option<&str>,
        raw: bool,
    ) {
        if raw {
            fs::write(path, members[0].1).unwrap();
            return;
        }
        let file = fs::File::create(path).unwrap();
        let gz = omnizip::archive_core::formats::gzip::GzipWriter::new(
            file,
            &omnizip::archive_core::formats::gzip::GzipOptions::default(),
        );
        let mut builder = tar::Builder::new(gz);
        let mut sums = String::new();
        for (name, bytes, mode) in members {
            if *mode == 0o777000 {
                // the symlink-member grammar violation
                let mut h = tar::Header::new_gnu();
                h.set_entry_type(tar::EntryType::Symlink);
                h.set_size(0);
                h.set_mode(0o777);
                builder.append_data(&mut h, name, std::io::empty()).unwrap();
            } else {
                let mut h = tar::Header::new_gnu();
                h.set_entry_type(tar::EntryType::Regular);
                h.set_size(bytes.len() as u64);
                h.set_mode(*mode);
                if let Some(raw_name) = name.strip_prefix('!') {
                    h.as_mut_bytes()[..raw_name.len()].copy_from_slice(raw_name.as_bytes());
                    h.set_cksum();
                    builder.append(&h, *bytes).unwrap();
                    sums.push_str(&format!("{}  {}\n", sha256_bytes_hex(bytes), raw_name));
                } else {
                    builder.append_data(&mut h, name, *bytes).unwrap();
                    sums.push_str(&format!("{}  {}\n", sha256_bytes_hex(bytes), name));
                }
            }
        }
        let sums = sums_override.map(str::to_string).unwrap_or(sums);
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Regular);
        h.set_size(sums.len() as u64);
        h.set_mode(0o444);
        builder
            .append_data(&mut h, "SHA256SUMS", sums.as_bytes())
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();
    }

    /// A scratch (cache root, release mirror) pair in the bundle era's
    /// shape (spec 36 §3): NO per-file payload assets — the shard
    /// `<stem>.manifest.json` with the additive `bundle` block, the
    /// `<stem>.tar.gz`, and its sidecar. The shard's per-member pins
    /// anchor the exe/image bytes passed in.
    #[allow(clippy::too_many_arguments)]
    fn bundle_mirror(
        tag: &str,
        exe_bytes: &[u8],
        image_bytes: &[u8],
        members: &[(&str, &[u8], u32)],
        sums_override: Option<&str>,
        raw: bool,
        pin_image_as: Option<&str>,
        with_sidecar: bool,
    ) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "tebako-resolve-bundle-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("home");
        let release = dir.join("mirror").join("v0.17.0");
        fs::create_dir_all(&release).unwrap();
        let stem = "tebako-runtime-0.17.0-3.4.2-macos-arm64";
        let image = format!("{stem}.tfs");
        let bundle = format!("{stem}.tar.gz");
        write_bundle(&release.join(&bundle), members, sums_override, raw);
        let bundle_sha = sha256_file_hex(&release.join(&bundle)).unwrap();
        if with_sidecar {
            fs::write(
                release.join(format!("{bundle}.sha256")),
                format!("{bundle_sha}  {bundle}\n"),
            )
            .unwrap();
        }
        let shard = format!(
            "{{\"tebako_version\":\"0.17.0\",\"contract_era\":2,\"contract_version\":2,\"mount_root\":\"/__tfs__\",\"ruby_version\":\"3.4.2\",\"platform\":\"macos-arm64\",\"filename\":\"{stem}\",\"sha256\":\"{}\",\"size_bytes\":{},\"image\":{{\"filename\":\"{image}\",\"sha256\":\"{}\",\"size_bytes\":{}}},\"bundle\":{{\"filename\":\"{bundle}\",\"sha256\":\"{bundle_sha}\",\"size_bytes\":{}}}}}\n",
            sha256_bytes_hex(exe_bytes),
            exe_bytes.len(),
            pin_image_as
                .map(str::to_string)
                .unwrap_or_else(|| sha256_bytes_hex(image_bytes)),
            image_bytes.len(),
            fs::metadata(release.join(&bundle)).unwrap().len(),
        );
        fs::write(release.join(format!("{stem}.manifest.json")), shard).unwrap();
        (cache, dir.join("mirror"))
    }

    fn bundle_entry_dir(cache: &Path) -> PathBuf {
        cache.join("runtimes").join("ruby-3.4.2-0.17.0-macos-arm64")
    }

    #[test]
    fn shard_bundle_block_parses() {
        let r = Resolver::new();
        let body = r#"{"tebako_version":"0.17.0","ruby_version":"3.4.2","platform":"macos-arm64","filename":"tebako-runtime-0.17.0-3.4.2-macos-arm64","sha256":"ABC","image":{"filename":"i.tfs","sha256":"DEF"},"bundle":{"filename":"tebako-runtime-0.17.0-3.4.2-macos-arm64.tar.gz","sha256":"012AB","size_bytes":46012377,"signature":{"keyid":"efc3c250f7862a48","asc":"tebako-runtime-0.17.0-3.4.2-macos-arm64.tar.gz.asc"}}}"#;
        let e = r
            .parse_shard(body, "3.4.2", "macos-arm64", "0.17.0")
            .unwrap();
        let b = e.bundle.as_ref().expect("the bundle block parses");
        assert_eq!(b.filename, "tebako-runtime-0.17.0-3.4.2-macos-arm64.tar.gz");
        assert_eq!(b.sha256, "012ab");
        assert_eq!(b.size_bytes, Some(46012377));
        let sig = b.signature.as_ref().expect("the declared signature");
        assert_eq!(sig.keyid, "efc3c250f7862a48");
        // a shard without the key is the per-file era, forever
        let body = r#"{"tebako_version":"0.17.0","ruby_version":"3.4.2","platform":"macos-arm64","filename":"tebako-runtime-0.17.0-3.4.2-macos-arm64","sha256":"ABC","image":{"filename":"i.tfs","sha256":"DEF"}}"#;
        let e = r
            .parse_shard(body, "3.4.2", "macos-arm64", "0.17.0")
            .unwrap();
        assert!(e.bundle.is_none());
        // an incomplete block is no bundle (the facet rule — never a
        // guess; the per-file path then breaks loud on a bundle-era
        // release)
        let body = r#"{"tebako_version":"0.17.0","ruby_version":"3.4.2","platform":"macos-arm64","filename":"tebako-runtime-0.17.0-3.4.2-macos-arm64","sha256":"ABC","bundle":{"filename":"b.tar.gz"}}"#;
        let e = r
            .parse_shard(body, "3.4.2", "macos-arm64", "0.17.0")
            .unwrap();
        assert!(e.bundle.is_none());
        // a torn signature block inside the bundle block is FATAL (the
        // trust-anchor rule — never a silent downgrade to unsigned)
        let body = r#"{"tebako_version":"0.17.0","ruby_version":"3.4.2","platform":"macos-arm64","filename":"tebako-runtime-0.17.0-3.4.2-macos-arm64","sha256":"ABC","bundle":{"filename":"b.tar.gz","sha256":"012AB","signature":{"keyid":"efc3c250f7862a48"}}}"#;
        let err = r
            .parse_shard(body, "3.4.2", "macos-arm64", "0.17.0")
            .unwrap_err();
        assert!(matches!(err, ParseFail::Torn(_)), "{err:?}");
    }

    #[test]
    fn resolve_runtime_bundle_era_installs_the_store_layout() {
        let exe = b"fake runtime exe\n";
        let image = b"fake env image\n";
        let stem = "tebako-runtime-0.17.0-3.4.2-macos-arm64";
        let image_name = format!("{stem}.tfs");
        let (cache, mirror) = bundle_mirror(
            "happy",
            exe,
            image,
            &[(stem, exe, 0o755), (&image_name, image, 0o444)],
            None,
            false,
            None,
            true,
        );
        let r = dll_resolver(&cache, &mirror);
        let resolved = r.resolve_runtime("3.4.2", "macos-arm64", "0.17.0").unwrap();
        let dir = bundle_entry_dir(&cache);
        // the exe landed under the shard's spelling, executable, with
        // the entry-level markers from the member pin
        assert_eq!(
            resolved.executable.file_name().unwrap().to_string_lossy(),
            stem
        );
        assert_eq!(fs::read(dir.join(stem)).unwrap(), exe);
        assert_eq!(
            fs::read_to_string(dir.join(SHA256_FILE)).unwrap(),
            format!("{}\n", sha256_bytes_hex(exe))
        );
        let origin = fs::read_to_string(dir.join(ORIGIN_FILE)).unwrap();
        assert!(
            origin.contains(&format!("/v0.17.0/{stem}.tar.gz")),
            "the bundle URL is the origin: {origin}"
        );
        // the env image read-only with its trusted markers
        let image_path = dir.join(&image_name);
        assert_eq!(fs::read(&image_path).unwrap(), image);
        assert_eq!(
            fs::read_to_string(dir.join(format!("{image_name}.sha256"))).unwrap(),
            format!("{}  {image_name}\n", sha256_bytes_hex(image))
        );
        assert!(
            dir.join(format!("{image_name}.origin")).is_file(),
            "the image origin marker landed"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                dir.join(stem).metadata().unwrap().permissions().mode() & 0o777,
                0o755
            );
            assert_eq!(
                image_path.metadata().unwrap().permissions().mode() & 0o777,
                0o444
            );
        }
        // the wrapped shard rode into the entry as the card
        let card = fs::read_to_string(dir.join("manifest.json")).unwrap();
        assert!(card.starts_with('['));
        // no per-file asset was ever fetched: the mirror carries none
        assert!(!mirror.join("v0.17.0").join(stem).exists());
        assert!(!mirror.join("v0.17.0").join(&image_name).exists());
        // a cache hit needs no mirror at all (a run is a run)
        fs::remove_dir_all(&mirror).unwrap();
        let hit = r.resolve_runtime("3.4.2", "macos-arm64", "0.17.0").unwrap();
        assert_eq!(hit.executable, resolved.executable);
        assert!(hit.image.is_some());
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    /// Every spec 36 §7 violation is the named InvalidBundle (exit 70's
    /// integrity class — the gem-table row 121) naming the member, and
    /// NOTHING was installed.
    #[test]
    fn resolve_runtime_bundle_violations_are_named() {
        let exe = b"fake runtime exe\n";
        let image = b"fake env image\n";
        let stem = "tebako-runtime-0.17.0-3.4.2-macos-arm64";
        let image_name = format!("{stem}.tfs");
        type ViolationCase<'a> = (
            &'a str,
            Vec<(&'a str, &'a [u8], u32)>,
            Option<String>,
            Option<&'a str>,
            bool,
            &'a str,
        );
        let cases: Vec<ViolationCase<'_>> = vec![
            // a symlink member
            (
                "symlink",
                vec![(stem, exe, 0o755), (&image_name, b"", 0o777000)],
                None,
                None,
                false,
                "regular files only",
            ),
            // a `..` segment
            (
                "dotdot",
                vec![(stem, exe, 0o755), ("!../evil", image, 0o444)],
                None,
                None,
                false,
                "bare relative file names",
            ),
            // a declared member absent from the bundle
            (
                "missing",
                vec![(stem, exe, 0o755)],
                None,
                None,
                false,
                "does not carry it",
            ),
            // an extra member the shard does not declare
            (
                "extra",
                vec![
                    (stem, exe, 0o755),
                    (&image_name, image, 0o444),
                    ("surprise.txt", b"surprise\n", 0o444),
                ],
                None,
                None,
                false,
                "does not declare this member",
            ),
            // a member whose bytes disagree with the shard's pin
            (
                "membersha",
                vec![(stem, exe, 0o755), (&image_name, image, 0o444)],
                None,
                Some("ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"),
                false,
                "member checksum mismatch",
            ),
            // SHA256SUMS disagreeing with the member bytes
            (
                "sums",
                vec![(stem, exe, 0o755), (&image_name, image, 0o444)],
                Some(format!(
                    "{}  {stem}\n{}  {image_name}\n",
                    sha256_bytes_hex(exe),
                    "0".repeat(64)
                )),
                None,
                false,
                "SHA256SUMS disagrees",
            ),
            // an undecodable stream
            (
                "garbage",
                vec![(stem, b"this is not a gzip stream\n", 0o755)],
                None,
                None,
                true,
                "undecodable",
            ),
        ];
        for (tag, members, sums, pin_image_as, raw, detail) in cases {
            let (cache, mirror) = bundle_mirror(
                tag,
                exe,
                image,
                &members,
                sums.as_deref(),
                raw,
                pin_image_as,
                true,
            );
            let r = dll_resolver(&cache, &mirror);
            let err = r
                .resolve_runtime("3.4.2", "macos-arm64", "0.17.0")
                .unwrap_err();
            assert_eq!(err.code, 121, "{tag}: {}", err.message);
            assert!(
                err.message.contains("invalid bundle"),
                "{tag}: {}",
                err.message
            );
            assert!(err.message.contains(detail), "{tag}: {}", err.message);
            let dir = bundle_entry_dir(&cache);
            assert!(!dir.join(stem).exists(), "{tag}: nothing was installed");
            assert!(
                !dir.join(&image_name).exists(),
                "{tag}: nothing was installed"
            );
            let _ = fs::remove_dir_all(cache.parent().unwrap());
        }
    }

    #[test]
    fn resolve_runtime_bundle_sidecar_failures_are_named() {
        let exe = b"fake runtime exe\n";
        let image = b"fake env image\n";
        let stem = "tebako-runtime-0.17.0-3.4.2-macos-arm64";
        let image_name = format!("{stem}.tfs");
        // a missing sidecar: the not-found/download class (122)
        let (cache, mirror) = bundle_mirror(
            "nosidecar",
            exe,
            image,
            &[(stem, exe, 0o755), (&image_name, image, 0o444)],
            None,
            false,
            None,
            false,
        );
        let r = dll_resolver(&cache, &mirror);
        let err = r
            .resolve_runtime("3.4.2", "macos-arm64", "0.17.0")
            .unwrap_err();
        assert_eq!(err.code, 122, "{}", err.message);
        assert!(err.message.contains(".sha256"), "{}", err.message);
        assert!(!bundle_entry_dir(&cache).join(stem).exists());
        let _ = fs::remove_dir_all(cache.parent().unwrap());

        // a sidecar disagreeing with the shard's pin: the integrity class
        let (cache, mirror) = bundle_mirror(
            "sidecarmismatch",
            exe,
            image,
            &[(stem, exe, 0o755), (&image_name, image, 0o444)],
            None,
            false,
            None,
            true,
        );
        let sidecar = mirror.join("v0.17.0").join(format!("{stem}.tar.gz.sha256"));
        fs::write(&sidecar, format!("{}  {stem}.tar.gz\n", "0".repeat(64))).unwrap();
        let r = dll_resolver(&cache, &mirror);
        let err = r
            .resolve_runtime("3.4.2", "macos-arm64", "0.17.0")
            .unwrap_err();
        assert_eq!(err.code, 121, "{}", err.message);
        assert!(err.message.contains("inconsistent"), "{}", err.message);
        assert!(!bundle_entry_dir(&cache).join(stem).exists());
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_runtime_bundle_absent_takes_the_per_file_path() {
        // the bundle-era mirror WITHOUT the bundle key in the shard:
        // today's per-file path, byte-for-byte (the keep-forever rule)
        let dir =
            std::env::temp_dir().join(format!("tebako-resolve-perfile-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("home");
        let release = dir.join("mirror").join("v0.17.0");
        fs::create_dir_all(&release).unwrap();
        let stem = "tebako-runtime-0.17.0-3.4.2-macos-arm64";
        let image = format!("{stem}.tfs");
        fs::write(release.join(stem), b"fake runtime exe\n").unwrap();
        fs::write(release.join(&image), b"fake env image\n").unwrap();
        let shard = format!(
            "{{\"tebako_version\":\"0.17.0\",\"contract_era\":2,\"contract_version\":2,\"mount_root\":\"/__tfs__\",\"ruby_version\":\"3.4.2\",\"platform\":\"macos-arm64\",\"filename\":\"{stem}\",\"sha256\":\"{}\",\"image\":{{\"filename\":\"{image}\",\"sha256\":\"{}\"}}}}\n",
            sha256_file_hex(&release.join(stem)).unwrap(),
            sha256_file_hex(&release.join(&image)).unwrap(),
        );
        fs::write(release.join(format!("{stem}.manifest.json")), shard).unwrap();
        let r = dll_resolver(&cache, &dir.join("mirror"));
        r.resolve_runtime("3.4.2", "macos-arm64", "0.17.0").unwrap();
        let entry = bundle_entry_dir(&cache);
        assert!(entry.join(stem).is_file());
        assert!(entry.join(&image).is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    // ---- spec 19 §4: the Rust bootstrap store ---------------------------

    /// A scratch (cache root, release mirror) pair in the product
    /// release's shape (finalize.sh): the tebako-bootstrap asset plus
    /// both index files — manifest.json's top-level `assets` IS the
    /// bootstrap set (a `tools` entry rides along and must not leak in)
    /// and SHA256SUMS carries every tool's lines. `tamper` poisons the
    /// declared sha.
    fn boot_mirror(tag: &str, tamper: bool) -> (PathBuf, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("tebako-resolve-boot-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("home");
        let release = dir.join("mirror").join("v0.1.8");
        fs::create_dir_all(&release).unwrap();
        let asset = "tebako-bootstrap-0.1.8-macos-arm64";
        fs::write(release.join(asset), b"fake rust bootstrap\n").unwrap();
        let declared = if tamper {
            "f".repeat(64)
        } else {
            sha256_file_hex(&release.join(asset)).unwrap()
        };
        let manifest = format!(
            r#"{{"name":"tebako-rs","version":"0.1.8","assets":[{{"platform":"macos-arm64","file":"{asset}","sha256":"{declared}","size_bytes":19}}],"tools":{{"tfs":[{{"platform":"macos-arm64","file":"tfs-0.1.8-macos-arm64","sha256":"{}","size_bytes":5}}]}}}}"#,
            "0".repeat(64)
        );
        fs::write(release.join("manifest.json"), manifest).unwrap();
        let sums = format!(
            "{declared}  {asset}\n{}  tfs-0.1.8-macos-arm64\n{}  tebako-0.1.8-macos-arm64\n{}  tebako-bootstrap-0.1.7-macos-arm64\n{}  link-unit-0.1.8-macos-arm64.tar.gz\n",
            "0".repeat(64),
            "1".repeat(64),
            "2".repeat(64),
            "3".repeat(64)
        );
        fs::write(release.join("SHA256SUMS"), sums).unwrap();
        (cache, dir.join("mirror"))
    }

    fn boot_resolver(cache: &Path, mirror: &Path, offline: bool) -> BootstrapResolver {
        BootstrapResolver {
            cache_root: cache.to_path_buf(),
            mirror: tebako_http::file_url(mirror),
            version: "0.1.8".to_string(),
            offline,
            lock_timeout: LOCK_TIMEOUT,
        }
    }

    fn boot_entry_dir(cache: &Path) -> PathBuf {
        cache.join("bootstraps").join("0.1.8-macos-arm64")
    }

    #[test]
    fn bootstrap_manifest_object_parses_the_assets_array() {
        let (cache, mirror) = boot_mirror("parse-manifest", false);
        let r = boot_resolver(&cache, &mirror, false);
        let body = fs::read_to_string(mirror.join("v0.1.8").join("manifest.json")).unwrap();
        let entries = r.parse_manifest(&body).unwrap();
        assert_eq!(entries.len(), 1, "the tools map never leaks in");
        assert_eq!(entries[0].platform, "macos-arm64");
        assert_eq!(entries[0].filename, "tebako-bootstrap-0.1.8-macos-arm64");
        // the array shape is mandatory — an object manifest is unusable
        let err = r.parse_manifest("[{\"platform\":\"x\"}]").unwrap_err();
        assert!(matches!(err, FetchError::IndexUnavailable(_)));
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn bootstrap_sha256sums_keeps_only_the_versioned_bootstrap_lines() {
        let (cache, mirror) = boot_mirror("parse-sums", false);
        let r = boot_resolver(&cache, &mirror, false);
        let body = fs::read_to_string(mirror.join("v0.1.8").join("SHA256SUMS")).unwrap();
        let entries = r.parse_sha256sums(&body);
        // tfs-/tebako-/link-unit- lines and the OTHER version's bootstrap
        // line are all filtered out
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].platform, "macos-arm64");
        assert_eq!(entries[0].filename, "tebako-bootstrap-0.1.8-macos-arm64");
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_bootstrap_installs_from_the_manifest_with_markers() {
        let (cache, mirror) = boot_mirror("install", false);
        let r = boot_resolver(&cache, &mirror, false);
        let path = r.resolve("macos-arm64").unwrap();
        let dir = boot_entry_dir(&cache);
        assert_eq!(path, dir.join("tebako-bootstrap-0.1.8-macos-arm64"));
        assert!(path.is_file());
        assert_eq!(
            fs::read_to_string(dir.join("sha256")).unwrap(),
            format!("{}\n", sha256_file_hex(&path).unwrap())
        );
        assert_eq!(
            fs::read_to_string(dir.join("origin")).unwrap(),
            format!(
                "{}/v0.1.8/tebako-bootstrap-0.1.8-macos-arm64\n",
                tebako_http::file_url(&mirror)
            )
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o755);
        }
        // a cache hit needs no mirror at all (a run is a run, offline-safe)
        fs::remove_dir_all(&mirror).unwrap();
        let offline_hit = boot_resolver(&cache, &mirror, true);
        assert_eq!(offline_hit.resolve("macos-arm64").unwrap(), path);
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_bootstrap_falls_back_to_sha256sums() {
        let (cache, mirror) = boot_mirror("sums", false);
        fs::remove_file(mirror.join("v0.1.8").join("manifest.json")).unwrap();
        let r = boot_resolver(&cache, &mirror, false);
        let path = r.resolve("macos-arm64").unwrap();
        assert!(path.is_file());
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_bootstrap_fetches_the_stack_sbom_asset_sha_pinned() {
        let (cache, mirror) = boot_mirror("stack-sbom", false);
        let release = mirror.join("v0.1.8");
        let name = "tebako-0.1.8-stack-macos-arm64.cdx.json";
        let body = "{\"bomFormat\":\"CycloneDX\"}\n";
        fs::write(release.join(name), body).unwrap();
        let sha = sha256_file_hex(&release.join(name)).unwrap();
        fs::write(
            release.join(format!("{name}.sha256")),
            format!("{sha}  {name}\n"),
        )
        .unwrap();
        let r = boot_resolver(&cache, &mirror, false);
        let binary = r.resolve("macos-arm64").unwrap();
        assert!(binary.is_file());
        let dir = boot_entry_dir(&cache);
        assert_eq!(r.stack_sbom_path("macos-arm64"), dir.join(name));
        assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), body);
        assert_eq!(
            fs::read_to_string(dir.join(format!("{name}.sha256"))).unwrap(),
            format!("{sha}  {name}\n")
        );
        // a cached entry resolves offline without the mirror
        fs::remove_dir_all(&mirror).unwrap();
        let offline_hit = boot_resolver(&cache, &mirror, true);
        assert_eq!(offline_hit.resolve("macos-arm64").unwrap(), binary);
        assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), body);
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_bootstrap_keeps_going_when_the_release_has_no_stack_sbom() {
        // an older release publishes no stack SBOM: the press keeps the
        // pre-existing fallback and the bootstrap resolves unchanged
        let (cache, mirror) = boot_mirror("no-stack-sbom", false);
        let r = boot_resolver(&cache, &mirror, false);
        let path = r.resolve("macos-arm64").unwrap();
        assert!(path.is_file());
        assert!(!r.stack_sbom_path("macos-arm64").exists());
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn a_stack_sbom_whose_pin_disagrees_is_refused_by_name() {
        let (cache, mirror) = boot_mirror("bad-stack-sbom", false);
        let release = mirror.join("v0.1.8");
        let name = "tebako-0.1.8-stack-macos-arm64.cdx.json";
        fs::write(release.join(name), b"tampered stack document").unwrap();
        fs::write(
            release.join(format!("{name}.sha256")),
            format!("{}  {name}\n", "0".repeat(64)),
        )
        .unwrap();
        let r = boot_resolver(&cache, &mirror, false);
        let err = r.resolve("macos-arm64").unwrap_err();
        assert_eq!(err.code, 139);
        assert!(err.message.contains(name), "{}", err.message);
        assert!(err.message.contains("download deleted"), "{}", err.message);
        assert!(!r.stack_sbom_path("macos-arm64").exists());
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_bootstrap_wrong_sha_is_a_named_error() {
        let (cache, mirror) = boot_mirror("badsha", true);
        let r = boot_resolver(&cache, &mirror, false);
        let err = r.resolve("macos-arm64").unwrap_err();
        assert_eq!(err.code, 139);
        assert!(err.message.contains("download deleted"), "{}", err.message);
        assert!(!boot_entry_dir(&cache)
            .join("tebako-bootstrap-0.1.8-macos-arm64")
            .exists());
        assert!(
            !fs::read_dir(cache.join(TMP_DIR))
                .unwrap()
                .filter_map(|e| e.ok())
                .any(|e| e.file_name().to_string_lossy().contains("tebako-bootstrap")),
            "the failed download was deleted"
        );
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_bootstrap_offline_miss_is_a_named_error() {
        let (cache, mirror) = boot_mirror("offline", false);
        let r = boot_resolver(&cache, &mirror, true);
        let err = r.resolve("macos-arm64").unwrap_err();
        assert_eq!(err.code, 138);
        assert!(err.message.contains("not cached"), "{}", err.message);
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_bootstrap_unknown_platform_is_a_named_error() {
        let (cache, mirror) = boot_mirror("noplatform", false);
        let r = boot_resolver(&cache, &mirror, false);
        let err = r.resolve("plan9-s390x").unwrap_err();
        assert_eq!(err.code, 137);
        assert!(
            err.message.contains("macos-arm64"),
            "the available list is named: {}",
            err.message
        );
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_bootstrap_without_an_index_is_a_named_error() {
        let (cache, mirror) = boot_mirror("noindex", false);
        let release = mirror.join("v0.1.8");
        fs::remove_file(release.join("manifest.json")).unwrap();
        fs::remove_file(release.join("SHA256SUMS")).unwrap();
        let r = boot_resolver(&cache, &mirror, false);
        let err = r.resolve("macos-arm64").unwrap_err();
        assert_eq!(err.code, 141);
        assert!(
            err.message.contains("no usable bootstrap index"),
            "{}",
            err.message
        );
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    // ---- tebako#493: the sidecar-era index (sidecar-first) --------------

    #[test]
    fn sidecar_parses_one_coreutils_line() {
        let r = BootstrapResolver {
            cache_root: PathBuf::new(),
            mirror: String::new(),
            version: "0.1.8".to_string(),
            offline: false,
            lock_timeout: LOCK_TIMEOUT,
        };
        let e = r
            .parse_sidecar(
                "ABC123  tebako-bootstrap-0.1.8-macos-arm64\n",
                "macos-arm64",
            )
            .unwrap();
        assert_eq!(e.filename, "tebako-bootstrap-0.1.8-macos-arm64");
        assert_eq!(e.sha256, "abc123");
        assert_eq!(e.platform, "macos-arm64");
        // a `*` prefix rides along (coreutils binary marker)
        let e = r
            .parse_sidecar(
                "abc123  *tebako-bootstrap-0.1.8-macos-arm64\n",
                "macos-arm64",
            )
            .unwrap();
        assert_eq!(e.filename, "tebako-bootstrap-0.1.8-macos-arm64");
        // the .exe spelling validates against the windows platform
        let e = r
            .parse_sidecar(
                "abc  tebako-bootstrap-0.1.8-windows-ucrt64.exe\n",
                "windows-ucrt64",
            )
            .unwrap();
        assert_eq!(e.filename, "tebako-bootstrap-0.1.8-windows-ucrt64.exe");
        // a different asset or platform cannot serve the request
        for body in [
            "abc  tebako-bootstrap-0.1.8-linux-gnu-x86_64\n",
            "abc  tfs-0.1.8-macos-arm64\n",
            "abc  tebako-bootstrap-0.1.7-macos-arm64\n",
            "garbage\n",
            "abc  tebako-bootstrap-0.1.8-macos-arm64\ndef  tebako-bootstrap-0.1.8-macos-arm64\n",
            "\n",
        ] {
            assert!(
                matches!(
                    r.parse_sidecar(body, "macos-arm64"),
                    Err(FetchError::IndexUnavailable(_))
                ),
                "{body:?}"
            );
        }
    }

    /// Write the per-asset sidecar into a boot_mirror release (the
    /// finalize.sh shape: `"<sha>  <asset>\n"`).
    fn write_sidecar(release: &Path, asset: &str) {
        let sha = sha256_file_hex(&release.join(asset)).unwrap();
        fs::write(
            release.join(format!("{asset}.sha256")),
            format!("{sha}  {asset}\n"),
        )
        .unwrap();
    }

    #[test]
    fn resolve_bootstrap_installs_from_the_sidecar_without_a_monolith() {
        let (cache, mirror) = boot_mirror("sidecar-only", false);
        let release = mirror.join("v0.1.8");
        fs::remove_file(release.join("manifest.json")).unwrap();
        fs::remove_file(release.join("SHA256SUMS")).unwrap();
        write_sidecar(&release, "tebako-bootstrap-0.1.8-macos-arm64");
        let r = boot_resolver(&cache, &mirror, false);
        let path = r.resolve("macos-arm64").unwrap();
        assert!(path.is_file());
        assert_eq!(
            fs::read_to_string(boot_entry_dir(&cache).join("sha256")).unwrap(),
            format!("{}\n", sha256_file_hex(&path).unwrap())
        );
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_bootstrap_the_sidecar_wins_over_a_tampered_monolith() {
        // boot_mirror(tamper=true) poisons the monoliths' declared sha —
        // the sidecar is read FIRST, so the honest sha gates
        let (cache, mirror) = boot_mirror("sidecar-precedence", true);
        write_sidecar(&mirror.join("v0.1.8"), "tebako-bootstrap-0.1.8-macos-arm64");
        let r = boot_resolver(&cache, &mirror, false);
        let path = r.resolve("macos-arm64").unwrap();
        assert!(path.is_file());
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_bootstrap_a_mismatched_sidecar_falls_through_to_the_monolith() {
        let (cache, mirror) = boot_mirror("sidecar-mismatch", false);
        let release = mirror.join("v0.1.8");
        // the sidecar names a DIFFERENT platform's asset
        fs::write(
            release.join("tebako-bootstrap-0.1.8-macos-arm64.sha256"),
            format!(
                "{}  tebako-bootstrap-0.1.8-linux-gnu-x86_64\n",
                "0".repeat(64)
            ),
        )
        .unwrap();
        let r = boot_resolver(&cache, &mirror, false);
        let path = r.resolve("macos-arm64").unwrap();
        assert!(path.is_file());
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    // ---- tebako#1466: the wasi-wasm32 bootstrap asset ---------------

    /// A release mirror in the sidecar-era product shape carrying ONLY
    /// the wasi-wasm32 bootstrap module + its per-asset sidecar (the
    /// `tebako-bootstrap-<ver>-wasi-wasm32` spelling `tebako press
    /// --platform wasm32-wasi` resolves). No monolith: a release with
    /// the asset publishes the sidecar, and nothing else.
    fn wasi_boot_mirror(tag: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "tebako-resolve-boot-wasi-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("home");
        let release = dir.join("mirror").join("v0.1.8");
        fs::create_dir_all(&release).unwrap();
        let asset = "tebako-bootstrap-0.1.8-wasi-wasm32";
        fs::write(
            release.join(asset),
            b"\0asm\x01\x00\x00\x00 fake wasm bootstrap module\n",
        )
        .unwrap();
        write_sidecar(&release, asset);
        (cache, dir.join("mirror"))
    }

    #[test]
    fn resolve_bootstrap_installs_the_wasi_wasm32_asset_from_its_sidecar() {
        // tebako#1466: a release carrying the portable wasi bootstrap
        // module under the `wasi-wasm32` release-asset spelling resolves
        // — the asset name, its sidecar and the store entry carry the
        // spelling, and the wasi module gets no `.exe` suffix.
        let (cache, mirror) = wasi_boot_mirror("sidecar");
        let r = boot_resolver(&cache, &mirror, false);
        let path = r.resolve("wasi-wasm32").unwrap();
        let dir = cache.join("bootstraps").join("0.1.8-wasi-wasm32");
        assert_eq!(path, dir.join("tebako-bootstrap-0.1.8-wasi-wasm32"));
        assert!(path.is_file());
        assert_eq!(
            fs::read_to_string(dir.join("sha256")).unwrap(),
            format!("{}\n", sha256_file_hex(&path).unwrap())
        );
        assert_eq!(
            fs::read_to_string(dir.join("origin")).unwrap(),
            format!(
                "{}/v0.1.8/tebako-bootstrap-0.1.8-wasi-wasm32\n",
                tebako_http::file_url(&mirror)
            )
        );
        // a cache hit needs no mirror at all (a run is a run, offline-safe)
        fs::remove_dir_all(&mirror).unwrap();
        let offline_hit = boot_resolver(&cache, &mirror, true);
        assert_eq!(offline_hit.resolve("wasi-wasm32").unwrap(), path);
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn resolve_bootstrap_absent_wasi_asset_is_the_named_141_refusal() {
        // The sidecar-era release without the wasi-wasm32 asset (the
        // published v2.8.114 shape the issue names): no sidecar, no
        // monoliths — the named 141 refusal, whose tried list names the
        // exact sidecar URL `tebako press --platform wasm32-wasi` wants.
        let dir = std::env::temp_dir().join(format!(
            "tebako-resolve-boot-wasi-absent-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("home");
        let release = dir.join("mirror").join("v0.1.8");
        fs::create_dir_all(&release).unwrap();
        // the macos asset IS published — the wasi one is not
        fs::write(
            release.join("tebako-bootstrap-0.1.8-macos-arm64"),
            b"fake rust bootstrap\n",
        )
        .unwrap();
        write_sidecar(&release, "tebako-bootstrap-0.1.8-macos-arm64");
        let mirror = dir.join("mirror");
        let r = boot_resolver(&cache, &mirror, false);
        let err = r.resolve("wasi-wasm32").unwrap_err();
        assert_eq!(err.code, 141, "{}", err.message);
        assert!(
            err.message.contains("no usable bootstrap index"),
            "{}",
            err.message
        );
        assert!(
            err.message
                .contains("tebako-bootstrap-0.1.8-wasi-wasm32.sha256"),
            "the tried list names the wasi spelling: {}",
            err.message
        );
        assert!(!cache
            .join("bootstraps")
            .join("0.1.8-wasi-wasm32")
            .join("tebako-bootstrap-0.1.8-wasi-wasm32")
            .exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_bootstrap_a_monolith_without_the_wasi_asset_is_the_named_137_refusal() {
        // A legacy-monolith mirror (pre-sidecar release): the index
        // parses, but no entry carries the wasi-wasm32 spelling — the
        // named 137 refusal lists the platforms the release does carry.
        let (cache, mirror) = boot_mirror("wasi-absent-monolith", false);
        let r = boot_resolver(&cache, &mirror, false);
        let err = r.resolve("wasi-wasm32").unwrap_err();
        assert_eq!(err.code, 137, "{}", err.message);
        assert!(
            err.message
                .contains("no tebako-bootstrap asset for wasi-wasm32"),
            "{}",
            err.message
        );
        assert!(err.message.contains("macos-arm64"), "{}", err.message);
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    // ---- G1: the signed runtime fetch (spec 09 §4/§5) -------

    /// Retrieval-triggering tests point the trust-anchor channel at an
    /// empty LOCAL directory (never the network) for the guard's
    /// lifetime; the process-global env is serialized on the lock and
    /// restored on drop.
    static ANCHOR_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct AnchorEnv(Option<String>);

    fn anchor_guard(dir: &Path) -> (std::sync::MutexGuard<'static, ()>, AnchorEnv) {
        let guard = ANCHOR_ENV_LOCK.lock().unwrap();
        let old = std::env::var("TEBAKO_ANCHOR_BASE").ok();
        std::env::set_var("TEBAKO_ANCHOR_BASE", tebako_http::file_url(dir));
        (guard, AnchorEnv(old))
    }

    impl Drop for AnchorEnv {
        fn drop(&mut self) {
            match &self.0 {
                Some(v) => std::env::set_var("TEBAKO_ANCHOR_BASE", v),
                None => std::env::remove_var("TEBAKO_ANCHOR_BASE"),
            }
        }
    }

    const G1_TAG: &str = "0.16.30";
    const G1_RUBY: &str = "3.3.12";
    const G1_PLATFORM: &str = "macos-arm64";

    /// The old-era (pre-tebako#716, engine-less) exe spelling — the
    /// immutable shape every ≤ v0.16.32 release line keeps forever (era
    /// law rule 2); the G1 fixtures stage it deliberately.
    fn g1_exe() -> String {
        format!("tebako-runtime-{G1_TAG}-{G1_RUBY}-{G1_PLATFORM}")
    }

    /// The new-era spelling beside it (tebako#716: the engine segment
    /// rides between the tebako line and the language version).
    fn g1_exe_new_era() -> String {
        format!("tebako-runtime-{G1_TAG}-ruby-{G1_RUBY}-{G1_PLATFORM}")
    }

    fn g1_image() -> String {
        format!("{}.tfs", g1_exe())
    }

    fn g1_dll() -> String {
        format!("{}.dll", g1_exe())
    }

    fn g1_entry_dir(cache: &Path) -> PathBuf {
        cache
            .join("runtimes")
            .join(format!("ruby-{G1_RUBY}-{G1_TAG}-{G1_PLATFORM}"))
    }

    fn g1_journal(cache: &Path) -> String {
        fs::read_to_string(cache.join("journal.log")).unwrap_or_default()
    }

    /// A scratch (cache root, release mirror, press key) triple: the
    /// exe/image/dll assets at v0.16.30 and a fresh press-local key that
    /// is NOT yet in the cache's trusted keyring — each test composes
    /// its own trust shape.
    fn g1_mirror(tag: &str) -> (PathBuf, PathBuf, tebako_signer::PressKey) {
        let dir =
            std::env::temp_dir().join(format!("tebako-resolve-g1-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("home");
        let release = dir.join("mirror").join(format!("v{G1_TAG}"));
        fs::create_dir_all(&release).unwrap();
        let key = tebako_signer::press_local_key(&dir.join("press")).unwrap();
        fs::write(release.join(g1_exe()), b"fake runtime exe\n").unwrap();
        fs::write(release.join(g1_image()), b"fake env image\n").unwrap();
        fs::write(release.join(g1_dll()), b"fake ruby dll\n").unwrap();
        (cache, dir.join("mirror"), key)
    }

    /// Write one detached `.asc` sibling for a release asset, signed by
    /// `key` over the asset's CURRENT bytes.
    fn g1_sign_file(release: &Path, key: &tebako_signer::PressKey, name: &str) {
        let bytes = fs::read(release.join(name)).unwrap();
        let asc = tebako_signer::sign_detached(&bytes, &key.secret_key, &key.fingerprint).unwrap();
        fs::write(release.join(format!("{name}.asc")), asc).unwrap();
    }

    /// Write the release's era-2 manifest.json (the contract set +
    /// exe/image/dll facets). `signed` attaches the declared `signature:`
    /// blocks (spec 13 §2a — entry + image + dll) and writes every
    /// `<asset>.asc` sibling, all by `key`.
    fn g1_write_manifest(release: &Path, key: &tebako_signer::PressKey, signed: bool) {
        let keyid = hex_lower(&key.keyid);
        let block = |name: &str| -> String {
            if !signed {
                return String::new();
            }
            g1_sign_file(release, key, name);
            format!(r#","signature":{{"keyid":"{keyid}","asc":"{name}.asc"}}"#)
        };
        let manifest = format!(
            r#"[{{"tebako_version":"{G1_TAG}","contract_era":2,"contract_version":2,"mount_root":"/__tfs__","ruby_version":"{G1_RUBY}","platform":"{G1_PLATFORM}","filename":"{}","sha256":"{}"{},"image":{{"filename":"{}","sha256":"{}"{}}},"dll":{{"filename":"{}","install_as":"libruby-x.dll","sha256":"{}"{}}}}}]"#,
            g1_exe(),
            sha256_file_hex(&release.join(g1_exe())).unwrap(),
            block(&g1_exe()),
            g1_image(),
            sha256_file_hex(&release.join(g1_image())).unwrap(),
            block(&g1_image()),
            g1_dll(),
            sha256_file_hex(&release.join(g1_dll())).unwrap(),
            block(&g1_dll()),
        );
        fs::write(release.join("manifest.json"), manifest).unwrap();
    }

    #[test]
    fn g1_signed_release_verifies_and_journals_every_signer() {
        let (cache, mirror, key) = g1_mirror("happy");
        let release = mirror.join(format!("v{G1_TAG}"));
        g1_write_manifest(&release, &key, true);
        g1_sign_file(&release, &key, "manifest.json");
        tebako_signer::register_trusted(&cache, &key.public_key).unwrap();
        let r = dll_resolver(&cache, &mirror);
        let resolved = r.resolve_runtime(G1_RUBY, G1_PLATFORM, G1_TAG).unwrap();
        assert!(resolved.executable.is_file());
        let dir = g1_entry_dir(&cache);
        assert!(dir.join(g1_image()).is_file());
        assert!(dir.join("libruby-x.dll").is_file());
        let journal = g1_journal(&cache);
        let keyid = hex_lower(&key.keyid);
        assert!(
            journal.contains(&format!(
                "event=runtime-index-verified form=manifest.json signer={keyid}"
            )),
            "{journal}"
        );
        assert!(
            journal.contains(&format!(
                "event=runtime-fetch-verified runtime_ref=ruby@{G1_RUBY} (tebako {G1_TAG}, {G1_PLATFORM})"
            )),
            "{journal}"
        );
        assert!(journal.contains(&format!("signer={keyid}")), "{journal}");
        assert!(!journal.contains("unsigned-runtime-fetch"), "{journal}");
        // a cache hit re-resolves without the mirror (a run is a run)
        fs::remove_dir_all(&mirror).unwrap();
        r.resolve_runtime(G1_RUBY, G1_PLATFORM, G1_TAG).unwrap();
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn g1_a_signed_new_era_shard_is_the_consumed_form() {
        // tebako#716 (era law rule 3): the trust scan probes the shard's
        // NEW-era spelling first — a release carrying ONLY the signed
        // new-era shard (no monoliths, no old-era shard) verifies through
        // it, and the flowed new-era asset spellings land verbatim.
        let (cache, mirror, key) = g1_mirror("new-era-shard");
        let release = mirror.join(format!("v{G1_TAG}"));
        let exe = g1_exe_new_era();
        let image = format!("{exe}.tfs");
        fs::rename(release.join(g1_exe()), release.join(&exe)).unwrap();
        fs::rename(release.join(g1_image()), release.join(&image)).unwrap();
        let shard = format!(
            r#"{{"tebako_version":"{G1_TAG}","contract_era":2,"contract_version":2,"mount_root":"/__tfs__","ruby_version":"{G1_RUBY}","platform":"{G1_PLATFORM}","filename":"{exe}","sha256":"{}","image":{{"filename":"{image}","sha256":"{}"}}}}"#,
            sha256_file_hex(&release.join(&exe)).unwrap(),
            sha256_file_hex(&release.join(&image)).unwrap(),
        );
        let shard_name = format!("{exe}.manifest.json");
        fs::write(release.join(&shard_name), &shard).unwrap();
        g1_sign_file(&release, &key, &shard_name);
        tebako_signer::register_trusted(&cache, &key.public_key).unwrap();
        let r = dll_resolver(&cache, &mirror);
        let resolved = r.resolve_runtime(G1_RUBY, G1_PLATFORM, G1_TAG).unwrap();
        assert_eq!(
            resolved.executable.file_name().unwrap().to_string_lossy(),
            exe,
            "the new-era exe spelling flowed verbatim from the shard"
        );
        assert!(g1_entry_dir(&cache).join(&image).is_file());
        let journal = g1_journal(&cache);
        let keyid = hex_lower(&key.keyid);
        assert!(
            journal.contains(&format!(
                "event=runtime-index-verified form={shard_name} signer={keyid}"
            )),
            "{journal}"
        );
        assert!(!journal.contains("unsigned-runtime-fetch"), "{journal}");
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn g1_untrusted_index_signer_is_a_named_72() {
        let (cache, mirror, key) = g1_mirror("untrusted");
        let release = mirror.join(format!("v{G1_TAG}"));
        g1_write_manifest(&release, &key, true);
        g1_sign_file(&release, &key, "manifest.json");
        // the signing key is NOT registered — nothing trusts it. The
        // spec 09 §10 ceremony looks it up on the trust-anchor channel
        // first — here an empty LOCAL anchor (never the network), so the
        // refusal is the named key-retrieval failure (72).
        let anchor = cache.parent().unwrap().join("anchor");
        fs::create_dir_all(&anchor).unwrap();
        let _guard = anchor_guard(&anchor);
        let r = dll_resolver(&cache, &mirror);
        let err = r.resolve_runtime(G1_RUBY, G1_PLATFORM, G1_TAG).unwrap_err();
        assert_eq!(err.code, 72);
        assert!(
            err.message.contains("trust-anchor channel"),
            "the retrieval failure names the channel: {}",
            err.message
        );
        assert!(
            err.message.contains(&hex_lower(&key.keyid)),
            "the untrusted signer is named: {}",
            err.message
        );
        assert!(
            err.message.contains("tebako keys import"),
            "the manual path is named: {}",
            err.message
        );
        let journal = g1_journal(&cache);
        assert!(
            journal.contains("event=key-retrieval-failed"),
            "the failed retrieval is journaled: {journal}"
        );
        assert!(!g1_entry_dir(&cache).join(g1_exe()).exists());
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn g1_tampered_exe_fails_the_signature_before_the_sha() {
        let (cache, mirror, key) = g1_mirror("tampered-exe");
        let release = mirror.join(format!("v{G1_TAG}"));
        g1_write_manifest(&release, &key, true);
        g1_sign_file(&release, &key, "manifest.json");
        tebako_signer::register_trusted(&cache, &key.public_key).unwrap();
        // tamper the exe AFTER its .asc was written — the manifest's
        // declared sha now also mismatches, but the signature check runs
        // FIRST (spec 09 §4)
        fs::write(release.join(g1_exe()), b"evil exe\n").unwrap();
        let r = dll_resolver(&cache, &mirror);
        let err = r.resolve_runtime(G1_RUBY, G1_PLATFORM, G1_TAG).unwrap_err();
        assert_eq!(err.code, 71);
        assert!(err.message.contains("does not verify"), "{}", err.message);
        assert!(!g1_entry_dir(&cache).join(g1_exe()).exists());
        let journal = g1_journal(&cache);
        assert!(!journal.contains("runtime-fetch-verified"), "{journal}");
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn g1_a_declared_signature_whose_asc_is_missing_is_a_named_71() {
        let (cache, mirror, key) = g1_mirror("missing-asc");
        let release = mirror.join(format!("v{G1_TAG}"));
        g1_write_manifest(&release, &key, true);
        g1_sign_file(&release, &key, "manifest.json");
        tebako_signer::register_trusted(&cache, &key.public_key).unwrap();
        // the exe's declared .asc vanishes from the release
        fs::remove_file(release.join(format!("{}.asc", g1_exe()))).unwrap();
        let r = dll_resolver(&cache, &mirror);
        let err = r.resolve_runtime(G1_RUBY, G1_PLATFORM, G1_TAG).unwrap_err();
        assert_eq!(err.code, 71);
        assert!(err.message.contains("did not fetch"), "{}", err.message);
        assert!(
            err.message.contains(&format!("{}.asc", g1_exe())),
            "the missing asset is named: {}",
            err.message
        );
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn g1_a_changed_signer_key_is_a_named_72() {
        let (cache, mirror, key) = g1_mirror("key-pin");
        let release = mirror.join(format!("v{G1_TAG}"));
        g1_write_manifest(&release, &key, true);
        tebako_signer::register_trusted(&cache, &key.public_key).unwrap();
        // the manifest's pin no longer names the signing key (the index
        // itself is honestly re-signed — the LIE is inside the card)
        let manifest_path = release.join("manifest.json");
        let pinned = fs::read_to_string(&manifest_path)
            .unwrap()
            .replace(&hex_lower(&key.keyid), &"0".repeat(16));
        fs::write(&manifest_path, pinned).unwrap();
        g1_sign_file(&release, &key, "manifest.json");
        let r = dll_resolver(&cache, &mirror);
        let err = r.resolve_runtime(G1_RUBY, G1_PLATFORM, G1_TAG).unwrap_err();
        assert_eq!(err.code, 72);
        assert!(
            err.message.contains("the signer key changed"),
            "{}",
            err.message
        );
        assert!(!g1_entry_dir(&cache).join(g1_exe()).exists());
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn g1_an_unsigned_release_installs_loudly() {
        let (cache, mirror, _key) = g1_mirror("unsigned");
        let release = mirror.join(format!("v{G1_TAG}"));
        // no signature blocks, no .asc siblings — the pre-signing shape
        g1_write_manifest(&release, &_key, false);
        let r = dll_resolver(&cache, &mirror);
        let resolved = r.resolve_runtime(G1_RUBY, G1_PLATFORM, G1_TAG).unwrap();
        assert!(resolved.executable.is_file());
        let journal = g1_journal(&cache);
        assert!(
            journal.contains(&format!(
                "event=unsigned-runtime-fetch runtime_ref=ruby@{G1_RUBY} (tebako {G1_TAG}, {G1_PLATFORM})"
            )),
            "{journal}"
        );
        assert!(!journal.contains("runtime-fetch-verified"), "{journal}");
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn g1_unsigned_gate_matrix() {
        let dir =
            std::env::temp_dir().join(format!("tebako-resolve-g1-gate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let r = Resolver {
            cache_root: dir.join("home"),
            mirror: "file:///nowhere".to_string(),
            lock_timeout: LOCK_TIMEOUT,
        };
        // a declared signature counts as signed coverage, always
        r.unsigned_gate("ruby@x", true, true).unwrap();
        r.unsigned_gate("ruby@x", true, false).unwrap();
        // unsigned + not required: a loud pass (stderr + the journal)
        r.unsigned_gate("ruby@x", false, false).unwrap();
        let journal = g1_journal(&r.cache_root);
        assert!(
            journal.contains("event=unsigned-runtime-fetch runtime_ref=ruby@x"),
            "{journal}"
        );
        // unsigned + TEBAKO_REQUIRE_SIGNED: refused before any download
        let err = r.unsigned_gate("ruby@x", false, true).unwrap_err();
        assert_eq!(err.code, 71);
        assert!(
            err.message.contains("TEBAKO_REQUIRE_SIGNED=1"),
            "{}",
            err.message
        );
        assert!(
            err.message.contains("nothing was cached"),
            "{}",
            err.message
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn g1_a_tampered_index_is_a_named_71() {
        let (cache, mirror, key) = g1_mirror("tampered-index");
        let release = mirror.join(format!("v{G1_TAG}"));
        g1_write_manifest(&release, &key, true);
        g1_sign_file(&release, &key, "manifest.json");
        tebako_signer::register_trusted(&cache, &key.public_key).unwrap();
        // tamper the index AFTER its .asc was written
        let manifest_path = release.join("manifest.json");
        let body = fs::read_to_string(&manifest_path)
            .unwrap()
            .replace("3.3.12", "3.3.99");
        fs::write(&manifest_path, body).unwrap();
        let r = dll_resolver(&cache, &mirror);
        let err = r.resolve_runtime(G1_RUBY, G1_PLATFORM, G1_TAG).unwrap_err();
        assert_eq!(err.code, 71);
        assert!(err.message.contains("does not verify"), "{}", err.message);
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn g1_a_verified_form_beats_an_unsigned_one_regardless_of_preference() {
        let (cache, mirror, key) = g1_mirror("verified-wins");
        let release = mirror.join(format!("v{G1_TAG}"));
        g1_write_manifest(&release, &key, true);
        g1_sign_file(&release, &key, "manifest.json");
        tebako_signer::register_trusted(&cache, &key.public_key).unwrap();
        // the shard (the preference-1 form) is UNSIGNED and POISONED —
        // its image sha would fail the install with 121 if it were read
        let shard = format!(
            r#"{{"tebako_version":"{G1_TAG}","contract_era":2,"contract_version":2,"mount_root":"/__tfs__","ruby_version":"{G1_RUBY}","platform":"{G1_PLATFORM}","filename":"{}","sha256":"{}","image":{{"filename":"{}","sha256":"{}"}}}}"#,
            g1_exe(),
            sha256_file_hex(&release.join(g1_exe())).unwrap(),
            g1_image(),
            "f".repeat(64),
        );
        fs::write(release.join(format!("{}.manifest.json", g1_exe())), shard).unwrap();
        let r = dll_resolver(&cache, &mirror);
        r.resolve_runtime(G1_RUBY, G1_PLATFORM, G1_TAG).unwrap();
        let journal = g1_journal(&cache);
        assert!(
            journal.contains("event=runtime-index-verified form=manifest.json"),
            "{journal}"
        );
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }

    #[test]
    fn g1_a_signed_sums_only_release_still_fails_the_contract_gate() {
        let (cache, mirror, key) = g1_mirror("sums-only");
        let release = mirror.join(format!("v{G1_TAG}"));
        // no manifest.json, no shard — SHA256SUMS.txt carries the entry,
        // and it IS signed (the verified index form)
        let sums = format!(
            "{}  {}\n{}  {}\n",
            sha256_file_hex(&release.join(g1_exe())).unwrap(),
            g1_exe(),
            sha256_file_hex(&release.join(g1_image())).unwrap(),
            g1_image(),
        );
        fs::write(release.join("SHA256SUMS.txt"), sums).unwrap();
        g1_sign_file(&release, &key, "SHA256SUMS.txt");
        tebako_signer::register_trusted(&cache, &key.public_key).unwrap();
        let r = dll_resolver(&cache, &mirror);
        let err = r.resolve_runtime(G1_RUBY, G1_PLATFORM, G1_TAG).unwrap_err();
        // the sums form carries no contract card — pre-era, exit 75
        assert_eq!(err.code, 75);
        assert!(err.message.contains("pre-era"), "{}", err.message);
        let journal = g1_journal(&cache);
        assert!(
            journal.contains("event=runtime-index-verified form=SHA256SUMS.txt"),
            "{journal}"
        );
        let _ = fs::remove_dir_all(cache.parent().unwrap());
    }
}
