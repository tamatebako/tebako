//! The tebako bootstrap launcher (Rust port of the C99 `tebako-bootstrap.c`
//! in tebako-bootstrap, v0.2.0 contract, launcher ABI v1).
//!
//! Flow (parity with the C++ bootstrap, never mounts images, never links
//! libtfs):
//! 1. find its own executable path;
//! 2. parse the tpkg manifest trailer at EOF (crates/tpkg);
//! 3. check the trailer's launcher_abi against TEBAKO_BOOTSTRAP_LAUNCHER_ABI;
//! 4. parse runtime_ref "type@version;tebako=<abi>[;image][;sha256=<hex>]"
//!    — when the package carries the L2 package manifest (extension block
//!    type 2, spec 02 §5b / spec 03 §6), argv0 selects the entry whose
//!    runtime_ref is used (exact name match, entries[0] fallback —
//!    per-entry refs for suites and multi-runtime packages; the trailer
//!    field stays for v1-era loaders and block-less packages behave
//!    byte-identically). Resolution only — the handoff argv shape is
//!    unchanged (ABI stays 1);
//! 5. resolve the language runtime — shared cache hit, else a fat-package
//!    payload extraction (SHA256-verified against the ;sha256= parameter of
//!    runtime_ref), else a download from the tebako-runtime-ruby releases
//!    (or $TEBAKO_RUNTIME_MIRROR), SHA256-verified against the release
//!    index — read shard-first (the per-identity `<stem>.manifest.json`,
//!    spec 05 §2), the release-wide manifest.json as the forever fallback
//!    (spec 00 invariant 7), SHA256SUMS.txt last — atomically installed
//!    (tmp + rename) under a per-entry lock;
//!
//! 5b. item 30b: when the ref carries the bare `;image` flag, also resolve
//!    the runtime image (`<asset>.tfs`) — downloaded and SHA256-verified
//!    against the same release index (manifest `image` key primary,
//!    SHA256SUMS line fallback), installed READ-ONLY with
//!    `<image>.sha256`/`<image>.origin` trusted markers, never extracted.
//!    A dll-era windows runtime (tebako-runtime-ruby#40) additionally
//!    resolves its ruby DLL under the same flag — installed read-only next
//!    to the exe under the manifest-declared PE name (`install_as`) with
//!    the same marker discipline, so the PE loader resolves the exe's
//!    imports against the exe's own directory;
//!
//! 6. apply the package's jail (spec 08 §2/§4): the `jail:` block of the
//!    type-2 package manifest REQUESTS host access; the user's TEBAKO_JAIL
//!    env TIGHTENS it — the effective policy (manifest request ∩ user
//!    tightening, user wins, never loosens) is exported to the driver as
//!    TEBAKO_JAIL (+ TEBAKO_JAIL_SOURCE for the audit source, and
//!    TEBAKO_JAIL_JOURNAL pointing at this home's journal.log so the
//!    driver's violations land in the same audit journal). A malformed
//!    policy fails closed (exit 73); no policy = byte-identical legacy
//!    behavior (nothing exported);
//! 7. exec the runtime, launcher ABI v1 (byte-identical handoff; an
//!    image-era run additionally exports TEBAKO_RUNTIME_IMAGE):
//! ```text
//! <runtime> --tebako-image <self>:<slot>:<mount> ...
//!           --tebako-entry <argv0> <user args...>
//! ```
//!
//! Downloads are in-process via crates/tebako-http (ureq + rustls with
//! webpki-roots bundled; HTTPS-only, `file://` mirrors; the OS trust
//! store is opt-in via TEBAKO_TLS_PLATFORM_ROOTS) — no curl anywhere
//! (see README for the size audit).
//!
//! Fetches render the spec 06 §5 progress UX (crates/tebako-term) on
//! stderr — `resolving` → `downloading` + live bar → `verifying sha256` →
//! `installing (locked)` → `installed … and shared by every tebako app on
//! this machine`; a cache hit is one quiet `runtime <ref> (cached)` line.
//! `TEBAKO_NO_PROGRESS=1` silences these lines entirely (tebako#400).
//! stdout is the payload's and is never touched.

pub mod artifact_info;
pub mod platform;
pub mod sha;

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use platform::{
    copy_file, exe_suffix, file_exists, flock_acquire, lock_release, make_executable,
    make_readonly, mkdir_p, os_rename, platform_string, remove_file, write_small_file, EntryLock,
};
use sha::sha256_file_hex;
use sha2::Digest;

/// The launcher ABI this bootstrap speaks.
pub const LAUNCHER_ABI: u32 = 1;
/// The bootstrap version string (error messages).
pub const VERSION: &str = "0.2.0";

/// Exit codes (documented in README).
pub const EX_TEBAKO_MANIFEST: u8 = 65;
pub const EX_TEBAKO_ABI: u8 = 66;
pub const EX_TEBAKO_RUNTIME_REF: u8 = 67;
pub const EX_TEBAKO_UNAVAILABLE: u8 = 69;
pub const EX_TEBAKO_SHA: u8 = 70;
/// Trailer signature invalid, or an unsigned package in
/// TEBAKO_REQUIRE_SIGNED=1 mode (item 29; named in README).
pub const EX_TEBAKO_SIGNATURE: u8 = 71;
/// The signer key of a v2-signed package is not in the trusted keyring.
pub const EX_TEBAKO_TRUST: u8 = 72;
/// The jail policy could not be applied: a malformed TEBAKO_JAIL env spec,
/// or an unusable `jail:` block in the package manifest (spec 08 — the
/// policy is fail-closed: an unparseable policy never silently runs open).
pub const EX_TEBAKO_JAIL: u8 = 73;
pub const EX_TEBAKO_IO: u8 = 74;
/// The runtime declares a bootstrap↔runtime contract this bootstrap does
/// not speak — or none at all: a pre-era
/// release manifest (no contract set declared), a newer contract era, or
/// a contract_version outside this bootstrap's supported range — fail
/// CLOSED before any download, never a guess.
pub const EX_TEBAKO_CONTRACT: u8 = 75;
/// The explicit install verb was refused
/// (`TPKG_FLAG_NO_INSTALL` — the publisher froze the package) or needs
/// the tebako CLI (the manifest read wants the TFS engine the
/// size-capped bootstrap deliberately does not carry).
pub const EX_TEBAKO_INSTALL: u8 = 76;

/// The bootstrap↔runtime contract this bootstrap speaks (spec 17's
/// handoff grammar — co-mount, `--tebako-image` triples, the env image):
/// **2** in the schema vocabulary (docs/spec/schemas/
/// runtime-manifest.yaml: 1 = spec 06, 2 = spec 17; the roadmap-45
/// interim numbering, 1 = "current", is superseded — the factory
/// declares 2 for its spec-17 runtimes from v0.16.0). A declared
/// contract other than this one is a different generation — refused
/// fail-closed either direction, both numbers named (spec 18 C2/S12).
/// Canonical owner: tebako-resolve::contract::SPOKEN_CONTRACT — the
/// size-capped bootstrap cannot link that crate (gix/reqwest would blow
/// the 3 MiB gate); the value is pinned identical by both sides'
/// refusal-message tests.
pub const SUPPORTED_CONTRACT: u32 = 2;

/// The contract era this bootstrap speaks (spec 18: anything undeclared
/// is pre-era — era 1 — and refused by name, never assumed). Canonical
/// owner: tebako-resolve::contract::SPOKEN_ERA (same mirror pin as
/// [`SUPPORTED_CONTRACT`]).
pub const SPOKEN_ERA: u32 = 2;

const DEFAULT_RELEASES_BASE: &str =
    "https://github.com/tamatebako/tebako-runtime-ruby/releases/download";
const LOCK_TIMEOUT_MS: u64 = 120_000;

/// A named bootstrap error: exit code + full message body (stderr gets
/// "tebako-bootstrap: {message}\n").
#[derive(Debug)]
pub struct BootError {
    pub code: u8,
    pub message: String,
}

impl BootError {
    fn new(code: u8, message: String) -> BootError {
        BootError { code, message }
    }
}

fn fail<T>(code: u8, message: String) -> Result<T, BootError> {
    Err(BootError::new(code, message))
}

fn io_fail<T>(message: String) -> Result<T, BootError> {
    fail(EX_TEBAKO_IO, message)
}

// ---------------------------------------------------------------------
// runtime_ref
// ---------------------------------------------------------------------

/// Parsed runtime_ref: `type@version;tebako=<abi>` (trailing `;key=val`
/// parameters tolerated).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeRef {
    pub r#type: String,
    pub version: String,
    pub abi: String,
}

/// The identity triple a release-index entry is matched by (spec 05 §2):
/// the runtime_ref's tebako abi + language version + the host platform.
/// The authoritative asset spellings flow from the matched entry, never
/// from consumer-side synthesis (tebako#456).
pub struct ReleaseIdentity<'a> {
    pub runtime_type: &'a str,
    pub lang_version: &'a str,
    pub tebako_version: &'a str,
    pub platform: &'a str,
}

impl<'a> ReleaseIdentity<'a> {
    /// The identity of the runtime `rr` on this host.
    pub fn of(rr: &'a RuntimeRef, platform: &'a str) -> ReleaseIdentity<'a> {
        ReleaseIdentity {
            runtime_type: &rr.r#type,
            lang_version: &rr.version,
            tebako_version: &rr.abi,
            platform,
        }
    }

    /// The matching release-index entry, when the index declares one.
    fn entry<'m>(&self, manifest_text: &'m str) -> Option<ManifestEntry<'m>> {
        manifest_entry_for_runtime(
            manifest_text,
            self.runtime_type,
            self.lang_version,
            self.tebako_version,
            self.platform,
        )
    }
}

/// Parse a runtime_ref (exact C++ `parse_runtime_ref` semantics; the
/// components become path/URL parts, so `/\\ \t\r\n` are refused).
pub fn parse_runtime_ref(ref_: &str) -> Result<RuntimeRef, BootError> {
    let err = || {
        BootError::new(
            EX_TEBAKO_RUNTIME_REF,
            format!(
                "cannot parse runtime_ref \"{ref_}\" — expected \"<type>@<version>;tebako=<abi>\""
            ),
        )
    };
    let Some(at) = ref_.find('@') else {
        return Err(err());
    };
    if at == 0 {
        return Err(err());
    }
    let Some(semi) = ref_[at + 1..].find(";tebako=") else {
        return Err(err());
    };
    let semi = at + 1 + semi;
    if semi == at + 1 {
        return Err(err());
    }
    let abiv = &ref_[semi + 8..];
    if abiv.is_empty() {
        return Err(err());
    }
    let ty = &ref_[..at];
    let ver = &ref_[at + 1..semi];
    let abi = abiv.split(';').next().unwrap_or("");
    if ty.is_empty() || ver.is_empty() || abi.is_empty() {
        return Err(err());
    }
    for part in [ty, ver, abi] {
        if part
            .chars()
            .any(|c| matches!(c, '/' | '\\' | ' ' | '\t' | '\r' | '\n'))
        {
            return Err(err());
        }
    }
    Ok(RuntimeRef {
        r#type: ty.to_string(),
        version: ver.to_string(),
        abi: abi.to_string(),
    })
}

/// Extract the trailing `;sha256=<64 lowercase hex>` parameter (the fat
/// package's payload checksum). Err(()) when absent or malformed.
#[allow(clippy::result_unit_err)] // C-style -1 error by design
pub fn runtime_ref_sha256(ref_: &str) -> Result<String, ()> {
    let Some(p) = ref_.find(";sha256=") else {
        return Err(());
    };
    let hex = &ref_[p + 8..];
    if hex.len() < 64 {
        return Err(());
    }
    let hex = &hex[..64];
    if !hex
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(());
    }
    let rest = &ref_[p + 8 + 64..];
    if rest.is_empty() || rest.starts_with(';') {
        Ok(hex.to_lowercase())
    } else {
        Err(())
    }
}

/// The `;image` flag (item 30b): the runtime is image-era — its
/// filesystem image (`<asset>.tfs`) is a separate artifact resolved
/// alongside the executable. Whole-segment match on the `;`-separated
/// runtime_ref parameters.
pub fn runtime_ref_wants_image(ref_: &str) -> bool {
    ref_.split(';').any(|segment| segment == "image")
}

/// Which entry of the package manifest `argv0` selects (spec 07 §2.0:
/// argv0 is the selector). The selector is argv0's file name (both
/// separators honored on every platform, any `.exe` suffix stripped); an
/// exact entry-name match wins, otherwise the package's primary entry
/// (`entries[0]`) — the standalone-download case, where the binary's
/// file name is arbitrary (version/platform suffixes), always runs the
/// primary command.
pub fn select_entry<'a>(pm: &'a tpkg::PackageManifest, argv0: &str) -> &'a tpkg::PackageEntry {
    let name = argv0.rsplit(['/', '\\']).next().unwrap_or(argv0);
    let name = name.strip_suffix(".exe").unwrap_or(name);
    pm.entries
        .iter()
        .find(|e| e.name == name)
        .unwrap_or(&pm.entries[0])
}

/// The package-manifest selection for this invocation: `None` when the
/// package carries no type-2 block (v1 behavior, byte-identical), else
/// the parsed manifest and the entry `argv0` selects. A corrupt block is
/// a named error; an entry naming a slot the container does not carry is
/// a named error (the package is internally inconsistent). A slot-less
/// entry (`slot: None`) is the pointer form — backed by a shared lock
/// slice of the same name, guaranteed by the manifest's own validation.
pub fn package_selection(
    m: &tpkg::Manifest,
    argv0: &str,
) -> Result<Option<(tpkg::PackageManifest, tpkg::PackageEntry)>, BootError> {
    match m.package_manifest() {
        Ok(Some(pm)) => {
            let entry = select_entry(&pm, argv0).clone();
            if let Some(slot) = entry.slot {
                if slot as usize >= m.slots.len() {
                    return fail(
                        EX_TEBAKO_MANIFEST,
                        format!(
                            "package manifest entry \"{}\" names slot {} but the package carries {} slot(s) — the package is internally inconsistent, re-stitch it",
                            entry.name,
                            slot,
                            m.slots.len()
                        ),
                    );
                }
            }
            Ok(Some((pm, entry.clone())))
        }
        Ok(None) => Ok(None),
        Err(e) => fail(
            EX_TEBAKO_MANIFEST,
            format!(
                "invalid package manifest (extension block type 2): {e} — re-stitch the package"
            ),
        ),
    }
}

/// Which runtime_ref this package resolves against (spec 02 §5b / spec 03
/// §6): when the package carries the L2 package manifest (extension block
/// type 2), the SELECTED entry's `runtime_ref` wins — per-entry refs kill
/// the trailer's 128-byte single-field limit (suites, multi-runtime
/// packages); argv0 selects the entry (exact name match, `entries[0]`
/// fallback — [`select_entry`]). A block-less package reads the trailer
/// field exactly as before (byte-identical behavior). Resolution only —
/// the handoff argv is unchanged in shape (launcher ABI stays 1).
pub fn resolution_runtime_ref(m: &tpkg::Manifest, argv0: &str) -> Result<String, BootError> {
    match package_selection(m, argv0)? {
        Some((_, entry)) => Ok(entry.runtime_ref),
        None => Ok(m.runtime_ref_str().unwrap_or_default().to_string()),
    }
}

// ---------------------------------------------------------------------
// jails (spec 08 §2/§4): manifest request ∩ user tightening = effective
// ---------------------------------------------------------------------

/// The jail the package REQUESTS (spec 08 §4): the `jail:` block of the
/// L2 package manifest (ext block type 2, written by `tebako press
/// --jail`). A block-less package requests nothing — the effective policy
/// is then the user's tightening alone (or nothing: byte-identical legacy
/// behavior).
pub fn package_jail(m: &tpkg::Manifest) -> Result<Option<tpkg::HostJail>, BootError> {
    match m.package_manifest() {
        Ok(Some(pm)) => Ok(pm.jail),
        Ok(None) => Ok(None),
        Err(e) => fail(
            EX_TEBAKO_MANIFEST,
            format!(
                "invalid package manifest (extension block type 2): {e} — re-stitch the package"
            ),
        ),
    }
}

/// The user's tightening from the environment: `TEBAKO_JAIL` in the spec
/// 08 §1 env form. Absent/empty = no tightening. A MALFORMED spec is a
/// named error (EX_TEBAKO_JAIL) — a security policy that cannot be parsed
/// must never silently run open (fail-closed).
pub fn user_jail_from_env() -> Result<Option<tpkg::HostJail>, BootError> {
    let spec = std::env::var("TEBAKO_JAIL").unwrap_or_default();
    let airgap = tpkg::jail::airgap_from_env(|k| std::env::var(k).ok()).map_err(|e| {
        BootError::new(
            EX_TEBAKO_JAIL,
            format!("cannot apply the air-gap mode: {e}"),
        )
    })?;
    let mut user = if spec.trim().is_empty() {
        None
    } else {
        Some(tpkg::HostJail::parse_env_spec(&spec).map_err(|e| {
            BootError::new(EX_TEBAKO_JAIL, format!("cannot apply the jail policy: {e}"))
        })?)
    };
    if airgap {
        let base = user.take().unwrap_or_else(tpkg::HostJail::open);
        let mut base = base;
        base.airgap = true;
        base.network.clear();
        user = Some(base);
    }
    Ok(user)
}

/// The effective jail exported to the runtime driver: spec, source label
/// (for TEBAKO_JAIL_SOURCE and the audit journal), and the journal file
/// the driver's violations land in (TEBAKO_JAIL_JOURNAL).
pub struct JailEnv {
    pub spec: String,
    pub source: &'static str,
    pub journal: PathBuf,
    /// The enforced air-gap mode (tebako#1397): the handoff exports
    /// `TEBAKO_AIRGAP=1` alongside the spec carrying the `airgap` token.
    pub airgap: bool,
}

/// Compose the effective jail (spec 08 §2, locked: the package's request ∩
/// the user's tightening — the user TIGHTENS, never loosens) and render it
/// for the handoff. `argv` includes argv[0]; with `argument_files:
/// auto-allowed` the user args naming existing files become read-only
/// grants ("the input file you hand the command is allowed even under
/// deny"). `Ok(None)` when no policy applies — nothing is exported and the
/// run is byte-identical to the pre-jails behavior.
pub fn prepare_jail(
    m: &tpkg::Manifest,
    user: Option<&tpkg::HostJail>,
    argv: &[String],
    home: &Path,
) -> Result<Option<JailEnv>, BootError> {
    let package = package_jail(m)?;
    let Some((jail, source)) = tpkg::jail::effective(package.as_ref(), user) else {
        return Ok(None);
    };
    if jail.is_trivially_open() {
        return Ok(None);
    }
    let arg_files = if jail.argument_files.auto {
        tpkg::jail::resolve_argument_files(&argv[1..])
    } else {
        Vec::new()
    };
    Ok(Some(JailEnv {
        spec: jail.to_env_spec(&arg_files),
        source,
        journal: home.join("journal.log"),
        airgap: jail.airgap,
    }))
}

// ---------------------------------------------------------------------
// cache layout
// ---------------------------------------------------------------------

/// The store layout version this bootstrap writes and reads (spec 18
/// C13). Canonical owner: tebako-resolve::store::STORE_LAYOUT_VERSION —
/// the size-capped bootstrap cannot link that crate (gix/reqwest would
/// blow the 3 MiB gate); the value and the refusal/migration message
/// texts are pinned identical by both sides' tests.
const STORE_LAYOUT_VERSION: u32 = 1;

/// spec 18 C13/S41/S42: `~/.tebako/layout-version` — checked once per
/// process (a run has exactly one home). A newer stamp is the upgrade
/// refusal; a pre-versioning store is stamped and the named migration
/// announced on stderr; a new store is born stamped. Mirrors
/// tebako-resolve::store (the canonical owner — see the constant).
fn store_layout_check(root: &Path) -> Result<(), BootError> {
    static DONE: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    let result = DONE.get_or_init(|| store_layout_check_once(root)).clone();
    match result {
        Ok(()) => Ok(()),
        Err(message) => fail(EX_TEBAKO_IO, message),
    }
}

fn store_layout_check_once(root: &Path) -> Result<(), String> {
    let stamp = root.join("layout-version");
    let write_stamp = || std::fs::write(&stamp, format!("{STORE_LAYOUT_VERSION}\n"));
    let migrate = || {
        eprintln!(
            "tebako-bootstrap: note: migrated the tebako store at {} to layout {STORE_LAYOUT_VERSION} (stamped layout-version; the store predates layout versioning)",
            root.display()
        );
    };
    match std::fs::read_to_string(&stamp) {
        Ok(text) => {
            let found: u32 = text.trim().parse().map_err(|_| {
                format!(
                    "the tebako store at {} carries an unreadable layout-version ({:?}) — remove the file and rerun, or clear the store",
                    root.display(),
                    text.trim().chars().take(40).collect::<String>()
                )
            })?;
            if found > STORE_LAYOUT_VERSION {
                return Err(format!(
                    "the tebako store at {} was created by a newer tebako (layout {found}); this build speaks layout {STORE_LAYOUT_VERSION} — upgrade tebako",
                    root.display()
                ));
            }
            if found < STORE_LAYOUT_VERSION {
                write_stamp().map_err(|e| format!("{e} (writing {})", stamp.display()))?;
                migrate();
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if root.exists() {
                write_stamp().map_err(|e| format!("{e} (writing {})", stamp.display()))?;
                migrate();
            } else {
                let _ = std::fs::create_dir_all(root);
                write_stamp().map_err(|e| format!("{e} (writing {})", stamp.display()))?;
            }
            Ok(())
        }
        Err(e) => Err(format!("{e} (reading {})", stamp.display())),
    }
}

fn cache_root() -> Result<PathBuf, BootError> {
    let root = cache_root_path()?;
    store_layout_check(&root)?;
    Ok(root)
}

fn cache_root_path() -> Result<PathBuf, BootError> {
    // spec 00 §8/§10 + spec 05 §3.1: the grammar's single owner — the
    // bundle-sibling tier included (a stitched package seated in a
    // bundle's bin/ resolves the bundle's home).
    tpkg::runtime_store::tebako_home(|k| std::env::var(k).ok())
        .map_err(|e| BootError::new(EX_TEBAKO_IO, e))
}

fn offline_mode() -> bool {
    let offline = std::env::var("TEBAKO_OFFLINE").is_ok_and(|v| !v.is_empty() && v != "0");
    let airgap = tpkg::jail::airgap_from_env(|k| std::env::var(k).ok()).unwrap_or(false);
    offline || airgap
}

fn releases_base() -> String {
    std::env::var("TEBAKO_RUNTIME_MIRROR")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_RELEASES_BASE.to_string())
}

fn base_is_local(base: &str) -> bool {
    !(base.starts_with("http://") || base.starts_with("https://"))
}

fn skip_file_scheme(base: &str) -> &str {
    // RFC 8089 drive recovery included: `file:///C:/x` strips to `/C:/x`,
    // which is not a windows path — file_path_from_url hands back `C:/x`.
    // Unix remainders pass through unchanged.
    tebako_http::file_path_from_url(base.strip_prefix("file://").unwrap_or(base))
}

/// The release-tag candidates, era-ordered (tebako#716, spec 36 §6): the
/// ≥ 0.17 era publishes per-line shards under `v<tebako>-<engine><line>`,
/// from 0.17.1 as per-platform shards
/// `v<tebako>-<engine><line>-<platform>`; the ≤ 0.16 era's monolithic
/// `v<tebako>` tags are immutable. All grammars are always probed — a
/// `file://` runtime mirror keeps the flat layout for every era; the
/// order only saves the doomed requests.
fn release_bases(base: &str, rr: &RuntimeRef) -> Vec<String> {
    let line = format!(
        "{base}/v{}-{}{}",
        rr.abi,
        rr.r#type,
        version_line(&rr.version)
    );
    let monolithic = format!("{base}/v{}", rr.abi);
    if tpkg::versions::sharded_release_era(&rr.abi) {
        let shard = tpkg::shard_tag_append(&line, tpkg::Platform::host());
        vec![shard, line, monolithic]
    } else {
        vec![monolithic, line]
    }
}

/// The distribution line of a version request — `4.0.7` → `4.0`,
/// `3.3.12` → `3.3`: the `<line>` segment of the spec 36 §6 tag.
fn version_line(version: &str) -> &str {
    let mut parts = version.splitn(3, '.');
    let major = parts.next().unwrap_or(version);
    match parts.next() {
        Some(minor) => &version[..major.len() + 1 + minor.len()],
        None => major,
    }
}

// ---------------------------------------------------------------------
// per-entry install (lock + tmp staging + atomic publish)
// ---------------------------------------------------------------------

struct EntryInstall {
    lock: EntryLock,
    tmp_dir: PathBuf,
    tmp_asset: PathBuf,
}

/// Sweep leftover tmp files from a crashed run (and the tmp dir itself).
fn cleanup_tmp_entry(dir: &Path, asset: &str) {
    let _ = remove_file(&dir.join(asset));
    let _ = remove_file(&dir.join("manifest.json"));
    let _ = remove_file(&dir.join("SHA256SUMS.txt"));
    let _ = remove_file(&dir.join("sha256"));
    let _ = remove_file(&dir.join("origin"));
    let _ = std::fs::remove_dir(dir);
}

/// begin_entry_install: lock + re-check + staging dir.
/// Ok(Some) = lock held, proceed; Ok(None) = entry appeared meanwhile
/// (use the cache); Err = named failure.
fn begin_entry_install(
    root: &Path,
    entry: &str,
    exe_path: &Path,
    asset: &str,
    runtime_ref: &str,
) -> Result<Option<EntryInstall>, BootError> {
    let locks = root.join("locks");
    mkdir_p(&locks).map_err(|e| {
        BootError::new(
            EX_TEBAKO_IO,
            format!(
                "cannot create tebako cache directories under {}: {e}",
                root.display()
            ),
        )
    })?;
    mkdir_p(&root.join("tmp")).map_err(|e| {
        BootError::new(
            EX_TEBAKO_IO,
            format!(
                "cannot create tebako cache directories under {}: {e}",
                root.display()
            ),
        )
    })?;
    mkdir_p(&root.join("runtimes")).map_err(|e| {
        BootError::new(
            EX_TEBAKO_IO,
            format!(
                "cannot create tebako cache directories under {}: {e}",
                root.display()
            ),
        )
    })?;

    let lock_path = locks.join(format!("{entry}.lock"));
    let lock = flock_acquire(&lock_path, LOCK_TIMEOUT_MS).map_err(|e| {
        if e.kind() == std::io::ErrorKind::TimedOut {
            BootError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "timed out after {}s waiting for another tebako bootstrap to finish installing \"{runtime_ref}\"\n  lock: {}\n  if no other tebako process is running, remove the stale lock file",
                    LOCK_TIMEOUT_MS / 1000,
                    lock_path.display()
                ),
            )
        } else {
            BootError::new(
                EX_TEBAKO_IO,
                format!("cannot acquire install lock {}: {e}", lock_path.display()),
            )
        }
    })?;

    // re-check under the lock: another process may have installed it.
    if file_exists(exe_path) {
        lock_release(lock);
        return Ok(None);
    }

    let tmp_dir = root
        .join("tmp")
        .join(format!("{entry}.{}", std::process::id()));
    let tmp_asset = tmp_dir.join(asset);
    cleanup_tmp_entry(&tmp_dir, asset);
    if let Err(e) = std::fs::create_dir(&tmp_dir) {
        lock_release(lock);
        return Err(BootError::new(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", tmp_dir.display()),
        ));
    }
    Ok(Some(EntryInstall {
        lock,
        tmp_dir,
        tmp_asset,
    }))
}

/// publish_entry: executable bit, sha256/origin metadata, atomic rename,
/// lock release.
fn publish_entry(
    ins: EntryInstall,
    entry_dir: &Path,
    exe_path: &Path,
    asset: &str,
    sha_hex: &str,
    origin: &str,
) -> Result<PathBuf, BootError> {
    make_executable(&ins.tmp_asset);
    let _ = write_small_file(
        &ins.tmp_dir.join("sha256"),
        &format!("{sha_hex}  {asset}\n"),
    );
    let _ = write_small_file(&ins.tmp_dir.join("origin"), origin);

    let rc = if file_exists(entry_dir) {
        // directory exists without the executable — an interrupted manual
        // edit; never delete user state behind its back.
        fail::<()>(
            EX_TEBAKO_IO,
            format!(
                "cache entry {} exists but is incomplete (missing {asset})\n  remove that directory and run again",
                entry_dir.display()
            ),
        )
        .err()
        .unwrap()
    } else if let Err(e) = os_rename(&ins.tmp_dir, entry_dir) {
        BootError::new(
            EX_TEBAKO_IO,
            format!(
                "cannot install runtime into the cache ({} -> {}): {e}",
                ins.tmp_dir.display(),
                entry_dir.display()
            ),
        )
    } else {
        lock_release(ins.lock);
        return Ok(exe_path.to_path_buf());
    };
    cleanup_tmp_entry(&ins.tmp_dir, asset);
    lock_release(ins.lock);
    Err(rc)
}

// ---------------------------------------------------------------------
// fetch (tebako-http in-process for http(s), copy for local mirrors)
// ---------------------------------------------------------------------

#[allow(clippy::result_unit_err)] // C-style -1 error by design
fn fetch_url(url: &str, local: bool, out: &Path) -> Result<(), ()> {
    if local {
        return copy_file(Path::new(url), out).map_err(|_| ());
    }
    // curl --retry 3 parity: transient failures get three attempts; a
    // missing object (404) fails fast. Throttling is a schedule, not a
    // failure: the server's hint is honored, bounded by THROTTLE_ROUNDS.
    let mut attempts = 0;
    let mut throttles = 0;
    loop {
        match tebako_http::get(url) {
            Ok(bytes) => return std::fs::write(out, bytes).map_err(|_| ()),
            Err(tebako_http::FetchError::IndexUnavailable(_)) => return Err(()),
            Err(tebako_http::FetchError::Throttled { retry_after, .. }) => {
                throttles += 1;
                if throttles >= tebako_http::THROTTLE_ROUNDS {
                    return Err(());
                }
                let wait = tebako_http::throttle_backoff(throttles, retry_after);
                eprintln!(
                    "{}",
                    tebako_http::throttle_wait_message(url, wait, throttles)
                );
                std::thread::sleep(wait);
            }
            // Deterministic config answers (a set proxy/CA env on this
            // compiled-out build) share this arm; the terminal failure
            // names the transport cause on stderr.
            Err(e) => {
                attempts += 1;
                if attempts >= 3 {
                    eprintln!("tebako-bootstrap: download failed: {e}");
                    return Err(());
                }
            }
        }
    }
}

/// The blksum sidecar's fetch classes (spec 39 §7): a MISSING object
/// (404 / no such file) is the loud eager fallback — the release simply
/// does not serve the lazy wire; anything else past fetch_url's
/// retry/throttle budget is the named fetch failure (exit 69). The
/// classes stay apart: a missing sidecar is never an error, an error is
/// never a fallback.
enum SidecarFetch {
    Fetched,
    Missing,
    Failed,
}

/// fetch_url with the Missing/Failed classes surfaced (same local/
/// remote rules, same retry/throttle budget).
fn fetch_sidecar(url: &str, local: bool, out: &Path) -> SidecarFetch {
    if local {
        return match copy_file(Path::new(url), out) {
            Ok(()) => SidecarFetch::Fetched,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => SidecarFetch::Missing,
            Err(_) => SidecarFetch::Failed,
        };
    }
    let mut attempts = 0;
    let mut throttles = 0;
    loop {
        match tebako_http::get(url) {
            Ok(bytes) => {
                return match std::fs::write(out, bytes) {
                    Ok(()) => SidecarFetch::Fetched,
                    Err(_) => SidecarFetch::Failed,
                };
            }
            Err(tebako_http::FetchError::IndexUnavailable(_)) => return SidecarFetch::Missing,
            Err(tebako_http::FetchError::Throttled { retry_after, .. }) => {
                throttles += 1;
                if throttles >= tebako_http::THROTTLE_ROUNDS {
                    return SidecarFetch::Failed;
                }
                let wait = tebako_http::throttle_backoff(throttles, retry_after);
                eprintln!(
                    "{}",
                    tebako_http::throttle_wait_message(url, wait, throttles)
                );
                std::thread::sleep(wait);
            }
            Err(e) => {
                attempts += 1;
                if attempts >= 3 {
                    eprintln!("tebako-bootstrap: download failed: {e}");
                    return SidecarFetch::Failed;
                }
            }
        }
    }
}

/// fetch_url's in-memory sibling for the small index documents
/// (manifest.json): the same local/remote rules and the same
/// retry/throttle budget, no staging file.
#[allow(clippy::result_unit_err)] // C-style -1 error by design
fn fetch_text(url: &str, local: bool) -> Result<String, ()> {
    if local {
        return std::fs::read_to_string(Path::new(url)).map_err(|_| ());
    }
    let mut attempts = 0;
    let mut throttles = 0;
    loop {
        match tebako_http::get(url) {
            Ok(bytes) => return String::from_utf8(bytes).map_err(|_| ()),
            Err(tebako_http::FetchError::IndexUnavailable(_)) => return Err(()),
            Err(tebako_http::FetchError::Throttled { retry_after, .. }) => {
                throttles += 1;
                if throttles >= tebako_http::THROTTLE_ROUNDS {
                    return Err(());
                }
                let wait = tebako_http::throttle_backoff(throttles, retry_after);
                eprintln!(
                    "{}",
                    tebako_http::throttle_wait_message(url, wait, throttles)
                );
                std::thread::sleep(wait);
            }
            // Deterministic config answers (a set proxy/CA env on this
            // compiled-out build) share this arm; the terminal failure
            // names the transport cause on stderr.
            Err(e) => {
                attempts += 1;
                if attempts >= 3 {
                    eprintln!("tebako-bootstrap: download failed: {e}");
                    return Err(());
                }
            }
        }
    }
}

// ---------------------------------------------------------------------
// progress UX (spec 06 §5, locked): phases + bar on stderr, never stdout
// ---------------------------------------------------------------------

/// The quiet cache-hit line: `runtime ruby-3.4.2 (cached)`.
pub fn cached_line(r#type: &str, version: &str) -> String {
    format!("runtime {type}-{version} (cached)")
}

/// The benefit line (spec 06 §5): on completion the user SEES what
/// landed, where it landed, and that it is shared.
pub fn installed_line(name: &str, size: u64, dir: &Path) -> String {
    format!(
        "installed {name} ({}) — cached at {} and shared by every tebako app on this machine",
        tebako_term::human_bytes(size),
        dir.display()
    )
}

/// The progress surface for one bootstrap run: a tebako-term renderer
/// over stderr plus the once-per-run `resolving <runtime_ref>` phase.
struct BootUx {
    prog: tebako_term::Progress<std::io::Stderr>,
    resolving_announced: bool,
}

impl BootUx {
    fn new() -> BootUx {
        BootUx {
            prog: tebako_term::Progress::stderr(),
            resolving_announced: false,
        }
    }

    /// `resolving <runtime_ref>` — once per run, ahead of the first fetch.
    fn resolving(&mut self, runtime_ref: &str) {
        if !self.resolving_announced {
            self.prog.phase(&format!("resolving {runtime_ref}"));
            self.resolving_announced = true;
        }
    }

    /// The quiet cache-hit line.
    fn cached(&mut self, rr: &RuntimeRef) {
        self.prog.line(&cached_line(&rr.r#type, &rr.version));
    }
}

/// Fetch the runtime executable or image with the spec 06 §5 progress:
/// `downloading <asset> (<size>)` plus the live bar (transport-fed via
/// tebako-http's on_progress; one truthful tick for instant local-mirror
/// copies). The body STREAMS into the tmp file chunk by chunk (spec 05
/// §6 — artifact bytes never materialize whole in memory). Same curl
/// --retry 3 parity as fetch_url.
#[allow(clippy::result_unit_err)] // C-style -1 error by design
fn fetch_asset(
    url: &str,
    local: bool,
    out: &Path,
    asset: &str,
    prog: &mut tebako_term::Progress<std::io::Stderr>,
) -> Result<(), ()> {
    if local {
        prog.download_begin(asset);
        return match copy_file(Path::new(url), out) {
            Ok(()) => {
                let n = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
                prog.download_tick(n, Some(n));
                prog.download_end();
                Ok(())
            }
            Err(_) => {
                prog.download_abort();
                Err(())
            }
        };
    }
    let mut attempts = 0;
    let mut throttles = 0;
    loop {
        prog.download_begin(asset);
        // A mid-stream failure retries FROM ZERO: the tmp truncates on
        // the next attempt's create.
        enum StreamFail {
            Transport(tebako_http::FetchError),
            Io(std::io::Error),
        }
        let result = match std::fs::File::create(out) {
            Ok(mut file) => {
                let mut tick = |so_far: u64, total: Option<u64>| {
                    prog.download_tick(so_far, total);
                    true
                };
                tebako_http::stream_to_writer(
                    url,
                    &tebako_http::GetOptions::default(),
                    &mut file,
                    Some(&mut tick),
                )
                .map_err(StreamFail::Transport)
            }
            Err(e) => Err(StreamFail::Io(e)),
        };
        match result {
            Ok(_) => {
                prog.download_end();
                return Ok(());
            }
            Err(StreamFail::Transport(tebako_http::FetchError::IndexUnavailable(_))) => {
                prog.download_abort();
                let _ = std::fs::remove_file(out);
                return Err(());
            }
            Err(StreamFail::Transport(tebako_http::FetchError::Throttled {
                retry_after, ..
            })) => {
                prog.download_abort();
                throttles += 1;
                if throttles >= tebako_http::THROTTLE_ROUNDS {
                    let _ = std::fs::remove_file(out);
                    return Err(());
                }
                let wait = tebako_http::throttle_backoff(throttles, retry_after);
                eprintln!(
                    "{}",
                    tebako_http::throttle_wait_message(url, wait, throttles)
                );
                std::thread::sleep(wait);
            }
            // Nobody cancels a bootstrap fetch — terminal, never retried.
            Err(StreamFail::Transport(tebako_http::FetchError::Cancelled(_))) => {
                prog.download_abort();
                let _ = std::fs::remove_file(out);
                return Err(());
            }
            Err(StreamFail::Transport(e)) => {
                prog.download_abort();
                attempts += 1;
                if attempts >= 3 {
                    eprintln!("tebako-bootstrap: download failed: {e}");
                    let _ = std::fs::remove_file(out);
                    return Err(());
                }
            }
            Err(StreamFail::Io(e)) => {
                prog.download_abort();
                attempts += 1;
                if attempts >= 3 {
                    eprintln!(
                        "tebako-bootstrap: download failed: {e} writing {}",
                        out.display()
                    );
                    let _ = std::fs::remove_file(out);
                    return Err(());
                }
            }
        }
    }
}

// ---------------------------------------------------------------------
// release checksum extraction (manifest.json / SHA256SUMS.txt)
// ---------------------------------------------------------------------

/// manifest.json: array of {"filename": ..., "sha256": ...} objects; locate
/// the asset name, bound the enclosing object, read that object's "sha256".
#[allow(clippy::result_unit_err)] // C-style -1 error by design
pub fn sha_from_manifest_json(text: &str, asset: &str) -> Result<String, ()> {
    let needle = format!("\"{asset}\"");
    let p = text.find(&needle).ok_or(())?;
    let obj = text[..p].rfind('{').ok_or(())?;
    let end = text[p..].find('}').map(|e| p + e).ok_or(())?;
    let body = &text[obj..end];
    let k = body.find("\"sha256\"").ok_or(())?;
    let after = &body[k + 8..];
    let after = after.trim_start_matches([':', ' ', '\t', '\n', '\r']);
    if !after.starts_with('"') {
        return Err(());
    }
    let hex = &after[1..];
    let endq = hex.find('"').ok_or(())?;
    let hex = &hex[..endq];
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(hex.to_string())
    } else {
        Err(())
    }
}

/// The integer field `key` of the release-manifest entry for `asset`
/// (the same bounding as [`sha_from_manifest_json`]): `None` when the
/// entry or the field is absent, unparseable, or zero (a zero contract
/// declares nothing). The contract keys are entry-level and precede the
/// nested `image` object in the factory's writer — the bounding assumes
/// no nested object before them.
fn int_field_of_entry(text: &str, asset: &str, key: &str) -> Option<u32> {
    let needle = format!("\"{asset}\"");
    let p = text.find(&needle)?;
    let obj = text[..p].rfind('{')?;
    let end = text[p..].find('}').map(|e| p + e)?;
    let body = &text[obj..end];
    let quoted = format!("\"{key}\"");
    let k = body.find(&quoted)?;
    let after = &body[k + quoted.len()..];
    let after = after.trim_start_matches([':', ' ', '\t', '\n', '\r']);
    let digits: String = after
        .bytes()
        .take_while(|b| b.is_ascii_digit())
        .map(char::from)
        .collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok().filter(|v| *v > 0)
}

/// The `contract_version` of the release-manifest entry for `asset`
///: the same bounding as [`sha_from_manifest_json`], reading
/// the object's integer "contract_version" when present. `None` when the
/// field is absent or unparseable — spec 18 reads that as the pre-era
/// signal (see [`contract_gate`]).
pub fn contract_from_manifest_json(text: &str, asset: &str) -> Option<u32> {
    int_field_of_entry(text, asset, "contract_version")
}

/// The `contract_era` of the release-manifest entry for `asset` (spec 18
/// C2): `None` when absent, unparseable, or zero.
pub fn era_from_manifest_json(text: &str, asset: &str) -> Option<u32> {
    int_field_of_entry(text, asset, "contract_era")
}

/// The `mount_root` of the release-manifest entry for `asset` (spec 18
/// C2): `None` when absent or not a non-empty string. Declared, never
/// guessed — the reader invents no fallback value.
pub fn mount_root_from_manifest_json(text: &str, asset: &str) -> Option<String> {
    let needle = format!("\"{asset}\"");
    let p = text.find(&needle)?;
    let obj = text[..p].rfind('{')?;
    let end = text[p..].find('}').map(|e| p + e)?;
    let body = &text[obj..end];
    let k = body.find("\"mount_root\"")?;
    let after = &body[k + 12..];
    let after = after.trim_start_matches([':', ' ', '\t', '\n', '\r']);
    if !after.starts_with('"') {
        return None;
    }
    let inner = &after[1..];
    let endq = inner.find('"')?;
    let value = &inner[..endq];
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// Whether the manifest carries an entry for `asset` at all (the gate's
/// "not a contract question" case — the checksum path names a missing
/// entry).
fn contract_entry_present(text: &str, asset: &str) -> bool {
    text.contains(&format!("\"{asset}\""))
}

/// negotiation failure (exe and image paths share the message).
fn contract_mismatch_error(runtime_ref: &str, declared: u32) -> BootError {
    BootError::new(
        EX_TEBAKO_CONTRACT,
        format!(
            "runtime \"{runtime_ref}\" declares contract_version {declared}, but this tebako-bootstrap speaks contract {SUPPORTED_CONTRACT} — refusing to install or execute\n  the runtime and this bootstrap are from different contract generations; upgrade tebako (or pin an older runtime) and retry"
        ),
    )
}

/// Fail-closed contract gate, run
/// BEFORE any asset download: the release manifest's entry for `asset`
/// must DECLARE its contract set (contract_era / contract_version /
/// mount_root) — anything undeclared is pre-era (era 1) and refused by
/// name, never assumed (no old-path readers; the manifest itself is the
/// release card, and an entry-less asset is undeclared by definition).
/// A declared era or contract_version newer than this bootstrap speaks
/// is refused with both numbers named. Returns the negotiation error to
/// propagate, or `None` when the entry is acceptable.
///
/// `asset` is the resolved spelling — the identity-matched entry's
/// `filename` when the index declares one (spec 05 §2), the synthesized
/// fallback otherwise; `id` names the identity triple the entry was
/// matched by, so the no-entry refusal diagnoses the mis-lookup as what
/// it is (tebako#456) instead of parroting a hand-invented name.
fn contract_gate(
    runtime_ref: &str,
    manifest_text: &str,
    asset: &str,
    id: &ReleaseIdentity,
) -> Option<BootError> {
    let pre_era = |detail: &str| {
        BootError::new(
            EX_TEBAKO_CONTRACT,
            format!(
                "runtime \"{runtime_ref}\" is pre-era — its release manifest entry declares no contract set ({detail}) — refusing to install or execute\n  the release was built by a pre-contract factory; rebuild it with the current tebako-runtime-ruby, or pin a runtime that declares its contract"
            ),
        )
    };
    if !contract_entry_present(manifest_text, asset) {
        return Some(pre_era(&format!(
            "no entry for tebako_version={} {}_version={} platform={} (asset spelling {asset})",
            id.tebako_version, id.runtime_type, id.lang_version, id.platform
        )));
    }
    let era = era_from_manifest_json(manifest_text, asset);
    let contract = contract_from_manifest_json(manifest_text, asset);
    let mount_root = mount_root_from_manifest_json(manifest_text, asset);
    let mut missing: Vec<&str> = Vec::new();
    if era.is_none() {
        missing.push("contract_era");
    }
    if contract.is_none() {
        missing.push("contract_version");
    }
    if mount_root.is_none() {
        missing.push("mount_root");
    }
    if !missing.is_empty() {
        return Some(pre_era(&format!("missing: {}", missing.join(", "))));
    }
    let era = era.unwrap_or(0);
    if era > SPOKEN_ERA {
        return Some(BootError::new(
            EX_TEBAKO_CONTRACT,
            format!(
                "runtime \"{runtime_ref}\" speaks contract era {era}, but this tebako-bootstrap speaks era {SPOKEN_ERA} — refusing to install or execute\n  upgrade tebako (or pin an older runtime) and retry"
            ),
        ));
    }
    let declared = contract.unwrap_or(0);
    if declared != SUPPORTED_CONTRACT {
        return Some(contract_mismatch_error(runtime_ref, declared));
    }
    None
}

/// SHA256SUMS.txt fallback: "<64hex><spaces>[*]<filename>" per line.
#[allow(clippy::result_unit_err)] // C-style -1 error by design
pub fn sha_from_sums(text: &str, asset: &str) -> Result<String, ()> {
    for line in text.lines() {
        let line = line.trim_end_matches(['\r', ' ', '\t']);
        if line.len() > 66 && line[..64].bytes().all(|b| b.is_ascii_hexdigit()) {
            let name = line[64..].trim_start_matches([' ', '\t']);
            let name = name.strip_prefix('*').unwrap_or(name);
            let name = name.trim_end_matches([' ', '\t']);
            if name == asset {
                return Ok(line[..64].to_string());
            }
        }
    }
    Err(())
}

/// manifest.json, the image entry (item 30b): locate "<image_asset>"
/// (the .tfs filename — it appears only inside the package entry's
/// additive `image` key) and read the NEXT "sha256" after it.
#[allow(clippy::result_unit_err)] // C-style -1 error by design
pub fn sha_from_manifest_image(text: &str, image_asset: &str) -> Result<String, ()> {
    let needle = format!("\"{image_asset}\"");
    let p = text.find(&needle).ok_or(())?;
    let body = &text[p + needle.len()..];
    let k = body.find("\"sha256\"").ok_or(())?;
    let after = &body[k + 8..];
    let after = after.trim_start_matches([':', ' ', '\t', '\n', '\r']);
    if !after.starts_with('"') {
        return Err(());
    }
    let hex = &after[1..];
    let endq = hex.find('"').ok_or(())?;
    let hex = &hex[..endq];
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(hex.to_string())
    } else {
        Err(())
    }
}

/// manifest.json, the dll facet (tebako-runtime-ruby#40): locate
/// `"<dll_asset>"` (the .dll filename — it appears only inside the exe
/// entry's additive `dll` key) and read the NEXT `"install_as"` value,
/// bounded by the dll object's closing brace (never a later entry's
/// key). The PE name is declared, never derived — the factory's
/// RubyVersion#msys_dll_name is its single owner.
#[allow(clippy::result_unit_err)] // C-style -1 error by design
pub fn dll_install_as_from_manifest(text: &str, dll_asset: &str) -> Result<String, ()> {
    let needle = format!("\"{dll_asset}\"");
    let p = text.find(&needle).ok_or(())?;
    let rest = &text[p + needle.len()..];
    let close = rest.find('}').ok_or(())?;
    let body = &rest[..close];
    let k = body.find("\"install_as\"").ok_or(())?;
    let after = &body[k + 12..];
    let after = after.trim_start_matches([':', ' ', '\t', '\n', '\r']);
    if !after.starts_with('"') {
        return Err(());
    }
    let inner = &after[1..];
    let endq = inner.find('"').ok_or(())?;
    let value = &inner[..endq];
    if value.is_empty() {
        Err(())
    } else {
        Ok(value.to_string())
    }
}

// ---------------------------------------------------------------------
// release index: entry matching by the identity triple (spec 05 §2)
// ---------------------------------------------------------------------

/// A release-index entry located by the identity triple: the verbatim
/// `filename` (the ONLY authoritative asset spelling — flowed into the
/// download URL, the cache layout, and the contract gate, never
/// synthesized) plus the entry's object body for the facet readers.
pub struct ManifestEntry<'a> {
    pub filename: String,
    body: &'a str,
}

/// The index of the closing quote of the JSON string opening at `open`
/// (`b[open] == b'"'`); `\\` and `\"` are the only escapes the factory
/// spellings can carry.
fn json_string_end(b: &[u8], open: usize) -> Option<usize> {
    let mut i = open + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return Some(i),
            _ => i += 1,
        }
    }
    None
}

/// The top-level `{…}` object bodies of a JSON array (the release index
/// shape), depth-tracked with string literals skipped. Malformed input
/// yields fewer bodies — the caller's no-match fallback covers it.
fn top_level_object_bodies(text: &str) -> Vec<&str> {
    let b = text.as_bytes();
    let mut bodies = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'"' => {
                let Some(end) = json_string_end(b, i) else {
                    break;
                };
                i = end + 1;
            }
            b'{' => {
                if depth == 0 {
                    start = i + 1;
                }
                depth += 1;
                i += 1;
            }
            b'}' => {
                if depth == 0 {
                    break; // unbalanced — stop, yield what we have
                }
                depth -= 1;
                if depth == 0 {
                    bodies.push(&text[start..i]);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    bodies
}

/// The depth-1 `"key": "string"` fields of a JSON object body (non-string
/// and deeper-nested values are skipped). A string token is a key when a
/// `:` follows it, else the pending key's value.
fn depth1_string_fields(body: &str) -> Vec<(&str, &str)> {
    let b = body.as_bytes();
    let mut fields = Vec::new();
    let mut depth = 0usize;
    let mut pending: Option<&str> = None;
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'"' => {
                let Some(end) = json_string_end(b, i) else {
                    break;
                };
                let s = &body[i + 1..end];
                if depth == 0 {
                    let mut j = end + 1;
                    while j < b.len() && b[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < b.len() && b[j] == b':' {
                        pending = Some(s);
                    } else if let Some(k) = pending.take() {
                        fields.push((k, s));
                    }
                }
                i = end + 1;
            }
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            _ => i += 1,
        }
    }
    fields
}

/// The body of the object value of a depth-1 key (`"image": { … }` → the
/// inner `…`) — an entry's additive facets (`image`, `dll`).
fn depth1_object_body<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let b = body.as_bytes();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'"' => {
                let end = json_string_end(b, i)?;
                if depth == 0 && &body[i + 1..end] == key {
                    let mut j = end + 1;
                    while j < b.len() && b[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < b.len() && b[j] == b':' {
                        j += 1;
                        while j < b.len() && b[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        if j < b.len() && b[j] == b'{' {
                            let mut d = 1usize;
                            let mut k = j + 1;
                            while k < b.len() {
                                match b[k] {
                                    b'"' => {
                                        k = json_string_end(b, k)? + 1;
                                    }
                                    b'{' => {
                                        d += 1;
                                        k += 1;
                                    }
                                    b'}' => {
                                        d -= 1;
                                        if d == 0 {
                                            return Some(&body[j + 1..k]);
                                        }
                                        k += 1;
                                    }
                                    _ => k += 1,
                                }
                            }
                            return None;
                        }
                    }
                }
                i = end + 1;
            }
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

/// The depth-1 `"key": true|false` bool field of a JSON object body —
/// the bare-token twin of depth1_string_fields (string, object, and
/// deeper-nested values read as None: a torn bool is no bool).
fn depth1_bool_field(body: &str, key: &str) -> Option<bool> {
    let b = body.as_bytes();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'"' => {
                let end = json_string_end(b, i)?;
                if depth == 0 && &body[i + 1..end] == key {
                    let mut j = end + 1;
                    while j < b.len() && b[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < b.len() && b[j] == b':' {
                        j += 1;
                        while j < b.len() && b[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        for (token, value) in [("true", true), ("false", false)] {
                            if body[j..].starts_with(token) {
                                let after = body[j + token.len()..].chars().next();
                                if after.is_none_or(|c| {
                                    c == ',' || c == '}' || c == ']' || c.is_ascii_whitespace()
                                }) {
                                    return Some(value);
                                }
                            }
                        }
                        return None;
                    }
                }
                i = end + 1;
            }
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

/// spec 05 §2 (SSOT, tebako#456): the release-index entry is matched by
/// the identity triple (`tebako_version`, `<type>_version`, `platform`)
/// — never by a synthesized asset name. The matched entry's `filename`
/// is the authoritative exe spelling (the factory publishes the windows
/// exe SUFFIX-LESS). `None` when no entry carries the triple (a
/// pre-identity index) or none matches — the caller falls back to the
/// synthesized spelling (the SHA256SUMS-only era) and names the triple
/// in its refusal.
pub fn manifest_entry_for_runtime<'a>(
    text: &'a str,
    runtime_type: &str,
    lang_version: &str,
    tebako_version: &str,
    platform: &str,
) -> Option<ManifestEntry<'a>> {
    let lang_key = format!("{runtime_type}_version");
    for body in top_level_object_bodies(text) {
        let fields = depth1_string_fields(body);
        let get = |key: &str| fields.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
        let matches = get("tebako_version") == Some(tebako_version)
            && get(&lang_key) == Some(lang_version)
            && get("platform") == Some(platform);
        if matches {
            if let Some(filename) = get("filename") {
                return Some(ManifestEntry {
                    filename: filename.to_string(),
                    body,
                });
            }
        }
    }
    None
}

/// The verbatim `filename` of an entry's additive facet (`image`, `dll`)
/// — the authoritative spelling of that facet's asset (spec 05 §2).
/// `None` when the entry declares no such facet or no filename in it.
pub fn manifest_entry_facet_filename(entry: &ManifestEntry, facet: &str) -> Option<String> {
    let body = depth1_object_body(entry.body, facet)?;
    depth1_string_fields(body)
        .into_iter()
        .find(|(k, _)| *k == "filename")
        .map(|(_, v)| v.to_string())
}

/// spec 39 §3: the `image.blksum` row of a release-index entry — the
/// sidecar asset's filename + its sha256 pin, the lazy wire's trust
/// anchor. `Ok(None)` when the entry declares no `image` facet or no
/// `blksum` key (every pre-2026 release — the loud-eager-fallback case
/// when lazy was requested). A PRESENT but torn row (fields missing,
/// empty, or a malformed pin) is `Err`: the index the fetch path
/// already trusted is lying about a trust anchor — never a silent
/// downgrade to eager (tpkg::runtime_store::entry_blksum owns the
/// tebako_json twin; this is the bootstrap's hand-rolled parity).
#[allow(clippy::result_unit_err)] // C-style -1 error by design
pub fn manifest_entry_blksum(entry: &ManifestEntry) -> Result<Option<(String, String)>, ()> {
    let Some(image) = depth1_object_body(entry.body, "image") else {
        return Ok(None);
    };
    if !image.contains("\"blksum\"") {
        return Ok(None);
    }
    let block = depth1_object_body(image, "blksum").ok_or(())?;
    let fields = depth1_string_fields(block);
    let get = |key: &str| {
        fields
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| *v)
            .filter(|s| !s.is_empty())
    };
    match (get("filename"), get("sha256")) {
        (Some(filename), Some(sha256))
            if sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            Ok(Some((filename.to_string(), sha256.to_lowercase())))
        }
        _ => Err(()),
    }
}

/// The verbatim text of the depth-1 `"key": [ … ]` array value of a
/// JSON object body (brackets included) — the hand-rolled twin of
/// `depth1_object_body` for the spec 39 §4 `startup:` list, whose
/// elements carry numbers as well as strings. `None` when the key is
/// absent, its value is not an array, or the array is unterminated.
fn depth1_array_text<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    let b = body.as_bytes();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'"' => {
                let end = json_string_end(b, i)?;
                if depth == 0 && &body[i + 1..end] == key {
                    let mut j = end + 1;
                    while j < b.len() && b[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < b.len() && b[j] == b':' {
                        j += 1;
                        while j < b.len() && b[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        if j < b.len() && b[j] == b'[' {
                            let start = j;
                            let mut d = 1usize;
                            let mut k = j + 1;
                            while k < b.len() {
                                match b[k] {
                                    b'"' => {
                                        k = json_string_end(b, k)? + 1;
                                    }
                                    b'[' => {
                                        d += 1;
                                        k += 1;
                                    }
                                    b']' => {
                                        d -= 1;
                                        if d == 0 {
                                            return Some(&body[start..=k]);
                                        }
                                        k += 1;
                                    }
                                    _ => k += 1,
                                }
                            }
                            return None;
                        }
                    }
                }
                i = end + 1;
            }
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

/// spec 39 §4: the `image.startup` boot set of a release-index entry —
/// the runtime's `startup:` list (path, digest, extent). Empty when the
/// entry declares none (every pre-`startup` card), and every torn
/// element is dropped: the boot set is a PREFETCH HINT and never fails
/// an install (tpkg::runtime_store::entry_startup owns the tebako_json
/// twin; this is the bootstrap's hand-rolled parity).
pub fn manifest_entry_startup(entry: &ManifestEntry) -> Vec<tpkg::lazy::StartupEntry> {
    let Some(image) = depth1_object_body(entry.body, "image") else {
        return Vec::new();
    };
    match depth1_array_text(image, "startup") {
        Some(text) => tpkg::lazy::parse_startup_text(text),
        None => Vec::new(),
    }
}

/// A shard entry's additive `bundle` block (spec 36 §3): the one
/// `<stem>.tar.gz` carrying the leg's bytes (exe + env image + windows
/// DLLs + the closing SHA256SUMS), its sha256 pin, and the declared
/// signature when the line is signing-enabled.
pub struct BundleDecl {
    pub filename: String,
    pub sha256: String,
    pub signature: Option<BundleSignature>,
}

/// The bundle's declared detached-signature block (spec 09 §5's
/// every-served-name rule): the signer pin + the `.asc` asset name
/// within the same release, flowed verbatim like `filename`.
pub struct BundleSignature {
    pub keyid: String,
    pub asc: String,
}

/// The `bundle` block of the entry (spec 36 §3). An INCOMPLETE block is
/// no bundle — the image/dll facet rule, never a guess: the per-file
/// path then breaks LOUD on the missing exe asset (spec 36 §4's compat
/// window — the failure an invalid publish earns), exactly like a
/// pre-bundle reader.
fn manifest_entry_bundle(entry: &ManifestEntry) -> Option<BundleDecl> {
    let body = depth1_object_body(entry.body, "bundle")?;
    let fields = depth1_string_fields(body);
    let get = |key: &str| fields.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    let filename = get("filename")?;
    let sha256 = get("sha256")?;
    if filename.is_empty() || sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let signature = depth1_object_body(body, "signature").and_then(|sig| {
        let fields = depth1_string_fields(sig);
        let get = |key: &str| fields.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
        match (get("keyid"), get("asc")) {
            (Some(keyid), Some(asc)) if !keyid.is_empty() && !asc.is_empty() => {
                Some(BundleSignature {
                    keyid: keyid.to_string(),
                    asc: asc.to_string(),
                })
            }
            _ => None,
        }
    });
    Some(BundleDecl {
        filename: filename.to_string(),
        sha256: sha256.to_lowercase(),
        signature,
    })
}

/// spec 36 §3's co-publish witness (runtime-manifest MINOR 2): the
/// shard's TOP-LEVEL `per_file_assets` bool — `true` declares the release
/// serves the per-file assets (the bare exe, `<stem>.tfs`, the windows
/// dll) as standalone assets BESIDE the bundle, the lazy arm's serving
/// requirement (spec 39 §7). The shard normalizes to the one-entry array
/// shape at the fetch boundary, so the schema's document-top-level key
/// reads as the matched entry's top-level key here. Absent reads false
/// (the additive rule); present but not a bool reads false too — the
/// `manifest_entry_bundle` facet doctrine (a torn facet is no facet): a
/// torn witness never ARMS the lazy gate, the bundle fetch stays the
/// eager default. (tpkg::runtime_store::entry_per_file_assets owns the
/// tebako_json twin; this is the bootstrap's hand-rolled parity.)
pub fn manifest_entry_per_file_assets(entry: &ManifestEntry) -> bool {
    depth1_bool_field(entry.body, "per_file_assets") == Some(true)
}

/// The spec 39 §7 bundle-era gate's decision — evaluated BEFORE the spec
/// 36 §4 era branch: the bundle fetch is SKIPPED exactly when the shard
/// declares a bundle, the lazy mode is on (the default since §10's
/// flip), the shard carries the co-publish witness, AND this host's boot
/// tier can read a seeded entry (`tpkg::lazy::host_boot_reads_lazy` —
/// the windows materialize tier cannot, tebako#853). The per-file exe
/// fetch and resolve_image's lazy seed then install the entry; the
/// bundle is never fetched. Any other combination takes the era branch
/// exactly as before (a bundle-declaring shard without the witness
/// stays eager by construction — its one tar fetch IS the runtime).
fn lazy_arm_skips_bundle(
    bundle: Option<&BundleDecl>,
    lazy_opt_in: bool,
    per_file_assets: bool,
) -> bool {
    bundle.is_some() && lazy_opt_in && per_file_assets && tpkg::lazy::host_boot_reads_lazy()
}

// ---------------------------------------------------------------------
// fat package: install the runtime payload slot
// ---------------------------------------------------------------------

/// Copy `size` bytes at `offset` of `self_file` into `dst`.
fn extract_payload(self_file: &Path, offset: u64, size: u64, dst: &Path) -> Result<(), i32> {
    let mut f = std::fs::File::open(self_file).map_err(|_| -1)?;
    let fsize = f.metadata().map_err(|_| -1)?.len() as i64;
    if fsize < 0 {
        return Err(-1);
    }
    if offset as i64 > fsize || size as i64 > fsize - offset as i64 {
        return Err(-2);
    }
    f.seek(SeekFrom::Start(offset)).map_err(|_| -1)?;
    let mut out = std::fs::File::create(dst).map_err(|_| -1)?;
    let mut left = size;
    let mut buf = [0u8; 65536];
    while left > 0 {
        let chunk = left.min(buf.len() as u64) as usize;
        if f.read_exact(&mut buf[..chunk]).is_err() {
            let _ = remove_file(dst);
            return Err(-1);
        }
        if out.write_all(&buf[..chunk]).is_err() {
            let _ = remove_file(dst);
            return Err(-1);
        }
        left -= chunk as u64;
    }
    out.flush().map_err(|_| -1)?;
    Ok(())
}

/// The cache layout for one runtime entry.
struct CacheLayout {
    root: PathBuf,
    entry_dir: PathBuf,
    exe_path: PathBuf,
    /// The resolved exe spelling: the identity-matched index entry's
    /// `filename` when one is known (the cached index on the hit path —
    /// spec 05 §2), the synthesized `<asset_base><exe_suffix>` fallback
    /// otherwise.
    asset: String,
    /// The asset name without the platform executable suffix; the
    /// synthesized fallback spellings (`<asset_base>.tfs`,
    /// `<asset_base>.dll`) derive from it when no index entry declares
    /// the facet (item 30b, tebako-runtime-ruby#40).
    asset_base: String,
    entry: String,
}

fn install_payload(
    runtime_ref: &str,
    rr: &RuntimeRef,
    self_path: &Path,
    slot: &tpkg::Slot,
    layout: &CacheLayout,
    ux: &mut BootUx,
) -> Result<PathBuf, BootError> {
    let (root, entry_dir, exe_path, asset, entry) = (
        &layout.root,
        &layout.entry_dir,
        &layout.exe_path,
        &layout.asset,
        &layout.entry,
    );
    let expected = runtime_ref_sha256(runtime_ref).map_err(|_| {
        BootError::new(
            EX_TEBAKO_RUNTIME_REF,
            format!(
                "fat package carries no usable payload checksum — runtime_ref \"{runtime_ref}\"\n  expected \"<type>@<version>;tebako=<abi>;sha256=<64 lowercase hex>\""
            ),
        )
    })?;

    let Some(ins) = begin_entry_install(root, entry, exe_path, asset, runtime_ref)? else {
        ux.cached(rr);
        return Ok(exe_path.clone());
    };

    if let Err(rc) = extract_payload(self_path, slot.offset, slot.size, &ins.tmp_asset) {
        cleanup_tmp_entry(&ins.tmp_dir, asset);
        lock_release(ins.lock);
        return if rc == -2 {
            fail(
                EX_TEBAKO_MANIFEST,
                format!(
                    "corrupt tebako manifest trailer in {} (runtime payload slot outside file bounds) — re-stitch the package",
                    self_path.display()
                ),
            )
        } else {
            io_fail(format!(
                "cannot extract the runtime payload from {}",
                self_path.display()
            ))
        };
    }

    let actual = match sha256_file_hex(&ins.tmp_asset) {
        Ok(a) => a,
        Err(e) => {
            cleanup_tmp_entry(&ins.tmp_dir, asset);
            lock_release(ins.lock);
            return Err(BootError::new(
                EX_TEBAKO_IO,
                format!("cannot hash extracted payload: {e}"),
            ));
        }
    };

    if expected != actual {
        cleanup_tmp_entry(&ins.tmp_dir, asset);
        lock_release(ins.lock);
        return fail(
            EX_TEBAKO_SHA,
            format!(
                "SHA256 mismatch for the runtime payload of {} — refusing to install or execute\n  expected: {expected} (from the package's runtime_ref)\n  actual:   {actual}\n  the cache was not touched",
                self_path.display()
            ),
        );
    }

    let origin = format!(
        "runtime_ref={runtime_ref}\npayload={}\nsha256={actual}\n",
        self_path.display()
    );
    publish_entry(ins, entry_dir, exe_path, asset, &actual, &origin)
}

// ---------------------------------------------------------------------
// chain of trust (item 29): trailer signature + per-slot sha256
// ---------------------------------------------------------------------

// ---------------------------------------------------------------------
// chain of trust (item 29): trailer signature + per-slot sha256
// ---------------------------------------------------------------------

/// The tamatebako release root-of-trust fingerprint, compile-time
/// embedded in the bootstrap (item 29 point 1: the root fingerprint is
/// published on tebako.org AND embedded in the artifacts). The
/// dual-mode v6 anchor (64-hex, RFC 9580 §5.5.4), minted 2026-12-12
/// (docs/root-ceremony.md); `TEBAKO_TRUSTED_ROOT` (a fingerprint)
/// extends/overrides it for development.
///
/// This literal stays local: the bootstrap builds WITHOUT tebako-signer
/// when `openpgp-verify` is off. tebako-signer's `V6_ROOT_FINGERPRINT` /
/// `V6_ROOT_PUBLIC_KEY` are the signer's copy of the same ceremony record;
/// tebako-cli's tests assert the two fingerprints agree (spec 00 §10's
/// parity-assertion form of SSOT — the release chains cannot flow one
/// constant across the optional-dependency boundary).
pub const EMBEDDED_ROOT_FINGERPRINT: &str =
    "35E2CD4C9786D6F6AD8A1C31C89A8F23E00AF6B48863E3C1F10D93409659298E";

/// Predecessor roots (tebako-signer's `predecessor_roots`' ceremony
/// record — the parity test asserts the two agree): anchors an earlier
/// ceremony minted, superseded by `EMBEDDED_ROOT_FINGERPRINT`, still
/// trusted for VERIFICATION of the artifacts published under them. A
/// predecessor never starts a successor chain. First entry: the
/// 2026-09-09 classical v4 root. The bootstrap carries no key material
/// and no load probe, so it trusts the whole record on every build: a
/// key a build cannot parse simply never matches a signer.
pub const EMBEDDED_PREDECESSOR_ROOT_FINGERPRINTS: &[&str] =
    &["9E210CA8E9FDE9E6587740B2EFC3C250F7862A48"];

/// A trusted root: fingerprint plus optionally-bundled public key bytes
/// (an env override may point at an armored public key file).
#[cfg(feature = "openpgp-verify")]
struct TrustedRoot {
    fingerprint: String,
    public_key: Option<Vec<u8>>,
}

/// The trusted roots in effect: the embedded root and its predecessors
/// (fingerprints only — their public keys reach the trusted keyring via
/// tebako-signer's embedded export or the normal channel), and the
/// `TEBAKO_TRUSTED_ROOT` override — a fingerprint (public key then
/// expected in the trusted keyring) or a path to an armored public key
/// file. A fingerprint never suffices on its own: the trailer signature
/// is always cryptographically verified against the root's public key.
#[cfg(feature = "openpgp-verify")]
fn trusted_roots() -> Vec<TrustedRoot> {
    let mut roots = Vec::new();
    if !EMBEDDED_ROOT_FINGERPRINT.is_empty() {
        roots.push(TrustedRoot {
            fingerprint: EMBEDDED_ROOT_FINGERPRINT.to_uppercase(),
            public_key: None,
        });
    }
    for fp in EMBEDDED_PREDECESSOR_ROOT_FINGERPRINTS {
        roots.push(TrustedRoot {
            fingerprint: fp.to_uppercase(),
            public_key: None,
        });
    }
    if let Ok(v) = std::env::var("TEBAKO_TRUSTED_ROOT") {
        let v = v.trim();
        if !v.is_empty() {
            let path = Path::new(v);
            if path.is_file() {
                if let Ok(bytes) = std::fs::read(path) {
                    let fp = (|| {
                        let ctx = rnp::Context::new().ok()?;
                        ctx.load_keys(rnp::KeyringFormat::Gpg, &bytes, rnp::LoadSaveFlags::PUBLIC)
                            .ok()?;
                        let mut ids = ctx.identifiers(rnp::IdentifierKind::Fingerprint).ok()?;
                        ids.next()
                    })();
                    if let Some(fp) = fp {
                        roots.push(TrustedRoot {
                            fingerprint: fp.to_uppercase(),
                            public_key: Some(bytes),
                        });
                    }
                }
            } else {
                roots.push(TrustedRoot {
                    fingerprint: v.to_uppercase(),
                    public_key: None,
                });
            }
        }
    }
    roots
}

/// Forward trust through the successor-statement chain (item 29
/// rotation): `$TEBAKO_HOME/keyring/successors/` holds successor
/// statements (`*.asc`) and the successor public keys (`<fingerprint>.pub`)
/// they authorize. When every statement verifies from a trusted root to
/// `signer_fp`, the signer's public key is registered in the trusted
/// keyring and the trailer signature is re-verified against it.
/// Returns Ok(true) only when the final signature verification is Trusted.
#[cfg(feature = "openpgp-verify")]
fn forward_trust_from_successors(
    home: &Path,
    roots: &[TrustedRoot],
    signer_fp: &str,
    region: &[u8],
    signature: &[u8],
    signer_keyid: &[u8; 8],
) -> Result<bool, BootError> {
    let dir = home.join("keyring").join("successors");
    let rd = match std::fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => {
            return Err(BootError::new(
                EX_TEBAKO_IO,
                format!("cannot read {}: {e}", dir.display()),
            ))
        }
    };

    let mut statements: Vec<Vec<u8>> = Vec::new();
    let mut extended: Vec<u8> = tebako_signer::trusted_keyring_bytes(home)
        .map_err(|e| BootError::new(EX_TEBAKO_IO, e.to_string()))?;
    for root in roots {
        if let Some(pk) = &root.public_key {
            extended.extend_from_slice(pk);
        }
    }
    for entry in rd.flatten() {
        let path = entry.path();
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if name.ends_with(".asc") {
            if let Ok(bytes) = std::fs::read(&path) {
                statements.push(bytes);
            }
        } else if name.ends_with(".pub") {
            if let Ok(bytes) = std::fs::read(&path) {
                // the trusted keyring is binary; successor public keys may
                // be armored — dearmor before concatenating
                let bytes = rnp::dearmor_bytes(&bytes).unwrap_or(bytes);
                extended.extend_from_slice(&bytes);
            }
        }
    }
    if statements.is_empty() || roots.is_empty() {
        return Ok(false);
    }

    for root in roots {
        // the signer may be any link in the rotation chain, not only its
        // tip: walk the verified path once and test membership (statement
        // order in the directory is irrelevant — the walk matches
        // predecessors; a broken link simply ends the reachable path).
        let path = tebako_signer::successor_chain_path(&root.fingerprint, &extended, &statements);
        if !path.iter().any(|fp| fp.eq_ignore_ascii_case(signer_fp)) {
            continue;
        }
        // rotation proven: register the signer's public key
        // (distributed alongside the statements) and re-verify
        let pub_path = dir.join(format!("{}.pub", signer_fp.to_uppercase()));
        let Ok(public_key) = std::fs::read(&pub_path) else {
            continue;
        };
        tebako_signer::register_trusted(home, &public_key)
            .map_err(|e| BootError::new(EX_TEBAKO_IO, e.to_string()))?;
        let keyring = tebako_signer::trusted_keyring_bytes(home)
            .map_err(|e| BootError::new(EX_TEBAKO_IO, e.to_string()))?;
        let outcome = tebako_signer::verify_detached(&keyring, region, signature, signer_keyid)
            .map_err(|e| BootError::new(EX_TEBAKO_SIGNATURE, e.to_string()))?;
        if matches!(outcome, tebako_signer::VerifyOutcome::Trusted(_)) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn require_signed_mode() -> bool {
    std::env::var("TEBAKO_REQUIRE_SIGNED").is_ok_and(|v| !v.is_empty() && v != "0")
}

/// Append one line to the audit journal ($TEBAKO_HOME/journal.log).
/// Best-effort: journaling never fails the run.
fn journal(home: &Path, line: &str) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(home);
    let path = home.join("journal.log");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{now} {line}");
    }
}

/// SHA-256 of `size` bytes at `offset` of `path` (streaming, one pass).
fn sha256_region(path: &Path, offset: u64, size: u64) -> Result<[u8; 32], BootError> {
    use sha2::Digest;

    let mut f = std::fs::File::open(path).map_err(|e| BootError {
        code: EX_TEBAKO_IO,
        message: format!("cannot open {} for slot hashing: {e}", path.display()),
    })?;
    f.seek(SeekFrom::Start(offset)).map_err(|e| BootError {
        code: EX_TEBAKO_IO,
        message: format!("cannot seek in {}: {e}", path.display()),
    })?;
    let mut h = sha2::Sha256::new();
    let mut buf = [0u8; 65536];
    let mut left = size;
    while left > 0 {
        let chunk = left.min(buf.len() as u64) as usize;
        f.read_exact(&mut buf[..chunk]).map_err(|e| BootError {
            code: EX_TEBAKO_IO,
            message: format!("cannot read {} for slot hashing: {e}", path.display()),
        })?;
        h.update(&buf[..chunk]);
        left -= chunk as u64;
    }
    Ok(h.finalize().into())
}

fn sha256_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(64);
    for &b in bytes {
        s.push(DIGITS[(b >> 4) as usize] as char);
        s.push(DIGITS[(b & 15) as usize] as char);
    }
    s
}

/// Verify the chain of trust of the package at `self_path` (item 29):
///
/// - v2-signed trailer: the OpenPGP signature must verify against the
///   trusted keyring (`EX_TEBAKO_SIGNATURE` when invalid,
///   `EX_TEBAKO_TRUST` when the signer key is not registered), then every
///   slot's SHA-256 is checked against the trailer's digest array
///   (`EX_TEBAKO_SHA` on mismatch, streaming one pass at install; a
///   trusted-cache marker avoids re-hashing unchanged packages).
/// - v1 (legacy unsigned) trailer: accepted with a loud stderr warning
///   on first acceptance per machine (tebako#400; marker under
///   `~/.tebako/warned-legacy/`, keyed on path|size|mtime) and an
///   audit-journal record on every acceptance — unless
///   TEBAKO_REQUIRE_SIGNED=1, which turns it into a hard
///   `EX_TEBAKO_SIGNATURE` failure. The durable remedy is
///   `tebako press --sign`: v2-signed trailers never warn.
pub fn verify_chain(self_path: &Path, m: &tpkg::Manifest) -> Result<(), BootError> {
    let home = cache_root()?;
    verify_chain_with_home(self_path, m, &home)
}

/// OpenPGP verification of the v2 signed trailer (feature
/// `openpgp-verify`): trusted keyring → embedded/dev roots → successor
/// rotation chain. Failures are named exits (EX_TEBAKO_SIGNATURE /
/// EX_TEBAKO_TRUST); every success path is journaled.
#[cfg(feature = "openpgp-verify")]
fn verify_v2_signature(
    self_path: &Path,
    m: &tpkg::Manifest,
    home: &Path,
    region: &[u8],
    keyid_hex: &str,
) -> Result<(), BootError> {
    let v2 = m.v2.as_ref().expect("v2 presence checked by caller");
    let keyring = tebako_signer::trusted_keyring_bytes(home)
        .map_err(|e| BootError::new(EX_TEBAKO_IO, e.to_string()))?;
    let outcome = tebako_signer::verify_detached(&keyring, region, &v2.signature, &v2.signer_keyid)
        .map_err(|e| BootError::new(EX_TEBAKO_SIGNATURE, e.to_string()))?;
    match outcome {
        tebako_signer::VerifyOutcome::Trusted(_) => {
            journal(
                home,
                &format!(
                    "event=v2-trusted package={} signer={keyid_hex}",
                    self_path.display()
                ),
            );
        }
        tebako_signer::VerifyOutcome::Untrusted(_) => {
            // Before the named trust error: the signer may be the
            // embedded/dev trusted root, or reach trust through the
            // successor-statement rotation chain.
            let signer_fp =
                tebako_signer::signature_issuer_fingerprint(&v2.signature).unwrap_or_default();
            let roots = trusted_roots();
            let mut root_verified = false;
            for root in &roots {
                if !root.fingerprint.eq_ignore_ascii_case(&signer_fp) {
                    continue;
                }
                // fingerprint matches a trusted root: the signature must
                // still cryptographically verify against the root's public
                // key (keyring, or bundled with the override)
                let mut ring = tebako_signer::trusted_keyring_bytes(home)
                    .map_err(|e| BootError::new(EX_TEBAKO_IO, e.to_string()))?;
                if let Some(pk) = &root.public_key {
                    ring.extend_from_slice(pk);
                }
                let outcome =
                    tebako_signer::verify_detached(&ring, region, &v2.signature, &v2.signer_keyid)
                        .map_err(|e| BootError::new(EX_TEBAKO_SIGNATURE, e.to_string()))?;
                if matches!(outcome, tebako_signer::VerifyOutcome::Trusted(_)) {
                    journal(
                        home,
                        &format!(
                            "event=v2-trusted-root package={} signer={signer_fp}",
                            self_path.display()
                        ),
                    );
                    root_verified = true;
                }
                break;
            }
            if !root_verified
                && forward_trust_from_successors(
                    home,
                    &roots,
                    &signer_fp,
                    region,
                    &v2.signature,
                    &v2.signer_keyid,
                )?
            {
                journal(
                    home,
                    &format!(
                        "event=v2-trusted-forwarded package={} signer={signer_fp}",
                        self_path.display()
                    ),
                );
                root_verified = true;
            }
            if !root_verified {
                return fail(
                    EX_TEBAKO_TRUST,
                    format!(
                        "the signer of {} is not in the trusted keyring — refusing to execute\n  signer keyid: {keyid_hex}\n  keyring: {}\n  register the signer's public key with tebako-pkg (TOFU) if you trust it",
                        self_path.display(),
                        tebako_signer::trusted_keyring_path(home).display()
                    ),
                );
            }
        }
        tebako_signer::VerifyOutcome::Invalid(_) => {
            return fail(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "the trailer signature of {} is INVALID — the package or its trailer was tampered with, refusing to execute\n  signer keyid: {keyid_hex}",
                    self_path.display()
                ),
            );
        }
    }
    Ok(())
}

/// The v1-legacy warning cadence (tebako#400): loud on the FIRST
/// acceptance of a given package per machine, silent afterwards — the
/// audit journal still records every acceptance. Returns true exactly
/// once per marker key. Best effort: when the marker cannot be written
/// the warning simply re-prints next run — bookkeeping never breaks a
/// boot.
#[doc(hidden)]
pub fn legacy_warn_due(home: &Path, self_path: &Path) -> bool {
    let marker = legacy_warn_marker(home, self_path);
    if marker.exists() {
        return false;
    }
    if let Some(parent) = marker.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&marker, b"");
    true
}

/// `~/.tebako/warned-legacy/<sha256(path|size|mtime)>` — the key rides
/// path + size + mtime so a re-pressed or replaced binary warns again.
fn legacy_warn_marker(home: &Path, self_path: &Path) -> PathBuf {
    let mut h = sha2::Sha256::new();
    h.update(self_path.as_os_str().as_encoded_bytes());
    if let Ok(md) = std::fs::metadata(self_path) {
        h.update(md.len().to_be_bytes());
        if let Ok(mtime) = md.modified() {
            if let Ok(d) = mtime.duration_since(std::time::UNIX_EPOCH) {
                h.update(d.as_secs().to_be_bytes());
                h.update(d.subsec_nanos().to_be_bytes());
            }
        }
    }
    home.join("warned-legacy").join(sha::hex(&h.finalize()))
}

/// The shared predicate's local name (the bootstrap reads it through
/// [`tpkg::Manifest::carries_package_manifest`] — one definition, four
/// callers: this file, `tebako info`, `tebako-pkg` and the verify card).
fn has_era2_block(m: &tpkg::Manifest) -> bool {
    m.carries_package_manifest()
}

/// What the unsigned-acceptance notice says about the package in hand
/// (spec 09 §3), and the remedy it offers.
fn unsigned_notice(m: &tpkg::Manifest) -> (&'static str, &'static str) {
    if has_era2_block(m) {
        (
            "no signature (unsigned package)",
            "sign it with `tebako press --sign` when a publisher key is available",
        )
    } else {
        (
            "an unsigned v1 (legacy) tpkg trailer",
            "re-bundle the package to give it an era-2 manifest",
        )
    }
}

/// The home-parameterized core of [`verify_chain`] (tests inject a temp
/// home; production resolves it through `cache_root()`).
pub fn verify_chain_with_home(
    self_path: &Path,
    m: &tpkg::Manifest,
    home: &Path,
) -> Result<(), BootError> {
    let Some(v2) = &m.v2 else {
        // Unsigned rule (spec 09 §3). An era-2 package carries its type-2
        // package-manifest block and no signature block; calling that a
        // "v1 (legacy) trailer" was wrong and told an author to re-bundle
        // a package that is already era 2 — the arc-02 stranger
        // walkthrough hit it on the very first press. Only a package with
        // no era-2 block is genuinely v1.
        let (what, hint) = unsigned_notice(m);
        if require_signed_mode() {
            return fail(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "{} carries {what} and TEBAKO_REQUIRE_SIGNED=1 is set — refusing to execute\n  sign the package, or unset TEBAKO_REQUIRE_SIGNED",
                    self_path.display()
                ),
            );
        }
        // tebako#400: the publisher may bake the notice off
        // (TPKG_FLAG_QUIET_NOTICES — the fat-binary distribution model,
        // where the user's trust decision happened at download). User
        // policy (REQUIRE_SIGNED above) outranks the bit; the acceptance
        // is journaled either way.
        if !m.is_quiet_notices() && legacy_warn_due(home, self_path) {
            eprintln!(
                "tebako-bootstrap: WARNING: {} carries {what}\n  — accepted; {hint}",
                self_path.display()
            );
        }
        // The ledger's vocabulary is spec 09 §3's (`legacy-unsigned-accepted`,
        // the name every other reader already journals — spec 40 §5 lists
        // it, and the shim/CLI/doctor all emit it). `era=` says which shape
        // was accepted, so an auditor never has to infer it from the path.
        journal(
            home,
            &format!(
                "event=legacy-unsigned-accepted package={} era={}",
                self_path.display(),
                if has_era2_block(m) { 2 } else { 1 }
            ),
        );
        return Ok(());
    };

    // -- trailer region (shared by both trust modes) ---------------------
    let keyid_hex = v2.signer_keyid_hex();
    let trailer = {
        let mut f = std::fs::File::open(self_path).map_err(|e| BootError {
            code: EX_TEBAKO_IO,
            message: format!(
                "cannot open {} for signature verification: {e}",
                self_path.display()
            ),
        })?;
        let tlen = tpkg::trailer_len(m);
        // The trailer ends before a trailing Mach-O code signature when
        // the package was codesigned post-press.
        let file_end = f.seek(SeekFrom::End(0)).map_err(|e| BootError {
            code: EX_TEBAKO_IO,
            message: format!("cannot seek trailer of {}: {e}", self_path.display()),
        })?;
        let end = tpkg::trailer_end(&mut f, file_end).map_err(|e| BootError {
            code: EX_TEBAKO_IO,
            message: format!("cannot read trailer of {}: {e}", self_path.display()),
        })?;
        f.seek(SeekFrom::Start(end - tlen)).map_err(|e| BootError {
            code: EX_TEBAKO_IO,
            message: format!("cannot seek trailer of {}: {e}", self_path.display()),
        })?;
        let mut buf = vec![0u8; tlen as usize];
        f.read_exact(&mut buf).map_err(|e| BootError {
            code: EX_TEBAKO_IO,
            message: format!("cannot read trailer of {}: {e}", self_path.display()),
        })?;
        buf
    };
    let region = tpkg::v2_signed_region(&trailer).map_err(|_| BootError {
        code: EX_TEBAKO_MANIFEST,
        message: format!(
            "corrupt tebako manifest trailer in {} (bad v2 extension bounds) — re-stitch the package",
            self_path.display()
        ),
    })?;

    #[cfg(feature = "openpgp-verify")]
    verify_v2_signature(self_path, m, home, &region, &keyid_hex)?;

    // -- unverified-first (openpgp-verify disabled) ----------------------
    #[cfg(not(feature = "openpgp-verify"))]
    {
        if require_signed_mode() {
            return fail(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "{} is a signed package, but this tebako-bootstrap was built WITHOUT OpenPGP verification (unverified-first) and cannot honor TEBAKO_REQUIRE_SIGNED=1\n  signer keyid: {keyid_hex}\n  run a verification-enabled bootstrap, or unset TEBAKO_REQUIRE_SIGNED to proceed unverified",
                    self_path.display()
                ),
            );
        }
        eprintln!(
            "tebako-bootstrap: WARNING: {} is a signed package executed UNVERIFIED — this bootstrap was built without OpenPGP verification\n  signer keyid: {keyid_hex}\n  — only run packages from sources you trust",
            self_path.display()
        );
        journal(
            home,
            &format!(
                "event=v2-unverified-accepted package={} signer={keyid_hex}",
                self_path.display()
            ),
        );
    }

    // -- per-slot sha256 (integrity anchor; verified when the feature is
    // enabled, unverified-but-corruption-evident when it is not) ---------
    let marker_key = {
        use sha2::Digest;
        sha256_hex(&sha2::Sha256::digest(region))
    };
    let marker_path = home
        .join("trusted-cache")
        .join(format!("{marker_key}.marker"));
    let meta = std::fs::metadata(self_path).map_err(|e| BootError {
        code: EX_TEBAKO_IO,
        message: format!("cannot stat {}: {e}", self_path.display()),
    })?;
    let size = meta.len();
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);

    if let Ok(marker) = std::fs::read_to_string(&marker_path) {
        let mut parts = marker.split_whitespace();
        let ok = parts.next() == Some(&*size.to_string())
            && parts.next() == Some(&*mtime.to_string())
            && parts.next() == Some(keyid_hex.as_str());
        if ok {
            journal(
                home,
                &format!(
                    "event=v2-slots-cache-hit package={} signer={keyid_hex}",
                    self_path.display()
                ),
            );
            return Ok(());
        }
    }

    for (i, slot) in m.slots.iter().enumerate() {
        let digest = sha256_region(self_path, slot.offset, slot.size)?;
        if digest != v2.slot_digests[i] {
            return fail(
                EX_TEBAKO_SHA,
                format!(
                    "SHA256 mismatch for slot {i} ({}) of {} — refusing to install or execute\n  expected: {} (from the signed trailer)\n  actual:   {}\n  the package content was tampered with after signing",
                    slot.mount_point_str().unwrap_or_default(),
                    self_path.display(),
                    sha256_hex(&v2.slot_digests[i]),
                    sha256_hex(&digest)
                ),
            );
        }
    }

    // publish the trusted-cache marker (best-effort)
    let _ = std::fs::create_dir_all(home.join("trusted-cache"));
    if let Err(e) = std::fs::write(&marker_path, format!("{size} {mtime} {keyid_hex}\n")) {
        journal(
            home,
            &format!(
                "event=trusted-cache-write-failed path={} error={e}",
                marker_path.display()
            ),
        );
    }
    journal(
        home,
        &format!(
            "event=v2-slots-verified package={} signer={keyid_hex}",
            self_path.display()
        ),
    );
    Ok(())
}

// ---------------------------------------------------------------------
// runtime resolution
// ---------------------------------------------------------------------

/// The cache layout for one runtime entry (spec 05 §2, tebako#456): the
/// exe spelling flows from the entry's cached release index when one
/// exists — the identity-matched entry's `filename` — and falls back to
/// the synthesized `<asset_base><exe_suffix>` otherwise (a fat/carried
/// install never fetched an index). `asset_base` deliberately composes
/// the PRE-tebako#716 (engine-less) spelling — era law rule 4: the
/// synthesis exists only for index-less entries (all pre-#716-shaped by
/// construction) and as the old-era leg of download_executable's
/// dual-era shard probe; flowed names are era-agnostic.
fn cache_layout(rr: &RuntimeRef) -> Result<CacheLayout, BootError> {
    let platform = platform_string();
    let id = ReleaseIdentity::of(rr, platform);
    let asset_base = format!("tebako-runtime-{}-{}-{platform}", rr.abi, rr.version);
    let entry = format!("{}-{}-{}-{platform}", rr.r#type, rr.version, rr.abi);
    let root = cache_root()?;
    let entry_dir = root.join("runtimes").join(&entry);
    let asset = std::fs::read_to_string(entry_dir.join("manifest.json"))
        .ok()
        .and_then(|text| id.entry(&text).map(|e| e.filename))
        .unwrap_or_else(|| format!("{asset_base}{}", exe_suffix()));
    Ok(CacheLayout {
        exe_path: entry_dir.join(&asset),
        asset,
        root,
        entry_dir,
        asset_base,
        entry,
    })
}

fn resolve_runtime(
    runtime_ref: &str,
    rr: &RuntimeRef,
    self_path: &Path,
    m: &tpkg::Manifest,
    carried: Option<&tpkg::LockedRuntime>,
) -> Result<(PathBuf, Option<String>), BootError> {
    let layout = cache_layout(rr)?;
    let mut ux = BootUx::new();
    // tebako#400: the package-baked quiet bit silences the same progress
    // lines TEBAKO_NO_PROGRESS does (OR'd into the gate, never cleared).
    ux.prog.set_quiet(m.is_quiet_notices());

    // spec 19 §6.1 / spec 23 §13.2: a self-contained package carries the
    // runtime pair as ordinary trailer slots — the exe (+ windows dll)
    // stages into the runtime cache, the env image stays IN the package
    // and reaches the driver as the `<package>:<slot>` form (spec 17
    // §2.1). The lock's digest pins anchor every staged byte.
    if let Some(lr) = carried {
        return stage_carried_runtime(runtime_ref, rr, self_path, m, &layout, lr, &mut ux);
    }

    // The interpreter: cache hit / fat payload slot / download+verify.
    let base_raw = releases_base();
    let exe = if file_exists(&layout.exe_path) {
        ux.cached(rr);
        layout.exe_path.clone()
    } else {
        let mut payload_exe = None;
        // fat package: the runtime rides along as a payload slot.
        for slot in &m.slots {
            if slot.format_id == tpkg::TPKG_FORMAT_RUNTIME {
                payload_exe = Some(install_payload(
                    runtime_ref,
                    rr,
                    self_path,
                    slot,
                    &layout,
                    &mut ux,
                )?);
                break;
            }
        }
        match payload_exe {
            Some(exe) => exe,
            None => download_executable(runtime_ref, rr, &layout, &mut ux, &base_raw)?,
        }
    };

    // item 30b: the `;image` flag resolves the runtime image alongside.
    let image = if runtime_ref_wants_image(runtime_ref) {
        Some(resolve_image(runtime_ref, rr, &layout, &mut ux, &base_raw)?)
    } else {
        None
    };
    // tebako-runtime-ruby#40: a dll-era (windows) runtime also needs its
    // ruby DLL next to the exe — it rides the same image-era release
    // card, resolved alongside; a no-op when the cached release index
    // declares no dll facet (every POSIX release, pre-#40 windows
    // releases). No handoff: the PE loader finds the DLL on its own.
    if runtime_ref_wants_image(runtime_ref) {
        resolve_dll(runtime_ref, rr, &layout, &mut ux, &base_raw)?;
    }
    // The image value is a wire form, not necessarily a bare path: the
    // carried branch spells it `<package>:<slot>` (spec 17 §2.1).
    Ok((exe, image.map(|p| p.to_string_lossy().into_owned())))
}

fn download_executable(
    runtime_ref: &str,
    rr: &RuntimeRef,
    layout: &CacheLayout,
    ux: &mut BootUx,
    base_raw: &str,
) -> Result<PathBuf, BootError> {
    let (root, entry_dir, entry) = (&layout.root, &layout.entry_dir, &layout.entry);

    let base = skip_file_scheme(base_raw).to_string();
    let local = base_is_local(base_raw);
    // tebako#716 (spec 36 §6): the release tag probes era-ordered — the
    // ≥ 0.17.1 per-platform shard tag, the ≥ 0.17 per-line tag, and the
    // immutable monolithic one.
    // Every index form and asset download below rides the winning base.
    let bases = release_bases(&base, rr);

    if offline_mode() {
        return fail(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "cannot resolve runtime \"{runtime_ref}\": not present in the cache and TEBAKO_OFFLINE is set\n  cache entry: {}\n  would fetch: {}/{}\n  unset TEBAKO_OFFLINE, or set TEBAKO_RUNTIME_MIRROR to a reachable mirror",
                entry_dir.display(),
                bases[0],
                layout.asset
            ),
        );
    }

    ux.resolving(runtime_ref);

    // spec 05 §2 (tebako#456): the index entry — matched by the identity
    // triple, never by a synthesized name — carries the authoritative
    // asset spelling, flowed verbatim into the URL, the cache layout, and
    // the contract gate below. Fetched ahead of the install lock (a pure
    // mirror read): the spelling decides the staging and cache paths.
    // Read shard-first: the per-identity `<stem>.manifest.json`
    // card is the primary form, the release-wide monolith the forever
    // fallback (spec 00 invariant 7). The stem probes dual-era
    // (tebako#716's era law, rule 3): the release's grammar era is
    // unknowable before the card is read, so the new-era spelling
    // (`tebako-runtime-<tebako>-<engine>-<lv>-<platform>`) is tried
    // first and the immutable old-era one (asset_base) follows. A shard
    // serves only when it declares THIS identity (a rebuilt release's
    // different triple never shadows);
    // it is then normalized to the one-element array shape the cached card
    // carries. No readable index at all is the pre-era signal (spec 18 C2;
    // the SHA256SUMS fallback covers checksums only, never the gate).
    let id = ReleaseIdentity::of(rr, platform_string());
    let shard_stems = [
        format!(
            "tebako-runtime-{}-{}-{}-{}.manifest.json",
            rr.abi, rr.r#type, rr.version, id.platform
        ),
        format!("{}.manifest.json", layout.asset_base),
    ];
    let mut index: Option<(String, String, String)> = None;
    let mut tried: Vec<String> = Vec::new();
    'bases: for b in &bases {
        for stem in &shard_stems {
            let url = format!("{b}/{stem}");
            if let Ok(shard) = fetch_text(&url, local) {
                if id.entry(&shard).is_some() {
                    index = Some((format!("[{}]", shard.trim_end()), url, b.clone()));
                    break 'bases;
                }
            }
            tried.push(url);
        }
        let url = format!("{b}/manifest.json");
        match fetch_text(&url, local) {
            Ok(text) => {
                index = Some((text, url, b.clone()));
                break 'bases;
            }
            Err(()) => tried.push(url),
        }
    }
    let Some((manifest_text, card_url, winning_base)) = index else {
        return fail(
            EX_TEBAKO_CONTRACT,
            format!(
                "runtime \"{runtime_ref}\" is pre-era — no readable release index for it\n  tried: {}\n  the release was built by a pre-contract factory; rebuild it with the current tebako-runtime-ruby, or pin a runtime that declares its contract",
                tried.join("\n         ")
            ),
        );
    };
    let sums_url = format!("{winning_base}/SHA256SUMS.txt");
    let asset = id
        .entry(&manifest_text)
        .map(|e| e.filename)
        .unwrap_or_else(|| layout.asset.clone());
    let exe_path = entry_dir.join(&asset);
    let asset_url = format!("{winning_base}/{asset}");

    let Some(ins) = begin_entry_install(root, entry, &exe_path, &asset, runtime_ref)? else {
        ux.cached(rr);
        return Ok(exe_path);
    };

    // The gated index rides the install into the cache entry: the image /
    // dll facets re-resolve from it offline (tebako-runtime-ruby#40), and
    // the next run's cache-hit path flows its spellings (spec 05 §2).
    if let Err(e) = write_small_file(&ins.tmp_dir.join("manifest.json"), &manifest_text) {
        cleanup_tmp_entry(&ins.tmp_dir, &asset);
        lock_release(ins.lock);
        return Err(BootError::new(
            EX_TEBAKO_IO,
            format!(
                "cannot stage the release manifest into {}: {e}",
                ins.tmp_dir.display()
            ),
        ));
    }

    // spec 18 C2: the release card gates BEFORE any asset download —
    // a contract refusal never downloads a byte of the runtime.
    if let Some(e) = contract_gate(runtime_ref, &manifest_text, &asset, &id) {
        cleanup_tmp_entry(&ins.tmp_dir, &asset);
        lock_release(ins.lock);
        return Err(e);
    }

    // spec 36 §4 — the era branch INSIDE the shard case: a shard entry
    // carrying the additive `bundle` block is ONE fetch (bundle +
    // sidecar + `.asc` when declared) — verified, unpacked in-process,
    // every member pinned — landing the whole entry in one tmp+rename.
    // A shard without `bundle` takes the per-file path below, forever
    // (keep-forever, spec 13 §8).
    //
    // spec 39 §7's bundle-era gate evaluates BEFORE the era branch: on a
    // bundle-declaring shard the lazy arm engages ONLY with the lazy
    // mode on (TEBAKO_RUNTIME_LAZY — default on since §10's flip; the
    // bootstrap reads env only; the config tier is the managed shim's —
    // a malformed value is the named 65)
    // AND the shard's co-publish witness (`per_file_assets: true`,
    // spec 36 §3, runtime-manifest MINOR 2 — the exe/image/dll are then
    // served standalone by construction). The engaged arm SKIPS the
    // bundle: the per-file fetch below installs the exe by its
    // standalone pin and resolve_image seeds the image — the bundle is
    // never fetched. A bundle-declaring shard without the witness (or
    // the opt-in off) stays eager by construction: its one tar fetch IS
    // the runtime.
    let shard_entry = id.entry(&manifest_text);
    if let Some(bundle) = shard_entry.as_ref().and_then(manifest_entry_bundle) {
        let lazy_opt_in = match tpkg::settings::resolve_runtime_lazy(
            std::env::var("TEBAKO_RUNTIME_LAZY").ok(),
            None,
        ) {
            Ok(v) => v,
            Err(e) => {
                cleanup_tmp_entry(&ins.tmp_dir, &asset);
                lock_release(ins.lock);
                return fail(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "cannot resolve runtime \"{runtime_ref}\": {e}\n  TEBAKO_RUNTIME_LAZY accepts 1/true/yes or 0/false/no"
                    ),
                );
            }
        };
        let witness = shard_entry
            .as_ref()
            .map(manifest_entry_per_file_assets)
            .unwrap_or(false);
        if !lazy_arm_skips_bundle(Some(&bundle), lazy_opt_in, witness) {
            return download_bundle(
                runtime_ref,
                rr,
                layout,
                ux,
                &winning_base,
                &manifest_text,
                ins,
                &asset,
                &exe_path,
                &id,
                bundle,
            );
        }
    }

    if fetch_asset(&asset_url, local, &ins.tmp_asset, &asset, &mut ux.prog).is_err() {
        cleanup_tmp_entry(&ins.tmp_dir, &asset);
        lock_release(ins.lock);
        return fail(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "cannot resolve runtime \"{runtime_ref}\": download failed\n  url: {asset_url}\n  downloads are in-process (ureq + rustls, webpki-roots) — check the network, or set\n  TEBAKO_RUNTIME_MIRROR to a reachable mirror, or TEBAKO_OFFLINE=1 for cache-only mode"
            ),
        );
    }

    ux.prog.phase("verifying sha256");

    // expected checksum: the (already gated) release manifest primary,
    // SHA256SUMS.txt fallback.
    const DIAG_NAMES: [&str; 5] = [
        "not tried",
        "download failed",
        "read failed",
        "no matching entry",
        "ok",
    ];
    let mut expected: Option<String> = None;
    let mut diag_manifest = 3;
    if let Ok(sha) = sha_from_manifest_json(&manifest_text, &asset) {
        diag_manifest = 4;
        expected = Some(sha);
    }
    let mut diag_sums = 0;
    if expected.is_none() {
        diag_sums = 1;
        let sums_tmp = ins.tmp_dir.join("SHA256SUMS.txt");
        if fetch_url(&sums_url, local, &sums_tmp).is_ok() {
            diag_sums = 2;
            if let Ok(text) = std::fs::read_to_string(&sums_tmp) {
                diag_sums = 3;
                if let Ok(sha) = sha_from_sums(&text, &asset) {
                    diag_sums = 4;
                    expected = Some(sha);
                }
            }
        }
    }
    let Some(expected) = expected else {
        cleanup_tmp_entry(&ins.tmp_dir, &asset);
        lock_release(ins.lock);
        return fail(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "cannot resolve runtime \"{runtime_ref}\": no checksum for {asset} in the release\n  tried: {card_url} ({})\n         {sums_url} ({})",
                DIAG_NAMES[diag_manifest], DIAG_NAMES[diag_sums]
            ),
        );
    };

    let actual = match sha256_file_hex(&ins.tmp_asset) {
        Ok(a) => a,
        Err(e) => {
            cleanup_tmp_entry(&ins.tmp_dir, &asset);
            lock_release(ins.lock);
            return Err(BootError::new(
                EX_TEBAKO_IO,
                format!(
                    "cannot hash downloaded file {}: {e}",
                    ins.tmp_asset.display()
                ),
            ));
        }
    };

    let expected = expected.to_lowercase();
    if expected != actual {
        cleanup_tmp_entry(&ins.tmp_dir, &asset);
        lock_release(ins.lock);
        return fail(
            EX_TEBAKO_SHA,
            format!(
                "SHA256 mismatch for downloaded runtime {asset} — refusing to install or execute\n  expected: {expected} (from {card_url})\n  actual:   {actual}\n  the download was deleted; the cache was not touched"
            ),
        );
    }

    let origin = format!("runtime_ref={runtime_ref}\nurl={asset_url}\nsha256={actual}\n");
    ux.prog.phase("installing (locked)");
    let installed = publish_entry(ins, entry_dir, &exe_path, &asset, &actual, &origin)?;
    let size = std::fs::metadata(&installed).map(|m| m.len()).unwrap_or(0);
    ux.prog.line(&installed_line(entry, size, entry_dir));
    Ok(installed)
}

// ---------------------------------------------------------------------
// runtime image resolution (item 30b, the `;image` flag)
// ---------------------------------------------------------------------

/// Resolve the runtime image into the executable's cache entry: download
/// (same mirror/offline rules), verify against the release index — read
/// shard-first (the per-identity `<stem>.manifest.json`,), the
/// release-wide manifest.json the forever fallback (spec 00 invariant 7),
/// the entry's `image` key primary, SHA256SUMS line fallback — then
/// install read-only with `<image>.sha256`/`<image>.origin` trusted
/// markers. The image is never extracted into the cache.
///
/// The image's spelling is the identity-matched entry's `image.filename`
/// (spec 05 §2, flowed verbatim — from the entry's cached index on the
/// fast path, from the fresh index on the download path); the
/// synthesized `<asset_base>.tfs` is the fallback for index-less entries
/// (a fat-payload install never fetches an index into the entry — its
/// fast path derives the fallback spelling per run).
fn resolve_image(
    runtime_ref: &str,
    rr: &RuntimeRef,
    layout: &CacheLayout,
    ux: &mut BootUx,
    base_raw: &str,
) -> Result<PathBuf, BootError> {
    let (root, entry_dir, entry) = (&layout.root, &layout.entry_dir, &layout.entry);
    let id = ReleaseIdentity::of(rr, platform_string());
    let cached_index = std::fs::read_to_string(entry_dir.join("manifest.json")).ok();
    let mut image_asset = cached_index
        .as_deref()
        .and_then(|text| id.entry(text))
        .and_then(|e| manifest_entry_facet_filename(&e, "image"))
        .unwrap_or_else(|| format!("{}.tfs", layout.asset_base));
    let mut image_path = entry_dir.join(&image_asset);
    let mut marker = entry_dir.join(format!("{image_asset}.sha256"));

    if file_exists(&image_path) && file_exists(&marker) {
        return Ok(image_path);
    }

    // spec 39 §9: a LAZY_SEEDING entry (the seed descriptor present,
    // the image absent) is installed-for-resolution — hand the (absent)
    // image path to the driver, which state-detects it against the
    // descriptor. A torn descriptor is the named error, never a silent
    // re-download.
    match tpkg::lazy::read_descriptor(entry_dir, &image_asset) {
        Ok(Some(_)) => return Ok(image_path),
        Ok(None) => {}
        Err(e) => {
            return fail(
                e.exit_code() as u8,
                format!(
                    "cannot resolve runtime image \"{runtime_ref}\": {e}\n  cache entry: {}\n  remove the corrupt entry and re-run to reinstall it",
                    entry_dir.display()
                ),
            );
        }
    }

    let base = skip_file_scheme(base_raw).to_string();
    let local = base_is_local(base_raw);
    // tebako#716 (spec 36 §6): the release tag probes era-ordered — the
    // ≥ 0.17.1 per-platform shard tag, the ≥ 0.17 per-line tag, and the
    // immutable monolithic one.
    // Every index form and asset download below rides the winning base.
    let bases = release_bases(&base, rr);

    if offline_mode() {
        return fail(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "cannot resolve runtime image \"{runtime_ref}\": not present in the cache and TEBAKO_OFFLINE is set\n  cache entry: {}\n  would fetch: {}/{image_asset}\n  unset TEBAKO_OFFLINE, or set TEBAKO_RUNTIME_MIRROR to a reachable mirror",
                entry_dir.display(),
                bases[0]
            ),
        );
    }

    ux.resolving(runtime_ref);

    // Serialize against other bootstraps installing this entry (the same
    // lock file the executable install uses).
    let locks = root.join("locks");
    mkdir_p(&locks).map_err(|e| {
        BootError::new(
            EX_TEBAKO_IO,
            format!(
                "cannot create tebako cache directories under {}: {e}",
                root.display()
            ),
        )
    })?;
    let lock_path = locks.join(format!("{entry}.lock"));
    let lock = flock_acquire(&lock_path, LOCK_TIMEOUT_MS).map_err(|e| {
        if e.kind() == std::io::ErrorKind::TimedOut {
            BootError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "timed out after {}s waiting for another tebako bootstrap to finish installing \"{runtime_ref}\"\n  lock: {}\n  if no other tebako process is running, remove the stale lock file",
                    LOCK_TIMEOUT_MS / 1000,
                    lock_path.display()
                ),
            )
        } else {
            BootError::new(
                EX_TEBAKO_IO,
                format!("cannot acquire install lock {}: {e}", lock_path.display()),
            )
        }
    })?;

    // re-check under the lock
    if file_exists(&image_path) && file_exists(&marker) {
        lock_release(lock);
        return Ok(image_path);
    }
    if matches!(
        tpkg::lazy::read_descriptor(entry_dir, &image_asset),
        Ok(Some(_))
    ) {
        lock_release(lock);
        return Ok(image_path);
    }

    let tmp_dir = root
        .join("tmp")
        .join(format!("{entry}.{}.image", std::process::id()));
    cleanup_tmp_entry(&tmp_dir, &image_asset);
    if let Err(e) = std::fs::create_dir(&tmp_dir) {
        lock_release(lock);
        return Err(BootError::new(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", tmp_dir.display()),
        ));
    }

    let fail_image = |lock: EntryLock, asset: &str, e: BootError| -> BootError {
        cleanup_tmp_entry(&tmp_dir, asset);
        lock_release(lock);
        e
    };

    // spec 18 C2: the release card gates BEFORE the image download (the
    // image is additive metadata of the exe's package entry — the entry
    // anchored by the executable's filename governs it, the same gate
    // the executable path applies). No readable index at all is the same
    // pre-era signal. Read shard-first: the per-identity
    // `<stem>.manifest.json` primary, the release-wide monolith the
    // forever fallback (spec 00 invariant 7); a shard serves only when it
    // declares THIS identity, then normalizes to the array shape. The
    // stem and tag probe dual-era (tebako#716's era law, rule 3): the
    // release's grammar era is unknowable before the card is read, so the
    // new-era spelling is tried first and the immutable old-era one
    // follows, each under both era-ordered tag bases.
    let manifest_tmp = tmp_dir.join("manifest.json");
    let shard_stems = [
        format!(
            "tebako-runtime-{}-{}-{}-{}.manifest.json",
            rr.abi, rr.r#type, rr.version, id.platform
        ),
        format!("{}.manifest.json", layout.asset_base),
    ];
    let mut index: Option<(String, String, String)> = None;
    let mut tried: Vec<String> = Vec::new();
    'bases: for b in &bases {
        for stem in &shard_stems {
            let url = format!("{b}/{stem}");
            if fetch_url(&url, local, &manifest_tmp).is_ok() {
                if let Ok(text) = std::fs::read_to_string(&manifest_tmp) {
                    if id.entry(&text).is_some() {
                        index = Some((format!("[{}]", text.trim_end()), url, b.clone()));
                        break 'bases;
                    }
                }
            }
            tried.push(url);
        }
        let url = format!("{b}/manifest.json");
        match fetch_url(&url, local, &manifest_tmp)
            .ok()
            .and_then(|()| std::fs::read_to_string(&manifest_tmp).ok())
        {
            Some(text) => {
                index = Some((text, url, b.clone()));
                break 'bases;
            }
            None => tried.push(url),
        }
    }
    let Some((manifest_text, card_url, winning_base)) = index else {
        return Err(fail_image(
            lock,
            &image_asset,
            BootError::new(
                EX_TEBAKO_CONTRACT,
                format!(
                    "runtime \"{runtime_ref}\" is pre-era — no readable release index for it\n  tried: {}\n  the release was built by a pre-contract factory; rebuild it with the current tebako-runtime-ruby, or pin a runtime that declares its contract",
                    tried.join("\n         ")
                ),
            ),
        ));
    };

    // spec 05 §2: the identity-matched entry anchors the gate by ITS
    // filename and carries the image's authoritative spelling — the fresh
    // index wins over the cached/fast-path spelling.
    let entry_match = id.entry(&manifest_text);
    let gate_asset = entry_match
        .as_ref()
        .map(|e| e.filename.clone())
        .unwrap_or_else(|| layout.asset.clone());
    if let Some(e) = contract_gate(runtime_ref, &manifest_text, &gate_asset, &id) {
        return Err(fail_image(lock, &image_asset, e));
    }
    if let Some(flowed) = entry_match
        .as_ref()
        .and_then(|e| manifest_entry_facet_filename(e, "image"))
    {
        if flowed != image_asset {
            image_asset = flowed;
            image_path = entry_dir.join(&image_asset);
            marker = entry_dir.join(format!("{image_asset}.sha256"));
            // a raced install under the flowed spelling
            if file_exists(&image_path) && file_exists(&marker) {
                cleanup_tmp_entry(&tmp_dir, &image_asset);
                lock_release(lock);
                return Ok(image_path);
            }
            if matches!(
                tpkg::lazy::read_descriptor(entry_dir, &image_asset),
                Ok(Some(_))
            ) {
                cleanup_tmp_entry(&tmp_dir, &image_asset);
                lock_release(lock);
                return Ok(image_path);
            }
        }
    }
    let image_url = format!("{winning_base}/{image_asset}");
    let sums_url = format!("{winning_base}/SHA256SUMS.txt");
    let tmp_image = tmp_dir.join(&image_asset);

    // expected checksum: the (already gated) manifest's `image` key
    // primary, SHA256SUMS line fallback (the same sources the
    // executable's checksum uses). Discovered BEFORE the download: the
    // lazy arm (spec 39 §7) needs the pin to decide against streaming a
    // single byte.
    const DIAG_NAMES: [&str; 5] = [
        "not tried",
        "download failed",
        "read failed",
        "no matching entry",
        "ok",
    ];
    let mut expected: Option<String> = None;
    let mut diag_manifest = 3;
    if let Ok(sha) = sha_from_manifest_image(&manifest_text, &image_asset) {
        diag_manifest = 4;
        expected = Some(sha);
    }
    let mut diag_sums = 0;
    if expected.is_none() {
        diag_sums = 1;
        let sums_tmp = tmp_dir.join("SHA256SUMS.txt");
        if fetch_url(&sums_url, local, &sums_tmp).is_ok() {
            diag_sums = 2;
            if let Ok(text) = std::fs::read_to_string(&sums_tmp) {
                diag_sums = 3;
                if let Ok(sha) = sha_from_sums(&text, &image_asset) {
                    diag_sums = 4;
                    expected = Some(sha);
                }
            }
        }
    }
    let Some(expected) = expected else {
        return Err(fail_image(
            lock,
            &image_asset,
            BootError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "cannot resolve runtime image \"{runtime_ref}\": no checksum for {image_asset} in the release\n  tried: {card_url} ({})\n         {sums_url} ({})",
                    DIAG_NAMES[diag_manifest], DIAG_NAMES[diag_sums]
                ),
            ),
        ));
    };
    let expected = expected.to_lowercase();

    // spec 39 §7: the LAZY_SEEDING arm. On by default since §10's flip
    // (TEBAKO_RUNTIME_LAZY=0 opts out); when the mode is on and the
    // release serves the lazy wire (the
    // entry's image.blksum row + sidecar) → write the blksum cache and
    // the seed descriptor INSTEAD of downloading the image: the entry
    // scans as installed,
    // the driver mounts the remote source on demand and seals in the
    // background. The wire is additive — a release without it is the
    // loud eager fallback, never an error; a torn row, a failed
    // sidecar fetch, or a pin mismatch is the named error (the index
    // the fetch path already trusted is lying about a trust anchor).
    let lazy_opt_in = match tpkg::settings::resolve_runtime_lazy(
        std::env::var("TEBAKO_RUNTIME_LAZY").ok(),
        None,
    ) {
        Ok(v) => v,
        Err(e) => {
            return Err(fail_image(
                lock,
                &image_asset,
                BootError::new(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "cannot resolve runtime image \"{runtime_ref}\": {e}\n  TEBAKO_RUNTIME_LAZY accepts 1/true/yes or 0/false/no"
                    ),
                ),
            ));
        }
    };
    // tebako#853: the host gate — the windows materialize tier extracts a
    // host tree from the image FILE, so a seeded entry it cannot read;
    // an opt-in there degrades to the loud eager fetch below.
    if lazy_opt_in && !tpkg::lazy::host_boot_reads_lazy() {
        eprintln!(
            "tebako-bootstrap: warning: runtime \"{runtime_ref}\" cannot install lazily — this host's boot tier extracts a host tree from the env image file, which a seeded entry does not have until it seals; fetching the env image whole (the loud eager fallback)"
        );
    }
    if lazy_opt_in && tpkg::lazy::host_boot_reads_lazy() {
        let blksum_row = match entry_match.as_ref().map(manifest_entry_blksum) {
            None | Some(Ok(None)) => None,
            Some(Ok(Some(row))) => Some(row),
            Some(Err(())) => {
                return Err(fail_image(
                    lock,
                    &image_asset,
                    BootError::new(
                        EX_TEBAKO_MANIFEST,
                        format!(
                            "cannot resolve runtime image \"{runtime_ref}\": the release index's image.blksum row is torn\n  index: {card_url}\n  the row is present but lacks a usable filename/sha256 — re-publish the runtime, or set TEBAKO_RUNTIME_LAZY=0 for the eager install"
                        ),
                    ),
                ));
            }
        };
        if let Some((sidecar_asset, sidecar_pin)) = blksum_row {
            let sidecar_url = format!("{winning_base}/{sidecar_asset}");
            let sidecar_tmp = tmp_dir.join(&sidecar_asset);
            match fetch_sidecar(&sidecar_url, local, &sidecar_tmp) {
                SidecarFetch::Missing => {}
                SidecarFetch::Failed => {
                    return Err(fail_image(
                        lock,
                        &image_asset,
                        BootError::new(
                            EX_TEBAKO_UNAVAILABLE,
                            format!(
                                "cannot resolve runtime image \"{runtime_ref}\": the blksum sidecar download failed\n  url: {sidecar_url}\n  the release declares the lazy wire but does not serve it — check the network, or set TEBAKO_RUNTIME_LAZY=0 for the eager install"
                            ),
                        ),
                    ));
                }
                SidecarFetch::Fetched => {
                    let sidecar_bytes = match std::fs::read(&sidecar_tmp) {
                        Ok(bytes) => bytes,
                        Err(e) => {
                            return Err(fail_image(
                                lock,
                                &image_asset,
                                BootError::new(
                                    EX_TEBAKO_IO,
                                    format!(
                                        "cannot read the fetched blksum sidecar {}: {e}",
                                        sidecar_tmp.display()
                                    ),
                                ),
                            ));
                        }
                    };
                    let actual_pin = tpkg::lazy::sha256_hex(&sidecar_bytes);
                    if actual_pin != sidecar_pin {
                        return Err(fail_image(
                            lock,
                            &image_asset,
                            BootError::new(
                                EX_TEBAKO_SHA,
                                format!(
                                    "SHA256 mismatch for the blksum sidecar {sidecar_asset} — refusing the lazy install\n  expected: {sidecar_pin} (from {card_url})\n  actual:   {actual_pin}\n  the cache was not touched"
                                ),
                            ),
                        ));
                    }
                    let blksum = match std::str::from_utf8(&sidecar_bytes)
                        .ok()
                        .map(tpkg::lazy::Blksum::parse)
                    {
                        Some(Ok(parsed)) => parsed,
                        Some(Err(e)) => {
                            return Err(fail_image(
                                lock,
                                &image_asset,
                                BootError::new(
                                    e.exit_code() as u8,
                                    format!(
                                        "cannot resolve runtime image \"{runtime_ref}\": {e}\n  sidecar: {sidecar_url}"
                                    ),
                                ),
                            ));
                        }
                        None => {
                            return Err(fail_image(
                                lock,
                                &image_asset,
                                BootError::new(
                                    EX_TEBAKO_MANIFEST,
                                    format!(
                                        "cannot resolve runtime image \"{runtime_ref}\": the blksum sidecar is not UTF-8\n  sidecar: {sidecar_url}"
                                    ),
                                ),
                            ));
                        }
                    };
                    if blksum.sha256 != expected {
                        return Err(fail_image(
                            lock,
                            &image_asset,
                            BootError::new(
                                EX_TEBAKO_SHA,
                                format!(
                                    "the blksum sidecar's whole-image sha256 disagrees with the release pin for {image_asset} — refusing the lazy install\n  sidecar: {} (from {sidecar_url})\n  release: {expected} (from {card_url})",
                                    blksum.sha256
                                ),
                            ),
                        ));
                    }
                    let seed = tpkg::lazy::LazySeed {
                        source: image_url.clone(),
                        sha256: expected.clone(),
                        blksum_sha256: sidecar_pin,
                        size_bytes: blksum.size_bytes,
                        group_count: blksum.group_count(),
                        startup: entry_match
                            .as_ref()
                            .map(manifest_entry_startup)
                            .unwrap_or_default(),
                    };
                    // The sidecar cache lands BEFORE the descriptor (the
                    // commit point): a LAZY_SEEDING entry never names a
                    // seed whose mount-open would owe the network a
                    // sidecar GET (spec 39 §3's cached-blksum arm).
                    if let Err(e) =
                        tpkg::lazy::write_blksum_cache(entry_dir, &image_asset, &sidecar_bytes)
                    {
                        return Err(fail_image(
                            lock,
                            &image_asset,
                            BootError::new(
                                e.exit_code() as u8,
                                format!("cannot resolve runtime image \"{runtime_ref}\": {e}"),
                            ),
                        ));
                    }
                    if let Err(e) = tpkg::lazy::write_descriptor(entry_dir, &image_asset, &seed) {
                        return Err(fail_image(
                            lock,
                            &image_asset,
                            BootError::new(
                                e.exit_code() as u8,
                                format!("cannot resolve runtime image \"{runtime_ref}\": {e}"),
                            ),
                        ));
                    }
                    cleanup_tmp_entry(&tmp_dir, &image_asset);
                    lock_release(lock);
                    ux.prog.line(&format!(
                        "runtime env image {image_asset} ({}) — lazy: seeding on demand, sealing in background",
                        tebako_term::human_bytes(blksum.size_bytes)
                    ));
                    return Ok(image_path);
                }
            }
        }
        // The loud eager fallback (spec 39 §7): the release does not
        // serve the lazy wire — the run stays a run, eagerly, and the
        // journal says why. On a BUNDLE-era line the eager default stays
        // the bundle fetch (spec 39 §7 / spec 36 §4): the image lands as
        // the bundle's pinned member, never the standalone asset.
        let bundle = entry_match.as_ref().and_then(manifest_entry_bundle);
        let eager = match &bundle {
            Some(b) => format!("the release bundle {}", b.filename),
            None => format!("the eager download of {image_asset}"),
        };
        eprintln!(
            "tebako-bootstrap: the lazy mount mode is on (the default) but this release does not serve the lazy wire (no image.blksum row/sidecar) — falling back to {eager}"
        );
        journal(
            root,
            &format!("event=lazy-fallback runtime_ref={runtime_ref} reason=blksum-missing"),
        );
        if let Some(bundle) = bundle {
            return install_image_from_bundle(
                runtime_ref,
                rr,
                layout,
                ux,
                &winning_base,
                &manifest_text,
                &tmp_dir,
                &gate_asset,
                &image_asset,
                &image_path,
                &id,
                &bundle,
                lock,
            );
        }
    }

    if fetch_asset(&image_url, local, &tmp_image, &image_asset, &mut ux.prog).is_err() {
        return Err(fail_image(
            lock,
            &image_asset,
            BootError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "cannot resolve runtime image \"{runtime_ref}\": download failed\n  url: {image_url}\n  downloads are in-process (ureq + rustls, webpki-roots) — check the network, or set\n  TEBAKO_RUNTIME_MIRROR to a reachable mirror, or TEBAKO_OFFLINE=1 for cache-only mode"
                ),
            ),
        ));
    }

    ux.prog.phase("verifying sha256");

    let actual = match sha256_file_hex(&tmp_image) {
        Ok(a) => a,
        Err(e) => {
            return Err(fail_image(
                lock,
                &image_asset,
                BootError::new(
                    EX_TEBAKO_IO,
                    format!("cannot hash downloaded file {}: {e}", tmp_image.display()),
                ),
            ));
        }
    };

    if expected != actual {
        return Err(fail_image(
            lock,
            &image_asset,
            BootError::new(
                EX_TEBAKO_SHA,
                format!(
                    "SHA256 mismatch for downloaded runtime image {image_asset} — refusing to install or execute\n  expected: {expected} (from {card_url})\n  actual:   {actual}\n  the download was deleted; the cache was not touched"
                ),
            ),
        ));
    }

    // Install: the image is immutable (0444) with trusted markers.
    ux.prog.phase("installing (locked)");
    make_readonly(&tmp_image);
    if let Err(e) = os_rename(&tmp_image, &image_path) {
        return Err(fail_image(
            lock,
            &image_asset,
            BootError::new(
                EX_TEBAKO_IO,
                format!(
                    "cannot install runtime image into the cache ({} -> {}): {e}",
                    tmp_image.display(),
                    image_path.display()
                ),
            ),
        ));
    }
    let _ = write_small_file(&marker, &format!("{actual}  {image_asset}\n"));
    let _ = write_small_file(
        &entry_dir.join(format!("{image_asset}.origin")),
        &format!("runtime_ref={runtime_ref}\nurl={image_url}\nsha256={actual}\n"),
    );
    cleanup_tmp_entry(&tmp_dir, &image_asset);
    lock_release(lock);
    let size = std::fs::metadata(&image_path).map(|m| m.len()).unwrap_or(0);
    ux.prog.line(&installed_line(&image_asset, size, entry_dir));
    Ok(image_path)
}

// ---------------------------------------------------------------------
// runtime ruby DLL resolution (tebako-runtime-ruby#40, windows runtimes)
// ---------------------------------------------------------------------

/// Resolve the windows ruby DLL (`<asset_base>.dll`) into the
/// executable's cache entry when the release declares the additive `dll`
/// facet: download (same mirror/offline rules as the image), verify
/// against the declared sha256, install read-only AS `install_as` — the
/// PE name the exe and the extension .so's import, never the asset name
/// (assets are unique per leg; two same-ABI legs share the PE name) —
/// with `<install_as>.sha256`/`<install_as>.origin` trusted markers. The
/// PE loader resolves the exe's imports against the exe's own directory
/// first, so the DLL must sit next to the exe. `Ok(None)` when the
/// release declares no dll facet (every POSIX release, pre-#40 windows
/// releases) — the facet is declared, never derived.
///
/// The facet source is the entry's cached release index (the verified
/// lean install leaves manifest.json in the entry), so a cached run
/// never re-fetches the index — a run stays a run, offline-safe. An
/// entry without a cached index (the fat-payload path never fetches one)
/// declares nothing here.
fn resolve_dll(
    runtime_ref: &str,
    rr: &RuntimeRef,
    layout: &CacheLayout,
    ux: &mut BootUx,
    base_raw: &str,
) -> Result<Option<PathBuf>, BootError> {
    let (root, entry_dir, entry) = (&layout.root, &layout.entry_dir, &layout.entry);

    let Ok(manifest_text) = std::fs::read_to_string(entry_dir.join("manifest.json")) else {
        return Ok(None);
    };
    // spec 05 §2: the identity-matched entry's `dll.filename` is the
    // authoritative facet spelling (flowed verbatim); the synthesized
    // `<asset_base>.dll` is the fallback for a pre-identity index.
    let id = ReleaseIdentity::of(rr, platform_string());
    let dll_asset = id
        .entry(&manifest_text)
        .and_then(|e| manifest_entry_facet_filename(&e, "dll"))
        .unwrap_or_else(|| format!("{}.dll", layout.asset_base));
    let Ok(install_as) = dll_install_as_from_manifest(&manifest_text, &dll_asset) else {
        return Ok(None);
    };
    let dll_path = entry_dir.join(&install_as);
    let marker = entry_dir.join(format!("{install_as}.sha256"));
    if file_exists(&dll_path) && file_exists(&marker) {
        return Ok(Some(dll_path));
    }
    let Ok(expected) = sha_from_manifest_image(&manifest_text, &dll_asset) else {
        return Ok(None); // an incomplete facet is no facet — never guess
    };
    if install_as.contains('/') || install_as.contains('\\') {
        return fail(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "release manifest dll facet for {} carries an unusable install_as (\"{install_as}\") — the PE name must be a bare file name — refusing to install or execute",
                layout.asset
            ),
        );
    }

    let base = skip_file_scheme(base_raw).to_string();
    let local = base_is_local(base_raw);
    // tebako#716 (spec 36 §6): the dll rides the same era-ordered tag
    // probe as the executable/image — first success wins.
    let bases = release_bases(&base, rr);

    if offline_mode() {
        return fail(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "cannot resolve runtime dll \"{runtime_ref}\": not present in the cache and TEBAKO_OFFLINE is set\n  cache entry: {}\n  would fetch: {}/{dll_asset}\n  unset TEBAKO_OFFLINE, or set TEBAKO_RUNTIME_MIRROR to a reachable mirror",
                entry_dir.display(),
                bases[0]
            ),
        );
    }

    ux.resolving(runtime_ref);

    // Serialize against other bootstraps installing this entry (the same
    // lock file the executable and image installs use).
    let locks = root.join("locks");
    mkdir_p(&locks).map_err(|e| {
        BootError::new(
            EX_TEBAKO_IO,
            format!(
                "cannot create tebako cache directories under {}: {e}",
                root.display()
            ),
        )
    })?;
    let lock_path = locks.join(format!("{entry}.lock"));
    let lock = flock_acquire(&lock_path, LOCK_TIMEOUT_MS).map_err(|e| {
        if e.kind() == std::io::ErrorKind::TimedOut {
            BootError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "timed out after {}s waiting for another tebako bootstrap to finish installing \"{runtime_ref}\"\n  lock: {}\n  if no other tebako process is running, remove the stale lock file",
                    LOCK_TIMEOUT_MS / 1000,
                    lock_path.display()
                ),
            )
        } else {
            BootError::new(
                EX_TEBAKO_IO,
                format!("cannot acquire install lock {}: {e}", lock_path.display()),
            )
        }
    })?;

    // re-check under the lock
    if file_exists(&dll_path) && file_exists(&marker) {
        lock_release(lock);
        return Ok(Some(dll_path));
    }

    let tmp_dir = root
        .join("tmp")
        .join(format!("{entry}.{}.dll", std::process::id()));
    let tmp_dll = tmp_dir.join(&dll_asset);
    cleanup_tmp_entry(&tmp_dir, &dll_asset);
    if let Err(e) = std::fs::create_dir(&tmp_dir) {
        lock_release(lock);
        return Err(BootError::new(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", tmp_dir.display()),
        ));
    }

    let fail_dll = |lock: EntryLock, e: BootError| -> BootError {
        cleanup_tmp_entry(&tmp_dir, &dll_asset);
        lock_release(lock);
        e
    };

    let mut dll_url = String::new();
    let mut fetched = false;
    for b in &bases {
        dll_url = format!("{b}/{dll_asset}");
        if fetch_asset(&dll_url, local, &tmp_dll, &dll_asset, &mut ux.prog).is_ok() {
            fetched = true;
            break;
        }
    }
    if !fetched {
        return Err(fail_dll(
            lock,
            BootError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "cannot resolve runtime dll \"{runtime_ref}\": download failed\n  url: {dll_url}\n  downloads are in-process (ureq + rustls, webpki-roots) — check the network, or set\n  TEBAKO_RUNTIME_MIRROR to a reachable mirror, or TEBAKO_OFFLINE=1 for cache-only mode"
                ),
            ),
        ));
    }

    ux.prog.phase("verifying sha256");

    let actual = match sha256_file_hex(&tmp_dll) {
        Ok(a) => a,
        Err(e) => {
            return Err(fail_dll(
                lock,
                BootError::new(
                    EX_TEBAKO_IO,
                    format!("cannot hash downloaded file {}: {e}", tmp_dll.display()),
                ),
            ));
        }
    };

    let expected = expected.to_lowercase();
    if expected != actual {
        return Err(fail_dll(
            lock,
            BootError::new(
                EX_TEBAKO_SHA,
                format!(
                    "SHA256 mismatch for downloaded runtime dll {dll_asset} — refusing to install or execute\n  expected: {expected} (from the cached release manifest)\n  actual:   {actual}\n  the download was deleted; the cache was not touched"
                ),
            ),
        ));
    }

    // Install: the dll is immutable (0444) with trusted markers, AS
    // install_as next to the exe.
    ux.prog.phase("installing (locked)");
    make_readonly(&tmp_dll);
    if let Err(e) = os_rename(&tmp_dll, &dll_path) {
        return Err(fail_dll(
            lock,
            BootError::new(
                EX_TEBAKO_IO,
                format!(
                    "cannot install the runtime dll into the cache ({} -> {}): {e}",
                    tmp_dll.display(),
                    dll_path.display()
                ),
            ),
        ));
    }
    let _ = write_small_file(&marker, &format!("{actual}  {install_as}\n"));
    let _ = write_small_file(
        &entry_dir.join(format!("{install_as}.origin")),
        &format!("runtime_ref={runtime_ref}\nurl={dll_url}\nsha256={actual}\n"),
    );
    cleanup_tmp_entry(&tmp_dir, &dll_asset);
    lock_release(lock);
    let size = std::fs::metadata(&dll_path).map(|m| m.len()).unwrap_or(0);
    ux.prog.line(&installed_line(&install_as, size, entry_dir));
    Ok(Some(dll_path))
}

// ---------------------------------------------------------------------
// the release bundle fetch (spec 36 §4): one `<stem>.tar.gz` per leg
// ---------------------------------------------------------------------

/// The named spec 36 §7 error — a member-grammar violation, a member-set
/// mismatch against the shard, a member checksum mismatch, or an
/// undecodable tar/gzip stream. Exit 70's integrity class
/// (EX_TEBAKO_SHA); the message names the member and the shard it
/// disagrees with. Never a best-effort unpack, never a skipped member,
/// never a partial store write (the caller drops the staging dir).
fn invalid_bundle_err(bundle: &str, member: &str, detail: &str) -> BootError {
    BootError::new(
        EX_TEBAKO_SHA,
        format!(
            "invalid release bundle {bundle} (member {member}): {detail} — the bundle disagrees with the shard that declared it — refusing to install or execute\n  nothing was installed"
        ),
    )
}

fn invalid_bundle<T>(bundle: &str, member: &str, detail: &str) -> Result<T, BootError> {
    Err(invalid_bundle_err(bundle, member, detail))
}

/// One member the shard declares the bundle carries: the served
/// basename plus the per-member pin (the shard's sha fields pin the
/// UNPACKED bytes, spec 36 §3).
struct BundleMember {
    name: String,
    sha256: String,
}

/// The `SHA256SUMS` member is the one member no shard pin covers, so it
/// is read into memory for the cross-check — bound it (one coreutils
/// line per member is ~70 bytes; a megabyte is far past any real bundle).
const SUMS_MEMBER_CAP: u64 = 1 << 20;

/// Unpack + verify one fetched bundle (spec 36 §2's grammar and §4's
/// checks; the same semantics tebako-cli's runtime_bundle module
/// carries — the size-gated bootstrap cannot link that crate, so both
/// pin spec 36): regular files only, bare relative basenames, the
/// member SET exactly the shard's declarations plus the closing
/// SHA256SUMS (LAST — a member after it violates the grammar), every
/// member's streamed sha256 against its pin, and the in-bundle
/// SHA256SUMS agreeing with the member bytes. Verified members are
/// staged inside `tmp_dir` under their member names. On ANY failure the
/// staged files are removed.
fn unpack_runtime_bundle(
    bundle_path: &Path,
    bundle_name: &str,
    expected: &[BundleMember],
    tmp_dir: &Path,
) -> Result<Vec<(String, String)>, BootError> {
    let mut staged: Vec<PathBuf> = Vec::new();
    let result =
        unpack_runtime_bundle_inner(bundle_path, bundle_name, expected, tmp_dir, &mut staged);
    if result.is_err() {
        for path in &staged {
            let _ = remove_file(path);
        }
    }
    result
}

fn unpack_runtime_bundle_inner(
    bundle_path: &Path,
    bundle_name: &str,
    expected: &[BundleMember],
    tmp_dir: &Path,
    staged: &mut Vec<PathBuf>,
) -> Result<Vec<(String, String)>, BootError> {
    let file = std::fs::File::open(bundle_path).map_err(|e| {
        BootError::new(
            EX_TEBAKO_IO,
            format!(
                "cannot open downloaded bundle {}: {e}",
                bundle_path.display()
            ),
        )
    })?;
    let gz = omnizip::archive_core::formats::gzip::gzip_reader(file);
    let mut archive = tar::Archive::new(gz);
    let undecodable = |member: &str| {
        invalid_bundle_err(bundle_name, member, "the tar/gzip stream is undecodable")
    };
    let mut unpacked: Vec<(String, String)> = Vec::new(); // (member name, sha256)
    let mut sums_seen = false;
    let entries = archive.entries().map_err(|_| undecodable(bundle_name))?;
    for entry in entries {
        let mut entry = entry.map_err(|_| undecodable(bundle_name))?;
        let path = entry
            .path()
            .map_err(|_| undecodable(bundle_name))?
            .into_owned();
        // The §2 grammar: a bare relative basename — nothing else (no
        // directories, no absolute paths, no `..` segments).
        let mut comps = path.components();
        let name = match (comps.next(), comps.next()) {
            (Some(std::path::Component::Normal(n)), None) => n.to_string_lossy().into_owned(),
            _ => {
                return invalid_bundle(
                    bundle_name,
                    &path.to_string_lossy(),
                    "member names must be bare relative file names (no directories, no absolute paths, no `..` segments)",
                );
            }
        };
        if sums_seen {
            return invalid_bundle(
                bundle_name,
                &name,
                "SHA256SUMS is the closing member — no member may follow it",
            );
        }
        if entry.header().entry_type() != tar::EntryType::Regular {
            return invalid_bundle(
                bundle_name,
                &name,
                "bundle members are regular files only (no directories, symlinks, or device nodes)",
            );
        }
        if name == "SHA256SUMS" {
            let mut text = String::new();
            Read::take(entry, SUMS_MEMBER_CAP + 1)
                .read_to_string(&mut text)
                .map_err(|_| undecodable("SHA256SUMS"))?;
            if text.len() as u64 > SUMS_MEMBER_CAP {
                return invalid_bundle(
                    bundle_name,
                    "SHA256SUMS",
                    "the checksum member exceeds its size bound",
                );
            }
            sums_seen = true;
            check_bundle_sums(bundle_name, &text, &unpacked)?;
            continue;
        }
        let Some(pin) = expected.iter().find(|m| m.name == name) else {
            return invalid_bundle(bundle_name, &name, "the shard does not declare this member");
        };
        let stage = tmp_dir.join(&name);
        let mut out = std::fs::File::create(&stage).map_err(|e| {
            BootError::new(
                EX_TEBAKO_IO,
                format!("cannot stage {} in {}: {e}", name, tmp_dir.display()),
            )
        })?;
        staged.push(stage);
        let mut hasher = sha2::Sha256::new();
        let mut buf = [0u8; 65536];
        loop {
            let n = entry.read(&mut buf).map_err(|_| undecodable(&name))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(|e| {
                BootError::new(
                    EX_TEBAKO_IO,
                    format!("cannot stage {name} in {}: {e}", tmp_dir.display()),
                )
            })?;
            hasher.update(&buf[..n]);
        }
        let actual = sha256_hex(&hasher.finalize());
        if !actual.eq_ignore_ascii_case(&pin.sha256) {
            return invalid_bundle(
                bundle_name,
                &name,
                &format!(
                    "member checksum mismatch — the shard pins {}, the bundle carries {actual}",
                    pin.sha256
                ),
            );
        }
        unpacked.push((name, actual));
    }
    if !sums_seen {
        return invalid_bundle(
            bundle_name,
            "SHA256SUMS",
            "the closing SHA256SUMS member is absent",
        );
    }
    // The exact member SET: every shard-declared member must have
    // appeared (extras were refused inline above).
    for pin in expected {
        if !unpacked.iter().any(|(name, _)| name == &pin.name) {
            return invalid_bundle(
                bundle_name,
                &pin.name,
                "the shard declares this member but the bundle does not carry it",
            );
        }
    }
    Ok(unpacked)
}

/// The in-bundle `SHA256SUMS` (coreutils `<sha>  <file>` lines, a `*`
/// prefix tolerated) must cover exactly the already-verified members
/// and agree with their bytes (spec 36 §4's cross-check).
fn check_bundle_sums(
    bundle_name: &str,
    text: &str,
    unpacked: &[(String, String)],
) -> Result<(), BootError> {
    let mut seen: Vec<(&str, &str)> = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches(['\r', ' ', '\t']);
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let (Some(sha), Some(file)) = (parts.next(), parts.next()) else {
            return invalid_bundle(
                bundle_name,
                "SHA256SUMS",
                "a SHA256SUMS line is not \"<sha256>  <file>\"",
            );
        };
        let file = file.trim().trim_start_matches('*');
        if !(sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())) {
            return invalid_bundle(
                bundle_name,
                "SHA256SUMS",
                "a SHA256SUMS line carries no 64-hex digest",
            );
        }
        seen.push((sha, file));
    }
    for (sha, file) in &seen {
        match unpacked.iter().find(|(name, _)| name == file) {
            Some((name, actual)) if actual.eq_ignore_ascii_case(sha) => {
                let _ = name;
            }
            Some((name, _)) => {
                return invalid_bundle(
                    bundle_name,
                    name,
                    "SHA256SUMS disagrees with the member bytes",
                );
            }
            None => {
                return invalid_bundle(
                    bundle_name,
                    file,
                    "SHA256SUMS names a member the bundle does not carry",
                );
            }
        }
    }
    for (name, _) in unpacked {
        if !seen.iter().any(|(_, f)| f == name) {
            return invalid_bundle(bundle_name, name, "SHA256SUMS does not pin this member");
        }
    }
    Ok(())
}

/// Drop a failed bundle install's staging dir (it holds the downloaded
/// bundle and any unpacked members — more than cleanup_tmp_entry's
/// fixed spelling list) and release the entry lock.
fn abort_bundle_install(ins: EntryInstall, e: BootError) -> BootError {
    let _ = std::fs::remove_dir_all(&ins.tmp_dir);
    lock_release(ins.lock);
    e
}

/// The verified, unpacked bundle (spec 36 §4's fetch half — the shared
/// front of the era branch's install (download_bundle) and the lazy
/// arm's bundle-line fallback (spec 39 §7)): the members staged under
/// the caller's tmp dir as `(member name, verified sha256)` — the
/// shard's per-member pins — plus the exe's manifest pin (lowercased)
/// and the dll member's declared PE install spelling when the shard
/// declares a dll. The bundle archive itself is dropped after the
/// unpack.
struct UnpackedBundle {
    members: Vec<(String, String)>,
    exe_sha: String,
    dll: Option<(String, String)>,
}

/// The spec 36 §4 bundle fetch's front half: download the bundle (+ its
/// `.sha256` sidecar, + the `.asc` when `bundle.signature` declares
/// one), verify the detached signature FIRST when declared (spec 09 §4's
/// runtime-fetch point — always strict when this bootstrap carries
/// OpenPGP verification; the REQUIRE_SIGNED gate fires BEFORE the
/// download otherwise), verify the bundle sha256 against the sidecar
/// AND the shard pin, unpack in-process with the §2 member-grammar
/// validation, verify EVERY member against the shard's per-member pins.
/// The caller owns its tmp dir and the entry lock on EVERY path — an
/// Err returns uncleaned.
#[allow(clippy::too_many_arguments)]
fn fetch_unpack_bundle(
    runtime_ref: &str,
    rr: &RuntimeRef,
    layout: &CacheLayout,
    ux: &mut BootUx,
    base_raw: &str,
    manifest_text: &str,
    tmp_dir: &Path,
    asset: &str,
    id: &ReleaseIdentity,
    bundle: &BundleDecl,
) -> Result<UnpackedBundle, BootError> {
    let base = skip_file_scheme(base_raw).to_string();
    let local = base_is_local(base_raw);
    // base_raw is the winning release base (the tag segment already
    // carried, tebako#716) — assets compose flat beneath it.
    let bundle_url = format!("{base}/{}", bundle.filename);
    let sidecar_url = format!("{bundle_url}.sha256");

    // The per-asset sidecar pins the bundle (spec 36 §3): fetched with
    // it; a missing one is the not-found class (a shard declaring a
    // bundle without its assets is an invalid publish).
    let sidecar = match fetch_text(&sidecar_url, local) {
        Ok(body) => body,
        Err(()) => {
            return Err(BootError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "cannot resolve runtime \"{runtime_ref}\": the bundle's checksum sidecar did not fetch\n  url: {sidecar_url}\n  the shard declares a bundle but the release does not carry its sidecar — an invalid publish; nothing was installed"
                ),
            ));
        }
    };
    let sidecar_pin = match sha_from_sums(&sidecar, &bundle.filename) {
        Ok(pin) => pin,
        Err(()) => {
            return Err(BootError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "cannot resolve runtime \"{runtime_ref}\": no checksum for {} in {sidecar_url}\n  the release is incomplete; nothing was installed",
                    bundle.filename
                ),
            ));
        }
    };
    if !sidecar_pin.eq_ignore_ascii_case(&bundle.sha256) {
        return Err(BootError::new(
            EX_TEBAKO_SHA,
            format!(
                "SHA256 mismatch for runtime bundle {} — the sidecar pins {sidecar_pin} but the shard declares {}\n  the release is inconsistent — refusing to install or execute; nothing was installed",
                bundle.filename, bundle.sha256
            ),
        ));
    }

    // A declared bundle signature on an unverified-first bootstrap gates
    // BEFORE the download under TEBAKO_REQUIRE_SIGNED=1 (a strict-mode
    // request is never silently downgraded to unverified, spec 06 §3).
    #[cfg(not(feature = "openpgp-verify"))]
    if let Some(sig) = &bundle.signature {
        if require_signed_mode() {
            return Err(BootError::new(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "the runtime bundle {} declares a signature (keyid {}), but this tebako-bootstrap was built WITHOUT OpenPGP verification (unverified-first) and cannot honor TEBAKO_REQUIRE_SIGNED=1\n  run a verification-enabled bootstrap, or unset TEBAKO_REQUIRE_SIGNED to proceed unverified",
                    bundle.filename, sig.keyid
                ),
            ));
        }
    }

    let tmp_bundle = tmp_dir.join(&bundle.filename);
    if fetch_asset(
        &bundle_url,
        local,
        &tmp_bundle,
        &bundle.filename,
        &mut ux.prog,
    )
    .is_err()
    {
        return Err(BootError::new(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "cannot resolve runtime \"{runtime_ref}\": download failed\n  url: {bundle_url}\n  downloads are in-process (ureq + rustls, webpki-roots) — check the network, or set\n  TEBAKO_RUNTIME_MIRROR to a reachable mirror, or TEBAKO_OFFLINE=1 for cache-only mode"
            ),
        ));
    }

    // The declared signature verifies FIRST (spec 09 §4), before the
    // sha256 check and before a byte is unpacked.
    if let Some(sig) = &bundle.signature {
        verify_bundle_signature(
            &layout.root,
            runtime_ref,
            &tmp_bundle,
            bundle,
            sig,
            &base,
            rr,
            local,
            tmp_dir,
        )?;
    }

    ux.prog.phase("verifying sha256");
    let actual = match sha256_file_hex(&tmp_bundle) {
        Ok(a) => a,
        Err(e) => {
            return Err(BootError::new(
                EX_TEBAKO_IO,
                format!("cannot hash downloaded file {}: {e}", tmp_bundle.display()),
            ));
        }
    };
    if actual != bundle.sha256 {
        return Err(BootError::new(
            EX_TEBAKO_SHA,
            format!(
                "SHA256 mismatch for downloaded runtime bundle {} — refusing to install or execute\n  expected: {} (from {sidecar_url})\n  actual:   {actual}\n  the download was deleted; the cache was not touched",
                bundle.filename, bundle.sha256
            ),
        ));
    }

    // The expected member set flows from the shard's declarations
    // (spec 36 §4): the exe (the entry's filename + sha256), the env
    // image, the dll when declared. A bundle-era shard declaring a dll
    // must name its PE install spelling — the bundle carries the
    // member, the shard must be able to install it.
    let Some(entry) = id.entry(manifest_text) else {
        return Err(BootError::new(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "cannot resolve runtime \"{runtime_ref}\": the release index no longer carries the identity triple\n  the release moved under the fetch; nothing was installed"
            ),
        ));
    };
    let exe_sha = match sha_from_manifest_json(manifest_text, asset) {
        Ok(sha) => sha,
        Err(()) => {
            return Err(BootError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "cannot resolve runtime \"{runtime_ref}\": no checksum for {asset} in the release\n  the shard's per-member pins anchor the bundle's members; nothing was installed"
                ),
            ));
        }
    };
    let mut members = vec![BundleMember {
        name: asset.to_string(),
        sha256: exe_sha.to_lowercase(),
    }];
    let image_name = manifest_entry_facet_filename(&entry, "image");
    if let Some(image) = &image_name {
        let sha = match sha_from_manifest_image(manifest_text, image) {
            Ok(sha) => sha,
            Err(()) => {
                return Err(BootError::new(
                    EX_TEBAKO_UNAVAILABLE,
                    format!(
                        "cannot resolve runtime \"{runtime_ref}\": no checksum for {image} in the release\n  the shard's per-member pins anchor the bundle's members; nothing was installed"
                    ),
                ));
            }
        };
        members.push(BundleMember {
            name: image.clone(),
            sha256: sha.to_lowercase(),
        });
    }
    let dll_name = manifest_entry_facet_filename(&entry, "dll");
    let mut dll_install_as: Option<String> = None;
    if let Some(dll) = &dll_name {
        let install_as = match dll_install_as_from_manifest(manifest_text, dll) {
            Ok(name) => name,
            Err(()) => {
                return Err(BootError::new(
                    EX_TEBAKO_UNAVAILABLE,
                    format!(
                        "release manifest dll facet for {dll} carries no install_as — a bundle-era shard must declare the PE name — refusing to install or execute"
                    ),
                ));
            }
        };
        if install_as.contains('/') || install_as.contains('\\') {
            return Err(BootError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "release manifest dll facet for {dll} carries an unusable install_as (\"{install_as}\") — the PE name must be a bare file name — refusing to install or execute"
                ),
            ));
        }
        let sha = match sha_from_manifest_image(manifest_text, dll) {
            Ok(sha) => sha,
            Err(()) => {
                return Err(BootError::new(
                    EX_TEBAKO_UNAVAILABLE,
                    format!(
                        "cannot resolve runtime \"{runtime_ref}\": no checksum for {dll} in the release\n  the shard's per-member pins anchor the bundle's members; nothing was installed"
                    ),
                ));
            }
        };
        members.push(BundleMember {
            name: dll.clone(),
            sha256: sha.to_lowercase(),
        });
        dll_install_as = Some(install_as);
    }

    // Unpack in-process: the §2 grammar, the exact member set, the
    // per-member pins, the closing SHA256SUMS cross-check. Any
    // disagreement is InvalidBundle and nothing was installed.
    let unpacked = unpack_runtime_bundle(&tmp_bundle, &bundle.filename, &members, tmp_dir)?;
    let _ = remove_file(&tmp_bundle);
    Ok(UnpackedBundle {
        members: unpacked,
        exe_sha: exe_sha.to_lowercase(),
        dll: dll_name.zip(dll_install_as),
    })
}

/// The spec 36 §4 bundle fetch (the era branch INSIDE the shard case —
/// a shard carrying the additive `bundle` block): fetch_unpack_bundle's
/// verified, in-process unpack, then the spec 05 §3 store layout written
/// exactly as the per-file path (exe 0755 + entry markers; image 0444,
/// the dll AS `install_as`, trusted markers from the member pins) — one
/// tmp-dir rename, so a partial install stays invisible.
#[allow(clippy::too_many_arguments)]
fn download_bundle(
    runtime_ref: &str,
    rr: &RuntimeRef,
    layout: &CacheLayout,
    ux: &mut BootUx,
    base_raw: &str,
    manifest_text: &str,
    ins: EntryInstall,
    asset: &str,
    exe_path: &Path,
    id: &ReleaseIdentity,
    bundle: BundleDecl,
) -> Result<PathBuf, BootError> {
    let unpacked = match fetch_unpack_bundle(
        runtime_ref,
        rr,
        layout,
        ux,
        base_raw,
        manifest_text,
        &ins.tmp_dir,
        asset,
        id,
        &bundle,
    ) {
        Ok(u) => u,
        Err(e) => return Err(abort_bundle_install(ins, e)),
    };
    let entry_dir = &layout.entry_dir;
    // base_raw is the winning release base (tebako#716) — the origin
    // markers compose flat beneath it.
    let bundle_url = format!("{}/{}", skip_file_scheme(base_raw), bundle.filename);

    // Stage the store layout inside the tmp dir — the same bytes and
    // markers the per-file path lands (publish_entry's rename then
    // installs the whole entry atomically).
    for (name, sha) in &unpacked.members {
        if name == asset {
            continue; // the exe is publish_entry's payload
        }
        let install_name = match &unpacked.dll {
            Some((dll_name, install_as)) if dll_name == name => install_as.clone(),
            _ => name.clone(),
        };
        let staged_member = ins.tmp_dir.join(name);
        let install_path = ins.tmp_dir.join(&install_name);
        if install_name != *name {
            if let Err(e) = os_rename(&staged_member, &install_path) {
                let detail = format!(
                    "cannot stage the runtime dll as {install_name} in {}: {e}",
                    ins.tmp_dir.display()
                );
                return Err(abort_bundle_install(
                    ins,
                    BootError::new(EX_TEBAKO_IO, detail),
                ));
            }
        }
        make_readonly(&install_path);
        let _ = write_small_file(
            &ins.tmp_dir.join(format!("{install_name}.sha256")),
            &format!("{sha}  {install_name}\n"),
        );
        let _ = write_small_file(
            &ins.tmp_dir.join(format!("{install_name}.origin")),
            &format!("runtime_ref={runtime_ref}\nurl={bundle_url}\nsha256={sha}\n"),
        );
    }

    let exe_actual = unpacked
        .members
        .iter()
        .find(|(name, _)| name == asset)
        .map(|(_, sha)| sha.clone())
        .unwrap_or_else(|| unpacked.exe_sha.clone());
    let origin = format!("runtime_ref={runtime_ref}\nurl={bundle_url}\nsha256={exe_actual}\n");
    ux.prog.phase("installing (locked)");
    let installed = publish_entry(ins, entry_dir, exe_path, asset, &exe_actual, &origin)?;
    let size = std::fs::metadata(&installed).map(|m| m.len()).unwrap_or(0);
    ux.prog
        .line(&installed_line(&layout.entry, size, entry_dir));
    Ok(installed)
}

/// The spec 39 §7 loud eager fallback's landing on a BUNDLE-era line:
/// the lazy wire is unserved but the shard declares the additive
/// `bundle` block — the eager default on bundle-era lines stays the
/// bundle fetch (never the standalone image asset). The bundle
/// downloads and verifies exactly as the era branch's fetch
/// (fetch_unpack_bundle: the declared signature FIRST when this
/// bootstrap verifies, the sidecar + shard pins, the in-process unpack
/// with EVERY member checked against the shard's per-member pins); the
/// IMAGE member then installs read-only with trusted markers into the
/// EXISTING entry — the exe already sits there from the per-file fetch
/// that preceded this resolution (the member pins ARE the standalone
/// pins, spec 36 §3) and the dll flows through resolve_dll as today.
#[allow(clippy::too_many_arguments)]
fn install_image_from_bundle(
    runtime_ref: &str,
    rr: &RuntimeRef,
    layout: &CacheLayout,
    ux: &mut BootUx,
    base_raw: &str,
    manifest_text: &str,
    tmp_dir: &Path,
    asset: &str,
    image_asset: &str,
    image_path: &Path,
    id: &ReleaseIdentity,
    bundle: &BundleDecl,
    lock: EntryLock,
) -> Result<PathBuf, BootError> {
    // The unpack staged the whole member set — more than
    // cleanup_tmp_entry's fixed spelling list (abort_bundle_install's
    // sweep shape).
    let fail_bundle = |lock: EntryLock, e: BootError| -> BootError {
        let _ = std::fs::remove_dir_all(tmp_dir);
        lock_release(lock);
        e
    };
    let unpacked = match fetch_unpack_bundle(
        runtime_ref,
        rr,
        layout,
        ux,
        base_raw,
        manifest_text,
        tmp_dir,
        asset,
        id,
        bundle,
    ) {
        Ok(u) => u,
        Err(e) => return Err(fail_bundle(lock, e)),
    };
    let Some((_, sha)) = unpacked
        .members
        .iter()
        .find(|(name, _)| name == image_asset)
    else {
        return Err(fail_bundle(
            lock,
            BootError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "cannot resolve runtime image \"{runtime_ref}\": the bundle {} carries no {image_asset} member\n  the shard's per-member pins anchor the bundle's members; nothing was installed",
                    bundle.filename
                ),
            ),
        ));
    };
    let sha = sha.clone();
    // base_raw is the winning release base (tebako#716) — the origin
    // markers compose flat beneath it.
    let bundle_url = format!("{}/{}", skip_file_scheme(base_raw), bundle.filename);

    // Install: the image is immutable (0444) with trusted markers — the
    // same landing the per-file fetch performs.
    ux.prog.phase("installing (locked)");
    let staged = tmp_dir.join(image_asset);
    make_readonly(&staged);
    if let Err(e) = os_rename(&staged, image_path) {
        return Err(fail_bundle(
            lock,
            BootError::new(
                EX_TEBAKO_IO,
                format!(
                    "cannot install runtime image into the cache ({} -> {}): {e}",
                    staged.display(),
                    image_path.display()
                ),
            ),
        ));
    }
    let entry_dir = &layout.entry_dir;
    let _ = write_small_file(
        &entry_dir.join(format!("{image_asset}.sha256")),
        &format!("{sha}  {image_asset}\n"),
    );
    let _ = write_small_file(
        &entry_dir.join(format!("{image_asset}.origin")),
        &format!("runtime_ref={runtime_ref}\nurl={bundle_url}\nsha256={sha}\n"),
    );
    let _ = std::fs::remove_dir_all(tmp_dir);
    lock_release(lock);
    let size = std::fs::metadata(image_path).map(|m| m.len()).unwrap_or(0);
    ux.prog.line(&installed_line(image_asset, size, entry_dir));
    Ok(image_path.to_path_buf())
}

/// The bundle's declared detached signature (spec 09 §4's runtime-fetch
/// point, always strict): the `.asc` fetches from the same release (a
/// declaration without its signature asset is an invalid signing state
/// — exit 71, never a skip), the bundle bytes verify against the
/// trusted keyring with the embedded/dev roots and the successor chain
/// as the trailer path's fallbacks, and the verified signer must BE the
/// pinned keyid (a signing subkey pins by its resolved PRIMARY keyid,
/// spec 09 §9). Invalid → 71; untrusted → 72. Returns the verified
/// primary keyid (the audit journal's signer identity).
#[cfg(feature = "openpgp-verify")]
#[allow(clippy::too_many_arguments)]
fn verify_bundle_signature(
    home: &Path,
    runtime_ref: &str,
    bundle_path: &Path,
    bundle: &BundleDecl,
    sig: &BundleSignature,
    base: &str,
    _rr: &RuntimeRef,
    local: bool,
    tmp_dir: &Path,
) -> Result<(), BootError> {
    // The asc names a sibling asset of the same release — a separator
    // would escape it; refuse by name, never fetch.
    if sig.asc.contains('/') || sig.asc.contains('\\') {
        return Err(BootError::new(
            EX_TEBAKO_MANIFEST,
            format!(
                "{} declares a signature asset (\"{}\") that is not a bare file name",
                bundle.filename, sig.asc
            ),
        ));
    }
    // base carries the release tag segment already (tebako#716).
    let asc_url = format!("{base}/{}", sig.asc);
    let asc_tmp = tmp_dir.join(&sig.asc);
    if fetch_url(&asc_url, local, &asc_tmp).is_err() {
        return Err(BootError::new(
            EX_TEBAKO_SIGNATURE,
            format!(
                "{} declares a signature but {asc_url} did not fetch — an invalid signing state; nothing was installed",
                bundle.filename
            ),
        ));
    }
    let asc = match std::fs::read(&asc_tmp) {
        Ok(bytes) => bytes,
        Err(e) => {
            return Err(BootError::new(
                EX_TEBAKO_IO,
                format!(
                    "cannot read the fetched signature {}: {e}",
                    asc_tmp.display()
                ),
            ))
        }
    };
    // the signature sidecar is fetch plumbing, never a store artifact
    let _ = remove_file(&asc_tmp);
    let bytes = match std::fs::read(bundle_path) {
        Ok(bytes) => bytes,
        Err(e) => {
            return Err(BootError::new(
                EX_TEBAKO_IO,
                format!(
                    "cannot read the staged {} for the signature check: {e}",
                    bundle_path.display()
                ),
            ))
        }
    };
    let keyring = match tebako_signer::trusted_keyring_bytes(home) {
        Ok(ring) => ring,
        Err(e) => return Err(BootError::new(EX_TEBAKO_IO, e.to_string())),
    };
    let outcome = match tebako_signer::verify_detached_full(&keyring, &bytes, &asc) {
        Ok(outcome) => outcome,
        Err(e) => {
            return Err(BootError::new(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "cannot verify the declared signature of {}: {e}",
                    bundle.filename
                ),
            ))
        }
    };
    let issuer = match outcome {
        tebako_signer::VerifyOutcome::Trusted(issuer) => issuer.to_ascii_lowercase(),
        tebako_signer::VerifyOutcome::Untrusted(keyid) => {
            // The trailer path's fallbacks: the embedded/dev trusted
            // root, then the successor-statement rotation chain.
            let signer_fp = tebako_signer::signature_issuer_fingerprint(&asc).unwrap_or_default();
            let roots = trusted_roots();
            let mut verified = None;
            for root in &roots {
                if !root.fingerprint.eq_ignore_ascii_case(&signer_fp) {
                    continue;
                }
                let mut ring = match tebako_signer::trusted_keyring_bytes(home) {
                    Ok(ring) => ring,
                    Err(e) => return Err(BootError::new(EX_TEBAKO_IO, e.to_string())),
                };
                if let Some(pk) = &root.public_key {
                    ring.extend_from_slice(pk);
                }
                match tebako_signer::verify_detached_full(&ring, &bytes, &asc) {
                    Ok(tebako_signer::VerifyOutcome::Trusted(issuer)) => {
                        journal(
                            home,
                            &format!(
                                "event=bundle-trusted-root runtime_ref={runtime_ref} bundle={} signer={signer_fp}",
                                bundle.filename
                            ),
                        );
                        verified = Some(issuer.to_ascii_lowercase());
                    }
                    _ => {}
                }
                break;
            }
            if verified.is_none() {
                let mut keyid_bytes = [0u8; 8];
                let kid = keyid.trim_start_matches("0x");
                if kid.len() == 16 && kid.bytes().all(|b| b.is_ascii_hexdigit()) {
                    for (i, pair) in kid.as_bytes().chunks(2).enumerate() {
                        keyid_bytes[i] =
                            u8::from_str_radix(std::str::from_utf8(pair).unwrap_or("00"), 16)
                                .unwrap_or(0);
                    }
                    match forward_trust_from_successors(
                        home,
                        &roots,
                        &signer_fp,
                        &bytes,
                        &asc,
                        &keyid_bytes,
                    ) {
                        Ok(true) => {
                            journal(
                                home,
                                &format!(
                                    "event=bundle-trusted-forwarded runtime_ref={runtime_ref} bundle={} signer={signer_fp}",
                                    bundle.filename
                                ),
                            );
                            let ring = match tebako_signer::trusted_keyring_bytes(home) {
                                Ok(ring) => ring,
                                Err(e) => return Err(BootError::new(EX_TEBAKO_IO, e.to_string())),
                            };
                            match tebako_signer::verify_detached_full(&ring, &bytes, &asc) {
                                Ok(tebako_signer::VerifyOutcome::Trusted(issuer)) => {
                                    verified = Some(issuer.to_ascii_lowercase());
                                }
                                _ => {}
                            }
                        }
                        Ok(false) => {}
                        Err(e) => return Err(e),
                    }
                }
            }
            match verified {
                Some(issuer) => issuer,
                None => {
                    return Err(BootError::new(
                        EX_TEBAKO_TRUST,
                        format!(
                            "{} is signed by {keyid}, which is not in the trusted keyring — refusing to install or execute\n  keyring: {}\n  register the signer's public key with tebako-pkg (TOFU) if you trust it",
                            bundle.filename,
                            tebako_signer::trusted_keyring_path(home).display()
                        ),
                    ));
                }
            }
        }
        tebako_signer::VerifyOutcome::Invalid(keyid) => {
            return Err(BootError::new(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "{} carries a signature that does not verify (signer {}) — the download or its signature is corrupt — refusing to install or execute; nothing was installed",
                    bundle.filename,
                    keyid.unwrap_or_else(|| "unknown".to_string())
                ),
            ));
        }
    };
    // The signature may issue from a signing subkey — the identity the
    // pin names is the resolved PRIMARY keyid (spec 09 §9).
    let keyring = match tebako_signer::trusted_keyring_bytes(home) {
        Ok(ring) => ring,
        Err(e) => return Err(BootError::new(EX_TEBAKO_IO, e.to_string())),
    };
    let primary = match tebako_signer::primary_keyid_of(&keyring, &issuer) {
        Ok(primary) => primary,
        Err(e) => {
            return Err(BootError::new(
                EX_TEBAKO_SIGNATURE,
                format!("{}: {e}", bundle.filename),
            ))
        }
    };
    let pin = sig.keyid.to_ascii_lowercase();
    if issuer != pin && primary.as_deref() != Some(pin.as_str()) {
        return Err(BootError::new(
            EX_TEBAKO_TRUST,
            format!(
                "{} declares signer {pin} but was signed by {issuer} — the signer key changed — refusing to install or execute; nothing was installed",
                bundle.filename
            ),
        ));
    }
    journal(
        home,
        &format!(
            "event=bundle-fetch-verified runtime_ref={runtime_ref} bundle={} signer={}",
            bundle.filename,
            primary.unwrap_or(issuer)
        ),
    );
    Ok(())
}

/// Unverified-first (the shipped default — `openpgp-verify` off): a
/// declared bundle signature verifies sha256-only with a loud UNVERIFIED
/// warning + audit journal, exactly as a signed trailer is treated
/// (spec 06 §3, spec 09 §4's bootstrap carve-out). The
/// TEBAKO_REQUIRE_SIGNED=1 refusal ran before the download.
#[cfg(not(feature = "openpgp-verify"))]
#[allow(clippy::too_many_arguments)]
fn verify_bundle_signature(
    home: &Path,
    runtime_ref: &str,
    _bundle_path: &Path,
    bundle: &BundleDecl,
    sig: &BundleSignature,
    _base: &str,
    _rr: &RuntimeRef,
    _local: bool,
    _tmp_dir: &Path,
) -> Result<(), BootError> {
    eprintln!(
        "tebako-bootstrap: WARNING: the runtime bundle {} declares a signature (keyid {}) but is installed UNVERIFIED — this bootstrap was built without OpenPGP verification\n  — only run packages from sources you trust",
        bundle.filename, sig.keyid
    );
    journal(
        home,
        &format!(
            "event=bundle-fetch-unverified runtime_ref={runtime_ref} bundle={} keyid={}",
            bundle.filename, sig.keyid
        ),
    );
    Ok(())
}

// ---------------------------------------------------------------------
// the composition spectrum (spec 23 §13, spec 19 §6.1, tebako#458):
// carried two-slot runtime staging, shared-slice resolution, lazy seed
// ---------------------------------------------------------------------

/// The trailer slot `slot`, bounds-checked — a lock naming a slot the
/// container does not carry is internally inconsistent (re-press).
fn slot_at<'a>(
    m: &'a tpkg::Manifest,
    slot: u32,
    self_path: &Path,
) -> Result<&'a tpkg::Slot, BootError> {
    m.slots.get(slot as usize).ok_or_else(|| {
        BootError::new(
            EX_TEBAKO_MANIFEST,
            format!(
                "the lock names slot {slot} but {} carries {} slot(s) — the package is internally inconsistent, re-press it",
                self_path.display(),
                m.slots.len()
            ),
        )
    })
}

/// The lock's digest pin for this host (spec 23 §13.3): a per-triplet
/// map that does not cover the host is a named coverage error, never a
/// nearest-platform guess.
fn pin_for_host<'a>(
    pin: &'a tpkg::DigestPin,
    what: &str,
    self_path: &Path,
) -> Result<&'a str, BootError> {
    let host = tpkg::Platform::host();
    pin.for_host(host).ok_or_else(|| {
        BootError::new(
            EX_TEBAKO_MANIFEST,
            format!(
                "the lock's {what} digest map does not cover this platform ({}) — {} was not pressed for it\n  the assertion narrows, never extends",
                host.release_asset_name(),
                self_path.display()
            ),
        )
    })
}

/// Stage one carried artifact's slot region into `dst`, verified against
/// the lock's pin. Mirrors install_payload's extract→hash→compare; the
/// caller owns tmp/lock cleanup on the error paths.
fn stage_locked_slot(
    self_path: &Path,
    slot: &tpkg::Slot,
    expected: &str,
    dst: &Path,
    what: &str,
) -> Result<String, BootError> {
    if let Err(rc) = extract_payload(self_path, slot.offset, slot.size, dst) {
        return if rc == -2 {
            fail(
                EX_TEBAKO_MANIFEST,
                format!(
                    "corrupt tebako manifest trailer in {} (the lock's {what} slot is outside file bounds) — re-press the package",
                    self_path.display()
                ),
            )
        } else {
            io_fail(format!(
                "cannot extract the {what} from {}",
                self_path.display()
            ))
        };
    }
    let actual = sha256_file_hex(dst).map_err(|e| {
        BootError::new(
            EX_TEBAKO_IO,
            format!("cannot hash extracted {what} ({}): {e}", dst.display()),
        )
    })?;
    if actual != expected {
        return fail(
            EX_TEBAKO_SHA,
            format!(
                "SHA256 mismatch for the carried {what} of {} — refusing to install or execute\n  expected: {expected} (the press-time lock pin)\n  actual:   {actual}\n  the cache was not touched",
                self_path.display()
            ),
        );
    }
    Ok(actual)
}

/// spec 19 §6.1: the carried two-slot runtime. The exe stages into the
/// runtime cache exactly like a fat payload install (tmp + rename under
/// the entry lock) — pinned to the lock's digest rather than a
/// `;sha256=` ref segment — and the env image stays IN the package: the
/// return's image value is the `<package>:<slot>` wire form the driver
/// mounts as a slot region (spec 17 §2.1). The staged exe IS the cache
/// entry: a later shared-runtime package resolving the same version
/// finds it cached (the seed converges the presets onto one cache).
fn stage_carried_runtime(
    runtime_ref: &str,
    rr: &RuntimeRef,
    self_path: &Path,
    m: &tpkg::Manifest,
    layout: &CacheLayout,
    lr: &tpkg::LockedRuntime,
    ux: &mut BootUx,
) -> Result<(PathBuf, Option<String>), BootError> {
    // carry: true without the exe/image pair fails the lock's own
    // validation at manifest parse; guard anyway — never an unwrap on
    // this path (spec 14).
    let (Some(exe_art), Some(image_art)) = (&lr.exe, &lr.image) else {
        return fail(
            EX_TEBAKO_MANIFEST,
            format!(
                "the lock of {} declares a carried runtime without its exe/image slots — re-press the package",
                self_path.display()
            ),
        );
    };

    let exe = if file_exists(&layout.exe_path) {
        ux.cached(rr);
        layout.exe_path.clone()
    } else {
        let expected = pin_for_host(&exe_art.sha256, "runtime executable", self_path)?;
        let slot = slot_at(m, exe_art.slot, self_path)?;
        let Some(ins) = begin_entry_install(
            &layout.root,
            &layout.entry,
            &layout.exe_path,
            &layout.asset,
            runtime_ref,
        )?
        else {
            ux.cached(rr);
            // A concurrent install won the race; the dll check below
            // still runs (the winner may be a pre-dll-era lean install).
            stage_carried_dll(self_path, m, layout, lr)?;
            return Ok((
                layout.exe_path.clone(),
                Some(format!("{}:{}", self_path.display(), image_art.slot)),
            ));
        };
        match stage_locked_slot(
            self_path,
            slot,
            expected,
            &ins.tmp_asset,
            "runtime executable",
        ) {
            Ok(actual) => {
                let origin = format!(
                    "runtime_ref={runtime_ref}\ncarried={} slot {}\nsha256={actual}\n",
                    self_path.display(),
                    exe_art.slot
                );
                publish_entry(
                    ins,
                    &layout.entry_dir,
                    &layout.exe_path,
                    &layout.asset,
                    &actual,
                    &origin,
                )?
            }
            Err(e) => {
                cleanup_tmp_entry(&ins.tmp_dir, &layout.asset);
                lock_release(ins.lock);
                return Err(e);
            }
        }
    };

    // tebako-runtime-ruby#40: the windows dll-era facet rides a third
    // slot; the PE loader resolves it next to the exe.
    stage_carried_dll(self_path, m, layout, lr)?;

    Ok((
        exe,
        Some(format!("{}:{}", self_path.display(), image_art.slot)),
    ))
}

/// Stage the carried windows dll (tebako-runtime-ruby#40) next to the
/// exe under its PE import name — single-file install into the
/// (existing) entry dir, the same lock discipline as resolve_dll.
/// A no-op when the lock declares no dll facet (every POSIX package).
fn stage_carried_dll(
    self_path: &Path,
    m: &tpkg::Manifest,
    layout: &CacheLayout,
    lr: &tpkg::LockedRuntime,
) -> Result<(), BootError> {
    let Some(dll_art) = &lr.dll else {
        return Ok(());
    };
    let Some(install_as) = dll_art.install_as.as_deref() else {
        return fail(
            EX_TEBAKO_MANIFEST,
            format!(
                "the lock of {} carries a dll slot without its install_as (the PE import name) — re-press with a current tebako",
                self_path.display()
            ),
        );
    };
    let dll_path = layout.entry_dir.join(install_as);
    let marker = layout.entry_dir.join(format!("{install_as}.sha256"));
    if file_exists(&dll_path) && file_exists(&marker) {
        return Ok(());
    }
    let expected = pin_for_host(&dll_art.sha256, "runtime dll", self_path)?;
    let slot = slot_at(m, dll_art.slot, self_path)?;

    let locks = layout.root.join("locks");
    mkdir_p(&locks).map_err(|e| {
        BootError::new(
            EX_TEBAKO_IO,
            format!(
                "cannot create tebako cache directories under {}: {e}",
                layout.root.display()
            ),
        )
    })?;
    let lock_path = locks.join(format!("{}.lock", layout.entry));
    let lock = flock_acquire(&lock_path, LOCK_TIMEOUT_MS).map_err(|e| {
        if e.kind() == std::io::ErrorKind::TimedOut {
            BootError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "timed out after {}s waiting for another tebako bootstrap to finish installing \"{}\"\n  lock: {}\n  if no other tebako process is running, remove the stale lock file",
                    LOCK_TIMEOUT_MS / 1000,
                    layout.entry,
                    lock_path.display()
                ),
            )
        } else {
            BootError::new(
                EX_TEBAKO_IO,
                format!("cannot acquire install lock {}: {e}", lock_path.display()),
            )
        }
    })?;
    if file_exists(&dll_path) && file_exists(&marker) {
        lock_release(lock);
        return Ok(());
    }
    let tmp_dir =
        layout
            .root
            .join("tmp")
            .join(format!("{}.{}.dll", layout.entry, std::process::id()));
    cleanup_tmp_entry(&tmp_dir, install_as);
    let result = (|| -> Result<(), BootError> {
        std::fs::create_dir(&tmp_dir).map_err(|e| {
            BootError::new(
                EX_TEBAKO_IO,
                format!("cannot create {}: {e}", tmp_dir.display()),
            )
        })?;
        let tmp_dll = tmp_dir.join(install_as);
        let actual = stage_locked_slot(self_path, slot, expected, &tmp_dll, "runtime dll")?;
        make_readonly(&tmp_dll);
        os_rename(&tmp_dll, &dll_path).map_err(|e| {
            BootError::new(
                EX_TEBAKO_IO,
                format!(
                    "cannot install the runtime dll into the cache ({} -> {}): {e}",
                    tmp_dll.display(),
                    dll_path.display()
                ),
            )
        })?;
        let _ = write_small_file(&marker, &format!("{actual}  {install_as}\n"));
        let _ = write_small_file(
            &layout.entry_dir.join(format!("{install_as}.origin")),
            &format!(
                "carried={} slot {}\nsha256={actual}\n",
                self_path.display(),
                dll_art.slot
            ),
        );
        Ok(())
    })();
    cleanup_tmp_entry(&tmp_dir, install_as);
    lock_release(lock);
    result
}

/// spec 23 §13.1: the shared slices resolve at first run into the
/// machine payload cache BY THE LOCKED DIGEST (never fresh semver —
/// spec 23 §4) and mount from the cache file. Returns `(slice name,
/// cache path)` pairs in lock order; a coverage gap, an offline miss, or
/// a digest mismatch is a named error (fail-closed, spec 23 §13.4).
fn resolve_shared_slices(
    lock: &tpkg::PackageLock,
    self_path: &Path,
) -> Result<Vec<(String, PathBuf)>, BootError> {
    let mut out = Vec::new();
    if lock.shared_slices().next().is_none() {
        return Ok(out);
    }
    let cache = tebako_resolve::PayloadCache::with_root(cache_root()?);
    for slice in lock.shared_slices() {
        let pin = pin_for_host(
            &slice.sha256,
            &format!("shared slice \"{}\"", slice.name),
            self_path,
        )?;
        let Some(source) = slice.source.as_deref() else {
            return fail(
                EX_TEBAKO_MANIFEST,
                format!(
                    "shared slice \"{}\" of {} carries no source reference — re-press the package with a current tebako",
                    slice.name,
                    self_path.display()
                ),
            );
        };
        let reference = tebako_resolve::Reference::parse(source).map_err(|e| {
            BootError::new(
                EX_TEBAKO_MANIFEST,
                format!(
                    "shared slice \"{}\" of {} carries an unparsable source reference \"{source}\" ({e}) — re-press the package",
                    slice.name,
                    self_path.display()
                ),
            )
        })?;
        let entry = tebako_resolve::resolve_locked_slice(
            &cache,
            &slice.name,
            &slice.version,
            pin,
            &reference,
        )
        .map_err(|e| match e {
            tebako_resolve::ResolveError::Sha256Mismatch {
                expected, actual, ..
            } => BootError::new(
                EX_TEBAKO_SHA,
                format!(
                    "SHA256 mismatch for shared slice \"{}\" {} — refusing to install or execute\n  expected: {expected} (the press-time lock pin)\n  actual:   {actual}\n  the cache was not touched",
                    slice.name, slice.version
                ),
            ),
            other => BootError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "cannot resolve shared slice \"{}\" {} of {}: {other}\n  the lock's fetch coordinates: {source}",
                    slice.name,
                    slice.version,
                    self_path.display()
                ),
            ),
        })?;
        out.push((slice.name.clone(), entry.path));
    }
    Ok(out)
}

// ---------------------------------------------------------------------
// spawned runtime edges (spec 30 §2's dispatch half, spec 23 §13.6)
// ---------------------------------------------------------------------

/// The recorded digest of an installed artifact: the first whitespace
/// token of its marker file, lowercased. `None` when the marker is
/// missing or empty — the caller's incomplete-entry signal.
fn recorded_digest(marker: &Path) -> Option<String> {
    std::fs::read_to_string(marker)
        .ok()?
        .split_whitespace()
        .next()
        .map(str::to_lowercase)
}

/// One spawned artifact's cache state against its lock pin.
enum SpawnedArtifactState {
    /// The bytes are absent — the caller installs.
    Missing,
    /// Bytes + recorded digest present and agreeing with the pin.
    Present,
}

/// The fail-closed pin discipline of a spawned row (spec 23 §13.4): an
/// artifact present WITHOUT its digest marker is an incomplete cache
/// entry (named — publish_entry's stance: never delete user state
/// behind its back); a recorded digest DISAGREEING with the lock pin
/// means the entry was installed from different bytes (a release re-cut
/// under the same version) — named, never a silent re-fetch.
fn spawned_artifact_state(
    path: &Path,
    marker: &Path,
    pin: &str,
    entry_dir: &Path,
    what: &str,
) -> Result<SpawnedArtifactState, BootError> {
    if !file_exists(path) {
        return Ok(SpawnedArtifactState::Missing);
    }
    let Some(recorded) = recorded_digest(marker) else {
        return fail(
            EX_TEBAKO_IO,
            format!(
                "cache entry {} exists but is incomplete (the {what} is present but its digest marker is missing)\n  remove that directory and run again",
                entry_dir.display()
            ),
        );
    };
    if recorded != pin {
        return fail(
            EX_TEBAKO_SHA,
            format!(
                "SHA256 mismatch for the {what} — refusing to execute\n  expected: {pin} (the press-time lock pin)\n  recorded: {recorded} ({})\n  the cache entry {} holds bytes a different press pinned — remove that directory and run again",
                marker.display(),
                entry_dir.display()
            ),
        );
    }
    Ok(SpawnedArtifactState::Present)
}

/// The spawned entry's env-image spelling: the cached release index's
/// verbatim `image.filename` when it names this identity, else the
/// synthesized fallback — the same derivation resolve_image applies, so
/// the completeness check and the carried staging agree on the name.
fn spawned_image_asset(rr: &RuntimeRef, layout: &CacheLayout) -> String {
    let id = ReleaseIdentity::of(rr, platform_string());
    let cached_index = std::fs::read_to_string(layout.entry_dir.join("manifest.json")).ok();
    cached_index
        .as_deref()
        .and_then(|text| id.entry(text))
        .and_then(|e| manifest_entry_facet_filename(&e, "image"))
        .unwrap_or_else(|| format!("{}.tfs", layout.asset_base))
}

/// The dispatch cache hit (spec 30 §2): the row's exe + image (+
/// host-covered dll facet) all present with recorded digests agreeing
/// with the lock pins. Any missing byte is simply `false` (the caller
/// installs); a present-but-unmarked or disagreeing artifact is the
/// named fail-closed error, never a guess.
fn spawned_entry_complete(
    rr: &RuntimeRef,
    layout: &CacheLayout,
    row: &tpkg::LockedSpawnedRuntime,
    self_path: &Path,
) -> Result<bool, BootError> {
    let what = format!("spawned runtime \"{}\" executable", row.engine);
    let exe_pin = pin_for_host(&row.exe.sha256, &what, self_path)?;
    match spawned_artifact_state(
        &layout.exe_path,
        &layout.entry_dir.join("sha256"),
        exe_pin,
        &layout.entry_dir,
        &what,
    )? {
        SpawnedArtifactState::Missing => return Ok(false),
        SpawnedArtifactState::Present => {}
    }

    let what = format!("spawned runtime \"{}\" image", row.engine);
    let image_pin = pin_for_host(&row.image.sha256, &what, self_path)?;
    let image_asset = spawned_image_asset(rr, layout);
    match spawned_artifact_state(
        &layout.entry_dir.join(&image_asset),
        &layout.entry_dir.join(format!("{image_asset}.sha256")),
        image_pin,
        &layout.entry_dir,
        &what,
    )? {
        SpawnedArtifactState::Missing => return Ok(false),
        SpawnedArtifactState::Present => {}
    }

    // The dll facet is the windows PE era's (tebako-runtime-ruby#40): a
    // row whose pin map does not cover this host carries no facet here.
    if let Some(dll) = &row.dll {
        if dll.sha256.for_host(tpkg::Platform::host()).is_some() {
            let what = format!("spawned runtime \"{}\" dll", row.engine);
            let Some(install_as) = dll.install_as.as_deref() else {
                return fail(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "the lock's spawned runtime \"{}\" carries a dll pin without its install_as (the PE import name) — re-press with a current tebako",
                        row.engine
                    ),
                );
            };
            let dll_pin = pin_for_host(&dll.sha256, &what, self_path)?;
            match spawned_artifact_state(
                &layout.entry_dir.join(install_as),
                &layout.entry_dir.join(format!("{install_as}.sha256")),
                dll_pin,
                &layout.entry_dir,
                &what,
            )? {
                SpawnedArtifactState::Missing => return Ok(false),
                SpawnedArtifactState::Present => {}
            }
        }
    }
    Ok(true)
}

/// Stage one carried spawned-runtime file (the env image; the windows
/// dll facet) into the existing cache entry dir — the stage_carried_dll
/// pattern: entry lock, re-check, tmp staging, the lock's digest pin,
/// trust markers, atomic rename. Present bytes with their marker are
/// never overwritten (the caller's completeness check owns the pin
/// comparison).
#[allow(clippy::too_many_arguments)]
fn stage_carried_spawned_file(
    self_path: &Path,
    slot_index: u32,
    slot: &tpkg::Slot,
    pin: &tpkg::DigestPin,
    install_name: &str,
    layout: &CacheLayout,
    what: &str,
) -> Result<(), BootError> {
    let dst = layout.entry_dir.join(install_name);
    let marker = layout.entry_dir.join(format!("{install_name}.sha256"));
    if file_exists(&dst) && file_exists(&marker) {
        return Ok(());
    }
    let expected = pin_for_host(pin, what, self_path)?;

    // Serialize against other bootstraps installing this entry (the
    // same lock file the exe/image/dll installs use).
    let locks = layout.root.join("locks");
    mkdir_p(&locks).map_err(|e| {
        BootError::new(
            EX_TEBAKO_IO,
            format!(
                "cannot create tebako cache directories under {}: {e}",
                layout.root.display()
            ),
        )
    })?;
    let lock_path = locks.join(format!("{}.lock", layout.entry));
    let lock = flock_acquire(&lock_path, LOCK_TIMEOUT_MS).map_err(|e| {
        if e.kind() == std::io::ErrorKind::TimedOut {
            BootError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "timed out after {}s waiting for another tebako bootstrap to finish installing \"{}\"\n  lock: {}\n  if no other tebako process is running, remove the stale lock file",
                    LOCK_TIMEOUT_MS / 1000,
                    layout.entry,
                    lock_path.display()
                ),
            )
        } else {
            BootError::new(
                EX_TEBAKO_IO,
                format!("cannot acquire install lock {}: {e}", lock_path.display()),
            )
        }
    })?;
    if file_exists(&dst) && file_exists(&marker) {
        lock_release(lock);
        return Ok(());
    }
    let tmp_dir =
        layout
            .root
            .join("tmp")
            .join(format!("{}.{}.spawned", layout.entry, std::process::id()));
    cleanup_tmp_entry(&tmp_dir, install_name);
    let result = (|| -> Result<(), BootError> {
        std::fs::create_dir(&tmp_dir).map_err(|e| {
            BootError::new(
                EX_TEBAKO_IO,
                format!("cannot create {}: {e}", tmp_dir.display()),
            )
        })?;
        let tmp = tmp_dir.join(install_name);
        let actual = stage_locked_slot(self_path, slot, expected, &tmp, what)?;
        make_readonly(&tmp);
        os_rename(&tmp, &dst).map_err(|e| {
            BootError::new(
                EX_TEBAKO_IO,
                format!(
                    "cannot install the {what} into the cache ({} -> {}): {e}",
                    tmp.display(),
                    dst.display()
                ),
            )
        })?;
        let _ = write_small_file(&marker, &format!("{actual}  {install_name}\n"));
        let _ = write_small_file(
            &layout.entry_dir.join(format!("{install_name}.origin")),
            &format!(
                "carried={} slot {slot_index}\nsha256={actual}\n",
                self_path.display()
            ),
        );
        Ok(())
    })();
    cleanup_tmp_entry(&tmp_dir, install_name);
    lock_release(lock);
    result
}

/// The carried spawned row's image (+ host-covered dll) facets — the
/// single-file staging shared by the fresh-publish and the
/// concurrent-winner paths.
fn stage_carried_spawned_facets(
    rr: &RuntimeRef,
    self_path: &Path,
    m: &tpkg::Manifest,
    layout: &CacheLayout,
    row: &tpkg::LockedSpawnedRuntime,
) -> Result<(), BootError> {
    // carry: true without the exe/image slots fails the lock's own
    // validation at manifest parse; guard anyway — never an unwrap on
    // this path (spec 14).
    let Some(image_slot) = row.image.slot else {
        return fail(
            EX_TEBAKO_MANIFEST,
            format!(
                "the lock of {} declares a carried spawned runtime \"{}\" without its image slot — re-press the package",
                self_path.display(),
                row.engine
            ),
        );
    };
    let image_asset = spawned_image_asset(rr, layout);
    stage_carried_spawned_file(
        self_path,
        image_slot,
        slot_at(m, image_slot, self_path)?,
        &row.image.sha256,
        &image_asset,
        layout,
        &format!("spawned runtime \"{}\" image", row.engine),
    )?;
    if let Some(dll) = &row.dll {
        if dll.sha256.for_host(tpkg::Platform::host()).is_some() {
            let Some(dll_slot) = dll.slot else {
                return fail(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "the lock of {} declares a carried spawned runtime \"{}\" dll without its slot — re-press the package",
                        self_path.display(),
                        row.engine
                    ),
                );
            };
            let Some(install_as) = dll.install_as.as_deref() else {
                return fail(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "the lock's spawned runtime \"{}\" carries a dll slot without its install_as (the PE import name) — re-press with a current tebako",
                        row.engine
                    ),
                );
            };
            stage_carried_spawned_file(
                self_path,
                dll_slot,
                slot_at(m, dll_slot, self_path)?,
                &dll.sha256,
                install_as,
                layout,
                &format!("spawned runtime \"{}\" dll", row.engine),
            )?;
        }
    }
    Ok(())
}

/// The carried spawned-runtime row (spec 30 §2, spec 23 §13.6): exe +
/// image (+ host-covered dll) stage from their trailer slots into the
/// machine runtime cache under the entry lock, digest-pinned by the
/// lock. UNLIKE the primary carried runtime — whose env image mounts
/// from the package as `<package>:<slot>` (spec 17 §2.1) — the spawned
/// image lands as a real cache file: the driver's spawn planner
/// resolves the entry from the store, never from this package.
fn stage_carried_spawned(
    runtime_ref: &str,
    rr: &RuntimeRef,
    self_path: &Path,
    m: &tpkg::Manifest,
    layout: &CacheLayout,
    row: &tpkg::LockedSpawnedRuntime,
    ux: &mut BootUx,
) -> Result<(), BootError> {
    // The exe stages as a whole-entry publish — the primary carried
    // runtime's staging (stage_carried_runtime's exe branch).
    if !file_exists(&layout.exe_path) {
        let Some(exe_slot) = row.exe.slot else {
            return fail(
                EX_TEBAKO_MANIFEST,
                format!(
                    "the lock of {} declares a carried spawned runtime \"{}\" without its exe slot — re-press the package",
                    self_path.display(),
                    row.engine
                ),
            );
        };
        let what = format!("spawned runtime \"{}\" executable", row.engine);
        let expected = pin_for_host(&row.exe.sha256, &what, self_path)?;
        let slot = slot_at(m, exe_slot, self_path)?;
        let Some(ins) = begin_entry_install(
            &layout.root,
            &layout.entry,
            &layout.exe_path,
            &layout.asset,
            runtime_ref,
        )?
        else {
            // A concurrent install won the race; the facets still run.
            ux.cached(rr);
            return stage_carried_spawned_facets(rr, self_path, m, layout, row);
        };
        match stage_locked_slot(self_path, slot, expected, &ins.tmp_asset, &what) {
            Ok(actual) => {
                let origin = format!(
                    "runtime_ref={runtime_ref}\ncarried={} slot {}\nsha256={actual}\n",
                    self_path.display(),
                    exe_slot
                );
                publish_entry(
                    ins,
                    &layout.entry_dir,
                    &layout.exe_path,
                    &layout.asset,
                    &actual,
                    &origin,
                )?;
            }
            Err(e) => {
                cleanup_tmp_entry(&ins.tmp_dir, &layout.asset);
                lock_release(ins.lock);
                return Err(e);
            }
        }
    }
    stage_carried_spawned_facets(rr, self_path, m, layout, row)
}

/// The shared spawned-runtime row (carry: false): the pair lands from
/// the lock's recorded fetch coordinates — `source` is the
/// press-resolved release download base, replayed verbatim through the
/// same shard/manifest.json machinery the primary runtime uses (spec 05
/// §2) — then the caller's completeness re-assert fails closed if the
/// release moved under the lock pins (spec 23 §13.4), never a silent
/// drift.
fn download_spawned(
    runtime_ref: &str,
    rr: &RuntimeRef,
    layout: &CacheLayout,
    row: &tpkg::LockedSpawnedRuntime,
    ux: &mut BootUx,
) -> Result<(), BootError> {
    // validate() already rejects a shared row without fetch
    // coordinates; guard anyway — never an unwrap on this path.
    let Some(base_raw) = row.source.as_deref().filter(|s| !s.is_empty()) else {
        return fail(
            EX_TEBAKO_MANIFEST,
            format!(
                "the lock's spawned runtime \"{}\" rides the machine cache but carries no fetch coordinates (source:) — re-press the package with a current tebako",
                row.engine
            ),
        );
    };
    download_executable(runtime_ref, rr, layout, ux, base_raw)?;
    resolve_image(runtime_ref, rr, layout, ux, base_raw)?;
    resolve_dll(runtime_ref, rr, layout, ux, base_raw)?;
    Ok(())
}

/// spec 30 §2's dispatch half for a self-contained package: every
/// `lock.spawned[]` edge resolves into the machine caches BEFORE
/// handoff — a cache hit by recorded digest, the carried pair staged
/// from its trailer slots, or the shared pair fetched from the lock's
/// recorded coordinates — and the pins reach the driver as
/// `TEBAKO_SPAWN_LOCK` (`;`-joined entries, manifest order: a runtime
/// row spells `engine=lang_version:tebako_version`, a spec 32 payload
/// row spells `payload@version=engine=lang_version:tebako_version`). The
/// driver's spawn planner then resolves cache-only: a spawn NEVER
/// downloads. `TEBAKO_OFFLINE=1` blocks only the fetch path (cache hits
/// and carried staging move no network bytes).
fn resolve_spawned_edges(
    self_path: &Path,
    m: &tpkg::Manifest,
    lock: &tpkg::PackageLock,
) -> Result<Vec<String>, BootError> {
    let mut out = Vec::new();
    for row in &lock.spawned {
        match row {
            tpkg::LockedSpawned::Runtime(row) => {
                resolve_spawned_runtime_row(self_path, m, row)?;
                out.push(tpkg::runtime_store::spawn_lock_entry(
                    &row.engine,
                    &row.version,
                    &row.tebako,
                ));
            }
            tpkg::LockedSpawned::Payload(row) => {
                // The nested pair first (the §13.6 runtime row), then the
                // provider image into the payload cache — both must land
                // before the row's pin may ride the spawn lock.
                resolve_spawned_runtime_row(self_path, m, &row.runtime)?;
                resolve_spawned_payload_image(self_path, m, row)?;
                out.push(tpkg::runtime_store::spawn_lock_payload_entry(
                    &row.payload,
                    &row.version,
                    &row.runtime.engine,
                    &row.runtime.version,
                    &row.runtime.tebako,
                ));
            }
        }
    }
    Ok(out)
}

/// One spawned-runtime row's resolution (spec 23 §13.6): the synthesized
/// ref reuses the whole runtime-resolution grammar (store layout, index
/// identity, contract gate) — `engine@lang_version;tebako=<line>;image`.
fn resolve_spawned_runtime_row(
    self_path: &Path,
    m: &tpkg::Manifest,
    row: &tpkg::LockedSpawnedRuntime,
) -> Result<(), BootError> {
    let runtime_ref = format!("{}@{};tebako={};image", row.engine, row.version, row.tebako);
    let rr = parse_runtime_ref(&runtime_ref)?;
    let layout = cache_layout(&rr)?;
    let mut ux = BootUx::new();
    ux.prog.set_quiet(m.is_quiet_notices());
    if spawned_entry_complete(&rr, &layout, row, self_path)? {
        ux.cached(&rr);
    } else {
        if row.carry {
            stage_carried_spawned(&runtime_ref, &rr, self_path, m, &layout, row, &mut ux)?;
        } else {
            download_spawned(&runtime_ref, &rr, &layout, row, &mut ux)?;
        }
        // Fail closed when the install left the entry short of the
        // lock's pins (a moved release, a partial publish) — never
        // hand the driver a spawn lock the store cannot honor.
        if !spawned_entry_complete(&rr, &layout, row, self_path)? {
            return fail(
                EX_TEBAKO_IO,
                format!(
                    "the spawned runtime \"{}\" installed into {} but the entry is still incomplete against the lock's pins — remove that directory and run again; if it persists, the release moved under the press-time pins (re-press the package)",
                    row.engine,
                    layout.entry_dir.display()
                ),
            );
        }
    }
    Ok(())
}

/// The spawned PAYLOAD row's provider image (spec 32 §6): a cache hit by
/// the locked digest, the carried image seeded from its trailer slot
/// (the lazy-seed machinery — but FAIL-CLOSED here: this row is a
/// dispatch requirement, not a best-effort share), or the shared image
/// fetched from the lock's `source` reference by the locked digest
/// (spec 23 §13.4's pinned-fetch discipline, resolve_locked_slice's).
fn resolve_spawned_payload_image(
    self_path: &Path,
    m: &tpkg::Manifest,
    row: &tpkg::LockedSpawnedPayload,
) -> Result<(), BootError> {
    let what = format!("spawned payload \"{}\"", row.payload);
    let pin = pin_for_host(&row.image.sha256, &what, self_path)?;
    let cache = tebako_resolve::PayloadCache::with_root(cache_root()?);
    if row.carry {
        let slot_ix = row.image.slot.ok_or_else(|| {
            BootError::new(
                EX_TEBAKO_MANIFEST,
                format!(
                    "the lock of {} declares a carried spawned payload \"{}\" without its image slot — re-press the package",
                    self_path.display(),
                    row.payload
                ),
            )
        })?;
        let slot = slot_at(m, slot_ix, self_path)?;
        let mut f = std::fs::File::open(self_path).map_err(|e| {
            BootError::new(
                EX_TEBAKO_IO,
                format!("cannot read {}: {e}", self_path.display()),
            )
        })?;
        f.seek(SeekFrom::Start(slot.offset)).map_err(|e| {
            BootError::new(
                EX_TEBAKO_IO,
                format!("cannot read {}: {e}", self_path.display()),
            )
        })?;
        let origin = format!("{} slot {slot_ix}", self_path.display());
        return cache
            .seed(
                &row.payload,
                &row.version,
                pin,
                &origin,
                std::io::Read::take(f, slot.size),
            )
            .map_err(|e| {
                BootError::new(
                    EX_TEBAKO_IO,
                    format!(
                        "cannot stage the spawned payload \"{}\" into the payload cache: {e}",
                        row.payload
                    ),
                )
            })
            .and_then(|outcome| match outcome {
                tebako_resolve::SeedOutcome::Seeded
                | tebako_resolve::SeedOutcome::AlreadySame => Ok(()),
                tebako_resolve::SeedOutcome::Conflict { existing_sha256 } => fail(
                    EX_TEBAKO_SHA,
                    format!(
                        "SHA256 mismatch for the {what} {} — refusing to execute\n  expected: {pin} (the press-time lock pin)\n  recorded: {existing_sha256} (the cached entry)\n  the cache holds {}@{} under a DIFFERENT digest — remove that entry and run again",
                        row.version, row.payload, row.version
                    ),
                ),
            });
    }
    let Some(source) = row.source.as_deref().filter(|s| !s.is_empty()) else {
        return fail(
            EX_TEBAKO_MANIFEST,
            format!(
                "the lock's spawned payload \"{}\" rides the machine cache but carries no fetch coordinates (source:) — re-press the package with a current tebako",
                row.payload
            ),
        );
    };
    let reference = tebako_resolve::Reference::parse(source).map_err(|e| {
        BootError::new(
            EX_TEBAKO_MANIFEST,
            format!(
                "the lock's spawned payload \"{}\" carries an unparsable source reference \"{source}\" ({e}) — re-press the package",
                row.payload
            ),
        )
    })?;
    tebako_resolve::resolve_locked_slice(&cache, &row.payload, &row.version, pin, &reference)
        .map_err(|e| match e {
            tebako_resolve::ResolveError::Sha256Mismatch {
                expected, actual, ..
            } => BootError::new(
                EX_TEBAKO_SHA,
                format!(
                    "SHA256 mismatch for the {what} {} — refusing to install or execute\n  expected: {expected} (the press-time lock pin)\n  actual:   {actual}\n  the cache was not touched",
                    row.version
                ),
            ),
            other => BootError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "cannot resolve the spawned payload \"{}\" {} of {}: {other}\n  the lock's fetch coordinates: {source}",
                    row.payload,
                    row.version,
                    self_path.display()
                ),
            ),
        })?;
    Ok(())
}

/// spec 05 §4's scoped lazy-seed exception (locked 2026-08-25,
/// tebako#460): a package that CARRIES artifacts seeds the machine cache
/// with them at run time, so later packages share them. Best-effort — a
/// seed that cannot complete NEVER blocks or fails the run; the carried
/// bytes keep serving from the package. tmp + rename under the entry
/// lock; idempotent same-sha skip; never an overwrite; journaled
/// (`event=lazy-seed`). `TEBAKO_OFFLINE=1` does not block seeding (no
/// network is involved); `TPKG_FLAG_NO_INSTALL` packages never seed.
///
/// The exe (and the windows dll) need no seeding here — the run itself
/// staged them into the runtime cache. What seeds: the env image (into
/// the runtime cache entry) and every carried payload slice (into the
/// payload cache).
fn lazy_seed(
    self_path: &Path,
    m: &tpkg::Manifest,
    lock: &tpkg::PackageLock,
    runtime_ref: &str,
    rr: &RuntimeRef,
) {
    if m.package_flags & tpkg::TPKG_FLAG_NO_INSTALL != 0 {
        return;
    }
    let Ok(root) = cache_root() else {
        return;
    };
    let host = tpkg::Platform::host();

    // The carried env image → the runtime cache entry.
    if let Some(image_art) = lock
        .runtime
        .as_ref()
        .filter(|r| r.carry)
        .and_then(|r| r.image.as_ref())
    {
        seed_carried_image(&root, self_path, m, image_art, runtime_ref, rr);
    }

    // Every carried payload slice → the payload cache.
    let cache = tebako_resolve::PayloadCache::with_root(&root);
    for slice in lock.slices.iter().filter(|s| s.carry) {
        let seeded = (|| -> Result<&str, String> {
            let slot_ix = slice
                .slot
                .ok_or_else(|| "a carried slice without its slot".to_string())?;
            let pin = slice
                .sha256
                .for_host(host)
                .ok_or_else(|| format!("no digest pin for {host:?}"))?;
            let slot = m
                .slots
                .get(slot_ix as usize)
                .ok_or_else(|| format!("slot {slot_ix} outside the container"))?;
            let mut f = std::fs::File::open(self_path).map_err(|e| e.to_string())?;
            f.seek(SeekFrom::Start(slot.offset))
                .map_err(|e| e.to_string())?;
            let origin = format!("{} slot {slot_ix}", self_path.display());
            cache
                .seed(
                    &slice.name,
                    &slice.version,
                    pin,
                    &origin,
                    std::io::Read::take(f, slot.size),
                )
                .map_err(|e| e.to_string())
                .and_then(|outcome| match outcome {
                    tebako_resolve::SeedOutcome::Seeded => Ok("seeded"),
                    tebako_resolve::SeedOutcome::AlreadySame => Ok("already-cached"),
                    tebako_resolve::SeedOutcome::Conflict { existing_sha256 } => Err(format!(
                        "the cache holds {name}@{version} under a DIFFERENT digest ({existing_sha256}) — the cached bytes win, the package's copy was not installed",
                        name = slice.name,
                        version = slice.version
                    )),
                })
        })();
        match seeded {
            Ok("seeded") => journal(
                &root,
                &format!(
                    "event=lazy-seed artifact={}@{} origin={} slot={}",
                    slice.name,
                    slice.version,
                    self_path.display(),
                    slice.slot.unwrap_or(0)
                ),
            ),
            Ok(_) => {}
            Err(reason) => {
                eprintln!(
                    "tebako-bootstrap: WARNING: lazy seed of {}@{} from {} skipped: {reason}\n  the run is unaffected — the carried bytes serve from the package",
                    slice.name,
                    slice.version,
                    self_path.display()
                );
                journal(
                    &root,
                    &format!(
                        "event=lazy-seed artifact={}@{} outcome=skipped reason=\"{reason}\"",
                        slice.name, slice.version
                    ),
                );
            }
        }
    }
}

/// The env-image half of the runtime-pair seed (spec 05 §4, spec 19
/// §6.1): extract the image slot into the runtime cache entry, verified
/// against the lock pin BEFORE anything lands, tmp + rename under the
/// entry lock. Same-sha entry skips; a different-sha entry is never
/// overwritten (loud + journaled). Every failure journals and returns —
/// the run mounts the package's own copy regardless.
fn seed_carried_image(
    root: &Path,
    self_path: &Path,
    m: &tpkg::Manifest,
    image_art: &tpkg::LockedArtifact,
    runtime_ref: &str,
    rr: &RuntimeRef,
) {
    let skip = |reason: &str| {
        journal(
            root,
            &format!("event=lazy-seed artifact=runtime-image outcome=skipped reason=\"{reason}\""),
        );
    };
    let host = tpkg::Platform::host();
    let Some(pin) = image_art.sha256.for_host(host) else {
        return skip("no digest pin for this platform");
    };
    let Some(slot) = m.slots.get(image_art.slot as usize) else {
        return skip("the image slot is outside the container");
    };
    let layout = match cache_layout(rr) {
        Ok(l) => l,
        Err(e) => return skip(&e.message),
    };
    // The entry's image spelling flows from its cached release index when
    // one exists (spec 05 §2) — the same derivation resolve_image applies.
    let id = ReleaseIdentity::of(rr, platform_string());
    let cached_index = std::fs::read_to_string(layout.entry_dir.join("manifest.json")).ok();
    let image_asset = cached_index
        .as_deref()
        .and_then(|text| id.entry(text))
        .and_then(|e| manifest_entry_facet_filename(&e, "image"))
        .unwrap_or_else(|| format!("{}.tfs", layout.asset_base));
    let image_path = layout.entry_dir.join(&image_asset);
    let marker = layout.entry_dir.join(format!("{image_asset}.sha256"));
    let marker_sha = || {
        std::fs::read_to_string(&marker)
            .ok()
            .and_then(|text| text.split_whitespace().next().map(str::to_string))
    };
    if file_exists(&image_path) && marker_sha().as_deref() == Some(pin) {
        return; // idempotent same-sha skip
    }
    if file_exists(&image_path) && file_exists(&marker) {
        let existing = marker_sha().unwrap_or_else(|| "unreadable".to_string());
        eprintln!(
            "tebako-bootstrap: WARNING: the runtime cache holds {image_asset} under a DIFFERENT digest ({existing}) than {}'s lock pin ({pin})\n  the cached image wins — the package's copy was not installed; the run is unaffected",
            self_path.display()
        );
        return skip("a different-sha cache entry exists (never overwritten)");
    }

    let locks = root.join("locks");
    if mkdir_p(&locks).is_err() || mkdir_p(&root.join("tmp")).is_err() {
        return skip("cannot create the cache directories");
    }
    let lock_path = locks.join(format!("{}.lock", layout.entry));
    let Ok(lock) = flock_acquire(&lock_path, LOCK_TIMEOUT_MS) else {
        return skip("the entry lock is held by another bootstrap");
    };
    let result = (|| -> Result<(), String> {
        if file_exists(&image_path) && file_exists(&marker) {
            return Ok(()); // a concurrent seed won the race
        }
        mkdir_p(&layout.entry_dir).map_err(|e| e.to_string())?;
        let tmp_dir = root.join("tmp").join(format!(
            "{}.{}.image-seed",
            layout.entry,
            std::process::id()
        ));
        cleanup_tmp_entry(&tmp_dir, &image_asset);
        std::fs::create_dir(&tmp_dir).map_err(|e| e.to_string())?;
        let inner = (|| -> Result<(), String> {
            let tmp_image = tmp_dir.join(&image_asset);
            let actual = stage_locked_slot(self_path, slot, pin, &tmp_image, "runtime image")
                .map_err(|e| e.message)?;
            make_readonly(&tmp_image);
            os_rename(&tmp_image, &image_path).map_err(|e| e.to_string())?;
            let _ = write_small_file(&marker, &format!("{actual}  {image_asset}\n"));
            let _ = write_small_file(
                &layout.entry_dir.join(format!("{image_asset}.origin")),
                &format!(
                    "runtime_ref={runtime_ref}\ncarried={} slot {}\nsha256={actual}\n",
                    self_path.display(),
                    image_art.slot
                ),
            );
            Ok(())
        })();
        cleanup_tmp_entry(&tmp_dir, &image_asset);
        inner
    })();
    lock_release(lock);
    match result {
        Ok(()) => journal(
            root,
            &format!(
                "event=lazy-seed artifact={image_asset} origin={} slot={}",
                self_path.display(),
                image_art.slot
            ),
        ),
        Err(reason) => {
            eprintln!(
                "tebako-bootstrap: WARNING: lazy seed of the runtime image from {} skipped: {reason}\n  the run is unaffected — the image serves from the package",
                self_path.display()
            );
            skip(&reason);
        }
    }
}

// ---------------------------------------------------------------------
// exec handoff (launcher ABI v1)
// ---------------------------------------------------------------------

/// The launcher ABI v1 handoff argv — byte-identical on every platform:
/// nargv[0] is the runtime, then one `--tebako-image <self>:<slot>:<mount>`
/// pair per mounted slot, then `--tebako-entry <entry> <user args...>`.
///
/// Suite mount rule (spec 03 §6): the SELECTED entry's slot mounts, slots
/// referenced by OTHER package-manifest entries do not (suite member
/// images are mutually exclusive — they share one mount point by
/// construction), and slots no entry references (extra `--image` payloads)
/// mount as always. Without a package manifest every non-runtime slot
/// mounts and `--tebako-entry` is argv0 verbatim — the v1 behavior.
///
/// Locked packages (spec 23 §4/§13): `lock.slices` order IS the mount
/// order — the app payload first, then its dependency closure — so a
/// pointer entry's shared slice leads the image list (the entry resolves
/// against the FIRST `--tebako-image` mount, spec 17 §1). A carried slice
/// mounts its trailer slot; a shared slice mounts its cache file as
/// `<path>:-:<mount>` (a bare image, slot `-` ≡ whole file); a slice
/// without a declared mount is a cache prime and emits no triple. Slots
/// the lock claims (the carried runtime pair) never mount; slots the
/// lock does not describe (extra `--image` payloads) mount as always,
/// after the locked slices.
/// Public for the integration tests; the flow uses it once per run.
#[allow(clippy::too_many_arguments)]
pub fn handoff_argv(
    runtime: &Path,
    self_path: &Path,
    m: &tpkg::Manifest,
    selection: Option<&(tpkg::PackageManifest, tpkg::PackageEntry)>,
    argv: &[String],
    lock: Option<&tpkg::PackageLock>,
    shared: &[(String, PathBuf)],
) -> Vec<String> {
    let mut nargv: Vec<String> = vec![runtime.to_string_lossy().into_owned()];
    // Another suite member's slot (spec 03 §6) — skipped under both forms.
    let suite_skip = |s: u32| -> bool {
        match selection {
            Some((pm, selected)) => {
                selected.slot != Some(s) && pm.entries.iter().any(|e| e.slot == Some(s))
            }
            None => false,
        }
    };
    match lock {
        None => {
            for (s, slot) in m.slots.iter().enumerate() {
                if slot.format_id == tpkg::TPKG_FORMAT_RUNTIME {
                    continue; // runtime payload: installed into the cache, never mounted
                }
                if suite_skip(s as u32) {
                    continue; // another suite member's image — not mounted
                }
                nargv.push("--tebako-image".to_string());
                nargv.push(format!(
                    "{}:{s}:{}",
                    self_path.display(),
                    slot.mount_point_str().unwrap_or_default()
                ));
            }
        }
        Some(lock) => {
            let claimed: std::collections::BTreeSet<u32> =
                lock.claimed_slots().into_iter().collect();
            let mut emitted: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
            for slice in &lock.slices {
                match slice.slot {
                    Some(s) => {
                        if suite_skip(s) {
                            continue; // another suite member's carried image
                        }
                        let Some(slot) = m.slots.get(s as usize) else {
                            continue; // the selection gate already bounds-checks
                        };
                        nargv.push("--tebako-image".to_string());
                        nargv.push(format!(
                            "{}:{s}:{}",
                            self_path.display(),
                            slot.mount_point_str().unwrap_or_default()
                        ));
                        emitted.insert(s);
                    }
                    None => {
                        // A shared slice with no declared mount is a cache
                        // prime — no triple (spec 23 §13.1).
                        let Some(mount) = slice.mount.as_deref() else {
                            continue;
                        };
                        let Some((_, path)) = shared.iter().find(|(n, _)| n == &slice.name) else {
                            continue; // resolution failed closed before this point
                        };
                        nargv.push("--tebako-image".to_string());
                        nargv.push(format!("{}:-:{mount}", path.display()));
                    }
                }
            }
            // Slots the lock does not describe (extra `--image` payloads)
            // mount as always, after the locked slices.
            for (s, slot) in m.slots.iter().enumerate() {
                let s = s as u32;
                if slot.format_id == tpkg::TPKG_FORMAT_RUNTIME
                    || claimed.contains(&s)
                    || emitted.contains(&s)
                    || suite_skip(s)
                {
                    continue;
                }
                nargv.push("--tebako-image".to_string());
                nargv.push(format!(
                    "{}:{s}:{}",
                    self_path.display(),
                    slot.mount_point_str().unwrap_or_default()
                ));
            }
        }
    }
    nargv.push("--tebako-entry".to_string());
    nargv.push(match selection {
        Some((_, entry)) => entry.entrypoint.clone(),
        None => argv
            .first()
            .cloned()
            .unwrap_or_else(|| self_path.to_string_lossy().into_owned()),
    });
    nargv.extend(argv.iter().skip(1).cloned());
    nargv
}

/// The standalone dispatcher's interp_env export (spec 07 §9.1's chain,
/// spec 17 §2.2): the package-manifest layer, computed at handoff. A
/// key the user already carries in the process env wins passively
/// (layer 1 — never rewritten); every other declared key exports for
/// the runtime process. The bootstrap reads no store config (the
/// managed shim owns that tier) and no image bytes (the L2 mirror is
/// the whole surface).
fn interp_env_exports(
    selection: Option<&(tpkg::PackageManifest, tpkg::PackageEntry)>,
) -> Vec<(String, String)> {
    let Some((_, entry)) = selection else {
        return Vec::new();
    };
    entry
        .interp_env
        .iter()
        .filter(|(k, _)| std::env::var_os(k).is_none())
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// Namespace-contract variables the driver exports into the runtime
/// process env (and the Ruby spawn hook copies into children). A nested
/// package boot (a pressed package exec'd from inside another package,
/// tebako#1304) must not carry the OUTER runtime's contract into its own
/// runtime: the outer Ruby's spawn is not preload-interposed (`LD_PRELOAD`
/// is exported for children only), so without this scrub the inner
/// runtime boots with the outer mounts + outer shim and SIGSEGVs.
const INHERITED_NAMESPACE_VARS: &[&str] = &[
    "TEBAKO_TFS_MOUNTS",
    "TEBAKO_MOUNT",
    "TEBAKO_JAIL",
    "TEBAKO_JAIL_SOURCE",
    "TEBAKO_JAIL_JOURNAL",
    "TEBAKO_PRELOAD_SHIM",
    "TEBAKO_LOADER_INTERPOSED",
    "TEBAKO_OVERLAYS",
    "TEBAKO_DECRYPT",
    "TEBAKO_RUNTIME_IMAGE",
    "TEBAKO_RUNTIME_DLL",
    "TEBAKO_PACKAGE_PATH",
    "TEBAKO_MATERIALIZED_MIRROR",
    "TEBAKO_VFS_DRIVE",
    "TEBAKO_CONTRACT_VERSION",
    "TEBAKO_EXEC_CACHE",
    "TEBAKO_PROGRAM_NAME",
    "TEBAKO_LAZY_SEAL",
    "TEBAKO_PREFETCH_CONCURRENCY",
    "TEBAKO_MATERIALIZE_BOOT",
    "TEBAKO_JIT_DEFAULT",
    "LD_PRELOAD",
    "DYLD_INSERT_LIBRARIES",
];

/// Strip the outer runtime's namespace contract from the runtime
/// handoff's environment before the fresh handoff vars are applied.
/// The mount-discovery surface (`TEBAKO_MOUNT_<slug>`) is scrubbed too,
/// except `TEBAKO_MOUNT_ROOT` — the user's mount-root override, which is
/// a package setting, not part of the outer namespace.
pub(crate) fn scrub_inherited_namespace(cmd: &mut std::process::Command) {
    for name in INHERITED_NAMESPACE_VARS {
        cmd.env_remove(name);
    }
    for (key, _) in std::env::vars_os() {
        if let Some(name) = key.to_str() {
            if name.starts_with("TEBAKO_MOUNT_") && name != "TEBAKO_MOUNT_ROOT" {
                cmd.env_remove(name);
            }
        }
    }
}

/// The effective JIT-policy env assignments for a runtime handoff: the
/// process environment with the package manifest's `interp_env` folded in
/// (so an authored declaration reads as explicit; spec 17 §2.2a). The
/// runtime entry's declared capabilities (spec 13 §2a) decide the default
/// JIT when present; `None` (a legacy manifest) keeps the version
/// heuristic.
fn jit_policy_env(
    engine: &str,
    lang_version: &str,
    capabilities: Option<&tpkg::capability::Capabilities>,
    selection: Option<&(tpkg::PackageManifest, tpkg::PackageEntry)>,
) -> Vec<(String, String)> {
    let get = |name: &str| -> Option<String> {
        std::env::var_os(name)
            .map(|v| v.to_string_lossy().into_owned())
            .or_else(|| selection.and_then(|(_, e)| e.interp_env.get(name).cloned()))
    };
    tpkg::jit::handoff_env_with(engine, lang_version, capabilities, &get, &[])
}

/// Unix: execv(3) replaces the bootstrap — never returns on success.
#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
fn exec_runtime(
    runtime: &Path,
    engine: &str,
    lang_version: &str,
    capabilities: Option<&tpkg::capability::Capabilities>,
    image: Option<&str>,
    self_path: &Path,
    m: &tpkg::Manifest,
    selection: Option<&(tpkg::PackageManifest, tpkg::PackageEntry)>,
    argv: &[String],
    jail: Option<&JailEnv>,
    lock: Option<&tpkg::PackageLock>,
    shared: &[(String, PathBuf)],
    spawn_lock: Option<&str>,
) -> BootError {
    use std::os::unix::process::CommandExt;

    let nargv = handoff_argv(runtime, self_path, m, selection, argv, lock, shared);
    let mut cmd = std::process::Command::new(runtime);
    cmd.args(&nargv[1..]);
    scrub_inherited_namespace(&mut cmd);
    for (k, v) in jit_policy_env(engine, lang_version, capabilities, selection) {
        cmd.env(k, v);
    }
    if let Some(image) = image {
        // item 30b: the runtime image rides the environment; image-era
        // drivers mount it instead of an embedded image, v1 drivers
        // ignore it. The handoff options themselves are unchanged. The
        // value is a wire form: a bare path, or `<package>:<slot>` for a
        // carried env image (spec 17 §2.1, spec 19 §6.1).
        cmd.env("TEBAKO_RUNTIME_IMAGE", image);
    }
    if let Some(jail) = jail {
        // spec 08: the effective jail (manifest request ∩ user
        // tightening) reaches the driver through its policy env; the
        // driver's violations journal into this home's journal.log.
        cmd.env("TEBAKO_JAIL", &jail.spec);
        cmd.env("TEBAKO_JAIL_SOURCE", jail.source);
        cmd.env("TEBAKO_JAIL_JOURNAL", &jail.journal);
        if jail.airgap {
            cmd.env(tpkg::jail::AIRGAP_VAR, "1");
        }
    }
    if let Some(lock) = spawn_lock {
        // spec 30 §3: the dispatch-time spawn pin — the driver's spawn
        // planner resolves exactly these version pairs, cache-only.
        cmd.env(tpkg::runtime_store::SPAWN_LOCK_VAR, lock);
    }
    for (k, v) in interp_env_exports(selection) {
        cmd.env(k, v);
    }
    let err = cmd.exec();
    BootError::new(
        EX_TEBAKO_IO,
        format!("cannot execute runtime {}: {err}", runtime.display()),
    )
}

/// Windows has no execve(2): the runtime is spawned as a child process,
/// waited on, and the bootstrap exits with the child's exit code
/// (platform::spawn_handoff) — the exit-code contract holds: the user
/// sees the runtime's code, and the loader errors (65–74) still
/// originate loader-side before this point. Never returns on success;
/// the spawn/wait failure maps onto the same EX_TEBAKO_IO message body
/// as the unix exec failure.
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn exec_runtime(
    runtime: &Path,
    engine: &str,
    lang_version: &str,
    capabilities: Option<&tpkg::capability::Capabilities>,
    image: Option<&str>,
    self_path: &Path,
    m: &tpkg::Manifest,
    selection: Option<&(tpkg::PackageManifest, tpkg::PackageEntry)>,
    argv: &[String],
    jail: Option<&JailEnv>,
    lock: Option<&tpkg::PackageLock>,
    shared: &[(String, PathBuf)],
    spawn_lock: Option<&str>,
) -> BootError {
    let nargv = handoff_argv(runtime, self_path, m, selection, argv, lock, shared);
    let jit_env = jit_policy_env(engine, lang_version, capabilities, selection);
    let err = platform::spawn_handoff(
        runtime,
        &nargv[1..],
        &jit_env,
        image,
        jail,
        spawn_lock,
        &interp_env_exports(selection),
    );
    BootError::new(
        EX_TEBAKO_IO,
        format!("cannot execute runtime {}: {err}", runtime.display()),
    )
}

// ---------------------------------------------------------------------
// main flow
// ---------------------------------------------------------------------

/// Run the bootstrap. `argv` includes argv[0]. Never returns Ok on any
/// platform (unix exec replaces the process; the Windows spawn handoff
/// exits with the child's code) — the return is a named error with its
/// exit code.
pub fn run(argv: &[String]) -> Result<std::convert::Infallible, BootError> {
    let self_path = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|_| BootError::new(EX_TEBAKO_IO, "cannot determine own executable path".into()))?;

    // spec 05 §3.1: a bundle-sourced home is exported up front so the
    // whole process tree (this process's own resolution, the driver,
    // spawned payloads) agrees on the store; an explicit TEBAKO_HOME is
    // never overridden (the env tier already won).
    if std::env::var_os("TEBAKO_HOME").is_none_or(|v| v.is_empty()) {
        if let Some(home) = tpkg::runtime_store::bundle_sibling_home(&self_path) {
            std::env::set_var("TEBAKO_HOME", &home);
        }
    }

    let mut f = std::fs::File::open(&self_path).map_err(|e| {
        BootError::new(
            EX_TEBAKO_IO,
            format!("cannot open own executable {}: {e}", self_path.display()),
        )
    })?;
    let m = match tpkg::read_from(&mut f) {
        Ok(m) => m,
        Err(tpkg::TpkgError::NoTrailer) => {
            return fail(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{} carries no tebako manifest trailer —\n  a bare tebako-bootstrap only becomes runnable when stitched into a\n  three-part package (tebakofs bundle --bootstrap … --image …)",
                    self_path.display()
                ),
            );
        }
        Err(e) => {
            return fail(
                EX_TEBAKO_MANIFEST,
                format!(
                    "corrupt tebako manifest trailer in {} ({}) — re-stitch the package",
                    self_path.display(),
                    tpkg::strerror(e.code())
                ),
            );
        }
    };

    // Chain of trust (item 29): verify the trailer signature and the
    // per-slot digests before anything is extracted or mounted.
    verify_chain(&self_path, &m)?;

    if m.launcher_abi > LAUNCHER_ABI {
        return fail(
            EX_TEBAKO_ABI,
            format!(
                "package requires launcher ABI {} but this tebako-bootstrap {VERSION} supports ABI {LAUNCHER_ABI} —\n  refresh the runtime via tebako cache, or re-bundle with a current tebako-bootstrap",
                m.launcher_abi
            ),
        );
    }

    // The explicit install verb: a run is a run — payload
    // slices land in the local store only when asked. The manifest read
    // needs the TFS engine the size-capped bootstrap deliberately does
    // not carry, so the verb refuses (frozen package) or guides to the
    // CLI. Placed after the chain + ABI gates: an install attempt is
    // verified exactly like a run.
    if argv.get(1).map(String::as_str) == Some("--tebako-install") {
        if m.package_flags & tpkg::TPKG_FLAG_NO_INSTALL != 0 {
            return fail(
                EX_TEBAKO_INSTALL,
                format!(
                    "{} was built non-installable (TPKG_FLAG_NO_INSTALL — the publisher froze it); it runs standalone",
                    self_path.display()
                ),
            );
        }
        return fail(
            EX_TEBAKO_INSTALL,
            format!(
                "to install this package's slices into the local store, run:\n  tebako install {}\n(the manifest read needs the TFS engine the bootstrap deliberately does not carry — the CLI does it for you)",
                self_path.display()
            ),
        );
    }

    // argv0 entry selection (spec 03 §6 / spec 07 §2.0): the type-2
    // package manifest's entries map command names to per-entry runtime
    // refs; argv0 picks one (entries[0] fallback), v1 packages see no
    // selection at all.
    let argv0 = argv.first().map(String::as_str).unwrap_or("");
    let selection = package_selection(&m, argv0)?;
    let runtime_ref = match &selection {
        Some((_, entry)) => entry.runtime_ref.clone(),
        None => m.runtime_ref_str().unwrap_or_default().to_string(),
    };
    if runtime_ref.is_empty() {
        return fail(
            EX_TEBAKO_RUNTIME_REF,
            "package has no runtime_ref (classic bundle?) — nothing for the bootstrap to resolve"
                .into(),
        );
    }
    let rr = parse_runtime_ref(&runtime_ref)?;

    // Jails (spec 08 §2/§4): the package's `jail:` request ∩ the user's
    // TEBAKO_JAIL tightening = the effective policy, exported to the
    // driver as TEBAKO_JAIL (+ TEBAKO_JAIL_SOURCE / TEBAKO_JAIL_JOURNAL)
    // at handoff. Fail-closed: a malformed policy never runs open.
    let jail = {
        let user = user_jail_from_env()?;
        let home = cache_root()?;
        prepare_jail(&m, user.as_ref(), argv, &home)?
    };

    // The composition spectrum (spec 23 §13, tebako#458): the L2 lock
    // rides the package manifest. A carried runtime (`lock.runtime.carry`)
    // stages its exe from its trailer slot and hands the env image to the
    // driver as `<package>:<slot>` — keyed on the lock, never on the
    // (deprecated) LEAN flag; the legacy format-4 slot scan below keeps
    // serving pre-#458 fat packages.
    let pm_lock = selection.as_ref().and_then(|(pm, _)| pm.lock.as_ref());
    let carried = pm_lock.and_then(|l| l.runtime.as_ref()).filter(|r| r.carry);
    let (runtime, image) = resolve_runtime(&runtime_ref, &rr, &self_path, &m, carried)?;
    // The runtime entry's declared capabilities (spec 13 §2a): read from
    // the cached release-index mirror the resolution left in the entry.
    // `None` for a legacy manifest (or an index-less carried runtime) —
    // the JIT policy then keeps the version heuristic (spec 17 §2.2a).
    let runtime_caps = cache_layout(&rr)
        .ok()
        .and_then(|l| tpkg::runtime_store::entry_capabilities(&l.entry_dir, &l.asset));
    if let Some(caps) = &runtime_caps {
        for note in caps.diagnostics() {
            eprintln!(
                "tebako-bootstrap: note: {note} (runtime {} {})",
                rr.r#type, rr.version
            );
        }
    }
    let shared = match pm_lock {
        Some(lock) => resolve_shared_slices(lock, &self_path)?,
        None => Vec::new(),
    };
    // spec 30 §2's dispatch half: the app payload's spawned-runtime
    // edges resolve into the machine cache BEFORE handoff (cache hit by
    // recorded digest / carried staging / locked-coordinate fetch), and
    // the pins ride to the driver as TEBAKO_SPAWN_LOCK — a spawn NEVER
    // downloads.
    let spawn_lock = match pm_lock {
        Some(lock) => resolve_spawned_edges(&self_path, &m, lock)?,
        None => Vec::new(),
    };
    // spec 05 §4's scoped exception: carried artifacts seed the machine
    // cache — best-effort, journaled, never blocking the run.
    if let Some(lock) = pm_lock {
        lazy_seed(&self_path, &m, lock, &runtime_ref, &rr);
    }
    let spawn_lock_value = (!spawn_lock.is_empty()).then(|| spawn_lock.join(";"));
    Err(exec_runtime(
        &runtime,
        &rr.r#type,
        &rr.version,
        runtime_caps.as_ref(),
        image.as_deref(),
        &self_path,
        &m,
        selection.as_ref(),
        argv,
        jail.as_ref(),
        pm_lock,
        &shared,
        spawn_lock_value.as_deref(),
    ))
}

#[cfg(test)]
/// Serializes the env-mutating tests: TEBAKO_OFFLINE /
/// TEBAKO_RUNTIME_LAZY are process-wide, and a sibling's fetch window
/// must never observe another test's mutation.
static ENV_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod store_layout_tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tebako-boot-store-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_new_store_is_born_stamped() {
        let home = dir("new");
        assert_eq!(store_layout_check_once(&home), Ok(()));
        assert_eq!(
            std::fs::read_to_string(home.join("layout-version")).unwrap(),
            format!("{STORE_LAYOUT_VERSION}\n")
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_pre_versioning_store_is_stamped() {
        let home = dir("legacy");
        std::fs::create_dir_all(home.join("runtimes")).unwrap();
        assert_eq!(store_layout_check_once(&home), Ok(()));
        assert_eq!(
            std::fs::read_to_string(home.join("layout-version")).unwrap(),
            format!("{STORE_LAYOUT_VERSION}\n")
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_newer_stamp_is_the_upgrade_refusal() {
        let home = dir("newer");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("layout-version"), "99\n").unwrap();
        let err = store_layout_check_once(&home).unwrap_err();
        // The canonical message text — pinned identical to
        // tebako-resolve::store's Newer refusal (the mirror rule).
        assert!(err.contains("layout 99"), "{err}");
        assert!(err.contains("speaks layout 1"), "{err}");
        assert!(err.contains("upgrade tebako"), "{err}");
        assert_eq!(
            std::fs::read_to_string(home.join("layout-version")).unwrap(),
            "99\n",
            "no silent downgrade"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_corrupt_stamp_is_named() {
        let home = dir("corrupt");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("layout-version"), "banana\n").unwrap();
        let err = store_layout_check_once(&home).unwrap_err();
        assert!(err.contains("banana"), "{err}");
        let _ = std::fs::remove_dir_all(&home);
    }
}

#[cfg(test)]
mod dll_tests {
    use super::*;

    const EXE: &str = "tebako-runtime-0.16.3-3.3.12-windows-ucrt64.exe";
    const DLL: &str = "tebako-runtime-0.16.3-3.3.12-windows-ucrt64.dll";
    const INSTALL_AS: &str = "x64-ucrt-ruby330.dll";
    const RUNTIME_REF: &str = "ruby@3.3.12;tebako=0.16.3;image";

    fn dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tebako-boot-dll-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// The era-2 factory manifest shape with the given `dll` key body
    /// appended to the exe entry ("" = no facet, the POSIX shape).
    fn manifest(dll_key: &str) -> String {
        format!(
            "[{{\"contract_era\": 2, \"contract_version\": 2, \"mount_root\": \"/__tfs__\", \"filename\": \"{EXE}\", \"sha256\": \"{}\", \"image\": {{\"filename\": \"tebako-runtime-0.16.3-3.3.12-windows-ucrt64.tfs\", \"sha256\": \"{}\"}}{dll_key}}}]\n",
            "a".repeat(64),
            "b".repeat(64),
        )
    }

    fn dll_key(install_as: &str, sha256: &str) -> String {
        format!(
            ", \"dll\": {{\"filename\": \"{DLL}\", \"install_as\": \"{install_as}\", \"sha256\": \"{sha256}\", \"size_bytes\": 14}}"
        )
    }

    /// A cache entry (exe + optional cached release index) in the shape
    /// the lean install leaves behind (its tmp/ dir included — the exe
    /// install creates it before the dll resolution runs).
    fn dll_layout(home: &Path, manifest_text: Option<&str>) -> (CacheLayout, RuntimeRef) {
        let entry = "ruby-3.3.12-0.16.3-windows-ucrt64";
        let asset_base = "tebako-runtime-0.16.3-3.3.12-windows-ucrt64";
        let asset = format!("{asset_base}.exe");
        let entry_dir = home.join("runtimes").join(entry);
        std::fs::create_dir_all(&entry_dir).unwrap();
        std::fs::create_dir_all(home.join("tmp")).unwrap();
        std::fs::write(entry_dir.join(&asset), b"fake runtime exe\n").unwrap();
        if let Some(text) = manifest_text {
            std::fs::write(entry_dir.join("manifest.json"), text).unwrap();
        }
        (
            CacheLayout {
                root: home.to_path_buf(),
                entry_dir: entry_dir.clone(),
                exe_path: entry_dir.join(&asset),
                asset,
                asset_base: asset_base.to_string(),
                entry: entry.to_string(),
            },
            RuntimeRef {
                r#type: "ruby".to_string(),
                version: "3.3.12".to_string(),
                abi: "0.16.3".to_string(),
            },
        )
    }

    #[test]
    fn dll_install_as_parses_from_the_dll_facet() {
        let text = manifest(&dll_key(INSTALL_AS, &"c".repeat(64)));
        assert_eq!(
            dll_install_as_from_manifest(&text, DLL),
            Ok(INSTALL_AS.to_string())
        );
        // the facet's sha rides the same next-sha256 reader the image uses
        assert_eq!(sha_from_manifest_image(&text, DLL), Ok("c".repeat(64)));
    }

    #[test]
    fn dll_facet_absent_or_incomplete_is_no_answer() {
        // no dll key at all (every POSIX release, pre-#40 windows)
        assert_eq!(dll_install_as_from_manifest(&manifest(""), DLL), Err(()));
        // the dll key without install_as — never guess the PE name
        let text = manifest(&format!(
            ", \"dll\": {{\"filename\": \"{DLL}\", \"sha256\": \"{}\"}}",
            "c".repeat(64)
        ));
        assert_eq!(dll_install_as_from_manifest(&text, DLL), Err(()));
        // an empty install_as is no name
        let text = manifest(&dll_key("", &"c".repeat(64)));
        assert_eq!(dll_install_as_from_manifest(&text, DLL), Err(()));
    }

    #[test]
    fn dll_install_as_is_bounded_to_its_own_entry() {
        // the first entry's dll object has no install_as; the second
        // entry's must not leak across the object boundary
        let text = format!(
            "[{{\"filename\": \"{EXE}\", \"sha256\": \"{a}\", \"dll\": {{\"filename\": \"{DLL}\", \"sha256\": \"{b}\"}}}}, {{\"filename\": \"other.exe\", \"sha256\": \"{a}\", \"dll\": {{\"filename\": \"other.dll\", \"install_as\": \"x64-ucrt-ruby340.dll\", \"sha256\": \"{b}\"}}}}]",
            a = "a".repeat(64),
            b = "b".repeat(64),
        );
        assert_eq!(dll_install_as_from_manifest(&text, DLL), Err(()));
    }

    /// The env-using flow (TEBAKO_OFFLINE) lives in ONE test so the
    /// process-wide variable never races a sibling; the mirror base is
    /// the explicit parameter every caller resolves (resolve_runtime's
    /// TEBAKO_RUNTIME_MIRROR consultation; the spawned-edge replay of
    /// the lock row's `source`).
    #[test]
    fn resolve_dll_flow() {
        let home = dir("flow");
        let mirror = home.join("mirror").join("v0.16.3");
        std::fs::create_dir_all(&mirror).unwrap();
        std::fs::write(mirror.join(DLL), b"fake ruby dll\n").unwrap();
        let dll_sha = sha256_file_hex(&mirror.join(DLL)).unwrap();
        let text = manifest(&dll_key(INSTALL_AS, &dll_sha));
        let (layout, rr) = dll_layout(&home, Some(&text));
        let base = tebako_http::file_url(&home.join("mirror"));

        // fresh install: the dll lands AS install_as with trusted markers
        let mut ux = BootUx::new();
        let got = resolve_dll(RUNTIME_REF, &rr, &layout, &mut ux, &base).unwrap();
        let dll_path = layout.entry_dir.join(INSTALL_AS);
        assert_eq!(got, Some(dll_path.clone()));
        assert!(dll_path.is_file());
        assert!(
            !layout.entry_dir.join(DLL).exists(),
            "the asset name is not the install name"
        );
        let marker =
            std::fs::read_to_string(layout.entry_dir.join(format!("{INSTALL_AS}.sha256"))).unwrap();
        assert_eq!(marker, format!("{dll_sha}  {INSTALL_AS}\n"));
        let origin =
            std::fs::read_to_string(layout.entry_dir.join(format!("{INSTALL_AS}.origin"))).unwrap();
        assert!(origin.contains(&format!("/v0.16.3/{DLL}")), "{origin}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                dll_path.metadata().unwrap().permissions().mode() & 0o777,
                0o444
            );
        }

        // a cached run needs no mirror at all (offline-safe re-resolution)
        std::fs::remove_dir_all(home.join("mirror")).unwrap();
        let mut ux = BootUx::new();
        let got = resolve_dll(RUNTIME_REF, &rr, &layout, &mut ux, &base).unwrap();
        assert_eq!(got, Some(dll_path.clone()));

        // a declared-but-missing dll under TEBAKO_OFFLINE is the named error
        std::fs::remove_file(&dll_path).unwrap();
        std::fs::remove_file(layout.entry_dir.join(format!("{INSTALL_AS}.sha256"))).unwrap();
        let _env = ENV_TEST_LOCK.lock().unwrap();
        std::env::set_var("TEBAKO_OFFLINE", "1");
        let mut ux = BootUx::new();
        let err = resolve_dll(RUNTIME_REF, &rr, &layout, &mut ux, &base).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        assert!(err.message.contains("TEBAKO_OFFLINE"), "{}", err.message);
        std::env::remove_var("TEBAKO_OFFLINE");
        drop(_env);

        // a wrong declared sha is exit 70; the download is deleted
        std::fs::create_dir_all(&mirror).unwrap();
        std::fs::write(mirror.join(DLL), b"fake ruby dll\n").unwrap();
        std::fs::write(
            layout.entry_dir.join("manifest.json"),
            manifest(&dll_key(INSTALL_AS, &"f".repeat(64))),
        )
        .unwrap();
        let mut ux = BootUx::new();
        let err = resolve_dll(RUNTIME_REF, &rr, &layout, &mut ux, &base).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SHA);
        assert!(!dll_path.exists());
        assert!(
            !layout
                .entry_dir
                .join(format!("{INSTALL_AS}.sha256"))
                .exists(),
            "a failed install leaves no trust marker"
        );

        // an install_as with a path separator is refused by name
        std::fs::write(
            layout.entry_dir.join("manifest.json"),
            manifest(&dll_key("../evil.dll", &dll_sha)),
        )
        .unwrap();
        let mut ux = BootUx::new();
        let err = resolve_dll(RUNTIME_REF, &rr, &layout, &mut ux, &base).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        assert!(err.message.contains("bare file name"), "{}", err.message);
        assert!(!home.join("runtimes").join("evil.dll").exists());

        // no dll key declared (every POSIX release): a quiet no-op
        let home2 = dir("nofacet");
        let (layout2, rr2) = dll_layout(&home2, Some(&manifest("")));
        let mut ux = BootUx::new();
        assert!(resolve_dll(RUNTIME_REF, &rr2, &layout2, &mut ux, &base)
            .unwrap()
            .is_none());
        // no cached release index at all (the fat-payload path): a no-op
        let home3 = dir("nomanifest");
        let (layout3, rr3) = dll_layout(&home3, None);
        let mut ux = BootUx::new();
        assert!(resolve_dll(RUNTIME_REF, &rr3, &layout3, &mut ux, &base)
            .unwrap()
            .is_none());

        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&home2);
        let _ = std::fs::remove_dir_all(&home3);
    }
}

#[cfg(test)]
mod bundle_tests {
    use super::*;

    const TV: &str = "0.17.0";
    const RV: &str = "3.4.2";
    const EXE_BYTES: &[u8] = b"fake runtime exe\n";
    const IMAGE_BYTES: &[u8] = b"fake env image\n";

    fn dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tebako-boot-bundle-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// The old-era (pre-tebako#716, engine-less) asset stem — deliberate:
    /// these fixtures model the immutable ≤ v0.16.32 release era, which
    /// keeps this spelling forever (tebako#716's era law, rule 2).
    fn stem() -> String {
        format!("tebako-runtime-{TV}-{RV}-{}", platform_string())
    }

    /// The new-era stem (tebako#716: the engine segment between the
    /// tebako line and the language version).
    fn stem_new_era() -> String {
        format!("tebako-runtime-{TV}-ruby-{RV}-{}", platform_string())
    }

    fn entry_name() -> String {
        format!("ruby-{RV}-{TV}-{}", platform_string())
    }

    fn image_name() -> String {
        format!("{}.tfs", stem())
    }

    fn bundle_name() -> String {
        format!("{}.tar.gz", stem())
    }

    fn runtime_ref() -> String {
        format!("ruby@{RV};tebako={TV};image")
    }

    /// Build a fixture bundle in-test (spec 36 §2's shape): the members
    /// in order, then the closing SHA256SUMS (auto-computed unless
    /// overridden). A member whose name starts with '@' is written as a
    /// SYMLINK (the grammar-violation case); a name starting with '!'
    /// is written raw into the header's name field (a spelling the tar
    /// crate itself refuses, e.g. the `..` grammar violation).
    /// `raw` writes garbage without any tar/gzip framing.
    fn build_bundle(path: &Path, members: &[(&str, &[u8])], sums_override: Option<String>) {
        let file = std::fs::File::create(path).unwrap();
        let gz = omnizip::archive_core::formats::gzip::GzipWriter::new(
            file,
            &omnizip::archive_core::formats::gzip::GzipOptions::default(),
        );
        let mut builder = tar::Builder::new(gz);
        let mut sums = String::new();
        for (name, bytes) in members {
            if let Some(link) = name.strip_prefix('@') {
                let mut h = tar::Header::new_gnu();
                h.set_entry_type(tar::EntryType::Symlink);
                h.set_size(0);
                h.set_mode(0o777);
                builder.append_data(&mut h, link, std::io::empty()).unwrap();
                continue;
            }
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Regular);
            h.set_size(bytes.len() as u64);
            h.set_mode(0o755);
            if let Some(raw_name) = name.strip_prefix('!') {
                h.as_mut_bytes()[..raw_name.len()].copy_from_slice(raw_name.as_bytes());
                h.set_cksum();
                builder.append(&h, *bytes).unwrap();
                sums.push_str(&format!(
                    "{}  {}\n",
                    sha256_hex(&sha2::Sha256::digest(bytes)),
                    raw_name
                ));
                continue;
            }
            builder.append_data(&mut h, name, *bytes).unwrap();
            sums.push_str(&format!(
                "{}  {}\n",
                sha256_hex(&sha2::Sha256::digest(bytes)),
                name
            ));
        }
        let sums = sums_override.unwrap_or(sums);
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Regular);
        h.set_size(sums.len() as u64);
        h.set_mode(0o444);
        builder
            .append_data(&mut h, "SHA256SUMS", sums.as_bytes())
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();
    }

    /// The shard text (spec 36 §3): identity triple + contract set + the
    /// per-member pins + the additive `bundle` block.
    fn shard(bundle_sha: &str, image_sha: &str, signature: &str) -> String {
        let exe_sha = sha256_hex(&sha2::Sha256::digest(EXE_BYTES));
        format!(
            "{{\"tebako_version\":\"{TV}\",\"contract_era\":2,\"contract_version\":2,\"mount_root\":\"/__tfs__\",\"ruby_version\":\"{RV}\",\"platform\":\"{}\",\"filename\":\"{}{}\",\"sha256\":\"{exe_sha}\",\"size_bytes\":17,\"image\":{{\"filename\":\"{}\",\"sha256\":\"{image_sha}\",\"size_bytes\":14}},\"bundle\":{{\"filename\":\"{}\",\"sha256\":\"{bundle_sha}\",\"size_bytes\":100{signature}}}}}\n",
            platform_string(),
            stem(),
            exe_suffix(),
            image_name(),
            bundle_name(),
        )
    }

    /// A cache layout in the shape dll_layout builds (the exe absent —
    /// the download path's starting point).
    fn bundle_layout(home: &Path) -> (CacheLayout, RuntimeRef) {
        let asset = format!("{}{}", stem(), exe_suffix());
        let entry_dir = home.join("runtimes").join(entry_name());
        (
            CacheLayout {
                root: home.to_path_buf(),
                exe_path: entry_dir.join(&asset),
                asset,
                asset_base: stem(),
                entry: entry_name(),
                entry_dir,
            },
            RuntimeRef {
                r#type: "ruby".to_string(),
                version: RV.to_string(),
                abi: TV.to_string(),
            },
        )
    }

    /// A bundle-era mirror: the shard, the bundle built from `members`,
    /// and (unless `without_sidecar`) the sidecar. Returns (home,
    /// layout, rr, base). `pin_image_as` poisons the shard's image pin.
    fn bundle_mirror(
        tag: &str,
        members: &[(&str, &[u8])],
        sums_override: Option<String>,
        raw: bool,
        pin_image_as: Option<&str>,
        without_sidecar: bool,
        signature: &str,
    ) -> (PathBuf, CacheLayout, RuntimeRef, String) {
        let home = dir(tag);
        let mirror = home.join("mirror").join(format!("v{TV}"));
        std::fs::create_dir_all(&mirror).unwrap();
        let bundle_path = mirror.join(bundle_name());
        if raw {
            std::fs::write(&bundle_path, b"this is not a gzip stream\n").unwrap();
        } else {
            build_bundle(&bundle_path, members, sums_override);
        }
        let bundle_sha = sha256_file_hex(&bundle_path).unwrap();
        if !without_sidecar {
            std::fs::write(
                mirror.join(format!("{}.sha256", bundle_name())),
                format!("{bundle_sha}  {}\n", bundle_name()),
            )
            .unwrap();
        }
        let image_sha = pin_image_as
            .map(str::to_string)
            .unwrap_or_else(|| sha256_hex(&sha2::Sha256::digest(IMAGE_BYTES)));
        std::fs::write(
            mirror.join(format!("{}.manifest.json", stem())),
            shard(&bundle_sha, &image_sha, signature),
        )
        .unwrap();
        let (layout, rr) = bundle_layout(&home);
        let base = tebako_http::file_url(&home.join("mirror"));
        (home, layout, rr, base)
    }

    fn happy_members() -> Vec<(String, &'static [u8])> {
        vec![
            (format!("{}{}", stem(), exe_suffix()), EXE_BYTES),
            (image_name(), IMAGE_BYTES),
        ]
    }

    #[test]
    fn the_bundle_block_parses_from_the_shard_entry() {
        let text = format!("[{}]", shard(&"b".repeat(64), &"c".repeat(64), ""));
        let entry = manifest_entry_for_runtime(&text, "ruby", RV, TV, platform_string()).unwrap();
        let bundle = manifest_entry_bundle(&entry).expect("the bundle block parses");
        assert_eq!(bundle.filename, bundle_name());
        assert_eq!(bundle.sha256, "b".repeat(64));
        assert!(bundle.signature.is_none());
        // the declared signature block rides along
        let signed = format!(
            "[{}]",
            shard(
                &"b".repeat(64),
                &"c".repeat(64),
                ",\"signature\":{\"keyid\":\"efc3c250f7862a48\",\"asc\":\"bundle.tar.gz.asc\"}"
            )
        );
        let entry = manifest_entry_for_runtime(&signed, "ruby", RV, TV, platform_string()).unwrap();
        let sig = manifest_entry_bundle(&entry)
            .and_then(|b| b.signature)
            .expect("the declared signature");
        assert_eq!(sig.keyid, "efc3c250f7862a48");
        assert_eq!(sig.asc, "bundle.tar.gz.asc");
        // an incomplete block is no bundle (the facet rule)
        let torn = format!(
            "[{{\"tebako_version\":\"{TV}\",\"ruby_version\":\"{RV}\",\"platform\":\"{}\",\"filename\":\"x\",\"sha256\":\"{}\",\"bundle\":{{\"filename\":\"b.tar.gz\"}}}}]",
            platform_string(),
            "a".repeat(64)
        );
        let entry = manifest_entry_for_runtime(&torn, "ruby", RV, TV, platform_string()).unwrap();
        assert!(manifest_entry_bundle(&entry).is_none());
    }

    #[test]
    fn the_bundle_fetch_installs_the_store_layout() {
        // tebako#858: this resolves, and a sibling may hold TEBAKO_OFFLINE.
        let _env = ENV_TEST_LOCK.lock().unwrap();
        let raw_members = happy_members();
        let members: Vec<(&str, &[u8])> =
            raw_members.iter().map(|(n, b)| (n.as_str(), *b)).collect();
        let (home, layout, rr, base) =
            bundle_mirror("happy", &members, None, false, None, false, "");
        let mut ux = BootUx::new();
        let exe = download_executable(&runtime_ref(), &rr, &layout, &mut ux, &base).unwrap();
        assert_eq!(exe, layout.exe_path);
        assert_eq!(std::fs::read(&exe).unwrap(), EXE_BYTES);
        // the exe markers (publish_entry's shape) from the member pin
        let exe_sha = sha256_hex(&sha2::Sha256::digest(EXE_BYTES));
        assert_eq!(
            std::fs::read_to_string(layout.entry_dir.join("sha256")).unwrap(),
            format!("{exe_sha}  {}\n", layout.asset)
        );
        let origin = std::fs::read_to_string(layout.entry_dir.join("origin")).unwrap();
        assert!(
            origin.contains(&format!("/v{TV}/{}", bundle_name())),
            "the bundle URL is the origin: {origin}"
        );
        // the env image read-only with its trusted markers
        let image_path = layout.entry_dir.join(image_name());
        assert_eq!(std::fs::read(&image_path).unwrap(), IMAGE_BYTES);
        let image_sha = sha256_hex(&sha2::Sha256::digest(IMAGE_BYTES));
        assert_eq!(
            std::fs::read_to_string(layout.entry_dir.join(format!("{}.sha256", image_name())))
                .unwrap(),
            format!("{image_sha}  {}\n", image_name())
        );
        assert!(layout
            .entry_dir
            .join(format!("{}.origin", image_name()))
            .is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(exe.metadata().unwrap().permissions().mode() & 0o777, 0o755);
            assert_eq!(
                image_path.metadata().unwrap().permissions().mode() & 0o777,
                0o444
            );
        }
        // the gated shard rode into the entry; no per-file assets exist
        assert!(layout.entry_dir.join("manifest.json").is_file());
        assert!(
            !home
                .join("mirror")
                .join(format!("v{TV}"))
                .join(&layout.asset)
                .exists(),
            "the per-file exe asset was never fetched"
        );
        // the follow-up facet resolutions are cache hits — no mirror at all
        std::fs::remove_dir_all(home.join("mirror")).unwrap();
        let mut ux = BootUx::new();
        let image = resolve_image(&runtime_ref(), &rr, &layout, &mut ux, &base).unwrap();
        assert_eq!(image, image_path);
        let mut ux = BootUx::new();
        assert!(resolve_dll(&runtime_ref(), &rr, &layout, &mut ux, &base)
            .unwrap()
            .is_none());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_dual_era_probe_serves_a_new_era_shard() {
        // tebako#858: this resolves, and a sibling may hold TEBAKO_OFFLINE.
        let _env = ENV_TEST_LOCK.lock().unwrap();
        // tebako#716 (era law rule 3): the release ships its shard under
        // the NEW-era spelling only — the probe's new-era-first order
        // consumes it, and the shard's flowed spellings (exe / image /
        // bundle, all new-era) land verbatim in the store entry.
        let home = dir("new-era");
        let mirror = home.join("mirror").join(format!("v{TV}"));
        std::fs::create_dir_all(&mirror).unwrap();
        let stem_n = stem_new_era();
        let exe_member = format!("{stem_n}{}", exe_suffix());
        let image_member = format!("{stem_n}.tfs");
        let bundle_member = format!("{stem_n}.tar.gz");
        let members: Vec<(&str, &[u8])> = vec![
            (exe_member.as_str(), EXE_BYTES),
            (image_member.as_str(), IMAGE_BYTES),
        ];
        let bundle_path = mirror.join(&bundle_member);
        build_bundle(&bundle_path, &members, None);
        let bundle_sha = sha256_file_hex(&bundle_path).unwrap();
        std::fs::write(
            mirror.join(format!("{bundle_member}.sha256")),
            format!("{bundle_sha}  {bundle_member}\n"),
        )
        .unwrap();
        let exe_sha = sha256_hex(&sha2::Sha256::digest(EXE_BYTES));
        let image_sha = sha256_hex(&sha2::Sha256::digest(IMAGE_BYTES));
        let shard = format!(
            "{{\"tebako_version\":\"{TV}\",\"contract_era\":2,\"contract_version\":2,\"mount_root\":\"/__tfs__\",\"ruby_version\":\"{RV}\",\"platform\":\"{}\",\"filename\":\"{exe_member}\",\"sha256\":\"{exe_sha}\",\"size_bytes\":17,\"image\":{{\"filename\":\"{image_member}\",\"sha256\":\"{image_sha}\",\"size_bytes\":14}},\"bundle\":{{\"filename\":\"{bundle_member}\",\"sha256\":\"{bundle_sha}\",\"size_bytes\":100}}}}\n",
            platform_string(),
        );
        std::fs::write(mirror.join(format!("{stem_n}.manifest.json")), shard).unwrap();
        let (layout, rr) = bundle_layout(&home);
        let base = tebako_http::file_url(&home.join("mirror"));
        let mut ux = BootUx::new();
        let exe = download_executable(&runtime_ref(), &rr, &layout, &mut ux, &base).unwrap();
        assert_eq!(
            exe.file_name().unwrap().to_string_lossy(),
            exe_member,
            "the new-era exe spelling flowed verbatim from the shard"
        );
        assert_eq!(std::fs::read(&exe).unwrap(), EXE_BYTES);
        assert!(layout.entry_dir.join(&image_member).is_file());
        assert!(layout.entry_dir.join("manifest.json").is_file());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_sharded_release_tag_serves_the_new_era() {
        // tebako#716 (spec 36 §6): the ≥ 0.17 era publishes under
        // `v<tebako>-<engine><line>` — the era-ordered probe finds the
        // shard there and the winning base rides EVERY asset download
        // (the exe's origin marker, the image's). The env lock is held
        // for the fetch body (a sibling's env mutation must never be
        // observed mid-probe).
        let _env = ENV_TEST_LOCK.lock().unwrap();
        let home = dir("sharded-tag");
        let mirror = home.join("mirror").join(format!("v{TV}-ruby3.4"));
        std::fs::create_dir_all(&mirror).unwrap();
        let stem_n = stem_new_era();
        let exe_asset = format!("{stem_n}{}", exe_suffix());
        let image_asset = format!("{stem_n}.tfs");
        std::fs::write(mirror.join(&exe_asset), EXE_BYTES).unwrap();
        std::fs::write(mirror.join(&image_asset), IMAGE_BYTES).unwrap();
        let exe_sha = sha256_hex(&sha2::Sha256::digest(EXE_BYTES));
        let image_sha = sha256_hex(&sha2::Sha256::digest(IMAGE_BYTES));
        let shard = format!(
            "{{\"tebako_version\":\"{TV}\",\"contract_era\":2,\"contract_version\":2,\"mount_root\":\"/__tfs__\",\"ruby_version\":\"{RV}\",\"platform\":\"{}\",\"filename\":\"{exe_asset}\",\"sha256\":\"{exe_sha}\",\"size_bytes\":17,\"per_file_assets\":true,\"image\":{{\"filename\":\"{image_asset}\",\"sha256\":\"{image_sha}\",\"size_bytes\":14}}}}\n",
            platform_string(),
        );
        std::fs::write(mirror.join(format!("{stem_n}.manifest.json")), shard).unwrap();
        let (layout, rr) = bundle_layout(&home);
        let base = tebako_http::file_url(&home.join("mirror"));
        let mut ux = BootUx::new();
        let exe = download_executable(&runtime_ref(), &rr, &layout, &mut ux, &base).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), EXE_BYTES);
        let origin = std::fs::read_to_string(layout.entry_dir.join("origin")).unwrap();
        assert!(
            origin.contains(&format!("/v{TV}-ruby3.4/{exe_asset}")),
            "the sharded tag is the exe fetch's origin: {origin}"
        );
        let mut ux = BootUx::new();
        let image = resolve_image(&runtime_ref(), &rr, &layout, &mut ux, &base).unwrap();
        assert_eq!(std::fs::read(&image).unwrap(), IMAGE_BYTES);
        let origin =
            std::fs::read_to_string(layout.entry_dir.join(format!("{image_asset}.origin")))
                .unwrap();
        assert!(
            origin.contains(&format!("/v{TV}-ruby3.4/{image_asset}")),
            "the sharded tag rides the image fetch: {origin}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn release_bases_orders_the_eras_and_spells_the_line() {
        let rr = |abi: &str| RuntimeRef {
            r#type: "ruby".to_string(),
            version: RV.to_string(),
            abi: abi.to_string(),
        };
        // ≥ 0.17 (a pre-release suffix rides its numeric line): the
        // per-platform shard tag probes first, the per-line shard next,
        // the monolith stays the forever fallback (file:// mirrors keep
        // the flat layout for every era).
        let host_segment = tpkg::Platform::host().shard_tag_segment();
        let bases = release_bases("https://x/download", &rr("0.17.0"));
        assert_eq!(
            bases[0],
            format!("https://x/download/v0.17.0-ruby3.4-{host_segment}")
        );
        assert_eq!(bases[1], "https://x/download/v0.17.0-ruby3.4");
        assert_eq!(bases[2], "https://x/download/v0.17.0");
        let bases = release_bases("https://x/download", &rr("0.17.0-rc1"));
        assert_eq!(
            bases[0],
            format!("https://x/download/v0.17.0-rc1-ruby3.4-{host_segment}")
        );
        // ≤ 0.16: the immutable monolithic tag probes first, and no
        // per-platform shard exists to name.
        let bases = release_bases("https://x/download", &rr("0.16.32"));
        assert_eq!(bases[0], "https://x/download/v0.16.32");
        assert_eq!(bases[1], "https://x/download/v0.16.32-ruby3.4");
        assert_eq!(bases.len(), 2);
    }

    /// Every spec 36 §7 violation is the named InvalidBundle (exit 70's
    /// integrity class) naming the member — and nothing was installed.
    #[test]
    fn bundle_violations_are_named() {
        // tebako#858: this resolves, and a sibling may hold TEBAKO_OFFLINE.
        let _env = ENV_TEST_LOCK.lock().unwrap();
        let exe_asset = format!("{}{}", stem(), exe_suffix());
        type ViolationCase<'a> = (
            &'a str,
            Vec<(String, &'a [u8])>,
            Option<String>,
            Option<String>,
            bool,
            &'a str,
        );
        let cases: Vec<ViolationCase<'_>> = vec![
            // a symlink member
            (
                "symlink",
                happy_members()
                    .into_iter()
                    .map(|(n, b)| {
                        if n == image_name() {
                            (format!("@{n}"), b)
                        } else {
                            (n, b)
                        }
                    })
                    .collect(),
                None,
                None,
                false,
                "regular files only",
            ),
            // a `..` segment
            (
                "dotdot",
                happy_members()
                    .into_iter()
                    .map(|(n, b)| {
                        if n == image_name() {
                            ("!../evil".to_string(), b)
                        } else {
                            (n, b)
                        }
                    })
                    .collect(),
                None,
                None,
                false,
                "bare relative file names",
            ),
            // a declared member absent from the bundle
            (
                "missing",
                vec![(exe_asset.clone(), EXE_BYTES)],
                Some(format!(
                    "{}  {}\n",
                    sha256_hex(&sha2::Sha256::digest(EXE_BYTES)),
                    exe_asset
                )),
                None,
                false,
                "does not carry it",
            ),
            // an extra member the shard does not declare
            (
                "extra",
                happy_members()
                    .into_iter()
                    .chain([("surprise.txt".to_string(), &b"surprise\n"[..])])
                    .collect(),
                None,
                None,
                false,
                "does not declare this member",
            ),
            // a member whose bytes disagree with the shard's pin
            (
                "membersha",
                happy_members(),
                None,
                Some("f".repeat(64)),
                false,
                "member checksum mismatch",
            ),
            // SHA256SUMS disagreeing with the member bytes
            (
                "sums",
                happy_members(),
                Some(format!(
                    "{}  {}\n{}  {}\n",
                    sha256_hex(&sha2::Sha256::digest(EXE_BYTES)),
                    exe_asset,
                    "0".repeat(64),
                    image_name()
                )),
                None,
                false,
                "SHA256SUMS disagrees",
            ),
            // an undecodable stream
            ("garbage", vec![], None, None, true, "undecodable"),
        ];
        for (tag, members, sums, pin_image_as, raw, detail) in cases {
            let member_refs: Vec<(&str, &[u8])> =
                members.iter().map(|(n, b)| (n.as_str(), *b)).collect();
            let (home, layout, rr, base) = bundle_mirror(
                tag,
                &member_refs,
                sums,
                raw,
                pin_image_as.as_deref(),
                false,
                "",
            );
            let mut ux = BootUx::new();
            let err =
                download_executable(&runtime_ref(), &rr, &layout, &mut ux, &base).unwrap_err();
            assert_eq!(err.code, EX_TEBAKO_SHA, "{tag}: {}", err.message);
            assert!(
                err.message.contains("invalid release bundle"),
                "{tag}: {}",
                err.message
            );
            assert!(err.message.contains(detail), "{tag}: {}", err.message);
            assert!(!layout.exe_path.exists(), "{tag}: nothing was installed");
            assert!(
                !layout.entry_dir.join(image_name()).exists(),
                "{tag}: nothing was installed"
            );
            let _ = std::fs::remove_dir_all(&home);
        }
    }

    #[test]
    fn bundle_sidecar_failures_are_named() {
        // tebako#858: this resolves, and a sibling may hold TEBAKO_OFFLINE.
        let _env = ENV_TEST_LOCK.lock().unwrap();
        let raw_members = happy_members();
        let members: Vec<(&str, &[u8])> =
            raw_members.iter().map(|(n, b)| (n.as_str(), *b)).collect();
        // a missing sidecar: the not-found class (69)
        let (home, layout, rr, base) =
            bundle_mirror("nosidecar", &members, None, false, None, true, "");
        let mut ux = BootUx::new();
        let err = download_executable(&runtime_ref(), &rr, &layout, &mut ux, &base).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE, "{}", err.message);
        assert!(err.message.contains(".sha256"), "{}", err.message);
        assert!(!layout.exe_path.exists());
        let _ = std::fs::remove_dir_all(&home);

        // a sidecar disagreeing with the shard's pin: the integrity class
        let (home, layout, rr, base) =
            bundle_mirror("sidecarmismatch", &members, None, false, None, false, "");
        std::fs::write(
            home.join("mirror")
                .join(format!("v{TV}"))
                .join(format!("{}.sha256", bundle_name())),
            format!("{}  {}\n", "0".repeat(64), bundle_name()),
        )
        .unwrap();
        let mut ux = BootUx::new();
        let err = download_executable(&runtime_ref(), &rr, &layout, &mut ux, &base).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SHA, "{}", err.message);
        assert!(err.message.contains("inconsistent"), "{}", err.message);
        assert!(!layout.exe_path.exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Unverified-first (the shipped `openpgp-verify`-off bootstrap,
    /// spec 09 §4's carve-out): a declared bundle signature installs
    /// sha256-only with the UNVERIFIED journal; TEBAKO_REQUIRE_SIGNED=1
    /// refuses BEFORE the download (exit 71, the missing capability
    /// named). The env mutation shares one test so process-wide
    /// variables never race a sibling.
    #[cfg(not(feature = "openpgp-verify"))]
    #[test]
    fn a_declared_bundle_signature_is_unverified_first() {
        // tebako#858: this resolves, and a sibling may hold TEBAKO_OFFLINE.
        let _env = ENV_TEST_LOCK.lock().unwrap();
        let raw_members = happy_members();
        let members: Vec<(&str, &[u8])> =
            raw_members.iter().map(|(n, b)| (n.as_str(), *b)).collect();
        let sig = ",\"signature\":{\"keyid\":\"efc3c250f7862a48\",\"asc\":\"bundle.tar.gz.asc\"}";
        let (home, layout, rr, base) =
            bundle_mirror("signed", &members, None, false, None, false, sig);
        let mut ux = BootUx::new();
        download_executable(&runtime_ref(), &rr, &layout, &mut ux, &base).unwrap();
        assert!(layout.exe_path.is_file());
        let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
        assert!(
            journal.contains("event=bundle-fetch-unverified"),
            "{journal}"
        );

        // TEBAKO_REQUIRE_SIGNED=1 fails closed BEFORE any download
        let (home2, layout2, rr2, base2) =
            bundle_mirror("requiresigned", &members, None, false, None, false, sig);
        std::env::set_var("TEBAKO_REQUIRE_SIGNED", "1");
        let mut ux = BootUx::new();
        let err = download_executable(&runtime_ref(), &rr2, &layout2, &mut ux, &base2).unwrap_err();
        std::env::remove_var("TEBAKO_REQUIRE_SIGNED");
        assert_eq!(err.code, EX_TEBAKO_SIGNATURE, "{}", err.message);
        assert!(
            err.message.contains("WITHOUT OpenPGP verification"),
            "{}",
            err.message
        );
        assert!(!layout2.exe_path.exists());
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&home2);
    }

    /// A shard WITHOUT the bundle key takes the per-file path, forever
    /// (the keep-forever rule — spec 36 §4).
    #[test]
    fn a_shard_without_the_bundle_key_fetches_per_file() {
        // tebako#858: this resolves, and a sibling may hold TEBAKO_OFFLINE.
        let _env = ENV_TEST_LOCK.lock().unwrap();
        let home = dir("perfile");
        let mirror = home.join("mirror").join(format!("v{TV}"));
        std::fs::create_dir_all(&mirror).unwrap();
        let asset = format!("{}{}", stem(), exe_suffix());
        std::fs::write(mirror.join(&asset), EXE_BYTES).unwrap();
        std::fs::write(mirror.join(image_name()), IMAGE_BYTES).unwrap();
        // the pre-bundle shard shape: no `bundle` key
        let text = shard(
            &"b".repeat(64),
            &sha256_hex(&sha2::Sha256::digest(IMAGE_BYTES)),
            "",
        );
        let shard = text.replace(
            &format!(
                ",\"bundle\":{{\"filename\":\"{}\",\"sha256\":\"{}\",\"size_bytes\":100}}",
                bundle_name(),
                "b".repeat(64)
            ),
            "",
        );
        assert!(!shard.contains("bundle"), "{shard}");
        std::fs::write(mirror.join(format!("{}.manifest.json", stem())), shard).unwrap();
        let (layout, rr) = bundle_layout(&home);
        let base = tebako_http::file_url(&home.join("mirror"));
        let mut ux = BootUx::new();
        let exe = download_executable(&runtime_ref(), &rr, &layout, &mut ux, &base).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), EXE_BYTES);
        // the image is NOT installed by download_executable on the
        // per-file path (resolve_image's own fetch does that)
        assert!(!layout.entry_dir.join(image_name()).exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A CO-PUBLISHED bundle-era mirror (spec 36 §3): the shard carries
    /// the additive `per_file_assets: true` witness and the mirror
    /// serves the per-file assets BESIDE the bundle. `with_bundle`
    /// stages the bundle + its sidecar (omit them to prove the engaged
    /// arm never fetches the bundle); `blksum` adds the image.blksum
    /// row to the shard and serves the sidecar (the spec 39 §3 lazy
    /// wire); `with_image_asset` serves the standalone image asset.
    fn copublish_mirror(
        tag: &str,
        with_bundle: bool,
        blksum: bool,
        with_image_asset: bool,
    ) -> (PathBuf, CacheLayout, RuntimeRef, String) {
        let home = dir(tag);
        let mirror = home.join("mirror").join(format!("v{TV}"));
        std::fs::create_dir_all(&mirror).unwrap();
        let asset = format!("{}{}", stem(), exe_suffix());
        std::fs::write(mirror.join(&asset), EXE_BYTES).unwrap();
        if with_image_asset {
            std::fs::write(mirror.join(image_name()), IMAGE_BYTES).unwrap();
        }
        let exe_sha = sha256_hex(&sha2::Sha256::digest(EXE_BYTES));
        let image_sha = sha256_hex(&sha2::Sha256::digest(IMAGE_BYTES));
        let mut bundle_block = String::new();
        if with_bundle {
            let raw_members = happy_members();
            let members: Vec<(&str, &[u8])> =
                raw_members.iter().map(|(n, b)| (n.as_str(), *b)).collect();
            let bundle_path = mirror.join(bundle_name());
            build_bundle(&bundle_path, &members, None);
            let bundle_sha = sha256_file_hex(&bundle_path).unwrap();
            std::fs::write(
                mirror.join(format!("{}.sha256", bundle_name())),
                format!("{bundle_sha}  {}\n", bundle_name()),
            )
            .unwrap();
            bundle_block = format!(
                ",\"bundle\":{{\"filename\":\"{}\",\"sha256\":\"{bundle_sha}\",\"size_bytes\":100}}",
                bundle_name()
            );
        }
        let mut blksum_row = String::new();
        if blksum {
            let sidecar = tpkg::lazy::Blksum::from_image_bytes(IMAGE_BYTES).render();
            let sidecar_name = format!("{}.blksum.json", image_name());
            let sidecar_sha = sha256_hex(&sha2::Sha256::digest(sidecar.as_bytes()));
            std::fs::write(mirror.join(&sidecar_name), &sidecar).unwrap();
            blksum_row = format!(
                ",\"blksum\":{{\"filename\":\"{sidecar_name}\",\"sha256\":\"{sidecar_sha}\"}}"
            );
        }
        let shard = format!(
            "{{\"tebako_version\":\"{TV}\",\"contract_era\":2,\"contract_version\":2,\"mount_root\":\"/__tfs__\",\"ruby_version\":\"{RV}\",\"platform\":\"{}\",\"filename\":\"{}\",\"sha256\":\"{exe_sha}\",\"size_bytes\":17,\"per_file_assets\":true,\"image\":{{\"filename\":\"{}\",\"sha256\":\"{image_sha}\",\"size_bytes\":14{blksum_row}}}{bundle_block}}}\n",
            platform_string(),
            asset,
            image_name(),
        );
        std::fs::write(mirror.join(format!("{}.manifest.json", stem())), shard).unwrap();
        let (layout, rr) = bundle_layout(&home);
        let base = tebako_http::file_url(&home.join("mirror"));
        (home, layout, rr, base)
    }

    /// The spec 39 §7 bundle-era gate, end to end (the lazy arm
    /// evaluates BEFORE the spec 36 §4 era branch): a witnessed bundle
    /// line under the opt-in fetches the exe per-file and seeds the
    /// image — the bundle is never fetched; the same opt-in WITHOUT the
    /// witness takes the bundle fetch exactly as today; a witnessed
    /// line whose lazy wire is unserved falls back LOUDLY onto the
    /// bundle fetch (the eager default on bundle-era lines). The env
    /// mutation shares one test so process-wide variables never race a
    /// sibling.
    #[test]
    fn the_bundle_era_lazy_gate() {
        let _env = ENV_TEST_LOCK.lock().unwrap();
        std::env::set_var("TEBAKO_RUNTIME_LAZY", "1");

        // tebako#853: the host gate outranks the opt-in, and this
        // fixture serves NO bundle — it can only exercise the SEEDING
        // arm, which is meaningful exactly where the host's boot tier
        // reads a seeded entry. The windows arm (the gate yielding to
        // the tier) is pinned by the gate's own unit test and by the
        // engine-surface arm's eager first run.
        if !tpkg::lazy::host_boot_reads_lazy() {
            return;
        }

        // bundle + witness + opt-in: the arm engages — the per-file exe
        // install, the image SEEDED; the mirror serves no bundle at
        // all, so any bundle fetch fails the test by name.
        let (home, layout, rr, base) = copublish_mirror("lazygate-armed", false, true, true);
        let mut ux = BootUx::new();
        let exe = download_executable(&runtime_ref(), &rr, &layout, &mut ux, &base).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), EXE_BYTES);
        let origin = std::fs::read_to_string(layout.entry_dir.join("origin")).unwrap();
        assert!(
            origin.contains(&format!("/v{TV}/{}", layout.asset)),
            "the per-file exe fetch is the origin: {origin}"
        );
        let mut ux = BootUx::new();
        let image = resolve_image(&runtime_ref(), &rr, &layout, &mut ux, &base).unwrap();
        assert!(!image.exists(), "the lazy install seeds, never fetches");
        let seed = tpkg::lazy::read_descriptor(&layout.entry_dir, &image_name())
            .unwrap()
            .expect("the seed descriptor is the lazy install");
        assert_eq!(seed.sha256, sha256_hex(&sha2::Sha256::digest(IMAGE_BYTES)));
        // The cached-blksum arm (spec 39 §3): the sidecar cache lands
        // BEFORE the descriptor, pinned byte-for-byte — the mount-open
        // owes the wire no sidecar GET.
        let cached = std::fs::read(tpkg::lazy::blksum_cache_path(
            &layout.entry_dir,
            &image_name(),
        ))
        .expect("the blksum cache lands with the seed");
        assert_eq!(tpkg::lazy::sha256_hex(&cached), seed.blksum_sha256);
        let _ = std::fs::remove_dir_all(&home);

        // bundle WITHOUT the witness + opt-in: the era branch's bundle
        // fetch, exactly as today (no per-file assets are served).
        let raw_members = happy_members();
        let members: Vec<(&str, &[u8])> =
            raw_members.iter().map(|(n, b)| (n.as_str(), *b)).collect();
        let (home, layout, rr, base) =
            bundle_mirror("lazygate-nowitness", &members, None, false, None, false, "");
        let mut ux = BootUx::new();
        download_executable(&runtime_ref(), &rr, &layout, &mut ux, &base).unwrap();
        let origin = std::fs::read_to_string(layout.entry_dir.join("origin")).unwrap();
        assert!(
            origin.contains(&format!("/v{TV}/{}", bundle_name())),
            "the bundle fetch is the origin: {origin}"
        );
        let mut ux = BootUx::new();
        let image = resolve_image(&runtime_ref(), &rr, &layout, &mut ux, &base).unwrap();
        assert_eq!(
            std::fs::read(&image).unwrap(),
            IMAGE_BYTES,
            "the bundle landed the image (a cache hit for resolve_image)"
        );
        let _ = std::fs::remove_dir_all(&home);

        // bundle + witness + the lazy mode on, the lazy wire UNSERVED (no blksum
        // row): the arm engaged (the exe fetched per-file), then the
        // loud fallback lands on the BUNDLE fetch — the mirror serves
        // no standalone image asset, so a per-file image fetch would
        // fail by name.
        let (home, layout, rr, base) = copublish_mirror("lazygate-fallback", true, false, false);
        let mut ux = BootUx::new();
        download_executable(&runtime_ref(), &rr, &layout, &mut ux, &base).unwrap();
        let origin = std::fs::read_to_string(layout.entry_dir.join("origin")).unwrap();
        assert!(
            !origin.contains(&bundle_name()),
            "the arm engaged: the exe fetched per-file: {origin}"
        );
        let mut ux = BootUx::new();
        let image = resolve_image(&runtime_ref(), &rr, &layout, &mut ux, &base).unwrap();
        assert_eq!(
            std::fs::read(&image).unwrap(),
            IMAGE_BYTES,
            "the fallback landed the image as the bundle's pinned member"
        );
        let image_origin =
            std::fs::read_to_string(layout.entry_dir.join(format!("{}.origin", image_name())))
                .unwrap();
        assert!(
            image_origin.contains(&bundle_name()),
            "the bundle is the image's origin: {image_origin}"
        );
        let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
        assert!(journal.contains("event=lazy-fallback"), "{journal}");
        let _ = std::fs::remove_dir_all(&home);

        std::env::remove_var("TEBAKO_RUNTIME_LAZY");
    }
}

#[cfg(test)]
mod manifest_identity_tests {
    use super::*;

    /// A multi-entry era-2 index: nested `image`/`dll`/`built_from`
    /// objects, a non-string field (`contract_era: 2`), reordered keys —
    /// the windows entry carries the factory's SUFFIX-LESS exe spelling
    /// (tebako#456).
    const INDEX: &str = r#"[
  {
    "tebako_version": "0.16.9",
    "contract_era": 2,
    "contract_version": 2,
    "mount_root": "/__tfs__",
    "ruby_version": "3.3.12",
    "platform": "macos-arm64",
    "filename": "tebako-runtime-0.16.9-3.3.12-macos-arm64",
    "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "size_bytes": 24191976,
    "built_from": {"scenario": "default", "toolchain": "clang"},
    "image": {"filename": "tebako-runtime-0.16.9-3.3.12-macos-arm64.tfs", "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "size_bytes": 20410208}
  },
  {
    "filename": "tebako-runtime-0.16.9-3.3.12-windows-ucrt64",
    "platform": "windows-ucrt64",
    "ruby_version": "3.3.12",
    "tebako_version": "0.16.9",
    "contract_era": 2,
    "contract_version": 2,
    "mount_root": "A:/t",
    "sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
    "size_bytes": 30000000,
    "image": {"size_bytes": 40000000, "sha256": "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd", "filename": "tebako-runtime-0.16.9-3.3.12-windows-ucrt64.tfs"},
    "dll": {"filename": "tebako-runtime-0.16.9-3.3.12-windows-ucrt64.dll", "install_as": "x64-ucrt-ruby330.dll", "sha256": "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee", "size_bytes": 5000000}
  }
]"#;

    #[test]
    fn the_identity_triple_selects_the_entry_not_the_spelling() {
        let win = manifest_entry_for_runtime(INDEX, "ruby", "3.3.12", "0.16.9", "windows-ucrt64")
            .expect("the windows entry matches its identity triple");
        // The flowed spelling is verbatim — NO synthesized `.exe`.
        assert_eq!(win.filename, "tebako-runtime-0.16.9-3.3.12-windows-ucrt64");

        let mac = manifest_entry_for_runtime(INDEX, "ruby", "3.3.12", "0.16.9", "macos-arm64")
            .expect("the posix entry matches");
        assert_eq!(mac.filename, "tebako-runtime-0.16.9-3.3.12-macos-arm64");
    }

    #[test]
    fn a_wrong_triple_leg_is_no_match() {
        assert!(
            manifest_entry_for_runtime(INDEX, "ruby", "3.3.12", "0.16.9", "linux-x86_64").is_none()
        );
        assert!(
            manifest_entry_for_runtime(INDEX, "ruby", "3.4.1", "0.16.9", "windows-ucrt64")
                .is_none()
        );
        assert!(
            manifest_entry_for_runtime(INDEX, "ruby", "3.3.12", "0.16.8", "windows-ucrt64")
                .is_none()
        );
        // The language key composes from the runtime type.
        assert!(
            manifest_entry_for_runtime(INDEX, "python", "3.3.12", "0.16.9", "windows-ucrt64")
                .is_none()
        );
    }

    #[test]
    fn facet_filenames_flow_verbatim() {
        let win = manifest_entry_for_runtime(INDEX, "ruby", "3.3.12", "0.16.9", "windows-ucrt64")
            .unwrap();
        assert_eq!(
            manifest_entry_facet_filename(&win, "image").as_deref(),
            Some("tebako-runtime-0.16.9-3.3.12-windows-ucrt64.tfs")
        );
        assert_eq!(
            manifest_entry_facet_filename(&win, "dll").as_deref(),
            Some("tebako-runtime-0.16.9-3.3.12-windows-ucrt64.dll")
        );
        // A facet the entry does not declare is no answer.
        let mac =
            manifest_entry_for_runtime(INDEX, "ruby", "3.3.12", "0.16.9", "macos-arm64").unwrap();
        assert!(manifest_entry_facet_filename(&mac, "dll").is_none());
    }

    #[test]
    fn the_boot_set_flows_from_the_image_facet_and_torn_elements_drop() {
        // The spec 39 §4.1 `image.startup` list: numbers AND strings in
        // one array, scanned out of the release card by the bootstrap's
        // hand-rolled reader and handed to tpkg's parser.
        let hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let text = format!(
            r#"[{{"tebako_version": "0.16.9", "ruby_version": "3.3.12", "platform": "macos-arm64", "filename": "tebako-runtime-0.16.9-3.3.12-macos-arm64", "sha256": "{hex}", "image": {{"filename": "rt.tfs", "sha256": "{hex}", "startup": [{{"path": "/lib/ruby/3.4/rubygems.rb", "digest": "{hex}", "offset": 1024, "length": 2048}}, {{"path": "/torn", "digest": "zz", "offset": 0, "length": 4}}, {{"path": "/x", "digest": "{hex}", "offset": 0, "length": 0}}]}}}}]"#
        );
        let entry =
            manifest_entry_for_runtime(&text, "ruby", "3.3.12", "0.16.9", "macos-arm64").unwrap();
        let startup = manifest_entry_startup(&entry);
        // The valid element survives; the torn digest and the zero-length
        // extent are DROPPED (the boot set never fails a parse).
        assert_eq!(startup.len(), 1, "{startup:?}");
        assert_eq!(startup[0].path, "/lib/ruby/3.4/rubygems.rb");
        assert_eq!(startup[0].digest, hex);
        assert_eq!(startup[0].offset, 1024);
        assert_eq!(startup[0].length, 2048);
        // A card without the key (every pre-boot-set release) is the
        // empty list — today's behaviour.
        let plain =
            manifest_entry_for_runtime(INDEX, "ruby", "3.3.12", "0.16.9", "macos-arm64").unwrap();
        assert!(manifest_entry_startup(&plain).is_empty());
    }

    #[test]
    fn an_entry_without_filename_is_no_match() {
        let text = r#"[{"tebako_version": "0.16.9", "ruby_version": "3.3.12", "platform": "macos-arm64", "sha256": "aaaa"}]"#;
        assert!(
            manifest_entry_for_runtime(text, "ruby", "3.3.12", "0.16.9", "macos-arm64").is_none()
        );
    }

    #[test]
    fn malformed_and_empty_indexes_are_no_match() {
        for text in ["", "[]", "not json", "[{\"tebako_version\": ", "{}"] {
            assert!(
                manifest_entry_for_runtime(text, "ruby", "3.3.12", "0.16.9", "macos-arm64")
                    .is_none(),
                "{text:?} must be no match"
            );
        }
    }

    #[test]
    fn the_blksum_row_flows_and_torn_rows_are_named() {
        // No image facet / no blksum key → Ok(None): the loud eager
        // fallback (every pre-2026 release).
        let no_image = ManifestEntry {
            filename: "x".to_string(),
            body: r#""filename": "x""#,
        };
        assert_eq!(manifest_entry_blksum(&no_image), Ok(None));
        let no_row = ManifestEntry {
            filename: "x".to_string(),
            body: r#""image": {"filename": "x.tfs", "sha256": "aaaa"}"#,
        };
        assert_eq!(manifest_entry_blksum(&no_row), Ok(None));
        // The full row flows; the pin lowercases.
        let row = ManifestEntry {
            filename: "x".to_string(),
            body: r#""image": {"filename": "x.tfs", "sha256": "bbbb", "blksum": {"filename": "x.tfs.blksum.json", "sha256": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}}"#,
        };
        assert_eq!(
            manifest_entry_blksum(&row),
            Ok(Some(("x.tfs.blksum.json".to_string(), "a".repeat(64))))
        );
        // Present-but-torn is Err — never a silent downgrade to eager.
        let torn = ManifestEntry {
            filename: "x".to_string(),
            body: r#""image": {"filename": "x.tfs", "blksum": {"filename": "x.tfs.blksum.json"}}"#,
        };
        assert!(manifest_entry_blksum(&torn).is_err());
        let not_a_map = ManifestEntry {
            filename: "x".to_string(),
            body: r#""image": {"filename": "x.tfs", "blksum": "yes"}"#,
        };
        assert!(manifest_entry_blksum(&not_a_map).is_err());
    }

    #[test]
    fn the_per_file_assets_witness_reads_document_top_level() {
        fn entry(body: &str) -> ManifestEntry<'_> {
            ManifestEntry {
                filename: "x".to_string(),
                body,
            }
        }
        // The co-publish witness arms the lazy gate only as the
        // document-top-level bool `true` (spec 36 §3, MINOR 2).
        assert!(manifest_entry_per_file_assets(&entry(
            r#""filename": "x", "per_file_assets": true, "bundle": {"filename": "b.tar.gz", "sha256": "cc"}"#
        )));
        // Explicit false and the absent key both read false (the
        // additive rule — every pre-bundle card).
        assert!(!manifest_entry_per_file_assets(&entry(
            r#""filename": "x", "per_file_assets": false"#
        )));
        assert!(!manifest_entry_per_file_assets(&entry(
            r#""filename": "x", "bundle": {"filename": "b.tar.gz", "sha256": "cc"}"#
        )));
        // Present-but-torn (a string, a number) reads false too — the
        // facet rule (a torn facet is no facet): a torn witness never
        // arms the gate.
        assert!(!manifest_entry_per_file_assets(&entry(
            r#""filename": "x", "per_file_assets": "yes""#
        )));
        assert!(!manifest_entry_per_file_assets(&entry(
            r#""filename": "x", "per_file_assets": 1"#
        )));
        // A nested same-named key is NOT the witness; a `truex` token
        // is torn, not true.
        assert!(!manifest_entry_per_file_assets(&entry(
            r#""filename": "x", "image": {"per_file_assets": true}"#
        )));
        assert!(!manifest_entry_per_file_assets(&entry(
            r#""filename": "x", "per_file_assets": truex"#
        )));
    }

    #[test]
    fn the_bundle_era_gate_skips_the_bundle_only_witnessed_and_opted_in() {
        let bundle = || BundleDecl {
            filename: "b.tar.gz".to_string(),
            sha256: "c".repeat(64),
            signature: None,
        };
        // The four gate combinations (spec 39 §7): the bundle fetch is
        // skipped EXACTLY on a bundle-declaring shard with the opt-in
        // AND the co-publish witness — and only where the host's boot
        // tier can read a seeded entry (tebako#853: the windows
        // materialize tier cannot, so it always takes the bundle).
        assert_eq!(
            lazy_arm_skips_bundle(Some(&bundle()), true, true),
            tpkg::lazy::host_boot_reads_lazy()
        );
        assert!(!lazy_arm_skips_bundle(Some(&bundle()), true, false));
        assert!(!lazy_arm_skips_bundle(Some(&bundle()), false, true));
        assert!(!lazy_arm_skips_bundle(None, true, true));
        assert!(!lazy_arm_skips_bundle(None, false, false));
    }

    #[test]
    fn the_sidecar_fetch_keeps_missing_and_failed_apart() {
        let dir = std::env::temp_dir().join(format!("tebako-boot-sidecar-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("out.json");
        // Missing: no such source — the fallback class.
        assert!(matches!(
            fetch_sidecar(dir.join("nope").to_str().unwrap(), true, &out),
            SidecarFetch::Missing
        ));
        assert!(!out.exists());
        // Fetched: a local copy lands.
        let src = dir.join("src.json");
        std::fs::write(&src, "{}").unwrap();
        assert!(matches!(
            fetch_sidecar(src.to_str().unwrap(), true, &out),
            SidecarFetch::Fetched
        ));
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "{}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod spawned_tests {
    use super::*;

    const EXE_BYTES: &[u8] = b"fake spawned java exe\n";
    const IMAGE_BYTES: &[u8] = b"fake spawned java image\n";
    const PROVIDER_BYTES: &[u8] = b"fake xml2rfc payload image\n";

    fn dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tebako-boot-spawned-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn sha_of(home: &Path, name: &str, bytes: &[u8]) -> String {
        let path = home.join(name);
        std::fs::write(&path, bytes).unwrap();
        sha256_file_hex(&path).unwrap()
    }

    /// The row under test: a carried java edge, pins covering every host
    /// (DigestPin::One) — the triplet-map coverage rule itself is pinned
    /// by tpkg's package tests.
    fn java_row(exe_sha: &str, image_sha: &str) -> tpkg::LockedSpawnedRuntime {
        tpkg::LockedSpawnedRuntime {
            engine: "java".to_string(),
            implementation: None,
            constraint: tpkg::Constraint::new(">= 21, < 26").unwrap(),
            expose: vec!["java".to_string()],
            version: "21.0.12".to_string(),
            tebako: "2.1.5".to_string(),
            carry: true,
            exe: tpkg::LockedSpawnedArtifact {
                slot: Some(1),
                sha256: tpkg::DigestPin::One(exe_sha.to_string()),
                install_as: None,
            },
            image: tpkg::LockedSpawnedArtifact {
                slot: Some(2),
                sha256: tpkg::DigestPin::One(image_sha.to_string()),
                install_as: None,
            },
            dll: None,
            source: None,
        }
    }

    /// A hand-built cache layout for the java row (the dll_tests
    /// pattern) — no env, no cache_root consultation.
    fn java_layout(home: &Path) -> (CacheLayout, RuntimeRef) {
        let platform = platform_string();
        let entry = format!("java-21.0.12-2.1.5-{platform}");
        let asset_base = format!("tebako-runtime-2.1.5-21.0.12-{platform}");
        let asset = format!("{asset_base}{}", exe_suffix());
        let entry_dir = home.join("runtimes").join(&entry);
        let exe_path = entry_dir.join(&asset);
        (
            CacheLayout {
                root: home.to_path_buf(),
                entry_dir,
                exe_path,
                asset,
                asset_base,
                entry,
            },
            RuntimeRef {
                r#type: "java".to_string(),
                version: "21.0.12".to_string(),
                abi: "2.1.5".to_string(),
            },
        )
    }

    /// The fake package: padding + the exe bytes + the image bytes + the
    /// provider payload image, with the manifest's slots 1/2/3 naming
    /// those regions (slot 0 is the app payload, never touched by the
    /// spawned path).
    fn fake_package(home: &Path) -> (PathBuf, tpkg::Manifest) {
        let pkg_path = home.join("fake-package");
        let mut bytes = vec![0u8; 64];
        bytes.extend_from_slice(EXE_BYTES);
        let exe_offset = 64u64;
        let image_offset = exe_offset + EXE_BYTES.len() as u64;
        bytes.extend_from_slice(IMAGE_BYTES);
        let provider_offset = image_offset + IMAGE_BYTES.len() as u64;
        bytes.extend_from_slice(PROVIDER_BYTES);
        std::fs::write(&pkg_path, &bytes).unwrap();
        let m = tpkg::Manifest {
            slots: vec![
                tpkg::Slot::default(),
                tpkg::Slot {
                    offset: exe_offset,
                    size: EXE_BYTES.len() as u64,
                    ..Default::default()
                },
                tpkg::Slot {
                    offset: image_offset,
                    size: IMAGE_BYTES.len() as u64,
                    ..Default::default()
                },
                tpkg::Slot {
                    offset: provider_offset,
                    size: PROVIDER_BYTES.len() as u64,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        (pkg_path, m)
    }

    /// A carried spawned-PAYLOAD row (spec 32 §6): the provider xml2rfc's
    /// image at slot 3, the nested java pair at slots 1/2.
    fn xml2rfc_row(exe_sha: &str, image_sha: &str, provider_sha: &str) -> tpkg::LockedSpawned {
        tpkg::LockedSpawned::Payload(tpkg::LockedSpawnedPayload {
            payload: "xml2rfc".to_string(),
            constraint: tpkg::Constraint::new(">= 3.34").unwrap(),
            expose: vec!["xml2rfc".to_string()],
            version: "3.34.0".to_string(),
            carry: true,
            image: tpkg::LockedSpawnedArtifact {
                slot: Some(3),
                sha256: tpkg::DigestPin::One(provider_sha.to_string()),
                install_as: None,
            },
            runtime: java_row(exe_sha, image_sha),
            source: None,
        })
    }

    #[test]
    fn recorded_digest_reads_the_first_token() {
        let home = dir("recorded");
        std::fs::create_dir_all(&home).unwrap();
        let marker = home.join("x.sha256");
        assert_eq!(recorded_digest(&marker), None);
        std::fs::write(&marker, b"").unwrap();
        assert_eq!(recorded_digest(&marker), None);
        std::fs::write(&marker, b"AABBcc00  x.exe\n").unwrap();
        assert_eq!(recorded_digest(&marker), Some("aabbcc00".to_string()));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn completeness_is_fail_closed() {
        let home = dir("complete");
        std::fs::create_dir_all(&home).unwrap();
        let exe_sha = sha_of(&home, "exe-bytes", EXE_BYTES);
        let image_sha = sha_of(&home, "image-bytes", IMAGE_BYTES);
        let (layout, rr) = java_layout(&home);
        std::fs::create_dir_all(&layout.entry_dir).unwrap();
        let row = java_row(&exe_sha, &image_sha);
        let self_path = home.join("fake-package");

        // nothing there: simply incomplete (the caller installs)
        assert!(!spawned_entry_complete(&rr, &layout, &row, &self_path).unwrap());

        // exe present without its digest marker: the named
        // incomplete-entry error, never a silent re-fetch
        std::fs::write(&layout.exe_path, EXE_BYTES).unwrap();
        let err = spawned_entry_complete(&rr, &layout, &row, &self_path).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_IO);
        assert!(err.message.contains("incomplete"), "{}", err.message);

        // marked but disagreeing with the lock pin: exit 70
        std::fs::write(
            layout.entry_dir.join("sha256"),
            format!("{}  {}\n", "f".repeat(64), layout.asset),
        )
        .unwrap();
        let err = spawned_entry_complete(&rr, &layout, &row, &self_path).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SHA);
        assert!(err.message.contains(&exe_sha), "{}", err.message);

        // exe agreeing, image still missing: incomplete again
        std::fs::write(
            layout.entry_dir.join("sha256"),
            format!("{exe_sha}  {}\n", layout.asset),
        )
        .unwrap();
        assert!(!spawned_entry_complete(&rr, &layout, &row, &self_path).unwrap());

        // the image lands with its marker: complete
        let image_asset = format!("{}.tfs", layout.asset_base);
        std::fs::write(layout.entry_dir.join(&image_asset), IMAGE_BYTES).unwrap();
        std::fs::write(
            layout.entry_dir.join(format!("{image_asset}.sha256")),
            format!("{image_sha}  {image_asset}\n"),
        )
        .unwrap();
        assert!(spawned_entry_complete(&rr, &layout, &row, &self_path).unwrap());

        // a dll pin that does not cover this host carries no facet here
        let mut row = row;
        row.dll = Some(tpkg::LockedSpawnedArtifact {
            slot: Some(3),
            sha256: tpkg::DigestPin::PerTriplet(std::collections::BTreeMap::from([(
                "a-triplet-that-is-never-the-host".to_string(),
                "c".repeat(64),
            )])),
            install_as: Some("jvm.dll".to_string()),
        });
        assert!(spawned_entry_complete(&rr, &layout, &row, &self_path).unwrap());

        let _ = std::fs::remove_dir_all(&home);
    }

    /// The carried row stages exe + image into the runtime cache — and
    /// the staged entry is EXACTLY what the driver's spawn planner picks
    /// (tpkg::runtime_store::resolve_locked, the spec 30 §3 consumer).
    #[test]
    fn carried_row_stages_into_a_driver_resolvable_entry() {
        let home = dir("carried");
        std::fs::create_dir_all(&home).unwrap();
        let exe_sha = sha_of(&home, "exe-bytes", EXE_BYTES);
        let image_sha = sha_of(&home, "image-bytes", IMAGE_BYTES);
        let (layout, rr) = java_layout(&home);
        let (pkg, m) = fake_package(&home);
        let row = java_row(&exe_sha, &image_sha);

        let mut ux = BootUx::new();
        stage_carried_spawned(
            "java@21.0.12;tebako=2.1.5;image",
            &rr,
            &pkg,
            &m,
            &layout,
            &row,
            &mut ux,
        )
        .unwrap();

        assert!(layout.exe_path.is_file());
        let image_asset = format!("{}.tfs", layout.asset_base);
        let image_path = layout.entry_dir.join(&image_asset);
        assert!(image_path.is_file());
        assert_eq!(
            std::fs::read_to_string(layout.entry_dir.join("sha256")).unwrap(),
            format!("{exe_sha}  {}\n", layout.asset)
        );
        assert_eq!(
            std::fs::read_to_string(layout.entry_dir.join(format!("{image_asset}.sha256")))
                .unwrap(),
            format!("{image_sha}  {image_asset}\n")
        );
        let origin = std::fs::read_to_string(layout.entry_dir.join("origin")).unwrap();
        assert!(origin.contains("carried="), "{origin}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                layout.exe_path.metadata().unwrap().permissions().mode() & 0o777,
                0o755
            );
            assert_eq!(
                image_path.metadata().unwrap().permissions().mode() & 0o777,
                0o444
            );
        }

        // the completeness check agrees, and the driver's locked pick
        // finds exe + verified image (spec 30 §3's contract)
        assert!(spawned_entry_complete(&rr, &layout, &row, &pkg).unwrap());
        let picked = tpkg::runtime_store::resolve_locked(&home, "java", None, "21.0.12", "2.1.5")
            .expect("the staged entry is the driver's spawn pick");
        assert_eq!(picked.exe, layout.exe_path);
        assert_eq!(picked.image.as_deref(), Some(image_path.as_path()));

        // idempotent: a second staging over present bytes is a quiet hit
        let mut ux = BootUx::new();
        stage_carried_spawned(
            "java@21.0.12;tebako=2.1.5;image",
            &rr,
            &pkg,
            &m,
            &layout,
            &row,
            &mut ux,
        )
        .unwrap();

        // a tampered slot region under the same pin fails closed
        // (nothing installed, exit 70)
        let home2 = dir("carried-sha");
        std::fs::create_dir_all(&home2).unwrap();
        let (layout2, rr2) = java_layout(&home2);
        let row2 = java_row(&"f".repeat(64), &image_sha);
        let mut ux = BootUx::new();
        let err = stage_carried_spawned(
            "java@21.0.12;tebako=2.1.5;image",
            &rr2,
            &pkg,
            &m,
            &layout2,
            &row2,
            &mut ux,
        )
        .unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SHA);
        assert!(!layout2.exe_path.exists());

        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&home2);
    }

    /// The env user (TEBAKO_HOME) is ONE test so the process-wide
    /// variable never races a sibling: the full dispatch loop — carried
    /// staging through resolve_spawned_edges — exports the spec 30 §3
    /// wire form in manifest order, and (spec 32 §6) the payload row
    /// stages the nested runtime pair AND seeds the provider image into
    /// the payload cache, exporting the `payload@version=engine=lv:tv`
    /// wire form.
    #[test]
    fn resolve_spawned_edges_exports_the_spawn_lock() {
        let home = dir("lock-export");
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("TEBAKO_HOME", &home);
        let exe_sha = sha_of(&home, "exe-bytes", EXE_BYTES);
        let image_sha = sha_of(&home, "image-bytes", IMAGE_BYTES);
        let provider_sha = sha_of(&home, "provider-bytes", PROVIDER_BYTES);
        let (pkg, m) = fake_package(&home);
        let lock = tpkg::PackageLock {
            runtime: None,
            slices: vec![],
            spawned: vec![
                tpkg::LockedSpawned::Runtime(java_row(&exe_sha, &image_sha)),
                xml2rfc_row(&exe_sha, &image_sha, &provider_sha),
            ],
        };

        let entries = resolve_spawned_edges(&pkg, &m, &lock).unwrap();
        assert_eq!(
            entries,
            vec![
                "java=21.0.12:2.1.5".to_string(),
                "xml2rfc@3.34.0=java=21.0.12:2.1.5".to_string()
            ]
        );
        // The provider image landed in the payload cache, digest-pinned
        // (the driver's cache-only spawn resolution's record).
        let cached = home.join("payloads/xml2rfc/3.34.0.tfs");
        assert!(cached.is_file());
        assert_eq!(std::fs::read(&cached).unwrap(), PROVIDER_BYTES);
        let anchor =
            std::fs::read_to_string(home.join("payloads/xml2rfc/3.34.0.tfs.sha256")).unwrap();
        assert!(anchor.starts_with(&provider_sha), "{anchor}");

        // a cache-hit run re-exports the same pins without touching bytes
        let entries = resolve_spawned_edges(&pkg, &m, &lock).unwrap();
        assert_eq!(
            entries,
            vec![
                "java=21.0.12:2.1.5".to_string(),
                "xml2rfc@3.34.0=java=21.0.12:2.1.5".to_string()
            ]
        );

        std::env::remove_var("TEBAKO_HOME");
        let _ = std::fs::remove_dir_all(&home);
    }
}

#[cfg(test)]
mod interp_env_tests {
    use super::*;

    fn selection_with_interp_env() -> (tpkg::PackageManifest, tpkg::PackageEntry) {
        let entry = tpkg::PackageEntry {
            name: "app".to_string(),
            slot: Some(0),
            entrypoint: "app".to_string(),
            runtime_ref: "ruby@3.4".to_string(),
            interp_env: [
                ("RUBY_YJIT_ENABLE".to_string(), "1".to_string()),
                // PATH is always present in a test process — the
                // layer-1 (user env) passive win needs no env mutation.
                ("PATH".to_string(), "/declared".to_string()),
            ]
            .into_iter()
            .collect(),
        };
        let m = tpkg::PackageManifest {
            schema_version: tpkg::PACKAGE_SCHEMA_VERSION,
            package: tpkg::PackageIdentity {
                name: "app".to_string(),
                version: "1.0.0".to_string(),
                producer: tpkg::Producer {
                    tool: "tebako-cli".to_string(),
                    tool_version: "0.16.0".to_string(),
                },
                created: "2026-10-07T00:00:00Z".to_string(),
            },
            entries: Vec::new(),
            jail: None,
            env: Default::default(),
            lock: None,
            mounts: Vec::new(),
        };
        (m, entry)
    }

    #[test]
    fn exports_declared_keys_the_process_does_not_carry() {
        let sel = selection_with_interp_env();
        let exports = interp_env_exports(Some(&sel));
        // PATH is already in the process env — skipped, never rewritten.
        assert_eq!(
            exports,
            vec![("RUBY_YJIT_ENABLE".to_string(), "1".to_string())]
        );
    }

    #[test]
    fn no_selection_exports_nothing() {
        assert!(interp_env_exports(None).is_empty());
    }
}

#[cfg(test)]
mod unsigned_notice_tests {
    use super::*;

    fn manifest_with_era2() -> tpkg::Manifest {
        let mut m = tpkg::Manifest {
            version: tpkg::TPKG_VERSION,
            package_flags: 0,
            launcher_abi: 1,
            ..Default::default()
        };
        m.ext_blocks.push(
            tpkg::ExtBlock::new(
                tpkg::TPKG_EXT_TYPE_PACKAGE_MANIFEST,
                b"schema: 1\n".to_vec(),
            )
            .expect("a free block type"),
        );
        m
    }

    #[test]
    fn an_era2_unsigned_package_is_not_called_a_v1_trailer() {
        let m = manifest_with_era2();
        assert!(has_era2_block(&m));
        let (what, hint) = unsigned_notice(&m);
        assert!(!what.contains("v1"), "{what}");
        assert!(what.contains("unsigned package"), "{what}");
        assert!(hint.contains("--sign"), "{hint}");
    }

    #[test]
    fn a_package_with_no_era2_block_keeps_the_v1_wording() {
        let m = tpkg::Manifest {
            version: tpkg::TPKG_VERSION,
            launcher_abi: 1,
            ..Default::default()
        };
        assert!(!has_era2_block(&m));
        let (what, _) = unsigned_notice(&m);
        assert!(what.contains("v1 (legacy)"), "{what}");
    }

    #[test]
    fn the_critical_bit_does_not_hide_the_era2_block() {
        let mut m = manifest_with_era2();
        m.ext_blocks[0].block_type |= tpkg::TPKG_EXT_FLAG_CRITICAL;
        assert!(has_era2_block(&m));
    }
}

#[cfg(test)]
mod nested_boot_env_tests {
    use super::*;

    #[test]
    fn scrub_strips_the_outer_namespace_contract() {
        let mut cmd = std::process::Command::new("/bin/true");
        scrub_inherited_namespace(&mut cmd);
        let removed: Vec<String> = cmd
            .get_envs()
            .filter(|&(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        for name in INHERITED_NAMESPACE_VARS {
            assert!(removed.iter().any(|r| r == name), "{name} not scrubbed");
        }
        assert!(!removed.iter().any(|r| r == "TEBAKO_HOME"));
        assert!(!removed.iter().any(|r| r == "TEBAKO_OFFLINE"));
        assert!(!removed.iter().any(|r| r == "TEBAKO_MOUNT_ROOT"));
    }
}
