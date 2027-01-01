//! Host-access policy (spec 08 — jails).
//!
//! The TFS ABI mediates memfs paths; a path no mount claims is handed back
//! to the consumer with ENOENT, and the consumer falls through to the host
//! filesystem — today unrestricted. The host policy is the gate on that
//! fall-through: every host-passthrough path decision in the context
//! (open/stat/opendir/dlmap2file, extract_all's destination, and the
//! mount-family's image read) consults it. Denied paths fail EACCES, writes
//! against a read-only grant fail EROFS, and allowed paths keep today's
//! answer (ENOENT = "not ours, pass through"), so bootstrap, the runtime
//! driver, `tebako run` and `tfs` enforce identically with no per-app work.
//!
//! Docker `-v` semantics: the namespace default is open, deny, or record
//! (spec 23 §8: record allows everything and journals each access — the
//! "perm all and monitor" mode); mounts
//! are (host dir, virtual point, ro|rw) grants matched by longest host
//! prefix on path-component boundaries; argument files are allowed for
//! reading even under deny; and the fixed device-node set (spec 08 §1's
//! deny-rule amendment, tebako#1128 — `/dev/null` and its siblings on
//! POSIX, `NUL` on windows) is allowed for reading AND writing under
//! every policy, because the grammar governs host content and a kernel
//! device is not content. Host paths are realpath-canonicalized at bind
//! time and RE-CANONICALIZED on every check, so a symlink swapped in after
//! the policy was installed resolves to its target and escapes fail.
//!
//! The policy is about HOST paths only; memfs mounts are unaffected. It is
//! process state, not namespace state: `unmount()` does not reset it
//! (fail-closed), and installing a new policy replaces the old one — the
//! caller (bootstrap / `tebako run`) is the policy owner. Payloads with raw
//! C-ABI access are outside this threat model: native code can always
//! syscall the host directly; the jail covers IO routed through TFS.
//!
//! Pure safe Rust; errno values are the crate's error convention.

use std::fmt;
use std::path::{Component, Path, PathBuf};

/// Socket address families for the air-gap socket gate. `libc` exports
/// these on Unix only — Windows and the WASI targets spell their own values
/// (Windows `AF_INET`/`AF_INET6` = 2/23; WASI `AF_INET`/`AF_INET6` = 1/2).
mod af {
    #[cfg(not(any(windows, target_family = "wasm")))]
    pub(crate) const INET: i32 = libc::AF_INET;
    #[cfg(not(any(windows, target_family = "wasm")))]
    pub(crate) const INET6: i32 = libc::AF_INET6;
    #[cfg(not(any(windows, target_family = "wasm")))]
    #[allow(dead_code)]
    pub(crate) const UNIX: i32 = libc::AF_UNIX;

    #[cfg(windows)]
    pub(crate) const INET: i32 = 2;
    #[cfg(windows)]
    pub(crate) const INET6: i32 = 23;
    #[cfg(windows)]
    #[allow(dead_code)]
    pub(crate) const UNIX: i32 = 1;

    #[cfg(all(target_family = "wasm", not(windows)))]
    pub(crate) const INET: i32 = 1;
    #[cfg(all(target_family = "wasm", not(windows)))]
    pub(crate) const INET6: i32 = 2;
    #[cfg(all(target_family = "wasm", not(windows)))]
    #[allow(dead_code)]
    pub(crate) const UNIX: i32 = 1;
}

#[allow(unused_imports)]
pub(crate) use af::{INET as AF_INET, INET6 as AF_INET6, UNIX as AF_UNIX};

/// Access mode: a mount's grant bit, and the level an IO route requests.
///
/// A request is satisfiable when the grant is at least as wide: `Ro` asks
/// read, `Rw` asks write (requires an `Rw` grant; against an `Ro` grant the
/// answer is EROFS). The C ABI maps this as 0 = ro, 1 = rw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostAccess {
    /// Read-only.
    Ro,
    /// Read-write.
    Rw,
}

/// The namespace default of a host policy (spec 08 §1, spec 23 §8).
///
/// `Open` is today's pass-through; `Deny` refuses every host path no grant
/// covers; `Record` allows everything AND journals each host access
/// (`event=jail-allow`) — the "perm all and monitor" mode whose journal the
/// `tfs needs` generator turns into a draft `needs:` block. Record carries
/// no grants: mounts and argument files are inert under it, so parsing or
/// binding one with either is a named error (MECE — configuration is never
/// silently inert).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyDefault {
    /// Open pass-through (today's behavior).
    Open,
    /// Deny every host path not covered by a grant or an argument file.
    Deny,
    /// Allow everything, journal every access (spec 23 §8).
    Record,
}

/// One host-mount grant, as bound (host side already canonicalized).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostMount {
    /// Host directory, realpath-canonicalized at bind time.
    pub host: PathBuf,
    /// Virtual mount point the host dir is exposed at (e.g. "/work").
    /// Carried for the dispatch layer (spec 07) and the future
    /// HostDirBackend; enforcement here matches on `host` prefixes.
    pub mount: String,
    /// Grant bit.
    pub access: HostAccess,
}

/// Bind-time form of a [`HostMount`] (host side not yet canonicalized).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostMountSpec {
    /// Host directory as handed in (may contain `.`/`..`/symlinks).
    pub host: PathBuf,
    /// Virtual mount point; must be absolute (EINVAL otherwise).
    pub mount: String,
    /// Grant bit.
    pub access: HostAccess,
}

/// One outbound-peer grant (spec 08 §1's `net:` directive — the network
/// axis): a DNS name or IPv4 literal, optionally pinned to one port.
///
/// The host is lowercased at parse (DNS names are case-insensitive) and
/// carries no `:` — the port separator — so an IPv6 LITERAL is not
/// spellable in the v1 grammar. A v6 peer is still grantable BY NAME:
/// the preload's resolver observation maps the numeric peer back to the
/// granted name. Ports are 1..=65535; `None` means any port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetGrant {
    /// DNS name or IPv4 literal, lowercased.
    pub host: String,
    /// The one granted port; `None` = any port.
    pub port: Option<u16>,
}

impl NetGrant {
    /// Parse a `net:` directive's payload: `host` or `host:port`. The
    /// message text is the caller's to dress (tpkg mirrors this grammar
    /// token-for-token — one grammar, one message set).
    pub fn parse(text: &str) -> Result<Self, String> {
        let (host, port) = match text.rsplit_once(':') {
            // host:port — the port must be ALL digits (a trailing
            // non-digit means the token was never host:port).
            Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
                let port: u16 = p
                    .parse()
                    .ok()
                    .filter(|p| *p > 0)
                    .ok_or_else(|| format!("net grant port {p:?} is out of range"))?;
                (h, Some(port))
            }
            Some((h, p)) if !h.contains(':') => {
                return if p.is_empty() {
                    Err(format!("empty port in net grant {text:?}"))
                } else {
                    Err(format!("net grant port {p:?} is not a number"))
                };
            }
            Some(_) => {
                return Err(format!(
                    "net grant {text:?} carries too many separators (an IPv6 literal is not spellable — grant the name)"
                ));
            }
            None => (text, None),
        };
        if host.is_empty() {
            return Err(format!("empty host in net grant {text:?}"));
        }
        if host.bytes().any(|b| b == b';' || b == b':') {
            return Err(format!("net grant host {host:?} carries a separator"));
        }
        Ok(NetGrant {
            host: host.to_lowercase(),
            port,
        })
    }

    /// True when this grant covers (host, port) — the host matches (the
    /// candidate is lowercased by the caller) and the grant's port is
    /// open-ended or equal.
    pub fn covers(&self, host: &str, port: u16) -> bool {
        self.host == host && self.port.is_none_or(|p| p == port)
    }

    /// The env-grammar spelling (`net:` prefix NOT included).
    pub fn to_spec(&self) -> String {
        match self.port {
            Some(p) => format!("{}:{p}", self.host),
            None => self.host.clone(),
        }
    }
}

/// The platform floor (spec 08 §2.1): the read-only grants every bound
/// deny policy gains — the platform surface a spawned interpreter or
/// runtime physically cannot boot without. On macOS the JVM's
/// locale/framework init reads under these trees and a scratch-only jail
/// crashed it with a SIGSEGV at `getMacOSXLocale` — never a named error
/// (spec 22 phase-E dogfood, 2026-08-13). On windows the loader's DLL
/// root, the 32-bit view, and the font tree are the corresponding
/// surface. The list is evidence-driven: a path joins it only with a
/// proven platform-process consumer, which is why the unix floor beyond
/// macOS is empty until a leg proves one.
///
/// Also the needs generator's exclusion input (spec 23 §8): a manifest
/// never claims floor paths — they are the platform's, granted implicitly.
#[cfg(target_os = "macos")]
pub fn platform_floor() -> Vec<PathBuf> {
    ["/usr", "/System", "/Library"]
        .iter()
        .map(PathBuf::from)
        .collect()
}

/// The platform floor on unix beyond macOS: empty (see the macOS variant).
#[cfg(all(unix, not(target_os = "macos")))]
pub fn platform_floor() -> Vec<PathBuf> {
    Vec::new()
}

/// The platform floor under WASI: EMPTY BY CONSTRUCTION — the preopened
/// directories are the entire host world a guest can name; there is no
/// platform surface to grant back (spike probe arm).
#[cfg(target_os = "wasi")]
pub fn platform_floor() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(target_os = "windows")]
pub fn platform_floor() -> Vec<PathBuf> {
    // %SystemRoot% (C:\Windows virtually everywhere): System32 is the
    // loader's DLL root (no process resolves its imports without it),
    // SysWOW64 the 32-bit view for 32-bit children, Fonts the GDI tree
    // GUI runtimes enumerate (the JVM's AWT init).
    let root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    ["System32", "SysWOW64", "Fonts"]
        .iter()
        .map(|sub| root.join(sub))
        .collect()
}

/// The VFS-side spelling a floor mount carries (the mount point is
/// informational — enforcement matches host prefixes): identity on unix,
/// the drive-qualified forward-slash form on windows (`C:/Windows/…`,
/// the driver's `X:/…` convention), so a serialized policy stays inside
/// the `host:mount:ro|rw` grammar (a windows `C:\…` mount would break
/// the right-split parse; floor entries therefore never ride
/// `to_env_spec` — every bind re-derives them).
#[cfg(any(unix, target_os = "wasi"))]
fn floor_mount_point(host: &Path) -> String {
    host.to_string_lossy().into_owned()
}

#[cfg(target_os = "windows")]
fn floor_mount_point(host: &Path) -> String {
    let s = host.to_string_lossy().replace('\\', "/");
    s.strip_prefix("//?/").unwrap_or(&s).to_string()
}

/// The device-node exemption set (spec 08 §1's deny-rule amendment,
/// tebako#1128). The jail grammar governs host filesystem CONTENT;
/// device files are process-essential kernel devices, not host content —
/// no secret leaks through them and no payload widens its reach by
/// opening them — so the fixed set is always permitted read+write
/// regardless of the bound policy, and no grant narrows it. POSIX:
/// exactly `/dev/null`, `/dev/zero`, `/dev/random`, `/dev/urandom`;
/// windows: the `NUL` DOS device in its bare and device-namespace
/// spellings. Like the floor, the set amends only with a proven
/// platform-process consumer, never by anticipation. Also the needs
/// generator's exclusion input (spec 23 §8): a manifest never claims a
/// device node — it is the platform's, granted implicitly.
#[cfg(unix)]
pub fn device_nodes() -> &'static [&'static str] {
    &["/dev/null", "/dev/zero", "/dev/random", "/dev/urandom"]
}

/// The device-node exemption set under WASI: empty — the capability model
/// names no device files, and the preopens are the entire host surface.
#[cfg(target_os = "wasi")]
pub fn device_nodes() -> &'static [&'static str] {
    &[]
}

/// The device-node exemption set on windows (see the unix variant).
#[cfg(target_os = "windows")]
pub fn device_nodes() -> &'static [&'static str] {
    &["NUL", r"\\.\NUL", r"\\?\NUL"]
}

/// True when the path names a member of the device-node exemption set
/// (spec 08 §1, tebako#1128). `canon` is the check-time canonical form
/// (the as-spelled path re-validated through realpath — the same input
/// the grants judge); `raw` is the path as handed in, for the windows
/// spellings canonicalization cannot produce. The match is EXACT, never
/// a prefix: a lookalike (`/dev/nullify`) and every other device node
/// (`/dev/sda`) fall to the policy's verdict.
#[cfg(unix)]
fn device_node_exempt(_raw: &Path, canon: &Path) -> bool {
    device_nodes().iter().any(|node| canon.as_os_str() == *node)
}

/// No device node is exempt under WASI (the set is empty).
#[cfg(target_os = "wasi")]
fn device_node_exempt(_raw: &Path, _canon: &Path) -> bool {
    false
}

/// The windows match: the bare `NUL` name and its device-namespace
/// spellings, case-insensitive (the DOS device names are).
#[cfg(target_os = "windows")]
fn device_node_exempt(raw: &Path, canon: &Path) -> bool {
    let matches = |p: &Path| {
        let s = p.to_string_lossy().replace('/', "\\");
        device_nodes()
            .iter()
            .any(|node| s.eq_ignore_ascii_case(node))
    };
    matches(raw) || matches(canon)
}

/// The host-access policy of a process (spec 08 §1).
///
/// The default is `open` with no mounts and no argument files — byte-for
/// byte today's behavior, so consumers that never install a policy see zero
/// change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPolicy {
    default: PolicyDefault,
    mounts: Vec<HostMount>,
    /// The platform floor (spec 08 §2.1), bound alongside `mounts` under
    /// the deny default. Kept separate so `to_env_spec` serializes the
    /// AUTHORED policy only — the floor is re-derived at every bind
    /// (supersede makes that idempotent) and never travels the
    /// `host:mount:ro|rw` grammar its windows spellings would break.
    floor_mounts: Vec<HostMount>,
    /// The mount-sidecar family (spec 08 §1a's amendment, tebako#1196):
    /// one rw mount per mounted image's entry dir (the lazy seal's
    /// staged blocks, the `<img>.seal.part` assembly, and the
    /// descriptor's tmp+rename commit all land there — a
    /// constructor-installed policy would otherwise deny them and kill
    /// the boot with `LazyStoreIo: read <img>.lazy.json: Operation not
    /// permitted`, the darwin dogfood's shape on v0.17.20), with the
    /// trust-anchor family read-ONLY by longest prefix
    /// (`<img>.sha256`, `.origin`, `.blksum.json`, `.asc`,
    /// `.manifest.json`) so the store's integrity chain stays
    /// unforgeable by the payload. Derived at every bind call site from
    /// the ctx's own mount table via [`Self::with_image_sources`],
    /// never authored, never serialized — like the floor.
    sidecar_mounts: Vec<HostMount>,
    arg_files: Vec<PathBuf>,
    /// The ancestor traverse set (spec 08 §2.1): the strict ancestors of
    /// every bound grant (mounts + floor + argument files), checkable as
    /// EXACT-path reads — never prefix, never write. Canonicalization
    /// walks are universal (the JVM reads its cwd and each ancestor at VM
    /// init; without the traverse grant the factory's jailed_exec leg
    /// died with "Could not determine current working directory", PR #95
    /// macOS, 2026-08-14 — and again under the `deny:arg` profile whose
    /// file grants missed the derivation, 2026-10-08).
    /// Derived at bind, never authored, never serialized.
    traverse: Vec<PathBuf>,
    /// The network axis's outbound-peer grants (spec 08 §1's `net:`
    /// directives). Nothing to canonicalize — grants name DNS hosts or
    /// IPv4 literals, matched case-insensitively at check time.
    net_grants: Vec<NetGrant>,
    /// The enforced air-gap mode (tebako#1397): denies EVERY network
    /// operation regardless of the default or any grant — `net_check`
    /// and `socket_check` answer EPERM, and the policy is never
    /// "never denies" (the journal must be open to record the refusal).
    airgap: bool,
    /// Who installed the policy (`manifest`, `user`, `manifest+user`,
    /// `TEBAKO_JAIL`, …), recorded in the audit journal on every denial
    /// (spec 08 §2: violations are logged with path + syscall class).
    source: String,
}

impl Default for HostPolicy {
    /// The initial policy is OPEN (today's behavior), never deny.
    fn default() -> Self {
        Self::open()
    }
}

impl HostPolicy {
    /// The open policy (today's behavior; the context's initial state).
    pub const fn open() -> Self {
        HostPolicy {
            default: PolicyDefault::Open,
            mounts: Vec::new(),
            floor_mounts: Vec::new(),
            sidecar_mounts: Vec::new(),
            arg_files: Vec::new(),
            traverse: Vec::new(),
            net_grants: Vec::new(),
            airgap: false,
            source: String::new(),
        }
    }

    /// Record who installed the policy (the audit-journal `source=` field,
    /// spec 08 §2): the bootstrap/dispatch surfaces label the composition
    /// (`manifest`, `user`, `manifest+user`), direct installers name their
    /// channel (`TEBAKO_JAIL`, `tebako_fs_host_policy`, …).
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = source.into();
        self
    }

    /// Select the enforced air-gap mode (tebako#1397): deny every network
    /// operation regardless of the default or any grant. A policy that
    /// combines airgap with net grants is refused at `JailSpec::parse`
    /// (never a silent partial policy); this builder is the engine-side
    /// switch for a spec the caller already validated.
    pub fn with_airgap(mut self, airgap: bool) -> Self {
        self.airgap = airgap;
        if airgap {
            self.net_grants.clear();
        }
        self
    }

    /// Whether the enforced air-gap mode is bound.
    pub fn is_airgap(&self) -> bool {
        self.airgap
    }

    /// Gate one socket-creation attempt (the air-gap mode's surface,
    /// tebako#1397): under airgap every network family (AF_INET,
    /// AF_INET6, AF_PACKET) is refused with EPERM before the kernel
    /// creates the socket; AF_UNIX and other local families pass (the fs
    /// axis's territory). Non-airgap policies always pass (the existing
    /// connect/sendto/sendmsg judgment is unchanged).
    pub fn socket_check(&self, domain: i32) -> Result<(), i32> {
        if !self.airgap {
            return Ok(());
        }
        #[allow(unused_mut)]
        let mut denied = domain == AF_INET || domain == AF_INET6;
        #[cfg(target_os = "linux")]
        {
            denied = denied || domain == libc::AF_PACKET;
        }
        if denied {
            Err(libc::EPERM)
        } else {
            Ok(())
        }
    }

    /// The installer's label (empty when never attributed).
    pub fn source(&self) -> &str {
        &self.source
    }

    /// True when this policy can never deny anything AND has nothing to
    /// journal (open default with no mounts — argument files only ever
    /// ALLOW). Installers skip opening the audit journal for it: there
    /// would never be a line to write. The record policy is NOT
    /// never-denies: it allows everything but journals every allow, so
    /// installers MUST open the journal for it.
    pub fn never_denies(&self) -> bool {
        self.default == PolicyDefault::Open && self.mounts.is_empty() && !self.airgap
    }

    /// True for the record policy (spec 23 §8): allow-all + audit. The
    /// context journals every allowed host access under it.
    pub fn is_record(&self) -> bool {
        self.default == PolicyDefault::Record
    }

    /// True when an uncovered host path's access is an event this policy
    /// must see. A deny default decides whether the host may answer at
    /// all; a record default writes the line that says it did; an open
    /// default's grants only ever ALLOW, so nothing needs consulting.
    ///
    /// This is the predicate a consumer's IO shim asks before it decides
    /// to bypass the router for a path no mount covers: coverage alone is
    /// a namespace test, and a namespace test cannot enforce a policy
    /// (tebako#917 — an uncovered read went straight to the kernel).
    pub fn guards_uncovered(&self) -> bool {
        self.default != PolicyDefault::Open || self.airgap
    }

    /// True when this policy is TRIVIALLY OPEN: the open default with no
    /// mounts and no argument files — nothing enforced, nothing authored
    /// (the context's initial state; argument files only ever ALLOW, but
    /// an authored policy is never trivial). Net grants are inert under
    /// the open default (`net_check` allows every peer), so they do not
    /// count against triviality.
    ///
    /// This is the windows spawn boundary's predicate (spec 08 §5,
    /// tebako#1021): with no injection tier to carry the policy into a
    /// spawned host child, an unplanned spawn is permitted only while the
    /// bound policy is trivially open.
    pub fn trivially_open(&self) -> bool {
        self.default == PolicyDefault::Open
            && self.mounts.is_empty()
            && self.arg_files.is_empty()
            && !self.airgap
    }

    /// Bind a policy: canonicalize every host path (mount sources and
    /// argument files) NOW, so later checks compare canonical forms.
    ///
    /// Under the deny default the platform floor (spec 08 §2.1,
    /// [`platform_floor`]) binds alongside as read-only grants: an
    /// authored mount covering a floor path (same or ancestor prefix)
    /// supersedes the floor entry — the floor never narrows what the
    /// author allowed — and a floor path absent on this host is skipped
    /// silently (it is a courtesy surface, not an authored request whose
    /// absence must fail the bind). Under `open` the floor grants
    /// nothing the default does not already allow, and under `record`
    /// everything is allowed anyway, so neither binds it (`never_denies`
    /// keeps its exact meaning). Floor mounts are NOT serialized by
    /// [`to_env_spec`](Self::to_env_spec): they are re-derived at every
    /// bind (supersede makes that idempotent) and their windows spellings
    /// would break the env grammar.
    ///
    /// Record carries no grants (spec 23 §8): binding `Record` with any
    /// mount or argument file fails EINVAL — inert configuration is a
    /// named error, never silently ignored.
    ///
    /// Errors: EINVAL for a non-absolute virtual mount point or a record
    /// policy with grants; the canonicalization errno (ENOENT for a
    /// missing mount source or argument file, ENOTDIR/ELOOP/… as
    /// reported) otherwise.
    pub fn bind(
        default: PolicyDefault,
        mounts: Vec<HostMountSpec>,
        arg_files: Vec<PathBuf>,
        net_grants: Vec<NetGrant>,
    ) -> Result<Self, i32> {
        if default == PolicyDefault::Record
            && (!mounts.is_empty() || !arg_files.is_empty() || !net_grants.is_empty())
        {
            return Err(libc::EINVAL);
        }
        let mut bound_mounts = Vec::with_capacity(mounts.len());
        for spec in mounts {
            if !spec.mount.starts_with('/') {
                return Err(libc::EINVAL);
            }
            let host = canonicalize(&spec.host)?;
            bound_mounts.push(HostMount {
                host,
                mount: spec.mount,
                access: spec.access,
            });
        }
        let mut floor_mounts = Vec::new();
        if default == PolicyDefault::Deny {
            'floor: for path in platform_floor() {
                // Best-effort canonicalize FIRST so the supersede check
                // below compares canonical with canonical (a symlinked
                // operator grant covers its canonical floor twin).
                let Ok(floor) = canonicalize(&path) else {
                    continue;
                };
                for m in &bound_mounts {
                    if m.host == floor || floor.starts_with(&m.host) {
                        continue 'floor;
                    }
                }
                floor_mounts.push(HostMount {
                    mount: floor_mount_point(&floor),
                    host: floor,
                    access: HostAccess::Ro,
                });
            }
        }
        let mut bound_files = Vec::with_capacity(arg_files.len());
        for f in &arg_files {
            bound_files.push(canonicalize(f)?);
        }
        // The ancestor traverse set (spec 08 §2.1): every strict ancestor
        // of every bound grant — authored mounts, the floor, AND the
        // argument files (a granted file you cannot stat your way to is
        // unusable: the JVM's cwd walk dies on the denied chain) — is
        // readable as an EXACT path: never prefix (no sideways exposure),
        // never write. Derived at bind, never authored, never serialized.
        let mut traverse: Vec<PathBuf> = Vec::new();
        for path in bound_mounts
            .iter()
            .map(|m| &m.host)
            .chain(floor_mounts.iter().map(|m| &m.host))
            .chain(bound_files.iter())
        {
            let mut anc = path.as_path();
            while let Some(parent) = anc.parent() {
                if !traverse.iter().any(|t| t == parent) {
                    traverse.push(parent.to_path_buf());
                }
                anc = parent;
            }
        }
        Ok(HostPolicy {
            default,
            mounts: bound_mounts,
            floor_mounts,
            sidecar_mounts: Vec::new(),
            arg_files: bound_files,
            traverse,
            net_grants,
            airgap: false,
            source: String::new(),
        })
    }

    /// The mount-sidecar family (spec 08 §1a's amendment, tebako#1196):
    /// grant the mounted images' seal machinery under the deny default.
    /// For each mounted image's backing path the family binds: the image's
    /// entry dir read-WRITE (the lazy seal's staged blocks, the
    /// `<img>.seal.part` assembly, and the descriptor's tmp+rename commit
    /// all land there — a constructor-installed policy would otherwise
    /// deny them and kill the boot with `LazyStoreIo: read
    /// <img>.lazy.json: Operation not permitted`, the darwin dogfood's
    /// shape on v0.17.20), and the trust-anchor family read-ONLY by
    /// longest prefix (`<img>.sha256`, `.origin`, `.blksum.json`, `.asc`,
    /// `.manifest.json`) so the store's integrity chain stays unforgeable
    /// by the payload: the anchors verify, and their rewrite is EROFS.
    /// The payload's own lazy reads ride the ctx backend, not interposed
    /// opens — this grant is the driver's seal machinery, not payload
    /// content. The floor's discipline exactly: derived at every bind
    /// call site from the ctx's own mount table, never serialized,
    /// supersede-aware (an authored mount covering a sidecar path wins),
    /// and the entry dirs' ancestors join the traverse set. A no-op under
    /// `open` (the default already allows) and `record` (never denies).
    pub fn with_image_sources(mut self, sources: &[PathBuf]) -> Self {
        if self.default != PolicyDefault::Deny {
            return self;
        }
        for source in sources {
            let source = canonicalize_lenient(source);
            let Some(dir) = source.parent().map(|p| p.to_path_buf()) else {
                continue;
            };
            if !self
                .mounts
                .iter()
                .any(|m| dir == m.host || dir.starts_with(&m.host))
            {
                self.sidecar_mounts.push(HostMount {
                    mount: floor_mount_point(&dir),
                    host: dir.clone(),
                    access: HostAccess::Rw,
                });
                let mut anc = dir.as_path();
                while let Some(parent) = anc.parent() {
                    if !self.traverse.iter().any(|t| t == parent) {
                        self.traverse.push(parent.to_path_buf());
                    }
                    anc = parent;
                }
            }
            let base = source
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if base.is_empty() {
                continue;
            }
            // The anchor family stays read-only: the store's integrity
            // chain (the image digest, the origin marker, the block
            // manifest, the signature, the pair-check manifest) must be
            // unforgeable by the payload — the rewrite is EROFS by
            // longest prefix even though the entry dir is writable for
            // the seal's staging. The supersede consults AUTHORED mounts
            // only: the sidecar's own dir mount never skips an anchor
            // (the ro anchor is meant to override it).
            for suffix in ["sha256", "origin", "blksum.json", "asc", "manifest.json"] {
                let anchor = dir.join(format!("{base}.{suffix}"));
                if self
                    .mounts
                    .iter()
                    .any(|m| anchor == m.host || anchor.starts_with(&m.host))
                {
                    continue;
                }
                self.sidecar_mounts.push(HostMount {
                    mount: floor_mount_point(&anchor),
                    host: anchor,
                    access: HostAccess::Ro,
                });
            }
        }
        self
    }

    /// The operator store grant (tebako#1221): the driver's own
    /// config/store resolution reads under `$TEBAKO_HOME` are its internal
    /// operations, not payload host reads — the jail governs the payload's
    /// host reads, never the driver's own. Under the deny default the
    /// operator's declared CAs (`<home>/trust/ca/*.pem`, public keys and
    /// certificates, never credentials) must stay readable for the boot's
    /// trust-bundle merge, or `trust_store_pems` fails closed with
    /// `cannot read the CA trust store …: Operation not permitted` — the
    /// metanorma dogfood's tight-jail shape on v0.17.21 (the read past the
    /// sidecar-fixed lazy descriptor, tebako#1196). `config.yaml` is NOT
    /// granted here: it is credential-bearing and stays denied by design
    /// (the quota channel is the deliberate answer). Derived at every bind
    /// call site from the ctx's own home, never serialized, supersede-aware
    /// (an authored mount covering the store wins), and the store's
    /// ancestors join the traverse set exactly like the sidecar's. A no-op
    /// under `open` and `record` (they never deny).
    pub fn with_operator_store(mut self, get: impl Fn(&str) -> Option<String>) -> Self {
        if self.default != PolicyDefault::Deny {
            return self;
        }
        let home = match tpkg::runtime_store::tebako_home(get) {
            Ok(home) => home,
            // An undiscoverable home declares no operator store — the
            // boot's trust arm binds the bare image bundle anyway (the
            // same undiscoverable-home tolerance trust_store_pems keeps).
            Err(_) => return self,
        };
        let dir = tpkg::runtime_store::trust_ca_dir(&home);
        if !self
            .mounts
            .iter()
            .any(|m| dir == m.host || dir.starts_with(&m.host))
        {
            self.sidecar_mounts.push(HostMount {
                mount: floor_mount_point(&dir),
                host: dir.clone(),
                access: HostAccess::Ro,
            });
            let mut anc = dir.as_path();
            while let Some(parent) = anc.parent() {
                if !self.traverse.iter().any(|t| t == parent) {
                    self.traverse.push(parent.to_path_buf());
                }
                anc = parent;
            }
        }
        self
    }

    /// The exec-cache/dlcache grant (tebako#1196's tight-jail proof): the
    /// driver's own materialization writes — the preload shim and the
    /// native-closure copies under `<exec-cache>/tebako-dlcache/` (the
    /// macOS persistent tier, tebako#1026) — are its internal machinery,
    /// never payload host IO. Under the deny default a shim-declaring env
    /// image otherwise dies at boot with `env image declares preload_shim
    /// … cannot be materialized (Input/output error)` — the metanorma
    /// dogfood's aarch64-macos tight-jail leg on runtime v0.17.22 (run
    /// 48490641909). The base resolves exactly like the writer's own
    /// (`dl_base` in tfs/src/context.rs): `TEBAKO_EXEC_CACHE`, else the
    /// process temp dir. Read-WRITE (the materialize commit lands there),
    /// derived at every bind call site, never serialized, supersede-aware
    /// (an authored mount covering the cache wins) — the floor's
    /// discipline. The per-process `tebako-dl-<hex>` leaf is deliberately
    /// NOT granted here: it is unauthorable by design (spec 08 §3's note),
    /// and no evidenced consumer writes it post-bind. A no-op under `open`
    /// and `record` (they never deny).
    pub fn with_exec_cache(mut self, get: impl Fn(&str) -> Option<String>) -> Self {
        if self.default != PolicyDefault::Deny {
            return self;
        }
        let base = get("TEBAKO_EXEC_CACHE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let dir = canonicalize_lenient(&base).join("tebako-dlcache");
        if !self
            .mounts
            .iter()
            .any(|m| dir == m.host || dir.starts_with(&m.host))
        {
            self.sidecar_mounts.push(HostMount {
                mount: floor_mount_point(&dir),
                host: dir.clone(),
                access: HostAccess::Rw,
            });
            let mut anc = dir.as_path();
            while let Some(parent) = anc.parent() {
                if !self.traverse.iter().any(|t| t == parent) {
                    self.traverse.push(parent.to_path_buf());
                }
                anc = parent;
            }
        }
        self
    }
    /// Gate one host-passthrough path decision. `need` is the access the IO
    /// route asks for (`Rw` for any write-class operation).
    ///
    /// Ok(()) means "allowed" — the caller answers ENOENT and the consumer
    /// passes through to the host fs, exactly like today. Err(EACCES) when no
    /// grant covers the path under a deny default; Err(EROFS) for a write
    /// against an ro grant. The device-node exemption (spec 08 §1,
    /// tebako#1128) precedes every other verdict: the fixed device set is
    /// kernel surface, not host content, so it answers Ok for read AND
    /// write under any policy — the deny stance cannot deny it and no
    /// grant narrows it — while a lookalike or unknown device path falls
    /// to the verdicts below.
    pub fn check(&self, path: &Path, need: HostAccess) -> Result<(), i32> {
        // Open policy with no mounts: today's behavior, zero overhead.
        // Record: allow everything (bind guarantees no grants; the context
        // journals the allow — spec 23 §8).
        match self.default {
            PolicyDefault::Open if self.mounts.is_empty() => return Ok(()),
            PolicyDefault::Record => return Ok(()),
            PolicyDefault::Open | PolicyDefault::Deny => {}
        }
        // Re-validate realpath on each open: the target is canonicalized at
        // check time, so symlink swaps after bind resolve to their target.
        let canon = canonicalize_lenient(path);

        // The device-node exemption (spec 08 §1's deny-rule amendment,
        // tebako#1128): exact canonical match on the fixed set, read+write,
        // ahead of the grants — a grant covering a device node (an ro bind
        // over /dev) never narrows it, because the grammar governs host
        // content and a kernel device is not content.
        if device_node_exempt(path, &canon) {
            return Ok(());
        }

        // Argument files: exact (canonical) match, read grant only, even
        // under deny — "the input file you hand the command is allowed".
        if need == HostAccess::Ro && self.arg_files.contains(&canon) {
            return Ok(());
        }

        // Longest host-prefix match across authored grants AND the floor
        // (identical semantics; the lists are kept apart only so the env
        // serialization stays authored-only); Path::starts_with matches
        // on whole path components, so "/work" never matches "/workshop".
        let mut best: Option<&HostMount> = None;
        for m in self
            .mounts
            .iter()
            .chain(self.floor_mounts.iter())
            .chain(self.sidecar_mounts.iter())
        {
            let longer = match best {
                Some(b) => b.host.as_os_str().len() < m.host.as_os_str().len(),
                None => true,
            };
            if longer && canon.starts_with(&m.host) {
                best = Some(m);
            }
        }
        if let Some(m) = best {
            // A mount's grant bit applies even under an open default (an ro
            // bind is ro in an otherwise open namespace, docker-style).
            if need == HostAccess::Rw && m.access == HostAccess::Ro {
                return Err(libc::EROFS);
            }
            return Ok(());
        }

        // The ancestor traverse set (spec 08 §2.1): exact-path read only.
        // Prefix grants are wider and matched above; a write against a
        // traverse path falls through to the default's denial.
        if need == HostAccess::Ro && self.traverse.iter().any(|t| t == &canon) {
            return Ok(());
        }

        if self.default == PolicyDefault::Open {
            return Ok(());
        }
        // The denial errno is EACCES, not EPERM (spec 08 §2.1): an
        // access-check failure is the access-class errno per POSIX —
        // EPERM is privilege/ownership semantics, and ruby's Dir.glob
        // swallows EACCES as an empty enumeration while raising EPERM,
        // so EPERM at this surface killed deny-jailed ruby boots whose
        // prelude stub-scans a denied dir (tebako#1218). The denial is
        // still a decision, not a miss — never ENOENT.
        Err(libc::EACCES)
    }

    /// Gate one outbound-peer decision (spec 08 §2's network axis).
    /// `peers` are the candidate spellings of ONE peer — the numeric
    /// address first, then every DNS name the caller's resolver
    /// observation maps to it — and a grant naming ANY of them allows the
    /// connection.
    ///
    /// The open default allows every peer (net grants are inert under it,
    /// exactly the fs axis's open default); record allows (the caller
    /// journals the allow); deny refuses with EPERM when no grant covers
    /// any candidate spelling at the connection's port.
    pub fn net_check(&self, peers: &[&str], port: u16) -> Result<(), i32> {
        if self.airgap {
            return Err(libc::EPERM);
        }
        match self.default {
            PolicyDefault::Open | PolicyDefault::Record => return Ok(()),
            PolicyDefault::Deny => {}
        }
        for peer in peers {
            if self
                .net_grants
                .iter()
                .any(|g| g.covers(&peer.to_lowercase(), port))
            {
                return Ok(());
            }
        }
        Err(libc::EPERM)
    }

    /// The network grants this policy binds (spec 08 §4's introspection —
    /// the info surface and tests read it; enforcement goes through
    /// [`net_check`](Self::net_check)).
    pub fn net_grants(&self) -> &[NetGrant] {
        &self.net_grants
    }

    /// The effective host grants for the kernel-hardened arm (spec 08
    /// §2.3): every bound author grant, the platform floor, the implicit
    /// sidecar/operator/exec-cache grants, and the argument files — one
    /// `(path, access, allow_exec)` triple each, coalesced to the looser
    /// access at an identical path (`allow_exec` is the union: an authored
    /// or floor grant may execute, a bare argument file is data read-only).
    /// This is the driver's Landlock allow-list source; the cooperative
    /// verdict keeps its longest-prefix semantics.
    pub fn kernel_grants(&self) -> Vec<(PathBuf, HostAccess, bool)> {
        fn push(
            out: &mut Vec<(PathBuf, HostAccess, bool)>,
            path: &Path,
            access: HostAccess,
            allow_exec: bool,
        ) {
            if let Some((_, existing, existing_exec)) =
                out.iter_mut().find(|(p, _, _)| p.as_path() == path)
            {
                if access == HostAccess::Rw {
                    *existing = HostAccess::Rw;
                }
                *existing_exec |= allow_exec;
            } else {
                out.push((path.to_path_buf(), access, allow_exec));
            }
        }
        let mut out: Vec<(PathBuf, HostAccess, bool)> = Vec::new();
        for m in self
            .mounts
            .iter()
            .chain(self.floor_mounts.iter())
            .chain(self.sidecar_mounts.iter())
        {
            push(&mut out, &m.host, m.access, true);
        }
        for f in &self.arg_files {
            push(&mut out, f, HostAccess::Ro, false);
        }
        out
    }

    /// Serialize the policy to the canonical `TEBAKO_JAIL` env form (the
    /// inverse of [`JailSpec::parse`]). Because the policy is bound, every
    /// host path is already canonical — a consumer that re-parses and
    /// re-binds the string gets an identical policy.
    pub fn to_env_spec(&self) -> String {
        let mut out = String::from(match self.default {
            PolicyDefault::Open => "open",
            PolicyDefault::Deny => "deny",
            PolicyDefault::Record => "record",
        });
        for m in &self.mounts {
            out.push(';');
            out.push_str(&m.host.to_string_lossy());
            out.push(':');
            out.push_str(&m.mount);
            out.push(':');
            out.push_str(match m.access {
                HostAccess::Ro => "ro",
                HostAccess::Rw => "rw",
            });
        }
        if self.airgap {
            out.push_str(";airgap");
        }
        for g in &self.net_grants {
            out.push_str(";net:");
            out.push_str(&g.to_spec());
        }
        for f in &self.arg_files {
            out.push(';');
            out.push('@');
            out.push_str(&f.to_string_lossy());
        }
        out
    }
}

/// The network-namespace isolation mode (spec 08 §2.5, tebako#1464): the
/// engine-side mirror of `tpkg::jail::NetnsIsolation` — one grammar, one
/// message set. `None` on [`JailSpec`] is the host network namespace
/// (today's behavior).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetnsIsolation {
    /// A fresh network namespace with no interface (loopback down).
    None,
    /// A fresh network namespace with loopback up and nothing else.
    Loopback,
}

impl NetnsIsolation {
    /// Canonical name (the env token's payload and the YAML value).
    pub fn as_str(self) -> &'static str {
        match self {
            NetnsIsolation::None => "none",
            NetnsIsolation::Loopback => "loopback",
        }
    }

    /// Parse the `netns=<value>` env token.
    pub fn parse_token(token: &str) -> Result<NetnsIsolation, String> {
        let value = token
            .strip_prefix("netns=")
            .ok_or_else(|| format!("netns directive {token:?} is not netns=none|loopback"))?;
        match value {
            "none" => Ok(NetnsIsolation::None),
            "loopback" => Ok(NetnsIsolation::Loopback),
            "" => Err("empty netns value (want none|loopback)".to_string()),
            other => Err(format!(
                "unknown netns isolation {other:?} (want none|loopback)"
            )),
        }
    }
}

/// The kernel-hardened Jail profile (spec 08 §2.3, tebako#1349): the
/// engine-side mirror of `tpkg::jail::HardenedProfile` — one grammar, one
/// message set. Absent = the cooperative preload/rlimit jail (compatibility
/// mode); `Kernel` requests the runtime driver's kernel arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardenedProfile {
    /// `kernel` (bare `hardened` / `hardened=true` are shorthand).
    Kernel,
    /// `strict` (spec 08 §2.5, tebako#1464): the kernel profile plus the
    /// kernel bounds tier (cgroup v2 `memory.max`/`cpu.max`/`pids.max`)
    /// and the kill-process seccomp posture for the privilege deny list.
    Strict,
}

impl HardenedProfile {
    /// Canonical profile name.
    pub fn as_str(self) -> &'static str {
        match self {
            HardenedProfile::Kernel => "kernel",
            HardenedProfile::Strict => "strict",
        }
    }

    /// Ordering rank (a stricter profile dominates under composition).
    pub fn rank(self) -> u8 {
        match self {
            HardenedProfile::Kernel => 1,
            HardenedProfile::Strict => 2,
        }
    }

    /// The stricter of two profiles.
    pub fn stricter(self, other: HardenedProfile) -> HardenedProfile {
        if self.rank() >= other.rank() {
            self
        } else {
            other
        }
    }

    /// Parse one env token (`hardened`, `hardened=...`).
    pub fn parse_token(token: &str) -> Result<Option<HardenedProfile>, String> {
        let value = if token == "hardened" {
            "true"
        } else {
            token
                .strip_prefix("hardened=")
                .ok_or_else(|| format!("hardened directive {token:?} is not hardened[=value]"))?
        };
        match value {
            "true" | "kernel" => Ok(Some(HardenedProfile::Kernel)),
            "strict" => Ok(Some(HardenedProfile::Strict)),
            "false" | "off" => Ok(None),
            "" => Err("empty hardened profile value (want true|false|kernel|strict)".to_string()),
            other => Err(format!(
                "unknown hardened profile {other:?} (want true|false|kernel|strict)"
            )),
        }
    }
}

/// The resource axis (spec 08 §2.2 — bounded consumption): the four
/// consumption bounds a jail spec may declare, all optional. The engine
/// mirror of `tpkg::jail::ResourceBounds` — one grammar, one message set.
///
/// The bounds are NOT part of [`HostPolicy`]: they judge no path or peer,
/// so they peel off at the consumer — the runtime driver installs them
/// around the interpreter handoff (`crates/tebako-driver`'s resources
/// module), and the preload shim re-parses them by design (a
/// preload-delivered child of a driver-rooted bounded tree is
/// kernel-inherited-bounded and never re-applies; the preload-only
/// `tfs exec` delivery is the PLANNED arm — spec 08 §2.2, §7 row 28).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResourceBounds {
    /// CPU-time ceiling, seconds (`RLIMIT_CPU` → `SIGXCPU`).
    pub cpu_seconds: Option<u64>,
    /// CPU-rate ceiling, per-mille of one core (the §2.5 cgroup `cpu.max`
    /// arm; authored as a percentage of one core — `cpu_max: 150%`).
    pub cpu_max_millis: Option<u64>,
    /// Address-space ceiling, bytes (`RLIMIT_AS`).
    pub memory_bytes: Option<u64>,
    /// Process-count ceiling (`RLIMIT_NPROC`, per-real-uid).
    pub processes: Option<u64>,
    /// Wall-clock ceiling, seconds (the driver's watchdog).
    pub wall_seconds: Option<u64>,
}

impl ResourceBounds {
    /// True when nothing is declared (unbounded — the axis is inert).
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Parse the env directive's payload (after the `resources:` prefix):
    /// comma-separated `key=value` assignments, any order, each key at
    /// most once. The message text mirrors `tpkg::jail::ResourceBounds`
    /// token-for-token.
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.is_empty() {
            return Err("empty resources directive".to_string());
        }
        let mut b = ResourceBounds::default();
        for pair in text.split(',') {
            let Some((key, value)) = pair.split_once('=') else {
                return Err(format!("resources assignment {pair:?} is not key=value"));
            };
            let slot = match key {
                "cpu_seconds" => &mut b.cpu_seconds,
                "cpu_max" => &mut b.cpu_max_millis,
                "memory" => &mut b.memory_bytes,
                "processes" => &mut b.processes,
                "wall_seconds" => &mut b.wall_seconds,
                other => {
                    return Err(format!(
                        "unknown resources key {other:?} (want cpu_seconds|cpu_max|memory|processes|wall_seconds)"
                    ))
                }
            };
            if slot.is_some() {
                return Err(format!("duplicate resources key {key:?}"));
            }
            *slot = Some(match key {
                "memory" => parse_resource_memory(value)?,
                "cpu_max" => parse_resource_cpu_max(value)?,
                _ => parse_resource_count(value, key)?,
            });
        }
        Ok(b)
    }

    /// The env directive's payload spelling (no `resources:` prefix), in
    /// the locked key order. Memory renders canonically as bytes.
    pub fn to_spec(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(v) = self.cpu_seconds {
            parts.push(format!("cpu_seconds={v}"));
        }
        if let Some(v) = self.cpu_max_millis {
            parts.push(format!("cpu_max={}", render_resource_cpu_max(v)));
        }
        if let Some(v) = self.memory_bytes {
            parts.push(format!("memory={v}"));
        }
        if let Some(v) = self.processes {
            parts.push(format!("processes={v}"));
        }
        if let Some(v) = self.wall_seconds {
            parts.push(format!("wall_seconds={v}"));
        }
        parts.join(",")
    }
}

/// A positive decimal count for the non-memory keys (`0` is out of range;
/// a unit suffix is never spellable on them).
fn parse_resource_count(text: &str, key: &str) -> Result<u64, String> {
    if text.is_empty() {
        return Err(format!("empty value for resources key {key}"));
    }
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "resources key {key} value {text:?} is not a number"
        ));
    }
    let v: u64 = text
        .parse()
        .map_err(|_| format!("resources key {key} value {text:?} is out of range"))?;
    if v == 0 {
        return Err(format!("resources key {key} must be positive (got 0)"));
    }
    Ok(v)
}

/// The memory value: decimal bytes with an optional 1024-based suffix —
/// `K`/`M`/`G`, case-insensitive, an optional trailing `B` (so `256M` and
/// `256MB` are the same bound). A bare integer is bytes.
fn parse_resource_memory(text: &str) -> Result<u64, String> {
    if text.is_empty() {
        return Err("empty value for resources key memory".to_string());
    }
    let digits_end = text.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_end == 0 {
        return Err(format!(
            "resources key memory value {text:?} is not a byte count"
        ));
    }
    let (mantissa, suffix) = text.split_at(digits_end);
    let shift = match suffix.to_ascii_uppercase().as_str() {
        "" => 0u32,
        "K" | "KB" => 10,
        "M" | "MB" => 20,
        "G" | "GB" => 30,
        _ => {
            return Err(format!(
            "resources key memory value {text:?} carries an unknown unit (want K|M|G, 1024-based)"
        ))
        }
    };
    let m: u64 = mantissa
        .parse()
        .map_err(|_| format!("resources key memory value {text:?} is out of range"))?;
    let v = m
        .checked_mul(1u64 << shift)
        .ok_or_else(|| format!("resources key memory value {text:?} is out of range"))?;
    if v == 0 {
        return Err("resources key memory must be positive (got 0)".to_string());
    }
    Ok(v)
}

/// The `cpu_max` value (§2.5's CPU-rate ceiling): a percentage of one
/// core, `%` REQUIRED, at most three fractional digits (per-mille is the
/// resolution). Stored per-mille (`150%` → 1500). The message mirror of
/// `tpkg::jail`'s `parse_cpu_max` — one grammar, one message set.
fn parse_resource_cpu_max(text: &str) -> Result<u64, String> {
    let Some(body) = text.strip_suffix('%') else {
        return Err(format!(
            "resources key cpu_max value {text:?} must carry the percent sign (a percentage of one core, e.g. 150%)"
        ));
    };
    let (whole, frac) = match body.split_once('.') {
        Some((w, f)) => (w, f),
        None => (body, ""),
    };
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "resources key cpu_max value {text:?} is not a percentage of one core"
        ));
    }
    if !frac.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "resources key cpu_max value {text:?} is not a percentage of one core"
        ));
    }
    if frac.len() > 3 {
        return Err(format!(
            "resources key cpu_max value {text:?} carries more than three fractional digits (per-mille is the resolution)"
        ));
    }
    let whole: u64 = whole
        .parse()
        .map_err(|_| format!("resources key cpu_max value {text:?} is out of range"))?;
    let mut millis = frac.to_string();
    while millis.len() < 3 {
        millis.push('0');
    }
    let frac_part: u64 = if millis.is_empty() {
        0
    } else {
        millis
            .parse()
            .map_err(|_| format!("resources key cpu_max value {text:?} is out of range"))?
    };
    let total = whole
        .checked_mul(1000)
        .and_then(|v| v.checked_add(frac_part))
        .ok_or_else(|| format!("resources key cpu_max value {text:?} is out of range"))?;
    if total == 0 {
        return Err("resources key cpu_max must be positive (got 0%)".to_string());
    }
    Ok(total)
}

/// The canonical `cpu_max` spelling: per-mille back to a percentage of one
/// core (`1500` → `150%`, `125` → `12.5%`).
fn render_resource_cpu_max(millis: u64) -> String {
    let whole = millis / 1000;
    let frac = millis % 1000;
    if frac == 0 {
        return format!("{whole}%");
    }
    let mut f = format!("{frac:03}");
    while f.ends_with('0') {
        f.pop();
    }
    format!("{whole}.{f}%")
}

/// The parsed form of a `TEBAKO_JAIL` / `--jail` spec string (spec 08 §1,
/// env encoding shared by the preload shim and the dispatch surfaces).
///
/// Grammar (`;`-separated directives, order-free):
///
/// ```text
/// jail      = directive *( ";" directive )
/// directive = "open" | "deny" | "record" # namespace default (default: open)
///           | host ":" mount ":" mode    # docker -v grant; mount absolute
///           | "@" path                   # argument file (read-only grant)
///           | "net:" net-host [ ":" port ] # outbound peer grant (spec 08 §1's
///                                        #   network axis)
///           | "resources:" r=r *("," r=r)  # the §2.2 consumption bounds
///           | "hardened" [ "=" "true" | "false" | "kernel" | "off" ]
///                                        # the §2.3 kernel-hardened profile
///                                        #   (requires deny; never with record)
/// mode      = "ro" | "rw"
/// r         = "cpu_seconds" / "memory" / "processes" / "wall_seconds"
/// ```
///
/// Example: `deny;/home/u/src:/work:rw;@/home/u/input.csv;net:example.com:443;resources:wall_seconds=300;hardened`.
///
/// `record` (spec 23 §8) is allow-all + audit: it journals every host
/// access (`event=jail-allow`) for the `tfs needs` generator. It carries
/// no grants — a spec mixing `record` with mounts, argument files, or net
/// grants is a named error, never silently-inert configuration. Resource
/// bounds are not grants: they compose with `record`.
///
/// Bind with [`HostPolicy::bind`]; serialize a bound policy back with
/// [`HostPolicy::to_env_spec`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JailSpec {
    /// Namespace default (open when no default directive is present).
    pub default: PolicyDefault,
    /// Host-mount grants (docker `-v` semantics).
    pub mounts: Vec<HostMountSpec>,
    /// Argument files: read-only grants, honored even under deny.
    pub arg_files: Vec<PathBuf>,
    /// Outbound-peer grants (the network axis).
    pub net_grants: Vec<NetGrant>,
    /// The resource axis's consumption bounds (spec 08 §2.2). NOT bound
    /// into [`HostPolicy`] — the bounds judge no path or peer; the
    /// consumer peels them off (the runtime driver installs them around
    /// the interpreter handoff).
    pub resources: ResourceBounds,
    /// The kernel-hardened profile (spec 08 §2.3). `None` = cooperative
    /// mode (the compatibility path); `Some(Kernel)` requires the deny
    /// default and is armed by the runtime driver.
    pub hardened: Option<HardenedProfile>,
    /// The enforced air-gap mode (tebako#1397): denies ALL network
    /// operations (socket creation and every outbound connect) regardless
    /// of the default. Composes with `open`/`deny`; refuses `net:` grants
    /// by name (a policy cannot be both air-gapped and net-granted).
    pub airgap: bool,
    /// The network-namespace isolation (spec 08 §2.5, tebako#1464): the
    /// kernel-enforced egress arm. `None` = the host network namespace
    /// (today's behavior); selected, the runtime driver places the run in
    /// a fresh network namespace. Refuses `net:` grants by name.
    pub netns: Option<NetnsIsolation>,
}

/// A named, human-readable jail-spec parse error (the offending token is
/// always quoted; spec 14 §3's "named errors on malformed input").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JailSpecError(pub String);

impl fmt::Display for JailSpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid jail spec: {}", self.0)
    }
}

impl std::error::Error for JailSpecError {}

impl JailSpec {
    /// Parse a `TEBAKO_JAIL` / `--jail` spec. Errors on: empty spec,
    /// conflicting or duplicated `open`/`deny`/`record`, unknown access
    /// modes, non-absolute mount points, empty hosts/mounts/argument
    /// files, malformed `net:` grants, malformed `resources:` assignments
    /// (unknown or duplicated keys, empty/non-numeric/zero/overflowing
    /// values, a unit suffix on a non-memory key, a second `resources:`
    /// token), a `record` default carrying grants, and unrecognised
    /// directive shapes.
    pub fn parse(spec: &str) -> Result<Self, JailSpecError> {
        let err = |msg: String| JailSpecError(format!("{msg} in {spec:?}"));
        if spec.trim().is_empty() {
            return Err(JailSpecError("empty spec".to_string()));
        }
        let mut default: Option<PolicyDefault> = None;
        let mut mounts = Vec::new();
        let mut arg_files = Vec::new();
        let mut net_grants = Vec::new();
        let mut resources: Option<ResourceBounds> = None;
        let mut hardened: Option<Option<HardenedProfile>> = None;
        let mut airgap = false;
        let mut netns: Option<NetnsIsolation> = None;
        for token in spec.split(';') {
            if token.is_empty() {
                return Err(err("empty directive (stray ';')".to_string()));
            }
            match token {
                "open" | "deny" | "record" => {
                    let value = match token {
                        "open" => PolicyDefault::Open,
                        "deny" => PolicyDefault::Deny,
                        _ => PolicyDefault::Record,
                    };
                    if default.is_some() {
                        return Err(err(format!(
                            "duplicate/conflicting default directive {token:?}"
                        )));
                    }
                    default = Some(value);
                }
                _ if token.starts_with('@') => {
                    let path = &token[1..];
                    if path.is_empty() {
                        return Err(err("empty argument file".to_string()));
                    }
                    arg_files.push(PathBuf::from(path));
                }
                // The network axis. Checked before the mount fallthrough:
                // a `net:` token's payload is host[:port], never the
                // host:mount:ro|rw shape (a RELATIVE host path literally
                // starting "net:" is pathological and loses the token).
                _ if token.starts_with("net:") => {
                    let grant = NetGrant::parse(&token[4..]).map_err(&err)?;
                    net_grants.push(grant);
                }
                // The kernel-hardened tier (spec 08 §2.3): bare
                // `hardened` or `hardened=true|kernel`; false/off selects
                // the cooperative compatibility mode explicitly.
                _ if token == "hardened" || token.starts_with("hardened=") => {
                    if hardened.is_some() {
                        return Err(err("duplicate hardened directive".to_string()));
                    }
                    hardened = Some(HardenedProfile::parse_token(token).map_err(&err)?);
                }
                // The air-gap mode (tebako#1397): one order-free token.
                "airgap" => {
                    if airgap {
                        return Err(err("duplicate airgap directive".to_string()));
                    }
                    airgap = true;
                }
                // The network-namespace isolation (spec 08 §2.5): one
                // order-free token naming the isolation mode.
                _ if token.starts_with("netns=") => {
                    if netns.is_some() {
                        return Err(err("duplicate netns directive".to_string()));
                    }
                    netns = Some(NetnsIsolation::parse_token(token).map_err(&err)?);
                }
                // The resource axis (spec 08 §2.2): one directive of
                // comma-separated assignments, same fallthrough argument
                // as `net:`.
                _ if token.starts_with("resources:") => {
                    if resources.is_some() {
                        return Err(err(
                            "duplicate resources directive — one directive carries all bounds"
                                .to_string(),
                        ));
                    }
                    resources = Some(ResourceBounds::parse(&token[10..]).map_err(&err)?);
                }
                _ => {
                    // host:mount:access — split from the RIGHT so host paths
                    // containing ':' survive; mount must be absolute.
                    let Some((head, access)) = token.rsplit_once(':') else {
                        return Err(err(format!(
                            "directive {token:?} is not open|deny, @file, or host:mount:ro|rw"
                        )));
                    };
                    let access = match access {
                        "ro" => HostAccess::Ro,
                        "rw" => HostAccess::Rw,
                        other => {
                            return Err(err(format!("unknown access mode {other:?} (want ro|rw)")))
                        }
                    };
                    let Some((host, mount)) = head.rsplit_once(':') else {
                        return Err(err(format!(
                            "grant {token:?} needs the host:mount:ro|rw shape"
                        )));
                    };
                    if host.is_empty() {
                        return Err(err(format!("empty host in grant {token:?}")));
                    }
                    if !mount.starts_with('/') {
                        return Err(err(format!("mount point {mount:?} is not absolute")));
                    }
                    mounts.push(HostMountSpec {
                        host: PathBuf::from(host),
                        mount: mount.to_string(),
                        access,
                    });
                }
            }
        }
        let default = default.unwrap_or(PolicyDefault::Open);
        if default == PolicyDefault::Record
            && (!mounts.is_empty() || !arg_files.is_empty() || !net_grants.is_empty())
        {
            return Err(err(
                "record carries no grants: mounts, net grants, and argument files are inert under it — drop them"
                    .to_string(),
            ));
        }
        if airgap && !net_grants.is_empty() {
            return Err(err(
                "airgap denies ALL network operations — a policy cannot combine 'airgap' with net: grants"
                    .to_string(),
            ));
        }
        if netns.is_some() && !net_grants.is_empty() {
            return Err(err(
                "netns isolation has no route to any peer — a policy cannot combine netns with net: grants"
                    .to_string(),
            ));
        }
        let hardened = hardened.flatten();
        if hardened.is_some() {
            if default == PolicyDefault::Record {
                return Err(err(
                    "hardened profile cannot compose with record — record is allow-all observation"
                        .to_string(),
                ));
            }
            if default != PolicyDefault::Deny {
                return Err(err(
                    "hardened profile requires the deny default (use 'deny')".to_string(),
                ));
            }
        }
        if resources.and_then(|r| r.cpu_max_millis).is_some()
            && hardened != Some(HardenedProfile::Strict)
        {
            return Err(err(
                "resources cpu_max is the cgroup tier's CPU-rate bound — it needs the strict hardened profile (hardened=strict); refusing rather than declaring a bound that cannot hold"
                    .to_string(),
            ));
        }
        Ok(JailSpec {
            default,
            mounts,
            arg_files,
            net_grants,
            resources: resources.unwrap_or_default(),
            hardened,
            airgap,
            netns,
        })
    }
}

/// Canonicalize a bind-time path; the errno channel speaks raw OS errors.
fn canonicalize(path: &Path) -> Result<PathBuf, i32> {
    std::fs::canonicalize(path).map_err(|e| e.raw_os_error().unwrap_or(libc::ENOENT))
}

/// Canonicalize for a check: strict realpath when the path exists; when it
/// does not (a write-create target, or a read that will ENOENT on the host
/// anyway), resolve the deepest ancestor that DOES exist and re-append the
/// missing tail with lexical `.`/`..` normalization. The resolved ancestor
/// chain is fully symlink-expanded either way, so escapes are caught; a
/// nonexistent tail cannot contain a symlink.
fn canonicalize_lenient(path: &Path) -> PathBuf {
    if let Ok(c) = std::fs::canonicalize(path) {
        return c;
    }
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = path;
    loop {
        let Some(parent) = cur.parent() else {
            // No existing ancestor at all (relative path with no cwd
            // anchor): fall back to the lexical form; prefix matching then
            // simply fails, which denies under a deny default.
            return normalize_lexically(path);
        };
        // Paths ending in ".." have no file_name; keep the component
        // verbatim so lexical normalization can still apply it.
        tail.push(
            cur.file_name()
                .unwrap_or_else(|| std::ffi::OsStr::new(".."))
                .to_os_string(),
        );
        cur = parent;
        if let Ok(mut base) = std::fs::canonicalize(cur) {
            for comp in tail.iter().rev() {
                base.push(comp);
            }
            return normalize_lexically(&base);
        }
    }
}

/// Lexical `.`/`..` normalization (no symlink resolution — the input's
/// existing prefix is already canonical).
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                // "/" stays "/"; a leading ".." of a relative path is kept.
                if !out.pop() && !out.has_root() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// A temp directory that removes itself on drop (unique per instance).
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "tfs-policy-test-{tag}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            // Canonicalize once: macOS temp dirs live behind /var ->
            // /private/var, and the policy compares canonical forms.
            TempDir(std::fs::canonicalize(&dir).unwrap())
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The shared fixture tree:
    ///
    /// ```text
    /// <tmp>/work/hello.txt
    /// <tmp>/work/sub/
    /// <tmp>/sibling/secret.txt
    /// <tmp>/rodir/ro.txt
    /// <tmp>/input.txt
    /// ```
    struct Tree {
        _tmp: TempDir,
        work: PathBuf,
        sibling: PathBuf,
        rodir: PathBuf,
        input: PathBuf,
    }

    impl Tree {
        fn new(tag: &str) -> Self {
            let tmp = TempDir::new(tag);
            let work = tmp.0.join("work");
            let sibling = tmp.0.join("sibling");
            let rodir = tmp.0.join("rodir");
            std::fs::create_dir_all(work.join("sub")).unwrap();
            std::fs::create_dir_all(&sibling).unwrap();
            std::fs::create_dir_all(&rodir).unwrap();
            std::fs::write(work.join("hello.txt"), b"hi").unwrap();
            std::fs::write(sibling.join("secret.txt"), b"secret").unwrap();
            std::fs::write(rodir.join("ro.txt"), b"ro").unwrap();
            let input = tmp.0.join("input.txt");
            std::fs::write(&input, b"input").unwrap();
            Tree {
                _tmp: tmp,
                work,
                sibling,
                rodir,
                input,
            }
        }

        fn spec(&self, host: &Path, mount: &str, access: HostAccess) -> HostMountSpec {
            HostMountSpec {
                host: host.to_path_buf(),
                mount: mount.to_string(),
                access,
            }
        }
    }

    #[test]
    fn open_policy_allows_everything() {
        let tree = Tree::new("open");
        let p = HostPolicy::open();
        assert_eq!(
            p.check(&tree.sibling.join("secret.txt"), HostAccess::Ro),
            Ok(())
        );
        assert_eq!(
            p.check(&tree.sibling.join("secret.txt"), HostAccess::Rw),
            Ok(())
        );
        assert_eq!(p.check(Path::new("/"), HostAccess::Ro), Ok(()));
    }

    #[test]
    fn default_policy_is_open() {
        // HostPolicy::default() must equal open() — consumers that never
        // install a policy see zero behavior change.
        let p = HostPolicy::default();
        assert_eq!(p.check(Path::new("/anything"), HostAccess::Rw), Ok(()));
    }

    #[test]
    fn deny_without_grants_denies_everything() {
        let tree = Tree::new("deny");
        let p = HostPolicy::bind(PolicyDefault::Deny, vec![], vec![], vec![]).unwrap();
        assert_eq!(
            p.check(&tree.work.join("hello.txt"), HostAccess::Ro),
            Err(libc::EACCES)
        );
        // The one exception beyond the floor itself: the floor's strict
        // ancestors are traversable (exact-path read, spec 08 §2.1).
        for dir in platform_floor() {
            let Ok(canon) = std::fs::canonicalize(&dir) else {
                continue;
            };
            let mut anc = canon.parent();
            while let Some(a) = anc {
                assert_eq!(p.check(a, HostAccess::Ro), Ok(()), "traverse {a:?}");
                anc = a.parent();
            }
        }
        assert_eq!(p.check(&tree.work, HostAccess::Rw), Err(libc::EACCES));
    }

    #[test]
    fn arg_file_grants_imply_the_ancestor_traverse() {
        let tree = Tree::new("argtrav");
        let nested = tree.work.join("a").join("b");
        std::fs::create_dir_all(&nested).unwrap();
        let file = nested.join("in.csv");
        std::fs::write(&file, b"x").unwrap();
        let p = HostPolicy::bind(PolicyDefault::Deny, vec![], vec![file.clone()], vec![]).unwrap();
        // The granted file reads (exact canonical match); every strict
        // ancestor traverses — exact-path read, never write (the JVM's
        // cwd walk under the `deny:arg` profile, tebako#539).
        assert_eq!(p.check(&file, HostAccess::Ro), Ok(()));
        let canon = std::fs::canonicalize(&file).unwrap();
        let mut anc = canon.parent();
        while let Some(a) = anc {
            assert_eq!(p.check(a, HostAccess::Ro), Ok(()), "traverse {a:?}");
            assert_eq!(
                p.check(a, HostAccess::Rw),
                Err(libc::EACCES),
                "never write {a:?}"
            );
            anc = a.parent();
        }
        // Sideways stays denied: a sibling of the granted file is not
        // exposed by the traverse set.
        let sib = nested.join("other.csv");
        std::fs::write(&sib, b"y").unwrap();
        assert_eq!(p.check(&sib, HostAccess::Ro), Err(libc::EACCES));
    }

    #[test]
    fn the_operator_store_is_read_only_under_deny_and_other_paths_stay_denied() {
        // tebako#1221: the driver's own config/store resolution reads are
        // its internal operations, not payload host reads — under the deny
        // default the operator's declared CAs (public keys, never
        // credentials) stay readable for the boot's trust-bundle merge,
        // and everything outside the store stays denied exactly like the
        // sidecar's coverage.
        let tmp = TempDir::new("operator-store");
        let home = tmp.0.clone();
        let store = home.join("trust").join("ca");
        std::fs::create_dir_all(&store).unwrap();
        let pem = store.join("root.pem");
        std::fs::write(
            &pem,
            b"-----BEGIN CERTIFICATE-----\n-----END CERTIFICATE-----\n",
        )
        .unwrap();
        let p = HostPolicy::bind(PolicyDefault::Deny, vec![], vec![], vec![])
            .unwrap()
            .with_operator_store(|k| {
                if k == "TEBAKO_HOME" {
                    Some(home.to_string_lossy().into_owned())
                } else {
                    None
                }
            });
        // The declared CAs read but never write (the store's integrity is
        // the operator's, not the payload's).
        assert_eq!(p.check(&pem, HostAccess::Ro), Ok(()), "store reads {pem:?}");
        assert_eq!(
            p.check(&store, HostAccess::Ro),
            Ok(()),
            "the dir itself reads"
        );
        assert_eq!(
            p.check(&store.join("new.pem"), HostAccess::Rw),
            Err(libc::EROFS),
            "never writable"
        );
        // config.yaml stays denied by design (credential-bearing — the
        // quota channel is the deliberate answer, never a grant).
        assert_eq!(
            p.check(&home.join("config.yaml"), HostAccess::Ro),
            Err(libc::EACCES),
            "config.yaml stays denied"
        );
        // Outside the store: still denied.
        assert_eq!(
            p.check(&tmp.0.join("other").join("x"), HostAccess::Ro),
            Err(libc::EACCES),
            "outside the store stays denied"
        );
    }

    #[test]
    fn the_exec_cache_is_writable_under_deny_and_other_paths_stay_denied() {
        // tebako#1196's tight-jail proof: the driver's own materialization
        // writes (the preload shim, the native-closure copies under
        // <exec-cache>/tebako-dlcache/) are its internal machinery, never
        // payload host IO — under the deny default they stay writable, and
        // everything outside the cache stays denied (the operator store's
        // discipline, tebako#1221).
        let tmp = TempDir::new("exec-cache");
        let base = tmp.0.join("exec");
        std::fs::create_dir_all(&base).unwrap();
        let cache = base.join("tebako-dlcache");
        let image_leaf = cache
            .join("deadbeef")
            .join("lib/tebako/libtfs_preload.dylib");
        let p = HostPolicy::bind(PolicyDefault::Deny, vec![], vec![], vec![])
            .unwrap()
            .with_exec_cache(|k| {
                if k == "TEBAKO_EXEC_CACHE" {
                    Some(base.to_string_lossy().into_owned())
                } else {
                    None
                }
            });
        // The materialize commit's writes land anywhere under the cache.
        assert_eq!(
            p.check(&image_leaf, HostAccess::Rw),
            Ok(()),
            "the dlcache writes {image_leaf:?}"
        );
        assert_eq!(p.check(&cache, HostAccess::Ro), Ok(()), "the dir reads");
        // The base's other children stay denied — the grant is the
        // tebako-dlcache namespace, not the exec root.
        let sibling = base.join("other");
        std::fs::create_dir_all(&sibling).unwrap();
        assert_eq!(
            p.check(&sibling.join("x"), HostAccess::Rw),
            Err(libc::EACCES),
            "outside the dlcache namespace stays denied"
        );
        // The ancestors traverse (exact-path read, never write).
        assert_eq!(p.check(&base, HostAccess::Ro), Ok(()), "traverse reads");
        assert_eq!(
            p.check(&base, HostAccess::Rw),
            Err(libc::EACCES),
            "traverse never writes"
        );
        // A no-op under open (never_denies keeps its exact meaning).
        let open = HostPolicy::bind(PolicyDefault::Open, vec![], vec![], vec![])
            .unwrap()
            .with_exec_cache(|k| {
                if k == "TEBAKO_EXEC_CACHE" {
                    Some(base.to_string_lossy().into_owned())
                } else {
                    None
                }
            });
        assert!(open.never_denies());
        assert!(open.sidecar_mounts.is_empty());
    }

    #[test]
    fn an_authored_mount_covering_the_cache_supersedes_the_exec_grant() {
        // The family discipline: an authored grant covering the dlcache
        // wins — the derived entry never narrows what the operator wrote.
        let tmp = TempDir::new("exec-supersede");
        let base = tmp.0.join("exec");
        std::fs::create_dir_all(&base).unwrap();
        let p = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![HostMountSpec {
                host: tmp.0.clone(),
                mount: "/tmp-root".to_string(),
                access: HostAccess::Rw,
            }],
            vec![],
            vec![],
        )
        .unwrap()
        .with_exec_cache(|k| {
            if k == "TEBAKO_EXEC_CACHE" {
                Some(base.to_string_lossy().into_owned())
            } else {
                None
            }
        });
        assert!(
            p.sidecar_mounts.is_empty(),
            "an authored grant covering the cache root supersedes the derived entry"
        );
        assert_eq!(
            p.check(
                &base.join("tebako-dlcache").join("k").join("f"),
                HostAccess::Rw
            ),
            Ok(())
        );
    }

    #[test]
    fn the_sidecar_family_grants_the_entry_dir_rw_and_anchors_ro() {
        // spec 08 §1a's amendment (tebako#1196): under the deny default a
        // mounted image's entry dir is read-WRITE for the seal machinery
        // (staged blocks, the `<img>.seal.part` assembly, the descriptor
        // commit), and the trust-anchor family stays read-ONLY by
        // longest prefix — the store's integrity chain is unforgeable.
        let tmp = TempDir::new("sidecar");
        let entry = tmp.0.join("entry");
        std::fs::create_dir_all(&entry).unwrap();
        let image = entry.join("image.tfs");
        std::fs::write(&image, b"image-bytes").unwrap();
        let p = HostPolicy::bind(PolicyDefault::Deny, vec![], vec![], vec![])
            .unwrap()
            .with_image_sources(std::slice::from_ref(&image));
        // The descriptor family + seal surface are writable.
        for path in [
            entry.join("image.tfs.lazy.json"),
            entry.join("image.tfs.9999.seal.part"),
            entry.join("image.tfs.blocks").join("0.blk"),
            image.clone(),
        ] {
            assert_eq!(p.check(&path, HostAccess::Rw), Ok(()), "rw {path:?}");
        }
        // The anchor family reads but never writes (EROFS by longest
        // prefix even though the entry dir is writable).
        for suffix in ["sha256", "origin", "blksum.json", "asc", "manifest.json"] {
            let anchor = entry.join(format!("image.tfs.{suffix}"));
            assert_eq!(p.check(&anchor, HostAccess::Ro), Ok(()), "ro {anchor:?}");
            assert_eq!(
                p.check(&anchor, HostAccess::Rw),
                Err(libc::EROFS),
                "never writable {anchor:?}"
            );
        }
        // Outside the entry dir: still denied.
        let outside = tmp.0.join("other").join("x");
        assert_eq!(p.check(&outside, HostAccess::Rw), Err(libc::EACCES));
    }

    #[test]
    fn an_authored_mount_covering_the_entry_supersedes_the_sidecar() {
        // The floor's discipline: an authored grant covering the sidecar
        // paths supersedes the derived entries — the family never narrows
        // what the operator wrote.
        let tmp = TempDir::new("sidecar-supersede");
        let entry = tmp.0.join("entry");
        std::fs::create_dir_all(&entry).unwrap();
        let image = entry.join("image.tfs");
        std::fs::write(&image, b"image-bytes").unwrap();
        let p = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![HostMountSpec {
                host: tmp.0.clone(),
                mount: "/store".to_string(),
                access: HostAccess::Rw,
            }],
            vec![],
            vec![],
        )
        .unwrap()
        .with_image_sources(std::slice::from_ref(&image));
        assert!(
            p.sidecar_mounts.is_empty(),
            "an authored grant on the store root supersedes every sidecar entry"
        );
        assert_eq!(p.check(&image, HostAccess::Rw), Ok(()));
    }

    #[test]
    fn the_sidecar_family_is_a_no_op_under_open() {
        // Under `open` the default already allows — `never_denies` keeps
        // its exact meaning.
        let tmp = TempDir::new("sidecar-open");
        let entry = tmp.0.join("entry");
        std::fs::create_dir_all(&entry).unwrap();
        let image = entry.join("image.tfs");
        std::fs::write(&image, b"image-bytes").unwrap();
        let p = HostPolicy::bind(PolicyDefault::Open, vec![], vec![], vec![])
            .unwrap()
            .with_image_sources(&[image]);
        assert!(p.never_denies());
        assert!(p.sidecar_mounts.is_empty());
    }

    #[test]
    fn deny_gains_the_platform_floor_read_only() {
        let p = HostPolicy::bind(PolicyDefault::Deny, vec![], vec![], vec![]).unwrap();
        for dir in platform_floor() {
            if std::fs::canonicalize(&dir).is_err() {
                continue; // absent on this host: skipped at bind
            }
            assert_eq!(p.check(&dir, HostAccess::Ro), Ok(()), "floor read {dir:?}");
            assert_eq!(
                p.check(&dir, HostAccess::Rw),
                Err(libc::EROFS),
                "floor write {dir:?}"
            );
        }
        // The floor's strict ancestors are traversable (exact-path read,
        // spec 08 §2.1) — never writable, never sideways.
        for dir in platform_floor() {
            let Ok(canon) = std::fs::canonicalize(&dir) else {
                continue;
            };
            if let Some(parent) = canon.parent() {
                assert_eq!(
                    p.check(parent, HostAccess::Ro),
                    Ok(()),
                    "traverse {parent:?}"
                );
                assert_eq!(
                    p.check(parent, HostAccess::Rw),
                    Err(libc::EACCES),
                    "traverse write {parent:?}"
                );
            }
        }
        // Everything outside the floor and its traverse chain stays denied.
        let tree = Tree::new("flooroutside");
        assert_eq!(p.check(&tree.work, HostAccess::Ro), Err(libc::EACCES));
    }

    #[test]
    #[cfg(unix)] // the fixture path is unix-shaped; the supersede rule it pins is platform-free
    fn authored_grant_covering_a_floor_path_supersedes_it() {
        // An authored rw grant at / would be CLAMPED by a naive /usr:ro
        // floor entry (longest-prefix) — the supersede rule skips floor
        // entries an authored grant already covers, so the floor never
        // narrows the authored allowance. (The floor list is empty off
        // macOS/windows today; the assertion holds identically there.)
        let p = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![HostMountSpec {
                host: PathBuf::from("/"),
                mount: "/".to_string(),
                access: HostAccess::Rw,
            }],
            vec![],
            vec![],
        )
        .unwrap();
        assert_eq!(p.check(Path::new("/usr"), HostAccess::Rw), Ok(()));
    }

    #[test]
    fn open_default_adds_no_floor_mounts() {
        // Under `open` the floor grants nothing the default does not
        // already allow — `never_denies` keeps its exact meaning.
        let p = HostPolicy::bind(PolicyDefault::Open, vec![], vec![], vec![]).unwrap();
        assert!(p.never_denies());
        assert!(p.mounts.is_empty());
        assert!(p.floor_mounts.is_empty());
    }

    #[test]
    fn trivially_open_is_exactly_the_unauthored_open_default() {
        // The context's initial state and an explicit bare `open` bind are
        // trivially open: nothing enforced, nothing authored (spec 08 §5's
        // spawn boundary predicate, tebako#1021).
        assert!(HostPolicy::default().trivially_open());
        assert!(HostPolicy::open().trivially_open());
        assert!(
            HostPolicy::bind(PolicyDefault::Open, vec![], vec![], vec![])
                .unwrap()
                .trivially_open()
        );

        // A mount, an argument file, or a closed/recording default each
        // make the policy non-trivial.
        let tree = Tree::new("trivial");
        assert!(!HostPolicy::bind(
            PolicyDefault::Open,
            vec![tree.spec(&tree.work, "/work", HostAccess::Rw)],
            vec![],
            vec![],
        )
        .unwrap()
        .trivially_open());
        assert!(!HostPolicy::bind(
            PolicyDefault::Open,
            vec![],
            vec![tree.input.clone()],
            vec![]
        )
        .unwrap()
        .trivially_open());
        assert!(
            !HostPolicy::bind(PolicyDefault::Deny, vec![], vec![], vec![])
                .unwrap()
                .trivially_open()
        );
        assert!(
            !HostPolicy::bind(PolicyDefault::Record, vec![], vec![], vec![])
                .unwrap()
                .trivially_open()
        );

        // A net grant is inert under the open default (`net_check` allows
        // every peer), so it does not count against triviality.
        assert!(HostPolicy::bind(
            PolicyDefault::Open,
            vec![],
            vec![],
            vec![NetGrant::parse("example.com").unwrap()],
        )
        .unwrap()
        .trivially_open());
    }

    #[test]
    fn floor_survives_an_env_spec_round_trip_once() {
        // The child side of the handoff: the serialized policy carries
        // the AUTHORED mounts only, and re-binding re-derives the floor
        // — p1 and p2 enforce identically, with no duplicated entries
        // (the TEBAKO_JAIL inheritance path relies on it).
        let p1 = HostPolicy::bind(PolicyDefault::Deny, vec![], vec![], vec![]).unwrap();
        let spec = p1.to_env_spec();
        let parsed = JailSpec::parse(&spec).unwrap();
        let p2 = HostPolicy::bind(
            parsed.default,
            parsed.mounts,
            parsed.arg_files,
            parsed.net_grants,
        )
        .unwrap();
        assert_eq!(p1, p2);
    }

    #[test]
    fn scoped_mount_rw_allows_inside_denies_sibling() {
        let tree = Tree::new("scoped");
        let p = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![tree.spec(&tree.work, "/work", HostAccess::Rw)],
            vec![],
            vec![],
        )
        .unwrap();
        assert_eq!(
            p.check(&tree.work.join("hello.txt"), HostAccess::Ro),
            Ok(())
        );
        assert_eq!(p.check(&tree.work.join("new.txt"), HostAccess::Rw), Ok(()));
        assert_eq!(
            p.check(&tree.sibling.join("secret.txt"), HostAccess::Ro),
            Err(libc::EACCES)
        );
        assert_eq!(p.check(&tree.sibling, HostAccess::Rw), Err(libc::EACCES));
    }

    #[test]
    fn ro_mount_refuses_writes_with_erofs() {
        let tree = Tree::new("ro");
        let p = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![tree.spec(&tree.rodir, "/ro", HostAccess::Ro)],
            vec![],
            vec![],
        )
        .unwrap();
        assert_eq!(p.check(&tree.rodir.join("ro.txt"), HostAccess::Ro), Ok(()));
        assert_eq!(
            p.check(&tree.rodir.join("ro.txt"), HostAccess::Rw),
            Err(libc::EROFS)
        );
        // A new file in the ro tree is equally refused.
        assert_eq!(
            p.check(&tree.rodir.join("new.txt"), HostAccess::Rw),
            Err(libc::EROFS)
        );
    }

    #[test]
    fn arg_file_allowed_even_under_deny() {
        let tree = Tree::new("arg");
        let p = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![],
            vec![tree.input.clone()],
            vec![],
        )
        .unwrap();
        assert_eq!(p.check(&tree.input, HostAccess::Ro), Ok(()));
        // …but only for reading, and only the file itself (not its dir).
        assert_eq!(p.check(&tree.input, HostAccess::Rw), Err(libc::EACCES));
        assert_eq!(
            p.check(&tree.sibling.join("secret.txt"), HostAccess::Ro),
            Err(libc::EACCES)
        );
    }

    #[test]
    #[cfg(unix)] // the POSIX device set; the windows arm is its own test
    fn device_nodes_are_exempt_under_deny_all() {
        // spec 08 §1's deny-rule amendment (tebako#1128): the fixed device
        // set answers read AND write under a grant-less deny — the
        // metanorma dogfood's `system(…, out: File::NULL)` shape (run
        // 45585078751) died EPERM on /dev/null before the exemption.
        let p = HostPolicy::bind(PolicyDefault::Deny, vec![], vec![], vec![]).unwrap();
        for dev in device_nodes() {
            assert_eq!(
                p.check(Path::new(dev), HostAccess::Ro),
                Ok(()),
                "read {dev}"
            );
            assert_eq!(
                p.check(Path::new(dev), HostAccess::Rw),
                Ok(()),
                "write {dev}"
            );
        }
        // A lookalike is not a member: `/dev/nullify` is host content and
        // stays denied, as does every other device node (/dev/sda) and the
        // device directory itself — the exemption never enumerates.
        for lookalike in ["/dev/nullify", "/dev/sda", "/dev"] {
            assert_eq!(
                p.check(Path::new(lookalike), HostAccess::Ro),
                Err(libc::EACCES),
                "read {lookalike}"
            );
            assert_eq!(
                p.check(Path::new(lookalike), HostAccess::Rw),
                Err(libc::EACCES),
                "write {lookalike}"
            );
        }
    }

    #[test]
    #[cfg(unix)] // the fixture path is unix-shaped; the narrowing rule it pins is platform-free
    fn device_exemption_is_not_narrowed_by_a_grant() {
        // The exemption is not a grant and no grant narrows it: an authored
        // ro bind over /dev still leaves /dev/null writable — the grammar
        // governs host content, and a kernel device is not content.
        let p = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![HostMountSpec {
                host: PathBuf::from("/dev"),
                mount: "/dev".to_string(),
                access: HostAccess::Ro,
            }],
            vec![],
            vec![],
        )
        .unwrap();
        assert_eq!(p.check(Path::new("/dev/null"), HostAccess::Rw), Ok(()));
        // …while the mount's own bit still governs the device-tree content
        // it actually covers.
        assert_eq!(
            p.check(Path::new("/dev/sda"), HostAccess::Rw),
            Err(libc::EROFS)
        );
        assert_eq!(p.check(Path::new("/dev/sda"), HostAccess::Ro), Ok(()));
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn nul_is_exempt_under_deny_all() {
        // The windows arm of tebako#1128: the NUL DOS device, by its bare
        // and device-namespace spellings, case-insensitive.
        let p = HostPolicy::bind(PolicyDefault::Deny, vec![], vec![], vec![]).unwrap();
        for spelling in device_nodes() {
            assert_eq!(
                p.check(Path::new(spelling), HostAccess::Ro),
                Ok(()),
                "read {spelling}"
            );
            assert_eq!(
                p.check(Path::new(spelling), HostAccess::Rw),
                Ok(()),
                "write {spelling}"
            );
        }
        assert_eq!(p.check(Path::new("nul"), HostAccess::Rw), Ok(()));
        // A lookalike name is host content and stays the policy's verdict.
        assert_eq!(
            p.check(Path::new("NULLED.txt"), HostAccess::Ro),
            Err(libc::EACCES)
        );
    }

    #[test]
    fn prefix_match_respects_component_boundaries() {
        let tree = Tree::new("boundary");
        let workshop = tree.work.with_file_name("workshop");
        std::fs::create_dir_all(&workshop).unwrap();
        std::fs::write(workshop.join("x.txt"), b"x").unwrap();
        let p = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![tree.spec(&tree.work, "/work", HostAccess::Rw)],
            vec![],
            vec![],
        )
        .unwrap();
        assert_eq!(
            p.check(&workshop.join("x.txt"), HostAccess::Ro),
            Err(libc::EACCES)
        );
    }

    #[test]
    fn longest_prefix_wins() {
        let tree = Tree::new("longest");
        let inner = tree.work.join("sub");
        let p = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![
                tree.spec(&tree.work, "/work", HostAccess::Ro),
                tree.spec(&inner, "/work/sub", HostAccess::Rw),
            ],
            vec![],
            vec![],
        )
        .unwrap();
        // Under the inner rw mount: writes allowed.
        assert_eq!(p.check(&inner.join("new.txt"), HostAccess::Rw), Ok(()));
        // Still inside the outer ro mount: EROFS.
        assert_eq!(
            p.check(&tree.work.join("hello.txt"), HostAccess::Rw),
            Err(libc::EROFS)
        );
    }

    #[test]
    fn open_default_with_ro_bind_still_enforces_the_bit() {
        let tree = Tree::new("openro");
        let p = HostPolicy::bind(
            PolicyDefault::Open,
            vec![tree.spec(&tree.rodir, "/ro", HostAccess::Ro)],
            vec![],
            vec![],
        )
        .unwrap();
        // Outside the bind: open.
        assert_eq!(
            p.check(&tree.sibling.join("secret.txt"), HostAccess::Rw),
            Ok(())
        );
        // Inside the ro bind: the bit applies even under an open default.
        assert_eq!(
            p.check(&tree.rodir.join("ro.txt"), HostAccess::Rw),
            Err(libc::EROFS)
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_is_denied() {
        let tree = Tree::new("escape");
        let p = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![tree.spec(&tree.work, "/work", HostAccess::Rw)],
            vec![],
            vec![],
        )
        .unwrap();
        // A symlink inside the granted tree pointing outside it.
        std::os::unix::fs::symlink(&tree.sibling, tree.work.join("evil")).unwrap();
        assert_eq!(
            p.check(&tree.work.join("evil").join("secret.txt"), HostAccess::Ro),
            Err(libc::EACCES)
        );
        // Same for a file-level symlink.
        std::os::unix::fs::symlink(tree.sibling.join("secret.txt"), tree.work.join("link.txt"))
            .unwrap();
        assert_eq!(
            p.check(&tree.work.join("link.txt"), HostAccess::Ro),
            Err(libc::EACCES)
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_swap_after_bind_is_caught_on_revalidation() {
        let tree = Tree::new("swap");
        let target = tree.work.join("data");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("f.txt"), b"f").unwrap();
        let p = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![tree.spec(&tree.work, "/work", HostAccess::Rw)],
            vec![],
            vec![],
        )
        .unwrap();
        assert_eq!(p.check(&target.join("f.txt"), HostAccess::Ro), Ok(()));
        // Swap the real dir for a symlink to the sibling: the next check
        // re-canonicalizes and the path resolves outside the grant.
        std::fs::remove_dir_all(&target).unwrap();
        std::os::unix::fs::symlink(&tree.sibling, &target).unwrap();
        assert_eq!(
            p.check(&target.join("secret.txt"), HostAccess::Ro),
            Err(libc::EACCES)
        );
    }

    #[test]
    fn nonexistent_paths_resolve_through_existing_ancestors() {
        let tree = Tree::new("nonexistent");
        let p = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![tree.spec(&tree.work, "/work", HostAccess::Rw)],
            vec![],
            vec![],
        )
        .unwrap();
        // Write-create deep inside the rw mount (parent chain partially
        // missing): allowed.
        assert_eq!(
            p.check(&tree.work.join("a/b/c.txt"), HostAccess::Rw),
            Ok(())
        );
        // Dot-dot in the missing tail is applied lexically, staying inside.
        assert_eq!(
            p.check(&tree.work.join("a/../b.txt"), HostAccess::Rw),
            Ok(())
        );
        // The same shape outside every grant: denied.
        assert_eq!(
            p.check(&tree.sibling.join("a/b/c.txt"), HostAccess::Rw),
            Err(libc::EACCES)
        );
    }

    #[test]
    fn bind_canonicalizes_mount_sources() {
        let tree = Tree::new("bindcanon");
        let dotted = tree.work.join("sub").join("..");
        let p = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![tree.spec(&dotted, "/work", HostAccess::Rw)],
            vec![],
            vec![],
        )
        .unwrap();
        assert_eq!(p.mounts[0].host, tree.work);
        assert_eq!(
            p.check(&tree.work.join("hello.txt"), HostAccess::Rw),
            Ok(())
        );
    }

    #[test]
    fn bind_derives_ancestor_traverse_grants() {
        // spec 08 §2.1: a host grant implies its strict ancestors are
        // traversable — exact-path READ, never prefix, never write.
        // Canonicalization walks are universal: the JVM reads its cwd and
        // every ancestor at VM init, and the factory's jailed_exec leg
        // died with "Could not determine current working directory" when
        // the chain was denied (PR #95 macOS legs, 2026-08-14). The
        // traverse grant is derived at bind — never authored, never
        // serialized — and never extends sideways.
        let tree = Tree::new("traverse");
        let deep = tree.work.join("a").join("b");
        std::fs::create_dir_all(&deep).unwrap();
        let p = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![tree.spec(&deep, "/work", HostAccess::Rw)],
            vec![],
            vec![],
        )
        .unwrap();
        // The grant itself keeps its full access.
        assert_eq!(p.check(&deep.join("f.txt"), HostAccess::Rw), Ok(()));
        // Every strict ancestor up to the root: readable, not writable.
        let mut anc = deep.parent().unwrap().to_path_buf();
        loop {
            assert_eq!(p.check(&anc, HostAccess::Ro), Ok(()), "{anc:?}");
            assert_eq!(p.check(&anc, HostAccess::Rw), Err(libc::EACCES), "{anc:?}");
            match anc.parent() {
                Some(parent) => anc = parent.to_path_buf(),
                None => break,
            }
        }
        // Sideways: a child of a traversed ancestor is NOT exposed.
        assert_eq!(p.check(&tree.sibling, HostAccess::Ro), Err(libc::EACCES));
    }

    #[test]
    fn bind_rejects_relative_mount_points_and_missing_sources() {
        let tree = Tree::new("binderr");
        assert_eq!(
            HostPolicy::bind(
                PolicyDefault::Deny,
                vec![tree.spec(&tree.work, "work", HostAccess::Rw)],
                vec![],
                vec![],
            ),
            Err(libc::EINVAL)
        );
        let missing = tree.work.join("no-such-dir");
        let err = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![tree.spec(&missing, "/work", HostAccess::Rw)],
            vec![],
            vec![],
        )
        .unwrap_err();
        assert_eq!(err, libc::ENOENT);
        let err = HostPolicy::bind(PolicyDefault::Deny, vec![], vec![missing.clone()], vec![])
            .unwrap_err();
        assert_eq!(err, libc::ENOENT);
    }

    // ---------------------------------------------------------------
    // JailSpec (TEBAKO_JAIL / --jail env form) + to_env_spec
    // ---------------------------------------------------------------

    #[test]
    fn jail_spec_parses_all_directive_kinds() {
        let s =
            JailSpec::parse("deny;/home/u/src:/work:rw;@/home/u/in.csv;/data:/data:ro").unwrap();
        assert_eq!(s.default, PolicyDefault::Deny);
        assert_eq!(
            s.mounts,
            vec![
                HostMountSpec {
                    host: PathBuf::from("/home/u/src"),
                    mount: "/work".to_string(),
                    access: HostAccess::Rw,
                },
                HostMountSpec {
                    host: PathBuf::from("/data"),
                    mount: "/data".to_string(),
                    access: HostAccess::Ro,
                },
            ]
        );
        assert_eq!(s.arg_files, vec![PathBuf::from("/home/u/in.csv")]);
    }

    #[test]
    fn jail_spec_defaults_to_open_without_a_default_directive() {
        let s = JailSpec::parse("/h:/w:ro").unwrap();
        assert_eq!(s.default, PolicyDefault::Open);
        assert_eq!(s.mounts.len(), 1);
    }

    #[test]
    fn jail_spec_host_may_contain_colons() {
        // Split from the right: only the last two ':' delimit mount+access.
        let s = JailSpec::parse("/Volumes/a:b/work:/w:rw").unwrap();
        assert_eq!(s.mounts[0].host, PathBuf::from("/Volumes/a:b/work"));
        assert_eq!(s.mounts[0].mount, "/w");
        assert_eq!(s.mounts[0].access, HostAccess::Rw);
    }

    #[test]
    fn jail_spec_rejects_malformed_input_with_named_errors() {
        for (spec, frag) in [
            ("", "empty spec"),
            ("   ", "empty spec"),
            ("open;deny", "duplicate/conflicting"),
            ("deny;deny", "duplicate/conflicting"),
            ("deny;;/h:/w:ro", "empty directive"),
            ("/h:/w:xx", "unknown access mode"),
            ("/h:w:ro", "not absolute"),
            ("/h:/w", "unknown access mode"),
            ("frob", "host:mount:ro|rw"),
            (":/w:ro", "empty host"),
            ("@", "empty argument file"),
        ] {
            let e = JailSpec::parse(spec).unwrap_err();
            assert!(
                e.0.contains(frag),
                "spec {spec:?}: error {e:?} should mention {frag:?}"
            );
        }
        // The offending spec is always quoted for the user.
        assert!(JailSpec::parse("frob").unwrap_err().0.contains("\"frob\""));
    }

    #[test]
    fn jail_spec_bind_env_round_trip() {
        let tree = Tree::new("jailrt");
        let spec = JailSpec::parse(&format!(
            "deny;{}:/work:rw;{}:/ro:ro;@{}",
            tree.work.display(),
            tree.rodir.display(),
            tree.input.display()
        ))
        .unwrap();
        let policy =
            HostPolicy::bind(spec.default, spec.mounts, spec.arg_files, spec.net_grants).unwrap();
        let env = policy.to_env_spec();
        let spec2 = JailSpec::parse(&env).unwrap();
        let policy2 =
            HostPolicy::bind(spec2.default, spec2.mounts, spec2.arg_files, vec![]).unwrap();
        assert_eq!(policy, policy2, "env round trip: {env}");
        assert!(env.starts_with("deny;"), "{env}");
        assert!(env.contains(":/work:rw"), "{env}");
        assert!(env.contains(":/ro:ro"), "{env}");
        assert!(env.contains(";@"), "{env}");
    }

    #[test]
    fn open_policy_serializes_to_open() {
        assert_eq!(HostPolicy::open().to_env_spec(), "open");
    }

    // ---------------------------------------------------------------
    // The record default (spec 23 §8): allow-all + audit
    // ---------------------------------------------------------------

    #[test]
    fn jail_spec_parses_the_record_default() {
        let s = JailSpec::parse("record").unwrap();
        assert_eq!(s.default, PolicyDefault::Record);
        assert!(s.mounts.is_empty());
        assert!(s.arg_files.is_empty());
    }

    #[test]
    fn record_rejects_inert_directives_with_named_errors() {
        // Mounts/argument files under record are inert (record allows
        // everything) — MECE: a record spec is the bare directive, anything
        // more is a named error, never a silently-ignored directive.
        for spec in ["record;/h:/w:ro", "record;@/f"] {
            let e = JailSpec::parse(spec).unwrap_err();
            assert!(
                e.0.contains("record carries no grants"),
                "spec {spec:?}: {e}"
            );
        }
        for spec in ["record;record", "open;record", "record;deny"] {
            let e = JailSpec::parse(spec).unwrap_err();
            assert!(e.0.contains("duplicate/conflicting"), "spec {spec:?}: {e}");
        }
    }

    #[test]
    fn record_policy_allows_everything_but_is_not_never_denies() {
        let tree = Tree::new("record");
        let p = HostPolicy::bind(PolicyDefault::Record, vec![], vec![], vec![]).unwrap();
        assert!(p.is_record());
        // It never denies — but it journals every allow, so installers MUST
        // open the journal for it: never_denies stays false.
        assert!(!p.never_denies());
        assert_eq!(
            p.check(&tree.sibling.join("secret.txt"), HostAccess::Rw),
            Ok(())
        );
        assert_eq!(p.check(Path::new("/private/etc"), HostAccess::Ro), Ok(()));
        // No floor: record allows everything, the courtesy surface is moot.
        assert!(p.floor_mounts.is_empty());
    }

    #[test]
    fn bind_rejects_record_with_grants() {
        let tree = Tree::new("recordgrants");
        let err = HostPolicy::bind(
            PolicyDefault::Record,
            vec![tree.spec(&tree.work, "/work", HostAccess::Rw)],
            vec![],
            vec![],
        )
        .unwrap_err();
        assert_eq!(err, libc::EINVAL);
        let err = HostPolicy::bind(
            PolicyDefault::Record,
            vec![],
            vec![tree.input.clone()],
            vec![],
        )
        .unwrap_err();
        assert_eq!(err, libc::EINVAL);
    }

    #[test]
    fn record_env_round_trip() {
        let p = HostPolicy::bind(PolicyDefault::Record, vec![], vec![], vec![]).unwrap();
        assert_eq!(p.to_env_spec(), "record");
        let parsed = JailSpec::parse(&p.to_env_spec()).unwrap();
        let p2 = HostPolicy::bind(
            parsed.default,
            parsed.mounts,
            parsed.arg_files,
            parsed.net_grants,
        )
        .unwrap();
        assert_eq!(p, p2);
    }

    // ---------------------------------------------------------------
    // The network axis (spec 08 §1/§2 — `net:` grants)
    // ---------------------------------------------------------------

    #[test]
    fn jail_spec_parses_net_grants() {
        let s = JailSpec::parse("deny;net:example.com:443;net:cdn.example.net;/a:/w:ro").unwrap();
        assert_eq!(s.default, PolicyDefault::Deny);
        assert_eq!(
            s.net_grants,
            vec![
                NetGrant::parse("example.com:443").unwrap(),
                NetGrant::parse("cdn.example.net").unwrap(),
            ]
        );
        assert_eq!(s.mounts.len(), 1);
        // Named rejections.
        for (spec, frag) in [
            ("deny;net:", "empty host"),
            ("deny;net:example.com:", "empty port"),
            ("deny;net:example.com:abc", "not a number"),
            ("deny;net:example.com:0", "out of range"),
            ("deny;net:::1", "separator"),
            ("record;net:example.com", "record carries no grants"),
        ] {
            let e = JailSpec::parse(spec).unwrap_err();
            assert!(
                e.to_string().contains(frag),
                "spec {spec:?}: error {e} should mention {frag:?}"
            );
        }
    }

    #[test]
    fn net_grants_env_round_trip() {
        let p = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![],
            vec![],
            vec![
                NetGrant::parse("example.com:443").unwrap(),
                NetGrant::parse("203.0.113.9").unwrap(),
            ],
        )
        .unwrap();
        let env = p.to_env_spec();
        assert_eq!(env, "deny;net:example.com:443;net:203.0.113.9");
        let parsed = JailSpec::parse(&env).unwrap();
        let p2 = HostPolicy::bind(
            parsed.default,
            parsed.mounts,
            parsed.arg_files,
            parsed.net_grants,
        )
        .unwrap();
        assert_eq!(p, p2);
    }

    #[test]
    fn net_check_denies_only_under_deny_and_matches_port() {
        let p = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![],
            vec![],
            vec![
                NetGrant::parse("example.com:443").unwrap(),
                NetGrant::parse("203.0.113.9").unwrap(),
            ],
        )
        .unwrap();
        // A granted name at its port (case-insensitive), a granted literal
        // at any port.
        assert_eq!(p.net_check(&["93.184.216.34", "example.com"], 443), Ok(()));
        assert_eq!(p.net_check(&["EXAMPLE.com"], 443), Ok(()));
        assert_eq!(p.net_check(&["203.0.113.9"], 8443), Ok(()));
        // The port pin bites; an ungranted peer refuses; the empty
        // candidate set refuses.
        assert_eq!(p.net_check(&["example.com"], 80), Err(libc::EPERM));
        assert_eq!(p.net_check(&["198.51.100.7"], 443), Err(libc::EPERM));
        assert_eq!(p.net_check(&[], 443), Err(libc::EPERM));

        // Under open the grants are inert (the fs axis's shape exactly).
        let open = HostPolicy::bind(
            PolicyDefault::Open,
            vec![],
            vec![],
            vec![NetGrant::parse("example.com").unwrap()],
        )
        .unwrap();
        assert_eq!(open.net_check(&["anything.example"], 1), Ok(()));
        // Record allows (the caller journals).
        let record = HostPolicy::bind(PolicyDefault::Record, vec![], vec![], vec![]).unwrap();
        assert_eq!(record.net_check(&["anything.example"], 1), Ok(()));
    }

    #[test]
    fn bind_rejects_record_with_net_grants() {
        let err = HostPolicy::bind(
            PolicyDefault::Record,
            vec![],
            vec![],
            vec![NetGrant::parse("example.com").unwrap()],
        )
        .unwrap_err();
        assert_eq!(err, libc::EINVAL);
    }

    // ---------------------------------------------------------------
    // The resource axis (spec 08 §2.2 — `resources:` bounds)
    // ---------------------------------------------------------------

    #[test]
    fn resource_bounds_parse_and_render() {
        let b = ResourceBounds::parse("cpu_seconds=60,memory=256M,processes=64,wall_seconds=300")
            .unwrap();
        assert_eq!(b.cpu_seconds, Some(60));
        assert_eq!(b.memory_bytes, Some(256 * 1024 * 1024));
        assert_eq!(b.processes, Some(64));
        assert_eq!(b.wall_seconds, Some(300));
        // Order-free; a subset parses; memory renders canonically as bytes.
        let b = ResourceBounds::parse("wall_seconds=5,memory=1GB").unwrap();
        assert_eq!(b.memory_bytes, Some(1024 * 1024 * 1024));
        assert_eq!(b.to_spec(), "memory=1073741824,wall_seconds=5");
        let full =
            ResourceBounds::parse("cpu_seconds=60,memory=256M,processes=64,wall_seconds=300")
                .unwrap();
        assert_eq!(ResourceBounds::parse(&full.to_spec()).unwrap(), full);
        assert!(ResourceBounds::default().is_empty());
        assert!(!full.is_empty());
    }

    #[test]
    fn resource_bounds_rejections_mirror_the_authored_model() {
        // One grammar, one message set with tpkg::jail::ResourceBounds.
        for (spec, frag) in [
            ("", "empty resources directive"),
            ("cpu_seconds", "is not key=value"),
            ("cpu_seconds=", "empty value"),
            ("cpu_seconds=abc", "is not a number"),
            ("cpu_seconds=0", "must be positive"),
            ("cpu_seconds=60s", "is not a number"),
            ("cpu_seconds=99999999999999999999999999", "out of range"),
            ("memory=", "empty value"),
            ("memory=M", "is not a byte count"),
            ("memory=12.5M", "unknown unit"),
            ("memory=1T", "unknown unit"),
            ("memory=0", "must be positive"),
            ("memory=17179869184G", "out of range"),
            ("processes=0", "must be positive"),
            ("wall_seconds=5m", "is not a number"),
            ("cpu=1", "unknown resources key"),
            ("memory=1M,memory=2M", "duplicate resources key"),
            ("cpu_seconds=1,,wall_seconds=2", "is not key=value"),
        ] {
            let e = ResourceBounds::parse(spec).unwrap_err();
            assert!(
                e.contains(frag),
                "spec {spec:?}: error {e:?} should mention {frag:?}"
            );
        }
    }

    #[test]
    fn jail_spec_parses_resource_directives() {
        let s = JailSpec::parse(
            "deny;/a:/w:rw;resources:cpu_seconds=60,wall_seconds=300;net:example.com",
        )
        .unwrap();
        assert_eq!(s.resources.cpu_seconds, Some(60));
        assert_eq!(s.resources.wall_seconds, Some(300));
        assert_eq!(s.resources.memory_bytes, None);
        assert_eq!(s.net_grants.len(), 1);
        assert_eq!(s.mounts.len(), 1);
        // Named rejections through the env form.
        for (spec, frag) in [
            ("deny;resources:", "empty resources directive"),
            ("deny;resources:cpu=1", "unknown resources key"),
            (
                "deny;resources:memory=1M;resources:wall_seconds=2",
                "duplicate resources directive",
            ),
        ] {
            let e = JailSpec::parse(spec).unwrap_err();
            assert!(
                e.to_string().contains(frag),
                "spec {spec:?}: error {e} should mention {frag:?}"
            );
        }
        // record composes with resources (bounds are not grants).
        let s = JailSpec::parse("record;resources:wall_seconds=60").unwrap();
        assert_eq!(s.default, PolicyDefault::Record);
        assert_eq!(s.resources.wall_seconds, Some(60));
    }

    // ---------------------------------------------------------------
    // The kernel-hardened tier (spec 08 §2.3 — `hardened` profile)
    // ---------------------------------------------------------------

    #[test]
    fn hardened_profile_parses_and_round_trips() {
        for spec in [
            "deny;hardened",
            "deny;hardened=true",
            "deny;hardened=kernel",
        ] {
            let s = JailSpec::parse(spec).unwrap();
            assert_eq!(s.hardened, Some(HardenedProfile::Kernel), "{spec}");
            assert_eq!(HardenedProfile::Kernel.as_str(), "kernel");
        }
        for spec in ["deny;hardened=false", "deny;hardened=off"] {
            let s = JailSpec::parse(spec).unwrap();
            assert_eq!(s.hardened, None, "{spec}");
        }
    }

    #[test]
    fn hardened_profile_rejections_are_named() {
        for (spec, frag) in [
            ("hardened", "requires the deny default"),
            ("open;hardened", "requires the deny default"),
            ("record;hardened", "cannot compose with record"),
            ("deny;hardened;hardened", "duplicate hardened directive"),
            ("deny;hardened=", "empty hardened profile value"),
            ("deny;hardened=strict", "unknown hardened profile"),
        ] {
            let e = JailSpec::parse(spec).unwrap_err();
            assert!(
                e.to_string().contains(frag),
                "spec {spec:?}: error {e} should mention {frag:?}"
            );
        }
    }

    #[test]
    fn kernel_grants_expose_the_effective_allow_list() {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "tebako-policy-kernel-grants-{}-{uniq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let arg = root.join("input.csv");
        std::fs::write(&arg, b"x").unwrap();
        let policy = HostPolicy::bind(
            PolicyDefault::Deny,
            vec![HostMountSpec {
                host: root.clone(),
                mount: "/work".to_string(),
                access: HostAccess::Rw,
            }],
            vec![arg.clone()],
            vec![],
        )
        .unwrap();
        let grants = policy.kernel_grants();
        let mount = grants
            .iter()
            .find(|(p, _, _)| p == &root)
            .expect("authored grant present");
        assert_eq!(mount.1, HostAccess::Rw);
        assert!(mount.2, "an authored mount may execute");
        let file = grants
            .iter()
            .find(|(p, _, _)| p == &arg)
            .expect("argument file present");
        assert_eq!(file.1, HostAccess::Ro);
        assert!(!file.2, "an argument file is data, never executed");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod airgap_policy_tests {
    use super::*;

    #[test]
    fn airgap_spec_parses_round_trips_and_refuses_net_grants() {
        let spec = JailSpec::parse("open;airgap").unwrap();
        assert!(spec.airgap);
        assert_eq!(spec.default, PolicyDefault::Open);
        let spec = JailSpec::parse("deny;airgap;hardened").unwrap();
        assert!(spec.airgap && spec.hardened == Some(HardenedProfile::Kernel));
        for bad in [
            "deny;airgap;net:example.com:443",
            "deny;airgap;airgap",
            "open;airgap;net:203.0.113.9",
        ] {
            let e = JailSpec::parse(bad).unwrap_err();
            assert!(e.to_string().contains("airgap"), "{bad}: {e}");
        }
    }

    #[test]
    fn airgap_denies_network_and_sockets_even_under_open() {
        let policy = HostPolicy::bind(PolicyDefault::Open, vec![], vec![], vec![])
            .unwrap()
            .with_airgap(true);
        assert!(policy.is_airgap());
        assert!(
            !policy.never_denies(),
            "an airgapped open policy still assigns and journals denials"
        );
        assert!(!policy.trivially_open());
        assert_eq!(policy.net_check(&["example.com"], 443), Err(libc::EPERM));
        assert_eq!(policy.socket_check(AF_INET), Err(libc::EPERM));
        assert_eq!(policy.socket_check(AF_INET6), Err(libc::EPERM));
        assert_eq!(policy.socket_check(AF_UNIX), Ok(()));
        assert!(policy.to_env_spec().contains("airgap"));

        // A non-airgap policy keeps the existing behavior.
        let open = HostPolicy::open();
        assert_eq!(open.net_check(&["example.com"], 443), Ok(()));
        assert_eq!(open.socket_check(AF_INET), Ok(()));
    }

    #[test]
    fn context_socket_check_journals_the_refusal() {
        // The engine-level gate journals event=jail-deny family=inet op=socket.
        let dir = std::env::temp_dir().join(format!(
            "tebako-tfs-airgap-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("journal.log");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        let policy = HostPolicy::bind(PolicyDefault::Open, vec![], vec![], vec![])
            .unwrap()
            .with_airgap(true)
            .with_source("airgap-test");
        {
            let mut ctx = crate::context::context().write().unwrap();
            ctx.unmount();
            ctx.set_host_policy(policy, Some(file));
        }
        let res = crate::context::context()
            .read()
            .unwrap()
            .socket_check(AF_INET);
        assert_eq!(res, Err(libc::EPERM));
        {
            let mut ctx = crate::context::context().write().unwrap();
            ctx.set_host_policy(HostPolicy::open(), None);
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("event=jail-deny family=inet op=socket source=airgap-test"),
            "{text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The kernel bounds + egress tier's grammar mirror (spec 08 §2.5,
/// tebako#1464): one grammar, one message set with `tpkg::jail`.
#[cfg(test)]
mod kernel_bounds_tier_tests {
    use super::*;

    #[test]
    fn cpu_max_parses_as_per_mille_and_round_trips() {
        let b = ResourceBounds::parse("cpu_max=150%").unwrap();
        assert_eq!(b.cpu_max_millis, Some(1500));
        assert_eq!(b.to_spec(), "cpu_max=150%");
        assert_eq!(ResourceBounds::parse("cpu_max=12.5%").unwrap().to_spec(), "cpu_max=12.5%");
        let full = ResourceBounds::parse("cpu_seconds=60,cpu_max=150%,memory=256M,processes=64,wall_seconds=300").unwrap();
        assert_eq!(ResourceBounds::parse(&full.to_spec()).unwrap(), full);
        for (bad, frag) in [
            ("cpu_max=150", "percent sign"),
            ("cpu_max=abc%", "not a percentage of one core"),
            ("cpu_max=1.2345%", "more than three fractional digits"),
            ("cpu_max=0%", "must be positive"),
        ] {
            let e = ResourceBounds::parse(bad).unwrap_err();
            assert!(e.contains(frag), "{bad}: {e}");
        }
        let e = ResourceBounds::parse("cpu=1").unwrap_err();
        assert!(e.contains("cpu_seconds|cpu_max|memory|processes|wall_seconds"), "{e}");
    }

    #[test]
    fn cpu_max_requires_the_strict_profile() {
        let e = JailSpec::parse("deny;resources:cpu_max=150%;hardened=kernel").unwrap_err().to_string();
        assert!(e.contains("cpu_max") && e.contains("strict"), "{e}");
        let ok = JailSpec::parse("deny;resources:cpu_max=150%;hardened=strict").unwrap();
        assert_eq!(ok.hardened, Some(HardenedProfile::Strict));
        assert_eq!(ok.resources.cpu_max_millis, Some(1500));
        assert_eq!(HardenedProfile::Strict.as_str(), "strict");
        assert_eq!(
            HardenedProfile::Kernel.stricter(HardenedProfile::Strict),
            HardenedProfile::Strict
        );
    }

    #[test]
    fn netns_parses_and_refuses_net_grants() {
        let spec = JailSpec::parse("deny;netns=none").unwrap();
        assert_eq!(spec.netns, Some(NetnsIsolation::None));
        let spec = JailSpec::parse("deny;netns=loopback;airgap").unwrap();
        assert_eq!(spec.netns, Some(NetnsIsolation::Loopback));
        assert!(spec.airgap);
        for bad in ["deny;netns=none;net:example.com:443", "deny;netns=none;netns=loopback", "deny;netns=", "deny;netns=host"] {
            let e = JailSpec::parse(bad).unwrap_err().to_string();
            assert!(e.contains("netns"), "{bad}: {e}");
        }
    }
}
