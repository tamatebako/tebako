//! The boot orchestration (the safe core; [`crate::ffi`] is the thin C
//! entry over it).
//!
//! Order of operations (spec 17 + spec 18 C3): parse the handoff → mount
//! the env image (whole-file at the runtime root) → **verify the env
//! image's `/lib/tebako/layout.yaml`** (post-mount, before any
//! interpreter handoff — exit 78) → mount each payload triple in order
//! (bare files whole; package files by trailer region) → install
//! the jail policy (after the mounts — spec 08 §3) → materialize each
//! mounted image's declared `materialize:` resources into the exec
//! cache (spec 22 §4 class R) → on windows, boot-materialize every
//! co-mounted image's declared `library_aliases:` and join the
//! materialized dirs to the PATH lead (spec 22 §2.1 — the raw
//! LoadLibrary surface) → resolve and verify
//! the entry → rewrite argv. Any failure unmounts everything: never a
//! partial mount.

use std::path::Path;

use tfs::context::context;

use crate::handoff::{Handoff, ImageSource, ImageSpec, SlotRef};
use crate::{
    EX_TEBAKO_IO, EX_TEBAKO_JAIL, EX_TEBAKO_LAYOUT, EX_TEBAKO_MANIFEST, EX_TEBAKO_UNAVAILABLE,
};

/// A named driver failure carrying the loader's exit code (spec 06 §4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriverError {
    pub code: i32,
    pub message: String,
}

impl DriverError {
    pub fn new(code: i32, message: String) -> DriverError {
        DriverError { code, message }
    }
}

impl std::fmt::Display for DriverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DriverError {}

pub(crate) fn manifest(message: impl Into<String>) -> DriverError {
    DriverError::new(EX_TEBAKO_MANIFEST, message.into())
}

fn unavailable(message: impl Into<String>) -> DriverError {
    DriverError::new(EX_TEBAKO_UNAVAILABLE, message.into())
}

fn io(message: impl Into<String>) -> DriverError {
    DriverError::new(EX_TEBAKO_IO, message.into())
}

fn jail(message: impl Into<String>) -> DriverError {
    DriverError::new(EX_TEBAKO_JAIL, message.into())
}

/// The package executable path for the `TEBAKO_PACKAGE_PATH` contract
/// (spec 17 §2): the concrete file path of the first slot-backed image
/// in the handoff, or the running executable for a literal `self:`
/// triple. The file must carry a tpkg trailer — a bare `.tfs` image
/// passed with slot `0` (the whole-file equivalence) is never a package
/// executable. `None` for managed, bare-image and standalone boots.
fn package_path_from_handoff(h: &Handoff) -> Option<String> {
    for spec in &h.images {
        let candidate = match &spec.source {
            ImageSource::File(path, SlotRef::Slot(_)) => path.clone(),
            ImageSource::OwnSlot(_) => match std::env::current_exe() {
                Ok(exe) => exe,
                Err(_) => continue,
            },
            ImageSource::File(_, SlotRef::Whole) => continue,
        };
        let Ok(mut probe) = std::fs::File::open(&candidate) else {
            continue;
        };
        if tpkg::read_from(&mut probe).is_err() {
            continue;
        }
        let resolved = std::fs::canonicalize(&candidate)
            .or_else(|_| std::path::absolute(&candidate))
            .unwrap_or_else(|_| candidate.clone());
        return Some(host_path_string(&resolved));
    }
    None
}

/// The OS-native spelling of a host path for the payload contract.
/// Windows canonical paths carry the `\\?\` verbatim prefix; the
/// payload receives the ordinary drive or UNC spelling so shells,
/// scripts and update helpers can use it directly.
fn host_path_string(path: &Path) -> String {
    let text = path.to_string_lossy();
    #[cfg(windows)]
    {
        strip_windows_verbatim(&text)
    }
    #[cfg(not(windows))]
    {
        text.into_owned()
    }
}

#[cfg(any(windows, test))]
fn strip_windows_verbatim(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            rest.to_string()
        } else {
            path.to_string()
        }
    } else {
        path.to_string()
    }
}

/// The run-time mount-root override (`TEBAKO_MOUNT_ROOT`, spec 17 §1):
/// the per-platform compiled-in root is the DEFAULT, never the only
/// spelling — the root is configurable per platform (the factory bakes
/// `/__tfs__` on POSIX, `A:/t` on windows) and overridable at boot. An
/// override is form-validated here (fail-closed, exit 65) and gated on
/// the env image's layout permission post-mount (exit 78): a runtime
/// whose rbconfig cannot follow the override refuses it by name instead
/// of booting a broken interpreter.
fn effective_root(declared: &str, env: &dyn Env) -> Result<String, DriverError> {
    let Some(root) = env_var(env, "TEBAKO_MOUNT_ROOT") else {
        return Ok(declared.to_string());
    };
    let b = root.as_bytes();
    let drive_qualified =
        b.len() >= 4 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'/';
    let posix_absolute = b.len() >= 2 && b[0] == b'/';
    let well_formed = (drive_qualified || posix_absolute)
        && !root.ends_with('/')
        && !root.split('/').any(|component| component == "..");
    if well_formed {
        Ok(root)
    } else {
        Err(manifest(format!(
            "TEBAKO_MOUNT_ROOT '{root}' is not a usable mount root (want an absolute path — '/…' or drive-qualified 'X:/…' — with no trailing slash and no '..')"
        )))
    }
}

pub(crate) fn errno_text(e: i32) -> String {
    tfs::errno::strerror_text(e).to_string()
}

/// Environment access, abstracted for tests (`TEBAKO_RUNTIME_IMAGE`,
/// `TEBAKO_JAIL`, `TEBAKO_JAIL_SOURCE`).
pub trait Env {
    fn var(&self, key: &str) -> Option<String>;
    /// Export into the interpreter's environment — the driver owns the
    /// handoff env (the spec 22 §6 surface: `TEBAKO_EXEC_CACHE`, the
    /// mount-discovery vars, the child-injection vars).
    fn set_var(&self, key: &str, value: &str);
    /// The names of the currently set variables carrying `prefix` —
    /// the packager-credential scrub's enumeration (tebako#737). Names
    /// only: no value crosses this seam.
    fn names_with_prefix(&self, prefix: &str) -> Vec<String>;
}

/// The process environment (the shipped path).
pub struct ProcessEnv;

impl Env for ProcessEnv {
    fn var(&self, key: &str) -> Option<String> {
        std::env::var(key).ok()
    }
    fn set_var(&self, key: &str, value: &str) {
        std::env::set_var(key, value);
    }
    fn names_with_prefix(&self, prefix: &str) -> Vec<String> {
        std::env::vars()
            .filter(|(k, _)| k.starts_with(prefix))
            .map(|(k, _)| k)
            .collect()
    }
}

pub(crate) fn env_var(env: &dyn Env, key: &str) -> Option<String> {
    env.var(key).filter(|s| !s.is_empty())
}

/// What [`boot`] hands back: the rewritten argv
/// (`[<original argv0>, <entry resolved in the VFS>, <user args…>]`,
/// or the input argv unchanged for a plain boot). The program name
/// stays at index 0: the interpreter parses its argv conventionally
/// and takes the entry as the script. `layout` is the env image's
/// verified layout declaration (spec 18 C3) when an env image mounted —
/// the linked driver ignores it past the boot; the wrapper exe
/// (spec 29) consumes its `interpreter`/`visibility` grants.
/// `runtime_root` is the EFFECTIVE root this boot established (the
/// compiled-in default or its `TEBAKO_MOUNT_ROOT` override).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootOutcome {
    pub argv: Vec<String>,
    pub layout: Option<crate::layout::ImageLayout>,
    pub runtime_root: String,
    /// The runtime-on-runtime composition (spec 33) when the first
    /// triple's mounted manifest declared it: the wrapper tail composes
    /// and bridges around this. `None` on every other boot.
    pub on_runtime: Option<crate::on_runtime::OnRuntimeMeta>,
    /// The resolved entry's index in [`Self::argv`] when this boot
    /// composed one (the path/bare-name entry arms) — the wrapper tail's
    /// exec-cache bridge target. `None` on the entry-less forms.
    pub entry_index: Option<usize>,
    /// The materialized HOST path of the env image's declared preload
    /// shim (spec 22 §3), when one was delivered. The macOS boot tail's
    /// shim re-exec (spec 22 §3.6, tebako#1125) names it in the
    /// re-exec's insert list; every other consumer ignores it.
    pub preload_shim_host: Option<String>,
}

/// The mount-mode source (spec 17 §1, locked 2026-08-04): mount
/// semantics ride the running package's OWN trailer (the `<self>`
/// manifest block — spelled `self` or as the package's path, the same
/// file), never the argv grammar — the launcher ABI is unchanged and
/// drivers predating this refuse a union package loudly (EEXIST).
/// Consulted only when a triple's mount point is already occupied;
/// `trailer` is the one [`resolve_image`] already parsed from the
/// triple's image file, and the answer is the L2 `mounts:` row for the
/// triple's slot.
pub trait MountModes {
    fn row_for(
        &self,
        spec: &crate::handoff::ImageSpec,
        trailer: Option<&tpkg::Manifest>,
    ) -> Result<Option<tpkg::PackageMount>, DriverError>;
}

/// The shipped source: the L2 `mounts:` block of the trailer the
/// triple's own image file carries. A bare image (no trailer), a
/// whole-file mount, a package without the block, and a slot without a
/// row are all spellings of "exclusive" — payloads handed over without
/// a package manifest (shim dispatch, bare images) are always
/// exclusive (spec 17 §1).
pub struct OwnTrailer;

impl MountModes for OwnTrailer {
    fn row_for(
        &self,
        spec: &crate::handoff::ImageSpec,
        trailer: Option<&tpkg::Manifest>,
    ) -> Result<Option<tpkg::PackageMount>, DriverError> {
        let slot = match &spec.source {
            ImageSource::OwnSlot(n) => *n,
            ImageSource::File(_, SlotRef::Slot(n)) => *n,
            // A whole-file mount is a bare image by construction (a
            // packaged file's `-` is resolve_image's named error
            // already) — nothing declares its mode.
            ImageSource::File(_, SlotRef::Whole) => return Ok(None),
        };
        let Some(trailer) = trailer else {
            return Ok(None);
        };
        let package = trailer.package_manifest().map_err(|e| {
            manifest(format!(
                "invalid L2 package manifest in the mounted package: {e}"
            ))
        })?;
        Ok(package.and_then(|p| p.mounts.into_iter().find(|row| row.slot == slot)))
    }
}

/// Where an image's bytes come from after trailer probing, plus the
/// parsed trailer when the file is a package (the mount-mode source's
/// input — spec 17 §1).
pub(crate) struct ResolvedImage {
    /// The region to mount.
    pub(crate) region: ResolvedRegion,
    /// The package's trailer, when the image file carries one.
    trailer: Option<tpkg::Manifest>,
}

/// The mount region of a probed image.
pub(crate) enum ResolvedRegion {
    /// A bare file, mounted whole (slot `0` ≡ `-`).
    Whole,
    /// A package file's slot region (offset, size).
    Region(u64, u64),
}

/// The failure half of a resolve decision: the named boot error (the
/// exit-code path, unchanged) plus the errno-level fact and class token
/// the `resolve` trace event carries (spec 25 §2, phase T2 — the schema's
/// `reason` key).
struct ResolveFailure {
    errno: i32,
    reason: &'static str,
    error: DriverError,
}

impl ResolveFailure {
    fn new(errno: i32, reason: &'static str, error: DriverError) -> ResolveFailure {
        ResolveFailure {
            errno,
            reason,
            error,
        }
    }
}

/// The slot reference as spelled in the triple (the schema's `slot`
/// detail): `-` for the whole-file form, the number otherwise.
fn slot_spelled(slot: &SlotRef) -> String {
    match slot {
        SlotRef::Whole => "-".to_string(),
        SlotRef::Slot(n) => n.to_string(),
    }
}

/// Emit the `resolve` event for one triple's resolution (spec 25 §2,
/// phase T2): `whole` for a bare image, `slot:<n>` with the region +
/// slot-count details for a package, `error:<errno>` with the `reason`
/// class on failure. `path` is the host file actually probed (a `<self>`
/// triple names the running executable) — the value the §6 correlator
/// matches the outside capture's reads against.
fn trace_resolve(
    start: tfs::trace::Start,
    slot: &SlotRef,
    mount: &str,
    display: &str,
    result: &Result<ResolvedImage, ResolveFailure>,
) {
    use tebako_json::Value;
    let event = match result {
        Ok(resolved) => match resolved.region {
            ResolvedRegion::Whole => {
                tfs::trace::Event::new(tfs::trace::Op::Resolve, display, "whole")
                    .detail("slot", Value::String(slot_spelled(slot)))
            }
            // A Region answer always comes from a trailer probe that
            // succeeded — the slots count rides along as the package's
            // slot-table size. The slot number is the ref's (only a
            // numeric ref resolves to a region); the Whole pairing is
            // unreachable by construction, and the bus's law is that a
            // trace-side surprise drops the event, never disturbs the
            // run — so no unreachable!() panic here.
            ResolvedRegion::Region(offset, size) => {
                let slots = resolved
                    .trailer
                    .as_ref()
                    .map_or(0, |t| t.slots.len() as u64);
                let SlotRef::Slot(n) = slot else {
                    return;
                };
                tfs::trace::Event::new(tfs::trace::Op::Resolve, display, format!("slot:{n}"))
                    .detail("offset", tfs::trace::num(offset))
                    .detail("size", tfs::trace::num(size))
                    .detail("slots", tfs::trace::num(slots))
            }
        },
        Err(f) => tfs::trace::Event::new(
            tfs::trace::Op::Resolve,
            display,
            format!("error:{}", f.errno),
        )
        .detail("slot", Value::String(slot_spelled(slot)))
        .detail("reason", Value::String(f.reason.to_string()))
        .with_errno(f.errno),
    };
    tfs::trace::emit(
        event
            .detail("mount", Value::String(mount.to_string()))
            .dur(start),
    );
}

/// Emit the resolve failure that is decided ABOVE resolve_image: a
/// `<self>` triple whose own executable carries no trailer probed clean
/// (a `whole` answer) but is refused by the self-slot rule.
fn trace_resolve_self_not_packaged(slot: &SlotRef, mount: &str, display: &str) {
    let Some(start) = tfs::trace::Start::now() else {
        return;
    };
    use tebako_json::Value;
    tfs::trace::emit(
        tfs::trace::Event::new(
            tfs::trace::Op::Resolve,
            display,
            format!("error:{}", libc::EINVAL),
        )
        .detail("slot", Value::String(slot_spelled(slot)))
        .detail("reason", Value::String("self-not-packaged".to_string()))
        .detail("mount", Value::String(mount.to_string()))
        .with_errno(libc::EINVAL)
        .dur(start),
    );
}

/// Probe a file's tpkg trailer and resolve the slot reference, tracing
/// the decision (one `resolve` event per triple, BEFORE the mount it
/// feeds — spec 25 §2). The disarmed cost is one relaxed atomic load.
pub(crate) fn resolve_image(
    path: &Path,
    slot: SlotRef,
    display: &str,
    mount: &str,
) -> Result<ResolvedImage, DriverError> {
    let start = tfs::trace::Start::now();
    let result = resolve_image_inner(path, slot, display);
    if let Some(start) = start {
        trace_resolve(start, &slot, mount, display, &result);
    }
    result.map_err(|f| f.error)
}

/// The trailer probe itself (the untraced core of [`resolve_image`]).
fn resolve_image_inner(
    path: &Path,
    slot: SlotRef,
    display: &str,
) -> Result<ResolvedImage, ResolveFailure> {
    let mut file = std::fs::File::open(path).map_err(|e| {
        let errno = e.raw_os_error().unwrap_or(libc::EIO);
        ResolveFailure::new(
            errno,
            "open",
            unavailable(format!("cannot open image file '{display}': {e}")),
        )
    })?;
    match tpkg::read_from(&mut file) {
        Err(tpkg::TpkgError::NoTrailer) => match slot {
            SlotRef::Whole | SlotRef::Slot(0) => Ok(ResolvedImage {
                region: ResolvedRegion::Whole,
                trailer: None,
            }),
            SlotRef::Slot(n) => Err(ResolveFailure::new(
                libc::EINVAL,
                "no-trailer",
                manifest(format!(
                    "--tebako-image slot {n} is out of range for '{display}' (a bare image file — no slot table; use slot 0 or -)"
                )),
            )),
        },
        Err(e) => Err(ResolveFailure::new(
            libc::EINVAL,
            "corrupt-trailer",
            manifest(format!(
                "corrupt tpkg manifest trailer in '{display}' ({e}) — re-stitch the package"
            )),
        )),
        Ok(m) => match slot {
            SlotRef::Whole => Err(ResolveFailure::new(
                libc::EINVAL,
                "whole-on-package",
                manifest(format!(
                    "--tebako-image slot - names a whole bare image, but '{display}' is a package ({} slot(s)) — use a numeric slot",
                    m.slots.len()
                )),
            )),
            SlotRef::Slot(n) => {
                let Some(s) = m.slots.get(n as usize) else {
                    return Err(ResolveFailure::new(
                        libc::ERANGE,
                        "slot-out-of-range",
                        manifest(format!(
                            "--tebako-image slot {n} is out of range for '{display}' ({} slot(s) in its manifest)",
                            m.slots.len()
                        )),
                    ));
                };
                if s.format_id == tpkg::TPKG_FORMAT_RUNTIME {
                    return Err(ResolveFailure::new(
                        libc::EINVAL,
                        "runtime-slot",
                        manifest(format!(
                            "--tebako-image slot {n} of '{display}' is a runtime payload slot — payload slots are never mounted"
                        )),
                    ));
                }
                Ok(ResolvedImage {
                    region: ResolvedRegion::Region(s.offset, s.size),
                    trailer: Some(m),
                })
            }
        },
    }
}

/// One established member of the boot's mount table: the point, a
/// human-readable member description for the union journal (spec 17 §1:
/// the union set — point + members + precedence — is journaled at boot),
/// and the member's OWN payload manifest, captured at mount time from
/// the backend BEFORE any union composites over it. The capture is the
/// tebako#825 fix: a member mounted at a point an earlier image already
/// holds reads its manifest from its own bytes, never through the union
/// view (which would fall through to the earlier image's copy when this
/// member carries none, and misattribute that image's declarations).
pub struct MountedMember {
    pub(crate) point: String,
    pub(crate) desc: String,
    /// The member's OWN payload manifest, captured at mount time from
    /// the backend BEFORE any union composites over it (the tebako#825
    /// fix — see the struct docs above).
    pub(crate) manifest: Option<tpkg::PayloadManifest>,
    /// The env-image member (at most one, mounted first). The alias
    /// boot's collection order — env first, then payload members —
    /// keys on this flag.
    pub(crate) is_env: bool,
}

/// Capture a member's payload manifest from the mount's OWN backend,
/// before the mount joins the table (and before any union composites
/// over it — the tebako#825 rule). The parse, the floor gate and the
/// error wording are `mounted_manifest_at`'s, applied at the moment the
/// bytes are still unambiguous.
fn capture_manifest(
    mount: &tfs::context::Mount,
    what: &str,
) -> Result<Option<tpkg::PayloadManifest>, DriverError> {
    // ENOENT is the NO-MANIFEST state (plain images mount fine — the
    // boot.rs fixtures carry no __tpkg__ at all); every other read
    // failure is the image lying about its self-description.
    let bytes = match mount.read_file(tpkg::PAYLOAD_MANIFEST_PATH, crate::layout::LAYOUT_MAX_BYTES)
    {
        Ok(b) => b,
        Err(libc::ENOENT) => return Ok(None),
        Err(e) => {
            return Err(manifest(format!(
                "cannot read {} in {what} ({}) — the payload's self-description lies",
                tpkg::PAYLOAD_MANIFEST_PATH,
                errno_text(e)
            )))
        }
    };
    if bytes.is_empty() {
        return Ok(None);
    }
    let text = String::from_utf8(bytes).map_err(|_| {
        manifest(format!(
            "corrupt {} in {what} (not UTF-8) — the payload's self-description lies",
            tpkg::PAYLOAD_MANIFEST_PATH
        ))
    })?;
    match tpkg::PayloadManifest::from_yaml(&text) {
        Ok(m) => {
            if let Some((floor, have)) = stale_floor(&m) {
                return Err(manifest(format!(
                    "the image in {what} declares min_runtime_tebako {floor} but this runtime is tebako {have} — the runtime is too old for this payload's manifest (needs {floor}, have {have}); update the runtime — the payload is not at fault"
                )));
            }
            Ok(Some(m))
        }
        Err(e) => {
            // The #666/#536 rewordings, in mounted_manifest_at's order:
            // a manifest this runtime predates says "runtime too old",
            // never "self-description lies", when the floor or the
            // schema counter says so.
            if let Some((floor, have)) = stale_floor_in_text(&text) {
                return Err(manifest(format!(
                    "the image in {what} declares min_runtime_tebako {floor} but this runtime is tebako {have} — the runtime is too old for this payload's manifest (needs {floor}, have {have}); update the runtime — the payload is not corrupt (parse: {e})"
                )));
            }
            if let Some((declared, spoken)) = schema_minor_skew_in_text(&text) {
                return Err(manifest(format!(
                    "the image in {what} declares identity.schema_minor {declared} but this runtime's driver speaks payload-manifest schema {major} only up to minor {spoken} — the manifest is NEWER than this runtime, not corrupt; point the payload at a newer runtime (or republish it against an older schema target) (parse: {e})",
                    major = tpkg::PAYLOAD_SCHEMA_VERSION
                )));
            }
            Err(manifest(format!(
                "corrupt {} in {what} ({e}) — the payload's self-description lies",
                tpkg::PAYLOAD_MANIFEST_PATH
            )))
        }
    }
}

/// Map a backend-construction failure into the named boot error
/// (ENOENT is the unavailable image; everything else is IO).
fn build_error(
    built: Result<tfs::context::Mount, i32>,
    what: &str,
) -> Result<tfs::context::Mount, DriverError> {
    built.map_err(|e| {
        if e == libc::ENOENT {
            unavailable(format!("{what}: {}", errno_text(e)))
        } else {
            io(format!("{what}: {}", errno_text(e)))
        }
    })
}

/// The exclusive mount path (the historical behavior): a free point is
/// claimed, an occupied point is the named EEXIST error. `what` phrases
/// the failure, `desc` is the success journal's member wording — the two
/// never share a string (a success line reading "failed to ..." sent
/// incident 13 hunting a mount that had in fact succeeded).
fn mount_exclusive(mount: tfs::context::Mount, what: &str, desc: &str) -> Result<(), DriverError> {
    let mount_point = mount.mount_point.clone();
    context()
        .write()
        .unwrap()
        .mount_checked(mount)
        .map_err(|e| {
            if e == libc::EEXIST {
                manifest(format!("{what}: duplicate mount point"))
            } else {
                io(format!("{what}: {}", errno_text(e)))
            }
        })?;
    tebako_log::log!(
        tebako_log::Level::Debug,
        "driver",
        "mounted {desc} at={mount_point}"
    );
    Ok(())
}

/// Mount one payload triple's image at its point (spec 17 §1 mount
/// modes): a free point is claimed exclusively; an occupied point is
/// governed by the L2 `mounts:` row the mode source answers for the
/// triple's slot — `union` merges the image over the incumbents with
/// the declared precedence (journaled at boot), anything else (no row,
/// `exclusive`) is the named EEXIST error it always was.
fn mount_at_point(
    mount: tfs::context::Mount,
    spec: &crate::handoff::ImageSpec,
    trailer: Option<&tpkg::Manifest>,
    what: &str,
    new_desc: &str,
    modes: &dyn MountModes,
    mounted: &mut Vec<MountedMember>,
) -> Result<(), DriverError> {
    if !context().read().unwrap().mount_point_taken(&spec.mount) {
        let member_manifest = capture_manifest(&mount, what)?;
        mount_exclusive(mount, what, new_desc)?;
        mounted.push(MountedMember {
            point: spec.mount.clone(),
            desc: new_desc.to_string(),
            manifest: member_manifest,
            is_env: false,
        });
        return Ok(());
    }
    let Some(row) = modes.row_for(spec, trailer)? else {
        return Err(manifest(format!("{what}: duplicate mount point")));
    };
    match row.mode {
        tpkg::MountMode::Union => {
            // The tebako#825 capture: read THIS member's manifest from
            // its own backend BEFORE the union composites it over the
            // incumbents — after mount_union the incumbent's backend is
            // the union view, and a manifest-less member's read would
            // fall through to an incumbent's copy.
            let member_manifest = capture_manifest(&mount, what)?;
            context()
                .write()
                .unwrap()
                .mount_union(mount)
                .map_err(|e| io(format!("{what}: {}", errno_text(e))))?;
            let precedence = row
                .precedence
                .map(|p| p.to_string())
                .unwrap_or_else(|| "-".to_string());
            let incumbents = mounted
                .iter()
                .filter(|m| m.point == spec.mount)
                .map(|m| m.desc.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            tebako_log::log!(
                tebako_log::Level::Debug,
                "driver",
                "union mount point={} members=[{}; {}] precedence={}",
                spec.mount,
                incumbents,
                new_desc,
                precedence
            );
            if !mounted
                .iter()
                .any(|m| m.point == spec.mount && m.desc == new_desc)
            {
                mounted.push(MountedMember {
                    point: spec.mount.clone(),
                    desc: new_desc.to_string(),
                    manifest: member_manifest,
                    is_env: false,
                });
            }
            Ok(())
        }
        // `exclusive` — and every spelling the L2 validation let through
        // without a row — keeps the named EEXIST error. The reserved
        // `cow`/`enc` spellings never reach here: the L2 block fails
        // tpkg's validation and the mode source answered with the named
        // error already.
        _ => Err(manifest(format!("{what}: duplicate mount point"))),
    }
}

/// The `TEBAKO_RUNTIME_IMAGE` value split: `<path>[:<slot>]` — the tail
/// after the LAST ':' counts as the slot only when it parses as u32 (a
/// windows drive colon never does; `<file>:0` on a bare image ≡ whole —
/// the spec 17 grammar's bare rule). The pure half of the slot form
/// (spec 23 §13.1), unit-tested without a mount. pub(crate): the §7
/// materialize tier keys the env image's extracted tree by the same
/// split.
pub(crate) fn env_image_ref(image: &str) -> (&str, Option<u32>) {
    match image.rfind(':') {
        Some(i) if i > 0 => match image[i + 1..].parse::<u32>() {
            Ok(n) => (&image[..i], Some(n)),
            Err(_) => (image, None),
        },
        _ => (image, None),
    }
}

/// The env image (`TEBAKO_RUNTIME_IMAGE`): a bare `.tfs`, mounted whole
/// at the runtime root — OR the slot form `<package-path>:<slot>` (spec 23
/// §13.1: the two-slot carried pair, where the env image rides INSIDE the
/// stitched package). The tail splits at the LAST ':' and only counts as
/// a slot when it parses as u32 (a windows drive colon never does).
/// Records `runtime_root` in `mounted`. A boot without it is a legal
/// shape (bare interpreter) but in managed mode a missing handoff
/// otherwise surfaces much later as load errors with no obvious cause
/// (incident 13 round 5) — so the absence is named on stderr (stdout is
/// the payload's, never the log's).
fn mount_env_image(
    env: &dyn Env,
    runtime_root: &str,
    mounted: &mut Vec<MountedMember>,
) -> Result<(), DriverError> {
    let Some(image) = env_var(env, "TEBAKO_RUNTIME_IMAGE") else {
        eprintln!(
            "tebako-driver: TEBAKO_RUNTIME_IMAGE is not set — booting with no env image; \
             the runtime root stays empty (a loader/harness handoff bug unless this is \
             a deliberate bare boot)"
        );
        return Ok(());
    };
    let (path, slot) = env_image_ref(&image);
    let desc = format!("env image '{image}'");
    let what = format!("failed to mount the runtime filesystem image from '{image}'");
    let mount = match slot {
        None => match crate::lazy::env_image_state(&image)? {
            // LAZY_SEEDING (spec 39 §4/§9): the image is absent and the
            // descriptor validates — mount the caching remote byte
            // source, then set the background seal going (the run never
            // waits on it). Offline opens the cache-only arm and never
            // spawns the seal (a fetch without the digest table is
            // forbidden).
            crate::lazy::EnvImageState::Seeding {
                entry_dir,
                image_base,
                seed,
            } => {
                let offline = crate::lazy::offline(env_var(env, "TEBAKO_OFFLINE"));
                let source =
                    crate::lazy::open_lazy_source(&entry_dir, &image_base, &seed, offline)?;
                // The boot set (spec 39 §4): the seed descriptor's
                // `startup` list is fetched in ONE bounded-parallel
                // burst before the mount open, so the prefix walk and
                // the interpreter's first reads serve from the block
                // cache. Best-effort: a group the burst misses is
                // demand-paged on its touching read.
                #[cfg(not(target_os = "wasi"))]
                let boot = {
                    let scheduler = crate::lazy::prefetch_scheduler(env_var(
                        env,
                        crate::lazy::PREFETCH_CONCURRENCY_ENV,
                    ))?;
                    let report = crate::lazy::prefetch_boot_set(&source, &seed, &scheduler);
                    Some((scheduler, report))
                };
                let byte_source: std::sync::Arc<dyn tfs::source::ByteSource> = source.clone();
                let mut mount = build_error(
                    tfs::mount::build_from_source(byte_source, runtime_root),
                    &what,
                )?;
                // The entry path is the mount's TEBAKO_TFS_MOUNTS
                // identity: the interpreter's preload shim (and every
                // exec'd child) re-reads the state there and rebuilds
                // an equivalent lazy mount (tebako#848).
                tfs::mount::declare_archive(&mut mount, path);
                // The boot record (spec 39 §4's `boot-bytes`): sampled
                // here — after the mount open, BEFORE the seal thread
                // starts and before the interpreter's first read — so
                // it is exactly what the boot phase pulled from the
                // wire.
                #[cfg(not(target_os = "wasi"))]
                if let Some((scheduler, report)) = &boot {
                    crate::lazy::report_lazy_boot(
                        &source,
                        &image_base,
                        seed.startup.len(),
                        scheduler,
                        report,
                    );
                }
                if !offline && crate::lazy::seal_enabled(env_var(env, "TEBAKO_LAZY_SEAL"))? {
                    crate::lazy::spawn_seal_thread(&source, entry_dir, image_base);
                }
                mount
            }
            // Sealed (the image file is present) or Absent (the
            // ordinary named unavailable fires inside the build) —
            // today's whole-file mount, unchanged.
            _ => build_error(tfs::mount::build_from_file(&image, runtime_root), &what)?,
        },
        Some(n) => {
            let resolved = resolve_image(Path::new(path), SlotRef::Slot(n), path, runtime_root)?;
            match resolved.region {
                // A bare image spelled '<file>:0' — slot 0 ≡ the whole
                // bare file (the spec 17 grammar's bare rule).
                ResolvedRegion::Whole => {
                    build_error(tfs::mount::build_from_file(path, runtime_root), &what)?
                }
                ResolvedRegion::Region(offset, size) => {
                    let mut mount = build_error(
                        tfs::mount::build_from_file_at(path, offset, size, runtime_root),
                        &what,
                    )?;
                    // A slot-mounted package region carries its slot
                    // identity so a spawned child's TEBAKO_TFS_MOUNTS
                    // re-mounts this region — never the whole package
                    // (spec 17 §2.1's emit rule; the env image obeys it
                    // exactly like a payload slot).
                    mount.slot = Some(n);
                    mount
                }
            }
        }
    };
    let env_manifest = capture_manifest(&mount, &desc)?;
    mount_exclusive(mount, &what, &desc)?;
    mounted.push(MountedMember {
        point: runtime_root.to_string(),
        desc,
        manifest: env_manifest,
        is_env: true,
    });
    Ok(())
}

/// Read a small text file through the mounted VFS (never the host fs) —
/// the layout declaration lives INSIDE the env image (spec 18 C3), and so
/// does each payload's own manifest (spec 22 §3.2).
pub(crate) fn read_mounted_text(path: &str) -> Result<String, i32> {
    let mut ctx = context().write().unwrap();
    let fd = ctx.open(path, libc::O_RDONLY)?;
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = match ctx.read(fd, &mut buf) {
            Ok(n) => n,
            Err(e) => {
                let _ = ctx.close(fd);
                return Err(e);
            }
        };
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() > crate::layout::LAYOUT_MAX_BYTES {
            let _ = ctx.close(fd);
            return Err(libc::EFBIG);
        }
    }
    ctx.close(fd)?;
    String::from_utf8(out).map_err(|_| libc::EINVAL)
}

/// The tebako tooling version this runtime was built from — the
/// driver's own crate version (the factory builds the runtime exe off a
/// tebako release; the store grammar names the runtime by that
/// version). The "have" of the spec 03 §2.9 min-runtime floor.
pub(crate) const DRIVER_TEBAKO_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The tebako#666 stale-runtime verdict on a PARSED manifest (spec 03
/// §2.9 + spec 17 §8): `Some((floor, have))` iff the manifest declares a
/// `min_runtime_tebako` floor above this runtime's tooling version. The
/// floor key is additive and old-reader-safe, so a manifest can parse
/// fine and still be too new for the runtime's semantics.
pub(crate) fn stale_floor(m: &tpkg::PayloadManifest) -> Option<(String, &'static str)> {
    let floor = m.min_runtime_tebako.as_deref()?;
    tpkg::versions::below_floor(DRIVER_TEBAKO_VERSION, floor)
        .then(|| (floor.to_string(), DRIVER_TEBAKO_VERSION))
}

/// The same verdict for a manifest TEXT whose full parse already FAILED
/// (the loose scan, tebako#666 proposal 3): the manifest almost
/// certainly uses grammar this runtime predates — the caller rewords its
/// corrupt-manifest error into the stale-runtime one instead of blaming
/// the payload.
pub(crate) fn stale_floor_in_text(text: &str) -> Option<(String, &'static str)> {
    let floor = tpkg::PayloadManifest::declared_min_runtime_tebako(text)?;
    tpkg::versions::below_floor(DRIVER_TEBAKO_VERSION, &floor)
        .then_some((floor, DRIVER_TEBAKO_VERSION))
}

/// The tebako#536 schema-skew verdict on a manifest TEXT whose full
/// parse already FAILED: `Some((declared, spoken))` iff the text
/// declares an `identity.schema_minor` above this reader's maximum
/// ([`tpkg::PAYLOAD_SCHEMA_MINOR`]). Within one MAJOR a newer minor is
/// TOLERATED on a clean parse (the spec 18 §3 evolution law — unknown
/// keys change nothing a reader does), so the verdict exists for the
/// failure path only: there, "the manifest speaks a newer schema minor"
/// is the diagnosis and the plain corrupt-manifest wording would send
/// the user after the payload when the fix is a newer runtime.
pub(crate) fn schema_minor_skew_in_text(text: &str) -> Option<(u32, u32)> {
    let declared = tpkg::PayloadManifest::declared_schema_minor(text)?;
    (declared > tpkg::PAYLOAD_SCHEMA_MINOR).then_some((declared, tpkg::PAYLOAD_SCHEMA_MINOR))
}

/// The mounted image's own manifest, when readable: no manifest
/// declares nothing (plain images mount fine); a corrupt one is the
/// image lying about its self-description — a named 65. Shared by the
/// path_env bin-dir export (spec 22 §3.2) and the class-R
/// materialization (spec 22 §4).
pub(crate) fn mounted_manifest_at(
    mount: &str,
) -> Result<Option<tpkg::PayloadManifest>, DriverError> {
    let path = join_mount(mount, tpkg::PAYLOAD_MANIFEST_PATH);
    let Ok(text) = read_mounted_text(&path) else {
        return Ok(None);
    };
    match tpkg::PayloadManifest::from_yaml(&text) {
        Ok(m) => {
            // spec 03 §2.9 (tebako#666): the floor gates even a clean
            // parse — the runtime's semantics predate what the payload
            // declares.
            if let Some((floor, have)) = stale_floor(&m) {
                return Err(manifest(format!(
                    "the image mounted at '{mount}' declares min_runtime_tebako {floor} but this runtime is tebako {have} — the runtime is too old for this payload's manifest (needs {floor}, have {have}); update the runtime — the payload is not at fault"
                )));
            }
            Ok(Some(m))
        }
        Err(e) => {
            // tebako#666 proposal 3: a manifest this runtime predates
            // fails the parse — say "runtime too old", not
            // "self-description lies", when the floor says so.
            if let Some((floor, have)) = stale_floor_in_text(&text) {
                return Err(manifest(format!(
                    "the image mounted at '{mount}' declares min_runtime_tebako {floor} but this runtime is tebako {have} — the runtime is too old for this payload's manifest (needs {floor}, have {have}); update the runtime — the payload is not corrupt (parse: {e})"
                )));
            }
            // tebako#536: the same rewording keyed on the schema
            // counter — the manifest speaks a schema minor this driver
            // predates (e.g. a `kind: executable` requires edge read by
            // a pre-minor-5 link unit).
            if let Some((declared, spoken)) = schema_minor_skew_in_text(&text) {
                return Err(manifest(format!(
                    "the image mounted at '{mount}' declares identity.schema_minor {declared} but this runtime's driver speaks payload-manifest schema {major} only up to minor {spoken} — the manifest is NEWER than this runtime, not corrupt; point the payload at a newer runtime (or republish it against an older schema target) (parse: {e})",
                    major = tpkg::PAYLOAD_SCHEMA_VERSION
                )));
            }
            Err(manifest(format!(
                "corrupt {} in the image mounted at '{mount}' ({e}) — the payload's self-description lies",
                tpkg::PAYLOAD_MANIFEST_PATH
            )))
        }
    }
}

/// The env-image layout check (spec 18 C3): after the env image mounts
/// and BEFORE any interpreter handoff, `/lib/tebako/layout.yaml` inside
/// it is verified against this exe's expectations — fail-closed, exit 78
/// (S17 absent → era-1 refusal; S18 newer → upgrade refusal; S19
/// mount_root mismatch). The image's declared root is checked against
/// the exe's BAKED root (`baked_root`); a `TEBAKO_MOUNT_ROOT` override
/// (`effective_root` ≠ `baked_root`) additionally requires the image's
/// `mount_root_override` permission — a runtime whose rbconfig predates
/// the override era refuses by name rather than booting an interpreter
/// whose load paths point at an unmounted root. A boot without
/// `TEBAKO_RUNTIME_IMAGE` mounts no env image and has no pair to check
/// (None) — the mount side already named the absence on stderr. On success the parsed declaration returns — its additive
/// grants drive the child injection (spec 22 §3).
fn check_env_layout(
    env: &dyn Env,
    baked_root: &str,
    effective_root: &str,
) -> Result<Option<crate::layout::ImageLayout>, DriverError> {
    let Some(image) = env_var(env, "TEBAKO_RUNTIME_IMAGE") else {
        return Ok(None);
    };
    let path = join_mount(effective_root, crate::layout::LAYOUT_IMAGE_PATH);
    let text = read_mounted_text(&path).map_err(|_| {
        DriverError::new(
            EX_TEBAKO_LAYOUT,
            format!(
                "env image '{image}' declares no /lib/tebako/layout.yaml — pre-era image (era 1): rebuild the runtime with the current factory"
            ),
        )
    })?;
    let declaration = crate::layout::ImageLayout::check(&text, baked_root, &image)?;
    if effective_root != baked_root && !declaration.mount_root_override {
        return Err(DriverError::new(
            EX_TEBAKO_LAYOUT,
            format!(
                "TEBAKO_MOUNT_ROOT override '{effective_root}' refused: env image '{image}' grants no mount_root_override (its rbconfig is pinned to '{baked_root}') — rebuild the runtime with the current factory"
            ),
        ));
    }
    Ok(Some(declaration))
}

fn mount_image(
    spec: &crate::handoff::ImageSpec,
    mounted: &mut Vec<MountedMember>,
    modes: &dyn MountModes,
) -> Result<(), DriverError> {
    match &spec.source {
        ImageSource::OwnSlot(n) => {
            let exe = std::env::current_exe()
                .map_err(|e| io(format!("cannot determine own executable path: {e}")))?;
            let display = exe.display().to_string();
            let resolved = resolve_image(&exe, SlotRef::Slot(*n), &display, &spec.mount)?;
            match resolved.region {
                ResolvedRegion::Whole => {
                    // The probe answered clean (a bare exe mounts whole
                    // for a FILE triple) — but a <self> triple requires
                    // the slot table. The refusal is the resolve
                    // decision's own event (spec 25 §2).
                    trace_resolve_self_not_packaged(&SlotRef::Slot(*n), &spec.mount, &display);
                    Err(manifest(
                        "the running executable carries no tpkg trailer — <self> slots require a stitched package",
                    ))
                }
                ResolvedRegion::Region(offset, size) => {
                    let what = format!("failed to mount own slot {n} at '{}'", spec.mount);
                    let mut mount = build_error(
                        tfs::mount::build_from_file_at(&display, offset, size, &spec.mount),
                        &what,
                    )?;
                    // The slot identity rides the mount so a spawned
                    // child's TEBAKO_TFS_MOUNTS re-mounts this region —
                    // never the whole package (spec 17 §2.1's emit rule).
                    mount.slot = Some(*n);
                    mount_at_point(
                        mount,
                        spec,
                        resolved.trailer.as_ref(),
                        &what,
                        &format!("own slot {n}"),
                        modes,
                        mounted,
                    )
                }
            }
        }
        ImageSource::File(path, slot) => {
            let display = path.display().to_string();
            let resolved = resolve_image(path, *slot, &display, &spec.mount)?;
            let what = format!("failed to mount image '{display}' at '{}'", spec.mount);
            let mut mount = match resolved.region {
                ResolvedRegion::Whole => {
                    build_error(tfs::mount::build_from_file(&display, &spec.mount), &what)?
                }
                ResolvedRegion::Region(offset, size) => build_error(
                    tfs::mount::build_from_file_at(&display, offset, size, &spec.mount),
                    &what,
                )?,
            };
            // A slot-mounted package region carries its slot identity so
            // the respawn env keeps the slot form (spec 17 §2.1).
            if let (SlotRef::Slot(n), Some(_)) = (slot, &resolved.trailer) {
                mount.slot = Some(*n);
            }
            mount_at_point(
                mount,
                spec,
                resolved.trailer.as_ref(),
                &what,
                &format!("'{display}'"),
                modes,
                mounted,
            )
        }
    }
}

/// `TEBAKO_JAIL` → the host policy, installed AFTER the mounts (spec 08
/// The mounted images' backing paths (spec 08 §1a's mount-sidecar
/// family, tebako#1196): the ctx's own mount table is the derivation's
/// source — every image this boot mounted gets its entry dir writable
/// for the seal machinery (staged blocks, the `<img>.seal.part`
/// assembly, the descriptor commit) with the trust anchors read-only by
/// longest prefix, or a constructor-installed policy kills the boot
/// with `LazyStoreIo: read <img>.lazy.json: Operation not permitted`
/// (the darwin dogfood's shape on v0.17.20).
fn mount_image_sources() -> Vec<std::path::PathBuf> {
    context()
        .read()
        .unwrap()
        .mount_decls()
        .iter()
        .map(|d| std::path::PathBuf::from(&d.image))
        .collect()
}

/// §3: the mount family's image read is itself policy-gated once a
/// policy is active), then the resource axis's bounds around the
/// interpreter handoff (spec 08 §2.2 — rlimits + the wall watchdog).
/// Malformed policy fails closed (exit 73).
///
/// Returns the kernel-hardened plan when the spec selects the `hardened`
/// profile (spec 08 §2.3) — the boot arms it at the end, after every
/// driver-side host operation. `None` is the unchanged cooperative mode.
fn apply_jail(env: &dyn Env) -> Result<Option<crate::hardened::HardenedPlan>, DriverError> {
    // The enforced air-gap mode (tebako#1397): `TEBAKO_AIRGAP=1` forces
    // the network-deny policy even with no TEBAKO_JAIL at all; a
    // malformed value (or a conflict with net: grants) is a named 73.
    let env_airgap = tpkg::jail::airgap_from_env(|k| env_var(env, k))
        .map_err(|e| jail(format!("TEBAKO_AIRGAP: {e}")))?;
    let raw_spec = env_var(env, "TEBAKO_JAIL").unwrap_or_default();
    if raw_spec.trim().is_empty() && !env_airgap {
        return Ok(None);
    }
    let mut spec_str = if raw_spec.trim().is_empty() {
        "open;airgap".to_string()
    } else {
        raw_spec.clone()
    };
    if env_airgap && !spec_str.split(';').any(|t| t == "airgap") {
        spec_str.push_str(";airgap");
    }
    // The exec cache is the driver's own machinery (spec 22 §6): under a
    // deny jail its dlcache writes are internal operations, never payload
    // host IO. The grant is AUTHORED into the spec — the cwd pattern —
    // so every parse carries it: the preload's constructor binds
    // pre-main (tebako#1196's class), and its policy is what the
    // interposed mkdir consults when the shim materializes; a grant
    // that only exists on the driver's later bind never reaches that
    // consultation (the v2.8.99 dogfood: the mkdir of
    // <exec-cache>/tebako-dlcache/<key> denied EACCES, surfacing as the
    // driver's "cannot be materialized (Input/output error)", exit 255).
    // Re-exporting the widened spec covers the re-exec'd child's
    // constructor too (the handoff env inherits TEBAKO_JAIL verbatim).
    let spec_str = {
        #[cfg(unix)]
        {
            widen_with_exec_cache(env, &spec_str)
        }
        #[cfg(not(unix))]
        {
            spec_str
        }
    };
    let spec =
        tfs::policy::JailSpec::parse(&spec_str).map_err(|e| jail(format!("TEBAKO_JAIL: {e}")))?;
    if spec.airgap {
        // The preload constructor and spawned children read the contract
        // env: export the mode marker and the effective spec carrying the
        // `airgap` token when it was not already there.
        env.set_var("TEBAKO_AIRGAP", "1");
        if env_airgap || raw_spec.trim().is_empty() {
            env.set_var("TEBAKO_JAIL", &spec_str);
        }
    }
    // The hardened plan is built from the parsed spec after the policy
    // binds; keep a copy only when the profile is requested (the bind
    // moves the grant vectors out).
    let plan_spec = spec.hardened.map(|_| spec.clone());
    let airgap = spec.airgap;
    let policy =
        tfs::policy::HostPolicy::bind(spec.default, spec.mounts, spec.arg_files, spec.net_grants)
            .map_err(|e| {
                jail(format!(
                    "TEBAKO_JAIL: cannot bind policy: {}",
                    errno_text(e)
                ))
            })?
            .with_airgap(airgap)
            .with_image_sources(&mount_image_sources())
            .with_operator_store(|k| env_var(env, k))
            .with_exec_cache(|k| env_var(env, k));
    let source = env_var(env, "TEBAKO_JAIL_SOURCE").unwrap_or_else(|| "TEBAKO_JAIL".to_string());
    let plan = match plan_spec {
        Some(plan_spec) => {
            let journal_path = tfs::journal::journal_file();
            Some(
                crate::hardened::build_plan(&plan_spec, &policy, journal_path.as_deref())
                    .map_err(|m| jail(format!("TEBAKO_JAIL: {m}")))?,
            )
        }
        None => None,
    };
    let journal = if policy.never_denies() {
        None
    } else {
        tfs::journal::open_journal()
    };
    context()
        .write()
        .unwrap()
        .set_host_policy(policy.with_source(source.clone()), journal);
    crate::resources::enforce(&spec.resources, &source, env)
        .map_err(|m| jail(format!("TEBAKO_JAIL: {m}")))?;
    // spec 08 §2.5: the cgroup v2 bounds tier rides `hardened=strict` —
    // the child cgroup carries memory.max / cpu.max / pids.max, armed
    // here so the interpreter and every descendant are inside it.
    if spec.hardened == Some(tfs::policy::HardenedProfile::Strict) {
        crate::cgroup::apply(&spec.resources, &source, env)
            .map_err(|m| jail(format!("TEBAKO_JAIL: {m}")))?;
    }
    // spec 08 §2.5: the network-namespace egress tier (`netns: none |
    // loopback`) is its own axis — armed before any kernel sandbox so
    // the seccomp filter's unshare deny applies only to the payload.
    crate::netns::apply(spec.netns, env).map_err(|m| jail(format!("TEBAKO_JAIL: {m}")))?;
    Ok(plan)
}

/// The exec-cache grant, authored into the jail spec (the cwd pattern):
/// `<exec-cache>:<exec-cache>:rw` appended when TEBAKO_EXEC_CACHE is set
/// and no authored grant already covers it. The VFS point mirrors the
/// host path (the exec cache is never mounted INTO the VFS view — the
/// point is the grammar's required absolute, and the mirror spelling
/// keeps `to_env_spec`'s round-trip faithful). Idempotent: a spec
/// already carrying the grant re-parses unchanged. The widened spec is
/// re-exported to the env so the re-exec'd child's preload constructor
/// (which binds pre-main, before any driver code) parses the same
/// grants the driver just bound.
#[cfg(unix)]
fn widen_with_exec_cache(env: &dyn Env, spec_str: &str) -> String {
    let Some(exec_cache) = env_var(env, "TEBAKO_EXEC_CACHE") else {
        return spec_str.to_string();
    };
    if exec_cache.trim().is_empty() {
        return spec_str.to_string();
    }
    let exec_path = std::path::Path::new(&exec_cache);
    let already = tfs::policy::JailSpec::parse(spec_str).map(|spec| {
        spec.mounts
            .iter()
            .any(|m| m.host == exec_path || exec_path.starts_with(&m.host))
    });
    match already {
        Ok(true) => spec_str.to_string(),
        _ => {
            // HostPolicy::bind canonicalizes every authored mount source
            // (ENOENT on a missing dir). Ensure the exec-cache root exists
            // before bind runs on a cold boot; on the re-exec'd child it
            // is already on disk.
            let _ = std::fs::create_dir_all(&exec_cache);
            let widened = format!("{spec_str};{exec_cache}:{exec_cache}:rw");
            env.set_var("TEBAKO_JAIL", &widened);
            widened
        }
    }
}

pub(crate) fn in_mount(path: &str, mount_point: &str) -> bool {
    let mp = mount_point.trim_end_matches('/');
    mp.is_empty() || path == mp || path.starts_with(&format!("{mp}/"))
}

/// Join the entry onto its mount: mount `/` + `/bin/app` → `/bin/app`;
/// mount `/opt` + `bin/app` → `/opt/bin/app`.
pub(crate) fn join_mount(mount_point: &str, entry: &str) -> String {
    format!(
        "{}/{}",
        mount_point.trim_end_matches('/'),
        entry.trim_start_matches('/')
    )
}

/// The VFS drive of a runtime root: `A:/t` → `Some("A:")`;
/// `/__tfs__` → `None` (POSIX — no drive qualification). The rule's
/// owner is tpkg (spec 17 §1 — every consumer flows it, never
/// re-authors it).
pub(crate) fn vfs_drive(runtime_root: &str) -> Option<&str> {
    tpkg::vfs_drive(runtime_root)
}

/// Windows (spec 17 §1): a declared mount is a POSIX absolute path in
/// the VFS namespace (`/`, `/t`, `/opt/x`); on windows the
/// namespace presents on its own drive — the drive of the runtime root
/// (`A:/t`, short by owner decision: MAX_PATH headroom on every in-image
/// path). The driver therefore mounts every declared point at
/// `<drive><mount>`. Ruby's C-level path expansion re-roots
/// drive-relative paths (`/...`) onto the process cwd drive; only
/// drive-qualified paths are stable across expansion, so qualifying is
/// what keeps payload paths inside the VFS. POSIX roots carry no
/// drive: the mount is used as declared. A relative mount (the grammar
/// admits it) is never qualified. pub(crate): the spec-29 wrapper
/// (`crate::wrapper`) qualifies the app payload's mount for its manifest
/// read by the same rule. Owner: tpkg.
pub(crate) fn qualify_mount(mount: &str, runtime_root: &str) -> String {
    tpkg::qualify_mount(mount, runtime_root)
}

/// The mechanical slug of a declared mount (spec 22 §6; v2-1/20): the
/// drive qualifier dropped (`A:/tools/x` slugs like `/tools/x`),
/// alphanumerics uppercased, everything else an underscore, edge
/// underscores trimmed; the root mount slugs ROOT.
fn mount_slug(mount: &str) -> String {
    let declared = match vfs_drive(mount) {
        Some(d) => &mount[d.len()..],
        None => mount,
    };
    let slug: String = declared
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = slug.trim_matches('_');
    if trimmed.is_empty() {
        "ROOT".to_string()
    } else {
        trimmed.to_string()
    }
}

/// The mount-discovery surface (spec 22 §6; v2-1/20): per payload image
/// this boot mounts, `TEBAKO_MOUNT_<SLUG>=<physical point>` rides the
/// handoff env — the portable way to reference a co-mounted payload's
/// files (the value is the QUALIFIED point on windows, re-rooting-proof).
/// Union members share their point and get one var; two DIFFERENT
/// physical points slugging alike is an authoring ambiguity — a named
/// error, never a silent winner. `host_overrides` carries the spec-17 §7
/// materialize tier's (mount → extracted host dir) pairs: a mount in the
/// map exports its HOST dir — the tier's interpreter reads plain host
/// files, never the VFS point.
///
/// The root mount (`/`) exports NOTHING: its slug would spell
/// `TEBAKO_MOUNT_ROOT`, which is the mount-root OVERRIDE var (spec 17
/// §1) — exporting it would make every child runtime read an override.
/// The app-at-/ flow needs no discovery var by construction (the
/// rewritten entry + `__dir__` qualify automatically — v2-1/20).
fn export_mount_vars(
    images: &[ImageSpec],
    env: &dyn Env,
    host_overrides: &[(String, String)],
) -> Result<Vec<String>, DriverError> {
    let mut seen: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut keys: Vec<String> = Vec::new();
    for spec in images {
        let slug = mount_slug(&spec.mount);
        if slug == "ROOT" {
            continue;
        }
        let value = host_overrides
            .iter()
            .find(|(mount, _)| mount == &spec.mount)
            .map(|(_, host)| host.clone())
            .unwrap_or_else(|| spec.mount.clone());
        match seen.get(&slug) {
            Some(point) if point != &value => {
                return Err(manifest(format!(
                    "mount points '{point}' and '{}' both derive TEBAKO_MOUNT_{slug} — the discovery surface is ambiguous; rename one mount",
                    value
                )));
            }
            Some(_) => continue,
            None => {
                seen.insert(slug.clone(), value.clone());
                let key = format!("TEBAKO_MOUNT_{slug}");
                env.set_var(&key, &value);
                keys.push(key);
            }
        }
    }
    Ok(keys)
}

/// tebako#737 (spec 03 §2.10): the app payload's `env_pass` opt-in,
/// read from the first image's embedded manifest through the mounted
/// VFS. An absent/unreadable/invalid manifest means NO opt-in — the
/// packager-credential scrub fails safe (scrub by default).
fn app_env_pass(mount: &str) -> Vec<String> {
    let path = format!("{mount}{}", tpkg::PAYLOAD_MANIFEST_PATH);
    let mut data = Vec::new();
    {
        let mut ctx = context().write().unwrap();
        let Ok(fd) = ctx.open(&path, libc::O_RDONLY) else {
            return Vec::new();
        };
        let mut buf = [0u8; 8192];
        loop {
            match ctx.read(fd, &mut buf) {
                Ok(0) => break,
                Ok(n) => data.extend_from_slice(&buf[..n]),
                Err(_) => {
                    let _ = ctx.close(fd);
                    return Vec::new();
                }
            }
        }
        let _ = ctx.close(fd);
    }
    tpkg::PayloadManifest::from_yaml(&String::from_utf8_lossy(&data))
        .map(|m| m.env_pass)
        .unwrap_or_default()
}

/// The boot's final step before the interpreter handoff: blank every
/// non-contract `TEBAKO_*` variable (the packager's credentials must
/// not ride into the packaged app) except the app manifest's declared
/// `env_pass` names. Called AFTER every contract read.
fn scrub_packager_env(env: &dyn Env, pass: &[String]) {
    crate::env_scrub::scrub(env, pass);
}

/// Resolve the entry against the first image's mount (the app payload —
/// spec 17 §1) and verify it exists in the mounted tree — but only
/// against mounts THIS boot established (an entry outside them belongs
/// to the interpreter's own startup, not to the handoff).
fn resolve_entry(
    h: &Handoff,
    base: &str,
    mounted: &[MountedMember],
) -> Result<String, DriverError> {
    let entry = h
        .entry
        .as_deref()
        .ok_or_else(|| manifest("--tebako-entry is required when --tebako-image is given"))?;
    let resolved = join_mount(base, entry);
    if mounted.iter().any(|m| in_mount(&resolved, &m.point)) {
        let mut ctx = context().write().unwrap();
        match ctx.open(&resolved, libc::O_RDONLY) {
            Ok(fd) => {
                let _ = ctx.close(fd);
            }
            Err(_) => {
                return Err(manifest(format!(
                    "entrypoint '{entry}' not found at '{resolved}' in the mounted tree"
                )));
            }
        }
    }
    Ok(resolved)
}

/// The spec-17 §7 entry handoff: under the materialize tier the
/// resolved entry's host twin inside the extracted tree is what the
/// interpreter can actually read; `None`/no-mapping hands the resolved
/// path over verbatim (a path outside this boot's mounts belongs to the
/// interpreter's own startup).
fn host_entry(
    tree_boot: &Option<crate::materialize::tree::TreeBoot>,
    resolved: String,
    runtime_root: &str,
) -> String {
    match tree_boot {
        Some(tier) => tier.to_host(&resolved, runtime_root).unwrap_or(resolved),
        None => resolved,
    }
}

/// spec 32 §2 (spec 17 §1's bare-name rule, the payload half): a bare
/// `--tebako-entry <name>` names an entrypoint of the FIRST
/// `--tebako-image` mount's own manifest when that payload is an app
/// declaring it — the spawned-payload child leads its triples with the
/// provider's image, so the provider's declarations own the bare name.
/// `Ok(None)` when the first mount carries no readable manifest, is not
/// an app payload, or declares no entrypoint of that name — the caller
/// falls back to the env image's runtime surface (spec 30 §2). The order
/// is unambiguous: spec 30 §1's collision refusal keeps an exposed name
/// out of the parent's own entrypoints, so the two surfaces never both
/// declare the name. A declared path absent from the mounted tree is the
/// named 65 it is everywhere.
fn resolve_payload_entrypoint(
    name: &str,
    images: &[ImageSpec],
    mounted: &[MountedMember],
) -> Result<Option<(String, Vec<String>)>, DriverError> {
    let Some(first) = images.first() else {
        return Ok(None);
    };
    let Some(manifest_doc) = mounted_manifest_at(&first.mount)? else {
        return Ok(None);
    };
    let tpkg::Provides::App(app) = &manifest_doc.provides else {
        return Ok(None);
    };
    let Some(ep) = app.entrypoints.iter().find(|e| e.name == name) else {
        return Ok(None);
    };
    let resolved = join_mount(&first.mount, &ep.path);
    if mounted.iter().any(|m| in_mount(&resolved, &m.point)) {
        let mut ctx = context().write().unwrap();
        match ctx.open(&resolved, libc::O_RDONLY) {
            Ok(fd) => {
                let _ = ctx.close(fd);
            }
            Err(_) => {
                return Err(manifest(format!(
                    "payload entrypoint '{name}' resolves to '{resolved}' but the path is absent from the mounted tree — the image's declaration lies"
                )));
            }
        }
    }
    Ok(Some((resolved, ep.args_default.clone())))
}

/// spec 30 §2 (spec 17 §1's bare-name rule): a bare `--tebako-entry
/// <name>` other than the reserved `self` keyword names an entrypoint
/// the ENV image's `runtimeProvides.entrypoints` declares. Resolved
/// against the runtime root (never the first image's mount — the
/// spawned-runtime child owns its own surface), verified to exist in
/// this boot's mounts, and composed with the declaration's
/// `args_default`. Returns `(resolved vfs path, args_default)`. Every
/// miss is a named 65: no env image mounted, a non-runtime env image,
/// an undeclared name, or a declared path absent from the tree — the
/// image lying about its spawn surface.
fn resolve_runtime_entrypoint(
    name: &str,
    runtime_root: &str,
    mounted: &[MountedMember],
) -> Result<(String, Vec<String>), DriverError> {
    let manifest_doc = mounted_manifest_at(runtime_root)?.ok_or_else(|| {
        manifest(format!(
            "--tebako-entry '{name}' names a runtime entrypoint but no env image manifest is readable at '{runtime_root}' (TEBAKO_RUNTIME_IMAGE unset, or the image carries no {}) — a runtime's spawn surface is declared in its env image manifest",
            tpkg::PAYLOAD_MANIFEST_PATH
        ))
    })?;
    let tpkg::Provides::Runtime(runtime) = &manifest_doc.provides else {
        return Err(manifest(format!(
            "--tebako-entry '{name}' names a runtime entrypoint but the image mounted at '{runtime_root}' is not a runtime payload"
        )));
    };
    let ep = runtime
        .entrypoints
        .iter()
        .find(|e| e.name == name)
        .ok_or_else(|| {
            let declared = runtime
                .entrypoints
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            manifest(format!(
                "--tebako-entry '{name}': the env image declares no runtime entrypoint of that name (declared: {declared}) — the ask outruns the runtime's spawn surface"
            ))
        })?;
    let resolved = join_mount(runtime_root, &ep.path);
    if mounted.iter().any(|m| in_mount(&resolved, &m.point)) {
        let mut ctx = context().write().unwrap();
        match ctx.open(&resolved, libc::O_RDONLY) {
            Ok(fd) => {
                let _ = ctx.close(fd);
            }
            Err(_) => {
                return Err(manifest(format!(
                    "runtime entrypoint '{name}' resolves to '{resolved}' but the path is absent from the mounted tree — the env image's declaration lies"
                )));
            }
        }
    }
    Ok((resolved, ep.args_default.clone()))
}

/// The boot (spec 17 §1–§3). `argv` is the process argv WITHOUT argv[0]
/// semantics preserved: the parser scans from index 0 (callers pass the
/// full argv; non-loader leading args end the scan — the plain-boot
/// case). `runtime_root` is the mount point the interpreter was compiled
/// against (ruby: `/__tfs__` on POSIX, `A:/t` on windows — per-platform
/// baked defaults, overridable at boot via `TEBAKO_MOUNT_ROOT`; spec 17
/// §1).
pub fn boot(
    argv: &[String],
    runtime_root: &str,
    env: &dyn Env,
) -> Result<BootOutcome, DriverError> {
    boot_with_mount_modes(argv, runtime_root, env, &OwnTrailer)
}

/// The boot with an explicit mount-mode source — the shipped [`boot`]
/// reads the modes from the running package's OWN trailer ([`OwnTrailer`],
/// spec 17 §1); the tests substitute a stub. The argv grammar is
/// identical either way: mount semantics never ride the handoff.
pub fn boot_with_mount_modes(
    argv: &[String],
    runtime_root: &str,
    env: &dyn Env,
    modes: &dyn MountModes,
) -> Result<BootOutcome, DriverError> {
    // The root this boot actually uses: the TEBAKO_MOUNT_ROOT override
    // when handed (form-validated here; the layout permission is gated
    // post-mount), else the exe's compiled-in value. Everything
    // downstream — the env-image mount, the drive qualification, the
    // entry resolution, the io-routing patches via tebako_mount_point —
    // sees the effective root and nothing else.
    //
    // Windows first (spec 17 §7's respawn rule): an inherited
    // materialize-tier state (the marker + the parent's rewired root) is
    // scrubbed BEFORE the override is read — the tier's own var is never
    // a §1 user override.
    #[cfg(windows)]
    crate::materialize::tree::scrub_inherited(env);
    let effective = effective_root(runtime_root, env)?;
    let baked_root = runtime_root;
    let runtime_root = effective.as_str();
    crate::ffi::set_mount_point(runtime_root);
    let mut h = Handoff::parse(argv)?;
    // The trace bus (spec 25 §2): --tebako-trace wins over TEBAKO_TRACE.
    // The channel opens BEFORE any mount — a path op is only safe this
    // early (the journal/trace fd discipline) — and covers both boot
    // shapes below. Arming never fails the boot: tfs::trace::arm notes
    // loudly on stderr and proceeds disarmed (observability never gates).
    let trace = h
        .trace
        .take()
        .or_else(|| env_var(env, tfs::trace::TRACE_ENV));
    if let Some(path) = trace {
        tfs::trace::arm(Path::new(&path));
    }
    // The exec cache (spec 22 §6) is named before anything can
    // materialize: both boot paths below export it to the handoff env.
    crate::exec_cache::export(env);
    // The per-mount materialization ceiling (tebako#1102): resolved from
    // the store config and armed against the just-named exec-cache root,
    // before any materialize seam can write (the class-R resources tier,
    // the windows tree tier, the persistent dlcache tier). A malformed
    // `mounts.quota` is a named 65 here — the boot never guesses.
    crate::quota::resolve_and_arm(env)?;
    // Windows: qualify the declared mounts onto the VFS drive (spec 17
    // §1) before any mount/entry use — the mount table, the union-mode
    // rows, and the entry resolution all see the physical points.
    for spec in &mut h.images {
        spec.mount = qualify_mount(&spec.mount, runtime_root);
    }

    // Plain boot: no loader args at all. The interpreter runs its own
    // argv; the env image still mounts when handed (image-era standalone
    // mode), and the jail still applies.
    if h.images.is_empty() && h.entry.is_none() {
        let result = (|| {
            let mut mounted = Vec::new();
            let mount_open = tfs::trace::phase(tfs::trace::PHASE_MOUNT_OPEN);
            mount_env_image(env, runtime_root, &mut mounted)?;
            if let Some(token) = mount_open {
                token.finish();
            }
            let verify = tfs::trace::phase(tfs::trace::PHASE_VERIFY);
            let declaration = check_env_layout(env, baked_root, runtime_root)?;
            if let Some(token) = verify {
                token.finish();
            }
            let hardened_plan = apply_jail(env)?;
            // The env image's own declared resources materialize before
            // the interpreter runs (spec 22 §4 class R — the cert case).
            crate::materialize::extract(&h.images, env, runtime_root)?;
            // Windows Class L (spec 22 §2.1): boot-materialize every
            // declared library alias, register the (name → host path)
            // table for the covered surface's `tebako_fs_dlalias2file`
            // (the patched dln.c route), and lead PATH with the
            // materialized dirs — the raw LoadLibrary surface's
            // interception-free answer.
            #[cfg(windows)]
            {
                let alias_boot = crate::alias::extract_from_captured(&mounted)?;
                crate::alias::register(&alias_boot);
                crate::alias::export_path(env, &alias_boot.dirs);
            }
            // The windows materialize tier (spec 17 §7): when the env
            // image's manifest grants `windows_boot: materialize`, every
            // mounted image extracts into the exec cache and the runtime
            // root rewires to the extracted env tree. POSIX never
            // engages (the tier's interpreter reads plain host files).
            #[cfg(windows)]
            let tree_boot = crate::materialize::tree::boot_tier(&h.images, env, runtime_root)?;
            #[cfg(not(windows))]
            let tree_boot: Option<crate::materialize::tree::TreeBoot> = None;
            // The standalone interpreter spawns too — arm its children
            // the same way (spec 22 §3).
            let shim = tfs::trace::phase(tfs::trace::PHASE_SHIM);
            let shim_host = crate::injection::export(env, declaration.as_ref(), runtime_root)?;
            // The exe shape's own file-IO family (spec 22 §3.6): the env
            // image is mounted and `TEBAKO_TFS_MOUNTS` now names it, so a
            // runtime that linked the family arms it here — before the
            // interpreter's first C-library read. A runtime without the
            // archive returns immediately.
            crate::exe_shape::arm();
            if let Some(token) = shim {
                token.finish();
            }
            // argv[0] + the interpreter's own args — byte-identical to
            // the incoming argv when no loader flags were present (the
            // parse then fed every arg to interpreter_args), but the
            // consumed --tebako-trace never leaks into the interpreter's
            // argv (the image-boot paths below compose the same way).
            let mut v = Vec::with_capacity(h.interpreter_args.len() + 1);
            if let Some(program) = argv.first() {
                v.push(program.clone());
            }
            v.extend(h.interpreter_args.iter().cloned());
            // spec 17 §2: a standalone boot has no package executable;
            // blank any inherited value (contract var, so the scrub
            // would keep it) — absence is the explicit contract.
            env.set_var("TEBAKO_PACKAGE_PATH", "");
            // tebako#737: the standalone boot scrubs with no opt-in
            // (no app payload is mounted; nothing declared env_pass).
            scrub_packager_env(env, &[]);
            // spec 08 §2.3: the kernel-hardened tier arms LAST — every
            // driver-side host operation above is complete, and the
            // interpreter handoff inherits the kernel sandbox.
            crate::hardened::apply(hardened_plan.as_ref(), env)
                .map_err(|m| jail(format!("TEBAKO_JAIL: {m}")))?;
            tfs::trace::phase_mark(tfs::trace::PHASE_HANDOFF);
            Ok(BootOutcome {
                argv: v,
                layout: declaration,
                runtime_root: tree_boot
                    .as_ref()
                    .map(|t| t.env_root_string())
                    .unwrap_or_else(|| runtime_root.to_string()),
                on_runtime: None,
                entry_index: None,
                preload_shim_host: shim_host,
            })
        })();
        if result.is_err() {
            context().write().unwrap().unmount();
        }
        return result;
    }

    let result = (|| {
        let mut mounted: Vec<MountedMember> = Vec::new();
        let mount_open = tfs::trace::phase(tfs::trace::PHASE_MOUNT_OPEN);
        mount_env_image(env, runtime_root, &mut mounted)?;
        // The env image's pair-check runs post-mount, before any payload
        // or interpreter touch (spec 18 C3 — exit 78).
        let verify = tfs::trace::phase(tfs::trace::PHASE_VERIFY);
        let declaration = check_env_layout(env, baked_root, runtime_root)?;
        if let Some(token) = verify {
            token.finish();
        }
        // spec 03 §2.8's runtime-side layout grants: `role:` mounts
        // resolve against the env image's declared grants (the env
        // manifest is captured in `mounted` by now), the slice names
        // itself from its own image, and the grant's search_env extends.
        // Before any payload mounts: a role triple never reaches the
        // table unrewritten.
        crate::layout_grants::resolve(&mut h, &mounted, env, runtime_root)?;
        for spec in &h.images {
            mount_image(spec, &mut mounted, modes)?;
        }
        if let Some(token) = mount_open {
            token.finish();
        }
        let hardened_plan = apply_jail(env)?;
        // Declared resources land in the exec cache after the mounts and
        // the jail, before any handoff (spec 22 §4 class R — Rule R3
        // fails the boot by name).
        crate::materialize::extract(&h.images, env, runtime_root)?;
        // Windows Class L (spec 22 §2.1, phase W2): boot-materialize
        // every co-mounted image's declared library aliases (the app
        // payload's included), register the (name → host path) table
        // for the covered surface's `tebako_fs_dlalias2file` (the
        // patched dln.c route), and join the materialized dirs to the
        // PATH lead — BEFORE path_env::export prepends the §3.2 bin
        // dirs in front, so the exec surface's locked lead order stays
        // byte-stable (… launcher → bins → alias dirs → inherited).
        #[cfg(windows)]
        {
            let alias_boot = crate::alias::extract_from_captured(&mounted)?;
            crate::alias::register(&alias_boot);
            crate::alias::export_path(env, &alias_boot.dirs);
        }
        // The windows materialize tier (spec 17 §7): when the env
        // image's manifest grants `windows_boot: materialize`, every
        // mounted image extracts into the exec cache, the runtime root
        // rewires to the extracted env tree, the discovery surface below
        // points at the host dirs, and the entry resolves against them.
        // POSIX never engages.
        #[cfg(windows)]
        let tree_boot = crate::materialize::tree::boot_tier(&h.images, env, runtime_root)?;
        #[cfg(not(windows))]
        let tree_boot: Option<crate::materialize::tree::TreeBoot> = None;
        // spec 33 §1: discover the runtime-on-runtime composition from
        // the FIRST triple's mounted manifest (the depending runtime's
        // env image leads the triples at its declared mount). The
        // remaining triples — ordinarily the app payload — are the boot's
        // entry/spawn surface; the depending image itself is neither (its
        // own spawned edges stay its standalone-boot surface, unchanged).
        let on_runtime = crate::on_runtime::discover(&h.images, runtime_root)?;
        let app_images: &[ImageSpec] = if on_runtime.is_some() {
            h.images.get(1..).unwrap_or(&[])
        } else {
            &h.images[..]
        };
        // The mounts are established — publish the discovery surface
        // (spec 22 §6; v2-1/20), capture the spawned-runtime edges
        // (spec 30 §2 — the expose map the FFI planner and the §3
        // launcher tier read), arm the children (spec 22 §3), and wire
        // the dependency bins onto PATH (spec 22 §3.2 — the launcher
        // tier embeds the shim's materialized copy when one is
        // delivered, so injection runs first).
        let host_overrides = tree_boot
            .as_ref()
            .map(|t| t.mount_overrides())
            .unwrap_or_default();
        let mount_keys = export_mount_vars(&h.images, env, &host_overrides)?;
        crate::spawn::capture(app_images, env, runtime_root, mount_keys)?;
        let shim = tfs::trace::phase(tfs::trace::PHASE_SHIM);
        let shim_host = crate::injection::export(env, declaration.as_ref(), runtime_root)?;
        crate::path_env::export(&h.images, env, shim_host.as_deref(), &host_overrides)?;
        // The mounts exist, the jail is bound, and `TEBAKO_TFS_MOUNTS` is
        // published (both `export_mount_vars` above and the injection
        // export name the same set). The exe shape's own file-IO family
        // arms here when the binary carries it (spec 22 §3.6); the
        // interpreter has not run, so its first C-library read is already
        // routed. A runtime without the archive returns immediately.
        crate::exe_shape::arm();
        if let Some(token) = shim {
            token.finish();
        }
        // tebako#237 (spec 17 §7): the invoked program NAME rides the
        // handoff so the interpreter's $0/$PROGRAM_NAME names the
        // program the user ran, not the resolved in-VFS script path
        // (the Thor/CLI-UI class reads it). The bare-keyword dispatch
        // names its entry; the path form takes the basename (the gem
        // binstub convention). The ruby patch assigns it at boot; the
        // variable is read-once — payloads cannot flip it for children.
        if let Some(entry) = h.entry.as_deref() {
            let name = if entry.contains('/') || entry.contains('\\') {
                entry
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or(entry)
                    .to_string()
            } else {
                entry.to_string()
            };
            env.set_var("TEBAKO_PROGRAM_NAME", &name);
        }
        // spec 17 §2: the host package executable path, derived from the
        // handoff itself (never trusted from inherited env). Set for
        // pressed-package boots; blank for managed/bare-image boots so an
        // inherited value can never leak into a payload.
        let package_path = package_path_from_handoff(&h).unwrap_or_default();
        env.set_var("TEBAKO_PACKAGE_PATH", &package_path);
        let template: &[String] = on_runtime
            .as_ref()
            .map(|on| on.template.as_slice())
            .unwrap_or(&[]);
        let (rewritten, entry_index) = match h.entry.as_deref() {
            // No entry: the interpreter starts with its own args (the
            // bare `--tebako-image` invocation — the deploy-driver
            // smoke; v1 behavior).
            None => {
                let mut v = Vec::with_capacity(h.interpreter_args.len() + 1);
                if let Some(program) = argv.first() {
                    v.push(program.clone());
                }
                v.extend(h.interpreter_args.iter().cloned());
                (v, None)
            }
            // A bare name (never a path): the reserved `self` keyword is
            // dropped (the deploy self-check re-enters the interpreter
            // with its own args). Any OTHER bare name names an
            // entrypoint — on a runtime-on-runtime boot the DEPENDING
            // runtime's own declaration (spec 33 §3: the user-facing
            // commands are the depending runtime's; the owner's
            // entrypoints stay spawn-only), else the FIRST payload
            // image's own declaration (spec 32 §2: the spawned-payload
            // child leads its triples with the provider's image; spec 17
            // §1's bare-name rule), else the ENV image's
            // runtimeProvides (spec 30 §2 — the spawned-runtime child
            // boot). All compose the declaration's args_default — the
            // declaration is the single owner; the composition boot
            // composes the template FIRST (spec 33 §3).
            Some(keyword) if !keyword.contains('/') => {
                if keyword == "self" {
                    let mut v = Vec::with_capacity(h.user_args.len() + 1);
                    if let Some(program) = argv.first() {
                        v.push(program.clone());
                    }
                    v.extend(h.user_args.iter().cloned());
                    (v, None)
                } else {
                    let (resolved, defaults) = match &on_runtime {
                        Some(on) => crate::on_runtime::dep_entrypoint(keyword, on, &mounted)?,
                        None => match resolve_payload_entrypoint(keyword, &h.images, &mounted)? {
                            Some(pair) => pair,
                            None => resolve_runtime_entrypoint(keyword, runtime_root, &mounted)?,
                        },
                    };
                    let resolved = host_entry(&tree_boot, resolved, runtime_root);
                    let mut v =
                        Vec::with_capacity(h.user_args.len() + template.len() + defaults.len() + 2);
                    if let Some(program) = argv.first() {
                        v.push(program.clone());
                    }
                    v.extend(template.iter().cloned());
                    let index = v.len() + defaults.len();
                    v.extend(defaults);
                    v.push(resolved);
                    v.extend(h.user_args.iter().cloned());
                    (v, Some(index))
                }
            }
            Some(entry) => {
                // spec 33 §1's amendment: on a runtime-on-runtime boot
                // the entry resolves against the first NON-depending
                // mount (ordinarily the app payload), falling back to
                // the depending runtime's own mount on the self-boot
                // smoke form — and the entry-directed args_default come
                // from the depending runtime's manifest (the single
                // owner), never the app payload's.
                let (resolved, defaults) = match &on_runtime {
                    Some(on) => (
                        resolve_entry(&h, crate::on_runtime::entry_base(on, app_images), &mounted)?,
                        crate::on_runtime::dep_args_default(on, entry)?,
                    ),
                    None => (
                        resolve_entry(
                            &h,
                            h.images
                                .first()
                                .map(|i| i.mount.as_str())
                                .unwrap_or(runtime_root),
                            &mounted,
                        )?,
                        crate::wrapper::args_default(&h, runtime_root)?,
                    ),
                };
                let resolved = host_entry(&tree_boot, resolved, runtime_root);
                // spec 17 §1 / tebako#503: the entrypoint's declared
                // `args_default` composes between the interpreter and the
                // resolved entry — the runtime side is its single owner
                // (the shim appends it only in the zero-runtime case,
                // where no driver exists). The rewritten argv keeps the
                // interpreter's convention: argv[0] (the program name)
                // first, then the composition template when present
                // (spec 33 §3), then the defaults, then the resolved
                // entry as the script, then the user's args verbatim.
                // Dropping argv[0] makes the interpreter treat the entry
                // as its own name and the first user arg as the script.
                let mut v =
                    Vec::with_capacity(h.user_args.len() + template.len() + defaults.len() + 2);
                if let Some(program) = argv.first() {
                    v.push(program.clone());
                }
                v.extend(template.iter().cloned());
                let index = v.len() + defaults.len();
                v.extend(defaults);
                v.push(resolved);
                v.extend(h.user_args.iter().cloned());
                (v, Some(index))
            }
        };
        // tebako#737 (spec 03 §2.10): the packager-credential scrub at
        // boot's end — every non-contract TEBAKO_* variable blanks
        // unless the app payload's manifest declared it in env_pass.
        let pass = h
            .images
            .first()
            .map(|i| app_env_pass(&i.mount))
            .unwrap_or_default();
        scrub_packager_env(env, &pass);
        // spec 08 §2.3: the kernel-hardened tier arms LAST (see the plain
        // boot's arm) — the interpreter handoff inherits the sandbox.
        crate::hardened::apply(hardened_plan.as_ref(), env)
            .map_err(|m| jail(format!("TEBAKO_JAIL: {m}")))?;
        tfs::trace::phase_mark(tfs::trace::PHASE_HANDOFF);
        Ok(BootOutcome {
            argv: rewritten,
            layout: declaration,
            runtime_root: tree_boot
                .as_ref()
                .map(|t| t.env_root_string())
                .unwrap_or_else(|| runtime_root.to_string()),
            on_runtime: on_runtime
                .as_ref()
                .map(|on| crate::on_runtime::OnRuntimeMeta {
                    template_len: on.template.len(),
                    mount: on.mount.clone(),
                }),
            entry_index,
            preload_shim_host: shim_host,
        })
    })();
    if result.is_err() {
        // Never a partial mount (spec 17 §1): one bad slot aborts the
        // whole namespace.
        context().write().unwrap().unmount();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_floor_reads_the_declared_min_runtime() {
        // spec 03 §2.9 (tebako#666): the verdict keys off the declared
        // floor vs this driver's own tooling version.
        let yaml = |extra: &str| {
            format!(
                "identity:\n  schema_version: 1\n  kind: data\n  name: x\n  version: 1.0.0\n\
                 \x20 producer: {{tool: t, tool_version: \"1\"}}\n  created: now\n\
                 \x20 digest: {{tree_hash: \"sha256:{}\", blob_sha256: {}}}\n\
                 \x20 signing: {{state: unsigned}}\n  encryption: {{state: none}}\n\
                 provides:\n  mount_semantics: {{suggested: /usr/share/x}}\n  capabilities: {{exec: false, read: true}}\n{extra}",
                "0".repeat(64),
                "0".repeat(64),
            )
        };
        let no_floor = tpkg::PayloadManifest::from_yaml(&yaml("")).unwrap();
        assert!(stale_floor(&no_floor).is_none());
        let served =
            tpkg::PayloadManifest::from_yaml(&yaml("min_runtime_tebako: \"0.0.1\"\n")).unwrap();
        assert!(stale_floor(&served).is_none());
        let stale =
            tpkg::PayloadManifest::from_yaml(&yaml("min_runtime_tebako: \"9999.0.0\"\n")).unwrap();
        let (floor, have) = stale_floor(&stale).expect("a floor past this driver is stale");
        assert_eq!(floor, "9999.0.0");
        assert_eq!(have, DRIVER_TEBAKO_VERSION);
    }

    #[test]
    fn stale_floor_in_text_survives_a_manifest_this_reader_predates() {
        // tebako#666 proposal 3: the loose scan answers where the full
        // parse fails (a requires edge kind from a later schema_minor).
        let future = "identity:\n  schema_version: 1\n  kind: app\n  name: x\n  version: 1.0.0\n\
                      \x20 producer: {tool: t, tool_version: \"1\"}\n  created: now\n\
                      \x20 digest: {tree_hash: \"sha256:00\", blob_sha256: \"00\"}\n\
                      \x20 signing: {state: unsigned}\n  encryption: {state: none}\n\
                      min_runtime_tebako: \"9999.0.0\"\n\
                      provides:\n  entrypoints: []\n  capabilities: {exec: true, read: true}\n\
                      requires:\n  - kind: quantum\n    name: q\n    constraint: \">= 1\"\n";
        assert!(tpkg::PayloadManifest::from_yaml(future).is_err());
        assert_eq!(
            stale_floor_in_text(future),
            Some(("9999.0.0".to_string(), DRIVER_TEBAKO_VERSION))
        );
        // Below the floor or absent: no verdict — the caller keeps the
        // plain corrupt-manifest wording.
        let old = &future.replace("9999.0.0", "0.0.1");
        assert_eq!(stale_floor_in_text(old), None);
        assert_eq!(stale_floor_in_text("not: a manifest\n"), None);
    }

    #[test]
    fn schema_minor_skew_in_text_names_a_manifest_this_reader_predates() {
        // tebako#536: a manifest speaking a schema minor this driver
        // predates fails the parse (here: a requires edge kind from a
        // later minor) — the loose scan still names the skew.
        let future = "identity:\n  schema_version: 1\n  schema_minor: 99\n  kind: app\n  name: x\n  version: 1.0.0\n\
                      \x20 producer: {tool: t, tool_version: \"1\"}\n  created: now\n\
                      \x20 digest: {tree_hash: \"sha256:00\", blob_sha256: \"00\"}\n\
                      \x20 signing: {state: unsigned}\n  encryption: {state: none}\n\
                      provides:\n  entrypoints: []\n  capabilities: {exec: true, read: true}\n\
                      requires:\n  - kind: quantum\n    name: q\n    constraint: \">= 1\"\n";
        assert!(tpkg::PayloadManifest::from_yaml(future).is_err());
        assert_eq!(
            schema_minor_skew_in_text(future),
            Some((99, tpkg::PAYLOAD_SCHEMA_MINOR))
        );
        // A clean parse TOLERATES the newer minor (spec 18 §3: unknown
        // keys within the MAJOR change nothing a reader does) — the
        // verdict exists for the failure path only.
        let tolerable = format!(
            "identity:\n  schema_version: 1\n  schema_minor: 99\n  kind: data\n  name: x\n  version: 1.0.0\n\
             \x20 producer: {{tool: t, tool_version: \"1\"}}\n  created: now\n\
             \x20 digest: {{tree_hash: \"sha256:{}\", blob_sha256: {}}}\n\
             \x20 signing: {{state: unsigned}}\n  encryption: {{state: none}}\n\
             provides:\n  mount_semantics: {{suggested: /usr/share/x}}\n  capabilities: {{exec: false, read: true}}\n",
            "0".repeat(64),
            "0".repeat(64),
        );
        assert!(tpkg::PayloadManifest::from_yaml(&tolerable).is_ok());
        // At or below the spoken minor, undeclared, or non-integer: no
        // verdict — the caller keeps the plain corrupt-manifest wording.
        let spoken = &future.replace(
            "schema_minor: 99",
            &format!("schema_minor: {}", tpkg::PAYLOAD_SCHEMA_MINOR),
        );
        assert_eq!(schema_minor_skew_in_text(spoken), None);
        let undeclared = &future.replace("  schema_minor: 99\n", "");
        assert_eq!(schema_minor_skew_in_text(undeclared), None);
        let non_integer = &future.replace("schema_minor: 99", "schema_minor: soon");
        assert_eq!(schema_minor_skew_in_text(non_integer), None);
        assert_eq!(schema_minor_skew_in_text("not: a manifest\n"), None);
    }

    #[test]
    fn vfs_drive_reads_the_root_drive() {
        assert_eq!(vfs_drive("A:/t"), Some("A:"));
        assert_eq!(vfs_drive("a:/t"), Some("a:"));
        assert_eq!(vfs_drive("A:"), Some("A:"));
        assert_eq!(vfs_drive("/__tfs__"), None);
        assert_eq!(vfs_drive("//share/x"), None);
        assert_eq!(vfs_drive("1:/x"), None);
        assert_eq!(vfs_drive(""), None);
    }

    #[test]
    fn env_image_ref_splits_only_a_u32_tail() {
        // the plain bare form
        assert_eq!(env_image_ref("/cache/env.tfs"), ("/cache/env.tfs", None));
        // the slot form (spec 23 §13.1)
        assert_eq!(env_image_ref("/pkg/app.tpkg:2"), ("/pkg/app.tpkg", Some(2)));
        assert_eq!(env_image_ref("/pkg/app.tpkg:0"), ("/pkg/app.tpkg", Some(0)));
        // a windows drive colon never parses as a slot
        assert_eq!(
            env_image_ref("C:/cache/env.tfs"),
            ("C:/cache/env.tfs", None)
        );
        assert_eq!(
            env_image_ref("C:\\cache\\env.tfs"),
            ("C:\\cache\\env.tfs", None)
        );
        // …but a windows package path with a slot tail splits
        assert_eq!(
            env_image_ref("C:/pkg/app.tpkg:2"),
            ("C:/pkg/app.tpkg", Some(2))
        );
        // an empty path before the colon is no slot form
        assert_eq!(env_image_ref(":2"), (":2", None));
        // a trailing colon is no slot form
        assert_eq!(env_image_ref("/pkg/x:"), ("/pkg/x:", None));
        // a colon inside the name stays part of the path
        assert_eq!(env_image_ref("/p:with/img.tfs"), ("/p:with/img.tfs", None));
    }

    #[test]
    fn declared_mounts_qualify_onto_the_vfs_drive() {
        // The uniform namespace (spec 17 §1): the POSIX absolute
        // namespace presents on the runtime root's drive.
        assert_eq!(qualify_mount("/", "A:/t"), "A:/");
        assert_eq!(qualify_mount("/t", "A:/t"), "A:/t");
        assert_eq!(qualify_mount("/opt/x", "A:/t"), "A:/opt/x");
    }

    #[test]
    fn posix_roots_never_qualify() {
        assert_eq!(qualify_mount("/", "/__tfs__"), "/");
        assert_eq!(qualify_mount("/__tfs__", "/__tfs__"), "/__tfs__");
        assert_eq!(qualify_mount("/opt/x", "/__tfs__"), "/opt/x");
    }

    #[test]
    fn relative_mounts_are_never_qualified() {
        assert_eq!(qualify_mount("rel", "A:/t"), "rel");
        assert_eq!(qualify_mount("rel", "/__tfs__"), "rel");
    }

    struct MapEnv(std::cell::RefCell<std::collections::HashMap<String, String>>);

    impl Env for MapEnv {
        fn var(&self, key: &str) -> Option<String> {
            self.0.borrow().get(key).cloned()
        }
        fn set_var(&self, key: &str, value: &str) {
            self.0
                .borrow_mut()
                .insert(key.to_string(), value.to_string());
        }
        fn names_with_prefix(&self, prefix: &str) -> Vec<String> {
            self.0
                .borrow()
                .keys()
                .filter(|k| k.starts_with(prefix))
                .cloned()
                .collect()
        }
    }

    fn env_with(pairs: &[(&str, &str)]) -> MapEnv {
        MapEnv(std::cell::RefCell::new(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        ))
    }

    #[test]
    fn no_override_keeps_the_compiled_in_root() {
        assert_eq!(
            effective_root("/__tfs__", &env_with(&[])).unwrap(),
            "/__tfs__"
        );
        // An empty value is no override (the env_var filter).
        assert_eq!(
            effective_root("A:/t", &env_with(&[("TEBAKO_MOUNT_ROOT", "")])).unwrap(),
            "A:/t"
        );
    }

    #[test]
    fn a_well_formed_override_wins() {
        let env = env_with(&[("TEBAKO_MOUNT_ROOT", "/rt")]);
        assert_eq!(effective_root("/__tfs__", &env).unwrap(), "/rt");
        // The drive-qualified form (the windows spelling) is accepted and
        // its drive governs the qualification downstream.
        let env = env_with(&[("TEBAKO_MOUNT_ROOT", "B:/rt")]);
        assert_eq!(effective_root("A:/t", &env).unwrap(), "B:/rt");
    }

    #[test]
    fn a_malformed_override_is_a_named_error() {
        for bad in [
            "relative/x",
            "/",
            "A:/",
            "/trail/",
            "/has/../dot",
            "A:\\\\win",
        ] {
            let err =
                effective_root("/__tfs__", &env_with(&[("TEBAKO_MOUNT_ROOT", bad)])).unwrap_err();
            assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{bad}");
            assert!(err.message.contains("TEBAKO_MOUNT_ROOT"), "{bad}");
        }
    }

    #[test]
    fn mount_slug_is_mechanical_and_drive_neutral() {
        assert_eq!(mount_slug("/"), "ROOT");
        assert_eq!(mount_slug("A:/"), "ROOT");
        assert_eq!(mount_slug("/tools/inkscape"), "TOOLS_INKSCAPE");
        assert_eq!(mount_slug("A:/tools/inkscape"), "TOOLS_INKSCAPE");
        assert_eq!(mount_slug("/a-b/c.d"), "A_B_C_D");
        assert_eq!(mount_slug("/x/"), "X");
        assert_eq!(mount_slug("rel"), "REL");
    }

    fn image_spec(mount: &str) -> ImageSpec {
        ImageSpec {
            source: ImageSource::File(std::path::PathBuf::from("/x/img.tfs"), SlotRef::Whole),
            mount: mount.to_string(),
        }
    }

    #[test]
    fn mount_vars_export_per_image_with_the_physical_value() {
        let env = env_with(&[]);
        export_mount_vars(&[image_spec("/"), image_spec("/tools/jdk")], &env, &[]).unwrap();
        let m = env.0.borrow();
        // The root mount exports nothing — TEBAKO_MOUNT_ROOT is the
        // spec-17 mount-root override, never a discovery var.
        assert!(!m.contains_key("TEBAKO_MOUNT_ROOT"));
        assert_eq!(
            m.get("TEBAKO_MOUNT_TOOLS_JDK").map(String::as_str),
            Some("/tools/jdk")
        );
    }

    #[test]
    fn union_members_at_one_point_share_one_var() {
        let env = env_with(&[]);
        export_mount_vars(&[image_spec("/opt/x"), image_spec("/opt/x")], &env, &[]).unwrap();
        assert_eq!(
            env.0.borrow().get("TEBAKO_MOUNT_OPT_X").map(String::as_str),
            Some("/opt/x")
        );
    }

    #[test]
    fn two_different_points_slugging_alike_is_a_named_error() {
        let env = env_with(&[]);
        let err =
            export_mount_vars(&[image_spec("/a-b"), image_spec("/a/b")], &env, &[]).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST);
        assert!(err.message.contains("TEBAKO_MOUNT_A_B"), "{}", err.message);
        assert!(err.message.contains("/a-b"), "{}", err.message);
        assert!(err.message.contains("/a/b"), "{}", err.message);
    }

    #[test]
    fn the_materialize_tiers_overrides_point_at_host_dirs() {
        // spec 17 §7: under the windows materialize tier the discovery
        // vars name the extracted HOST dirs, never the VFS points; a
        // mount without an override keeps its physical point.
        let env = env_with(&[]);
        let overrides = vec![(
            "/tools/jdk".to_string(),
            "C:/cache/trees/abc123".to_string(),
        )];
        export_mount_vars(
            &[
                image_spec("/"),
                image_spec("/tools/jdk"),
                image_spec("/data"),
            ],
            &env,
            &overrides,
        )
        .unwrap();
        let m = env.0.borrow();
        assert_eq!(
            m.get("TEBAKO_MOUNT_TOOLS_JDK").map(String::as_str),
            Some("C:/cache/trees/abc123")
        );
        assert_eq!(
            m.get("TEBAKO_MOUNT_DATA").map(String::as_str),
            Some("/data")
        );
        assert!(!m.contains_key("TEBAKO_MOUNT_ROOT"));
    }

    #[cfg(unix)]
    #[test]
    fn widen_with_exec_cache_appends_and_reexports_grant() {
        let env = env_with(&[
            ("TEBAKO_JAIL", "deny;/work:/work:rw"),
            ("TEBAKO_EXEC_CACHE", "/tmp/tebako-exec-abc"),
        ]);
        let widened = widen_with_exec_cache(&env, "deny;/work:/work:rw");
        assert_eq!(
            widened,
            "deny;/work:/work:rw;/tmp/tebako-exec-abc:/tmp/tebako-exec-abc:rw"
        );
        assert_eq!(
            env.0.borrow().get("TEBAKO_JAIL").map(String::as_str),
            Some("deny;/work:/work:rw;/tmp/tebako-exec-abc:/tmp/tebako-exec-abc:rw")
        );
    }

    #[cfg(unix)]
    #[test]
    fn widen_with_exec_cache_is_idempotent_and_skips_covered_spec() {
        let env = env_with(&[("TEBAKO_EXEC_CACHE", "/tmp/tebako-exec-abc")]);
        let already = "deny;/work:/work:rw;/tmp/tebako-exec-abc:/tmp/tebako-exec-abc:rw";
        assert_eq!(widen_with_exec_cache(&env, already), already);
        let parent = "deny;/tmp:/tmp:rw";
        assert_eq!(widen_with_exec_cache(&env, parent), parent);
        assert!(!env.0.borrow().contains_key("TEBAKO_JAIL"));
    }

    #[cfg(unix)]
    #[test]
    fn widen_with_exec_cache_is_noop_when_unset_or_empty() {
        let unset = env_with(&[]);
        assert_eq!(widen_with_exec_cache(&unset, "deny"), "deny");
        let empty = env_with(&[("TEBAKO_EXEC_CACHE", "   ")]);
        assert_eq!(widen_with_exec_cache(&empty, "deny"), "deny");
    }
}

#[cfg(test)]
mod package_path_tests {
    use super::strip_windows_verbatim;

    #[test]
    fn windows_verbatim_drive_paths_return_the_ordinary_spelling() {
        assert_eq!(
            strip_windows_verbatim(r"\\?\C:\Program Files\SlovoKlad\slovoklad.exe"),
            r"C:\Program Files\SlovoKlad\slovoklad.exe"
        );
        assert_eq!(
            strip_windows_verbatim(r"C:\Apps\app.exe"),
            r"C:\Apps\app.exe"
        );
    }

    #[test]
    fn windows_verbatim_unc_paths_return_the_share_spelling() {
        assert_eq!(
            strip_windows_verbatim(r"\\?\UNC\server\share\slovoklad.exe"),
            r"\\server\share\slovoklad.exe"
        );
    }

    #[test]
    fn non_drive_verbatim_paths_are_preserved() {
        assert_eq!(
            strip_windows_verbatim(r"\\?\Volume{abc}\app.exe"),
            r"\\?\Volume{abc}\app.exe"
        );
    }
}
