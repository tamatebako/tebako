//! FsContext: the process-global VFS state behind the C ABI.
//!
//! One mount table (legacy single-mount `init*` API on top of it via the
//! compat handle), the fd table (`TEBAKO_FD_FLAG`-tagged descriptors) and
//! the directory-handle table. Mirrors the C++ `FsContext`
//! (`src/c_api/fs_context.cpp`) semantics exactly; see each function's
//! comments for the errno contract.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::RwLock;

use tebako_json::Value;

use crate::backend::{Backend, EntryType, RawDirEntry, RawStat, WritableBackend};
use crate::exec_closure;
use crate::load_tier::{self, LoadTier};
use crate::mount::MountMode;
use crate::policy::{HostAccess, HostPolicy};
use crate::trace;

/// Flag bit distinguishing libtfs FDs from host OS FDs.
pub const TEBAKO_FD_FLAG: i32 = 0x4000_0000;
/// Maximum internal FD value.
pub const TEBAKO_FD_MAX: i32 = 0x0FFF_FFFF;

/// The hop bound of one symlink resolution (spec 11 §9): past it the
/// call answers `ELOOP`, matching the kernel's own bound.
pub const SYMLINK_MAX_HOPS: usize = 32;

/// Directory entry type constant (POSIX DT_REG).
pub const DT_REG: u8 = 8;
/// Directory entry type constant (POSIX DT_DIR).
pub const DT_DIR: u8 = 4;

/// `struct tebako_c_dirent` from the C API header, POSIX-dirent flavored.
#[repr(C)]
#[derive(Clone)]
pub struct TebakoCDirent {
    /// Entry name (NUL-terminated, truncated to 255 bytes like the C++ side).
    pub d_name: [libc::c_char; 256],
    /// DT_REG or DT_DIR.
    pub d_type: u8,
}

impl Default for TebakoCDirent {
    fn default() -> Self {
        TebakoCDirent {
            d_name: [0; 256],
            d_type: 0,
        }
    }
}

impl TebakoCDirent {
    fn fill_from(&mut self, entry: &RawDirEntry) {
        // strncpy semantics: zero-fill, then copy at most 255 bytes.
        self.d_name = [0; 256];
        let bytes = entry.name.as_bytes();
        let n = bytes.len().min(255);
        for (i, &b) in bytes[..n].iter().enumerate() {
            self.d_name[i] = b as libc::c_char;
        }
        self.d_type = if entry.is_dir { DT_DIR } else { DT_REG };
    }
}

/// One mounted archive.
pub struct Mount {
    /// Mount handle (never reused within a process run).
    pub handle: i32,
    /// Virtual mount point (e.g. "/__tebako__").
    pub mount_point: String,
    /// NUL-terminated mount point, boxed for a pointer stable across
    /// BTreeMap moves (tebako_get_mount_point's "valid until unmount").
    pub mount_point_c: Box<std::ffi::CString>,
    /// Archive path on disk, when mounted from a file — and, for a lazy
    /// mount (spec 39), the store entry path the byte source's image
    /// will occupy. Either way it is the mount's `TEBAKO_TFS_MOUNTS`
    /// identity: a spawned child re-reads the state at this path and
    /// rebuilds the same mount (spec 17 §2.1).
    pub archive_path: Option<Box<std::ffi::CString>>,
    /// The package slot the mount was established from, when the archive
    /// is a stitched tpkg package and a slot region was mounted (spec 17
    /// §2.1); `None` for a whole-file mount. Serialized into
    /// `TEBAKO_TFS_MOUNTS` so a spawned child re-mounts the same region.
    pub slot: Option<u32>,
    /// The image region's byte offset inside `archive_path` (0 for a
    /// whole-file mount; the slot offset for a region mount) — the POSIX
    /// map tier rebases a backend's image-relative extent onto the host
    /// file with it (spec 20 §10.3).
    pub region_offset: u64,
    /// Union members layered OVER this mount's incumbent (spec 17 §1's
    /// union mode), in shadow order — each member shadows the ones before
    /// it. Retained for `mounts_env`: the child rebuilds the union from
    /// the member list, incumbent first — a union that serialized only
    /// its incumbent would boot children with half the tree (the
    /// packed-mn POSIX jing failure: the app payload, unioned over the
    /// env image at the runtime root, never reached the java child).
    pub union_tail: Vec<UnionMember>,
    /// The backend.
    pub backend: Box<dyn Backend>,
    /// Mount mode (spec 11 §3; writes on RO mounts fail with EROFS).
    pub mode: MountMode,
}

impl Mount {
    /// Read a file's bytes from THIS mount's backend — never through the
    /// context's longest-prefix union. The per-image consumers (the alias
    /// boot's declaration capture, tebako#825) hold a specific member and
    /// must see ITS bytes: a member unioned over an incumbent would
    /// otherwise read the incumbent's copy through the union view when it
    /// carries no such entry itself. `rel` is backend-relative
    /// (`/`-separated, `""` is the mount root); `max` caps the read.
    pub fn read_file(&self, rel: &str, max: usize) -> Result<Vec<u8>, i32> {
        let st = self.backend.stat(rel)?;
        if st.entry_type != EntryType::File {
            return Err(libc::EISDIR);
        }
        if st.size < 0 {
            return Err(libc::EIO);
        }
        let want = (st.size as usize).min(max);
        let mut out = Vec::with_capacity(want.min(1 << 20));
        let mut buf = vec![0u8; 64 * 1024];
        let mut off: u64 = 0;
        while out.len() < want {
            let n = self.backend.pread(rel, &mut buf, off)?;
            if n == 0 {
                break;
            }
            let take = (want - out.len()).min(n);
            out.extend_from_slice(&buf[..take]);
            off += n as u64;
        }
        if out.len() > max {
            return Err(libc::EFBIG);
        }
        Ok(out)
    }
}

/// One union member layered over a mount's incumbent: its serialization
/// identity (the member's backend moved into the `UnionBackend`
/// composite; only the rebuild coordinates remain here).
pub struct UnionMember {
    /// Archive path on disk (union members in the driver's composition
    /// are file-backed; optional for parity with `Mount`).
    pub archive_path: Option<Box<std::ffi::CString>>,
    /// The package slot the member mounts, when any (spec 17 §2.1).
    pub slot: Option<u32>,
}

/// One open file descriptor.
pub struct FdEntry {
    /// In-image path (for fstat re-dispatch, like the C++ implementation).
    pub path: String,
    /// File size at open time.
    pub size: u64,
    /// Current position.
    pub pos: u64,
    /// Owning mount handle.
    pub owner: i32,
}

/// One open directory handle.
pub struct DirState {
    /// Snapshot of the directory's entries at opendir time.
    pub entries: Vec<RawDirEntry>,
    /// Ordinal of the entry the next readdir returns.
    pub position: usize,
    /// Owning mount handle.
    #[allow(dead_code)]
    pub owner: i32,
    /// Current entry in ABI form; the pointer returned by readdir points
    /// here and stays valid until the next readdir/closedir (boxed so the
    /// address is stable across BTreeMap moves).
    pub current: Box<TebakoCDirent>,
}

/// One registered library alias (spec 22 §2.1, phase W2): the declared
/// bare name (the manifest's own spelling — the match is
/// case-insensitive, the spelling is preserved for the journal) and the
/// alias target's boot-materialized absolute host path.
struct DlAlias {
    name: String,
    host: std::path::PathBuf,
}

/// Which interception surface a dlmap2file answer serves — the trace
/// event's op and shape follow it (spec 25 §2: the `dlopen` op carries
/// the closure walk; an fopen routing is an `open` event with the
/// `materialized` detail; internal callers emit their own op events).
#[derive(Clone, Copy)]
enum DlSurface {
    Dlopen,
    /// The load surface proper: the dlopen consumer's answer, where the
    /// load tier may serve the module from a memfd (`/proc/self/fd/<N>`,
    /// spec 22 §6, tebako#1444). Same trace event as `Dlopen`; the
    /// driver-owned `Dlopen` answer stays a real host path.
    DlopenLoad,
    Open,
    Silent,
}

/// The process-global context state (behind a lock; see [`context`]).
pub struct FsContext {
    mounts: BTreeMap<i32, Mount>,
    fd_table: BTreeMap<i32, FdEntry>,
    /// The dup class (tebako#534, spec 07 §8): alias internal fd → the
    /// canonical internal fd holding the shared open-file description.
    /// An alias carries no FdEntry of its own — every fd operation
    /// resolves through the canonical number, so the description's
    /// position is shared exactly like a POSIX dup.
    fd_alias: BTreeMap<i32, i32>,
    dir_table: BTreeMap<usize, DirState>,
    next_handle: i32,
    next_fd: i32,
    next_dir_id: usize,
    /// The mount made through the legacy single-mount `init*` API; the
    /// compat getters (`tebako_get_mount_point`, ...) report on it.
    compat_handle: Option<i32>,
    /// Per-process temp dir for dlmap2file extractions (created lazily).
    dl_tmpdir: Option<std::path::PathBuf>,
    /// The persistent dlcache tier's platform gate, resolved at
    /// construction (tebako#1026): macOS lands dlmap extractions in the
    /// leave-in-place `tebako-dlcache/<image-key>` namespace; elsewhere
    /// the per-process `tebako-dl-<hex>` leaf serves. Tests flip the
    /// field directly — the engine is platform-free.
    dl_persist: bool,
    /// The native-extension load tier (spec 22 §6, tebako#1444): how a
    /// verified extraction reaches the platform loader. `None` is the
    /// process default ([`load_tier::current`] — the platform's tier, the
    /// `TEBAKO_NO_LOAD_TIER` knob honored); tests pin an explicit tier in
    /// the field — the engine is platform-free.
    load_tier: Option<LoadTier>,
    /// The content-addressed blob store's root (the Clone tier's delivery
    /// source). `None` derives `<exec-cache base>/tebako-blobs` at use —
    /// the same seam `dl_persist` gives the engine on every platform.
    blobs_root: Option<std::path::PathBuf>,
    /// dlmap2file cache: memfs path -> extracted host path. Extractions
    /// live for the process run and are removed at teardown (atexit).
    dl_cache: BTreeMap<String, std::path::PathBuf>,
    /// The home-layout verdict per mount handle (the in-image manifest's
    /// `identity.annotations.home`, or the shipped `java_home` alias),
    /// memoized on first exec probe — see `exec_materialize`.
    home_memos: BTreeMap<i32, bool>,
    /// The app-kind verdict per mount handle (the in-image manifest's
    /// `identity.kind == "app"`), memoized on first exec probe — the
    /// app-dir rule's gate (tebako#1139, spec 22 §3 Rule E5).
    app_memos: BTreeMap<i32, bool>,
    /// The home mounts whose whole tree already materialized into the
    /// dl tmpdir this process run (extract once per mount).
    home_trees: BTreeSet<i32>,
    /// The directories whose subtree already extracted into the dl
    /// tmpdir this process run (exec_materialize_dir's extract-once set).
    dl_dirs: BTreeSet<String>,
    /// The app-operand parent directories whose subtree already
    /// materialized into the exec-materialization root this process run
    /// (the app-dir rule's extract-once set — keyed like `dl_dirs` but
    /// rooted where the closure walk answers, which on the persistent
    /// tier is NOT the dl tmpdir `dl_dirs` mirrors).
    app_dirs: BTreeSet<String>,
    /// Host-access policy (spec 08 jails): consulted on every
    /// host-passthrough path decision (a path no memfs mount claims, and
    /// the mount family's image read). Process state, not namespace state:
    /// `unmount()` deliberately does NOT reset it (fail-closed); only the
    /// `tebako_fs_host_policy` C entry replaces it.
    host_policy: HostPolicy,
    /// The open audit-journal file for policy denials (spec 08 §2),
    /// resolved and opened by the policy installer BEFORE the context
    /// guard was taken — a denial is then a bare write(2), never a path
    /// operation under the lock (see `crate::journal` for the deadlock
    /// rationale). Follows the policy: replaced alongside it, left alone
    /// by `unmount()`.
    journal: Option<std::fs::File>,
    /// The boot's registered library-alias table (spec 22 §2.1, phase
    /// W2 — the windows bare-name rule's covered surface): declared bare
    /// name → the target's boot-materialized absolute host path.
    /// Installed by the driver after the class-L extraction pass
    /// (windows boots only — the registration channel itself is
    /// platform-neutral); the DEFAULT empty table answers every name
    /// HOST, the bare-name rule's default. Process state like the
    /// policy: `unmount()` deliberately leaves it.
    dlaliases: Vec<DlAlias>,
}

impl FsContext {
    const fn new() -> Self {
        FsContext {
            mounts: BTreeMap::new(),
            fd_table: BTreeMap::new(),
            fd_alias: BTreeMap::new(),
            dir_table: BTreeMap::new(),
            next_handle: 0,
            next_fd: 1,
            next_dir_id: 1,
            compat_handle: None,
            dl_tmpdir: None,
            dl_persist: dlcache_persistent(),
            load_tier: None,
            blobs_root: None,
            dl_cache: BTreeMap::new(),
            home_memos: BTreeMap::new(),
            app_memos: BTreeMap::new(),
            home_trees: BTreeSet::new(),
            dl_dirs: BTreeSet::new(),
            app_dirs: BTreeSet::new(),
            host_policy: HostPolicy::open(),
            journal: None,
            dlaliases: Vec::new(),
        }
    }

    // ---------------------------------------------------------------
    // Host-access policy (spec 08)
    // ---------------------------------------------------------------

    /// Install the host-access policy, replacing the current one. The
    /// audit-journal file for denials (spec 08 §2) rides alongside —
    /// resolved and opened by the CALLER before the context guard was
    /// taken (`crate::journal::open_journal`), so a denial under the lock
    /// is a bare write(2), never a re-entrant path operation.
    pub fn set_host_policy(&mut self, policy: HostPolicy, journal: Option<std::fs::File>) {
        self.host_policy = policy;
        self.journal = journal;
        self.publish_fastpath();
    }

    /// Republish the lock-free mount-prefix filter (spec 11 §2.2,
    /// tebako#1447) from the current mount table and the bound policy.
    /// The filter is DERIVED state: every mutation that can change its
    /// answer (a mount point, a COW mode, the policy's never-denies
    /// class) republishes, under the context's exclusive guard — the
    /// documented writer discipline of [`crate::fastpath`].
    fn publish_fastpath(&self) {
        let points: Vec<&str> = self
            .mounts
            .values()
            .map(|m| m.mount_point.as_str())
            .collect();
        let all_read_only = self.mounts.values().all(|m| m.mode == MountMode::ReadOnly);
        crate::fastpath::publish(&points, self.host_policy.never_denies(), all_read_only);
    }

    /// Whether the installed policy decides an UNCOVERED host path's fate
    /// (see [`HostPolicy::guards_uncovered`]). A consumer that routes IO
    /// through this ABI only for paths the mounts cover asks this to widen
    /// its predicate while a jail is installed — otherwise the policy
    /// never sees the paths it exists to judge.
    pub fn host_guarded(&self) -> bool {
        self.host_policy.guards_uncovered()
    }

    /// Whether the bound policy is TRIVIALLY OPEN (see
    /// [`HostPolicy::trivially_open`]) — the open default with no mounts
    /// and no argument files. The windows spawn boundary consults it
    /// (spec 08 §5, tebako#1021): with no injection tier to carry the
    /// policy into a spawned host child, an unplanned spawn is permitted
    /// only under a trivially open policy.
    pub fn host_trivially_open(&self) -> bool {
        self.host_policy.trivially_open()
    }

    /// Gate one host-passthrough path decision against the policy.
    /// Ok(()) = allowed (answer ENOENT, the consumer passes through to the
    /// host fs as today); Err(EACCES)/Err(EROFS) = the jail's answer.
    /// Denials are journaled (spec 08 §2 — the audit journal records the
    /// path, the op class and the policy's source label) via the cached,
    /// pre-opened file: a bare write(2), no path operation under the lock.
    /// Under the record policy (spec 23 §8) ALLOWS are journaled too
    /// (`event=jail-allow`) — the "perm all and monitor" trail the
    /// `tfs needs` generator turns into a draft `needs:` block.
    ///
    /// The trace bus's jail channel (spec 25 §2) is the same decisions,
    /// formalized: every journaled decision is also a `jail` event
    /// (`record` / `allow:<source>` / `deny:<source>`). The open default
    /// stays silent on the bus exactly as on the journal — the open/stat
    /// events already carry the passthrough.
    pub fn host_check<P: AsRef<std::path::Path>>(
        &self,
        path: P,
        need: HostAccess,
    ) -> Result<(), i32> {
        let path = path.as_ref();
        let trace_start = trace::Start::now();
        match self.host_policy.check(path, need) {
            Ok(()) => {
                if self.host_policy.is_record() {
                    if let Some(journal) = &self.journal {
                        crate::journal::journal_allow(
                            journal,
                            path,
                            need,
                            self.host_policy.source(),
                        );
                    }
                }
                if let Some(start) = trace_start {
                    let verdict = if self.host_policy.is_record() {
                        Some("record".to_string())
                    } else if !self.host_policy.never_denies() {
                        Some(format!("allow:{}", self.host_policy.source()))
                    } else {
                        None
                    };
                    if let Some(verdict) = verdict {
                        trace::emit(
                            trace::Event::new(trace::Op::Jail, path.to_string_lossy(), verdict)
                                .detail("access", Value::String(need_token(need).to_string()))
                                .dur(start),
                        );
                    }
                }
                Ok(())
            }
            Err(e) => {
                if let Some(journal) = &self.journal {
                    crate::journal::journal_deny(journal, path, need, self.host_policy.source());
                }
                if let Some(start) = trace_start {
                    trace::emit(
                        trace::Event::new(
                            trace::Op::Jail,
                            path.to_string_lossy(),
                            format!("deny:{}", self.host_policy.source()),
                        )
                        .detail("access", Value::String(need_token(need).to_string()))
                        .with_errno(e)
                        .dur(start),
                    );
                }
                Err(e)
            }
        }
    }

    /// Gate one outbound-peer decision (spec 08 §2's network axis).
    /// `peers` are the candidate spellings of ONE peer — the numeric
    /// address first, then every DNS name the preload's resolver
    /// observation maps to it; `port` is the connection's destination
    /// port. Ok(()) = allowed; Err(EPERM) = the jail's refusal. Denials
    /// journal as `event=jail-deny peer=<ip>:<port> op=connect`; under
    /// the record policy allows journal as `jail-allow` — the needs
    /// generator's `network:` draft reads those lines. The journaled peer
    /// is the numeric address (peers[0]): the observed names are
    /// enforcement input, not journal material.
    pub fn net_check(&self, peers: &[&str], port: u16) -> Result<(), i32> {
        let trace_start = trace::Start::now();
        let peer = peers.first().copied().unwrap_or("?");
        // The first resolver-observed name (peers[1..]) rides the journal
        // line: the needs generator's network draft prefers a name.
        let name = peers.get(1).copied();
        match self.host_policy.net_check(peers, port) {
            Ok(()) => {
                if self.host_policy.is_record() {
                    if let Some(journal) = &self.journal {
                        crate::journal::journal_net_event(
                            journal,
                            crate::journal::JAIL_ALLOW_EVENT,
                            peer,
                            port,
                            name,
                            self.host_policy.source(),
                        );
                    }
                }
                if let Some(start) = trace_start {
                    let verdict = if self.host_policy.is_record() {
                        Some("record".to_string())
                    } else if !self.host_policy.never_denies() {
                        Some(format!("allow:{}", self.host_policy.source()))
                    } else {
                        None
                    };
                    if let Some(verdict) = verdict {
                        trace::emit(
                            trace::Event::new(trace::Op::Jail, peer, verdict)
                                .detail("op", Value::String("connect".to_string()))
                                .detail("port", Value::String(port.to_string()))
                                .dur(start),
                        );
                    }
                }
                Ok(())
            }
            Err(e) => {
                if let Some(journal) = &self.journal {
                    crate::journal::journal_net_event(
                        journal,
                        crate::journal::JAIL_DENY_EVENT,
                        peer,
                        port,
                        name,
                        self.host_policy.source(),
                    );
                }
                if let Some(start) = trace_start {
                    trace::emit(
                        trace::Event::new(
                            trace::Op::Jail,
                            peer,
                            format!("deny:{}", self.host_policy.source()),
                        )
                        .detail("op", Value::String("connect".to_string()))
                        .detail("port", Value::String(port.to_string()))
                        .with_errno(e)
                        .dur(start),
                    );
                }
                Err(e)
            }
        }
    }

    /// Gate one socket-creation attempt against the bound policy (the
    /// air-gap mode's surface, tebako#1397). Under airgap every network
    /// family is refused EPERM before the kernel creates the socket and
    /// the refusal journals `event=jail-deny family=<f> op=socket
    /// source=<s>`; AF_UNIX and other local families pass.
    pub fn socket_check(&self, domain: i32) -> Result<(), i32> {
        let trace_start = trace::Start::now();
        match self.host_policy.socket_check(domain) {
            Ok(()) => Ok(()),
            Err(e) => {
                let family = if domain == crate::policy::AF_INET {
                    "inet"
                } else if domain == crate::policy::AF_INET6 {
                    "inet6"
                } else {
                    "packet"
                };
                if let Some(journal) = &self.journal {
                    crate::journal::journal_socket_deny(journal, family, self.host_policy.source());
                }
                if let Some(start) = trace_start {
                    trace::emit(
                        trace::Event::new(
                            trace::Op::Jail,
                            format!("socket:{family}"),
                            format!("deny:{}", self.host_policy.source()),
                        )
                        .detail("op", Value::String("socket".to_string()))
                        .with_errno(e)
                        .dur(start),
                    );
                }
                Err(e)
            }
        }
    }

    // ---------------------------------------------------------------
    // Mount management
    // ---------------------------------------------------------------

    /// Legacy single-mount init: fails with EEXIST when anything is mounted.
    pub fn init_mount(&mut self, mount: Mount) -> Result<(), i32> {
        let trace_start = trace::Start::now();
        // The event's subjects are captured only when armed — disarmed,
        // the cost stays the single Start::now() branch (spec 25 §2).
        let subject = trace_start.map(|_| {
            (
                mount.mount_point.clone(),
                mount
                    .archive_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned()),
            )
        });
        let result = if self.mounts.is_empty() {
            let handle = self.insert_mount(mount);
            self.compat_handle = Some(handle);
            Ok(handle)
        } else {
            Err(libc::EEXIST)
        };
        if let Some((point, image)) = &subject {
            trace_mount(trace_start, "init", point, image.as_deref(), &result);
        }
        result.map(|_| ())
    }

    /// Insert a mount; returns its handle.
    pub fn insert_mount(&mut self, mount: Mount) -> i32 {
        let handle = self.next_handle;
        self.next_handle += 1;
        let mount = Mount { handle, ..mount };
        self.mounts.insert(mount.handle, mount);
        self.publish_fastpath();
        handle
    }

    /// Multi-mount API: validate + insert, with the C++ errno contract.
    /// `Err` on taken mount point (EEXIST) or empty mount point (EINVAL).
    pub fn mount_checked(&mut self, mount: Mount) -> Result<i32, i32> {
        let trace_start = trace::Start::now();
        let subject = trace_start.map(|_| {
            (
                mount.mount_point.clone(),
                mount
                    .archive_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned()),
            )
        });
        let result = if mount.mount_point.is_empty() {
            Err(libc::EINVAL)
        } else if self.mount_point_taken(&mount.mount_point) {
            Err(libc::EEXIST)
        } else {
            Ok(self.insert_mount(mount))
        };
        if let Some((point, image)) = &subject {
            trace_mount(trace_start, "insert", point, image.as_deref(), &result);
        }
        result
    }

    /// Multi-mount API, union mode (spec 17 §1 / spec 03 §6): `mount`'s
    /// point is already taken — merge its backend over the incumbent's
    /// as a UNION composite (the new image shadows; members stay
    /// read-only). The incumbent keeps its handle; the union view
    /// replaces its backend in place, so established fds keep their
    /// owner. `Err(EINVAL)` on an empty point, `Err(ENODEV)` when the
    /// point is free — a union needs an incumbent (a lone image is a
    /// plain exclusive mount).
    pub fn mount_union(&mut self, mount: Mount) -> Result<i32, i32> {
        let trace_start = trace::Start::now();
        let subject = trace_start.map(|_| {
            (
                mount.mount_point.clone(),
                mount
                    .archive_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned()),
            )
        });
        if mount.mount_point.is_empty() {
            if let Some((point, image)) = &subject {
                trace_mount(
                    trace_start,
                    "union",
                    point,
                    image.as_deref(),
                    &Err(libc::EINVAL),
                );
            }
            return Err(libc::EINVAL);
        }
        let Some(handle) = self
            .mounts
            .values()
            .find(|m| m.mount_point == mount.mount_point)
            .map(|m| m.handle)
        else {
            if let Some((point, image)) = &subject {
                trace_mount(
                    trace_start,
                    "union",
                    point,
                    image.as_deref(),
                    &Err(libc::ENODEV),
                );
            }
            return Err(libc::ENODEV);
        };
        let mut incumbent = self.mounts.remove(&handle).ok_or(libc::ENODEV)?;
        // The member's serialization identity outlives its backend (which
        // moves into the composite): mounts_env hands the child the full
        // member list — incumbent first, then members in shadow order —
        // so the union is rebuilt, not halved (spec 17 §2.1).
        let member = UnionMember {
            archive_path: mount.archive_path,
            slot: mount.slot,
        };
        let union = match crate::backends_union::UnionBackend::new(vec![
            incumbent.backend,
            mount.backend,
        ]) {
            Ok(union) => union,
            Err(e) => {
                if let Some((point, image)) = &subject {
                    trace_mount(trace_start, "union", point, image.as_deref(), &Err(e));
                }
                return Err(e);
            }
        };
        incumbent.union_tail.push(member);
        incumbent.backend = Box::new(union);
        self.mounts.insert(handle, incumbent);
        self.publish_fastpath();
        if let Some((point, image)) = &subject {
            trace_mount(trace_start, "union", point, image.as_deref(), &Ok(handle));
        }
        Ok(handle)
    }

    /// The mount with `handle`, when it exists (boot-time introspection:
    /// the driver journals the union set it established).
    pub fn mount_by_handle(&self, handle: i32) -> Option<&Mount> {
        self.mounts.get(&handle)
    }

    /// Unmount a single mount by handle: force-close only its own fds and
    /// dir handles (they fail with EBADF afterwards), drop the mount, and
    /// release the mount point. Handles are never reused. The dlmap cache
    /// is flushed whole (entries carry no owner; serving an extraction of
    /// the removed mount's image afterwards would be a stale leak).
    pub fn unmount_handle(&mut self, handle: i32) -> Result<(), i32> {
        let trace_start = trace::Start::now();
        let subject =
            trace_start.and_then(|_| self.mounts.get(&handle).map(|m| m.mount_point.clone()));
        let result = if self.mounts.contains_key(&handle) {
            self.fd_table.retain(|_, e| e.owner != handle);
            // Aliases whose description died with the mount die too.
            self.fd_alias
                .retain(|_, canon| self.fd_table.contains_key(canon));
            self.dir_table.retain(|_, e| e.owner != handle);
            self.mounts.remove(&handle);
            if self.compat_handle == Some(handle) {
                self.compat_handle = None;
            }
            self.dl_cache.clear();
            self.publish_fastpath();
            Ok(handle)
        } else {
            Err(libc::ENODEV)
        };
        if trace_start.is_some() {
            trace_mount(
                trace_start,
                "remove",
                subject.as_deref().unwrap_or(""),
                None,
                &result,
            );
        }
        result.map(|_| ())
    }

    /// Unmount everything; all fds and dir handles become invalid. The
    /// dlmap cache dies with the mount table: its entries are a function
    /// of THESE mounts' images, and serving them against a later table
    /// would be a stale-extraction leak (the extracted FILES linger in
    /// the per-process tmpdir until the exit cleanup — the map is what
    /// must not outlive the mounts).
    pub fn unmount(&mut self) {
        if let Some(start) = trace::Start::now() {
            trace::emit(
                trace::Event::new(trace::Op::Mount, "", "ok")
                    .detail("action", Value::String("clear".to_string()))
                    .detail("count", trace::num(self.mounts.len()))
                    .dur(start),
            );
        }
        self.mounts.clear();
        self.fd_table.clear();
        self.fd_alias.clear();
        self.dir_table.clear();
        self.next_fd = 1;
        self.next_dir_id = 1;
        self.compat_handle = None;
        self.dl_cache.clear();
        self.publish_fastpath();
    }

    pub fn is_mounted(&self) -> bool {
        !self.mounts.is_empty()
    }

    /// True when `mount_point` is already taken.
    pub fn mount_point_taken(&self, mount_point: &str) -> bool {
        self.mounts.values().any(|m| m.mount_point == mount_point)
    }

    /// Longest-prefix dispatch: the mount owning `path`, if any.
    fn find_mount(&self, path: &str) -> Option<&Mount> {
        self.mounts
            .values()
            .filter(|m| path_is_in_mount(path, &m.mount_point))
            .max_by_key(|m| m.mount_point.len())
    }

    /// The names of the mount points DIRECTLY below `path` — the
    /// synthesized directory entries a mount boundary materializes (spec
    /// 17 §1's multi-mount: a slice mounts BELOW a point dir no image
    /// holds, and stat/readdir/realpath must still walk the boundary —
    /// GEM_PATH expansion realpaths each mounted home component-wise).
    /// Sorted, deduped; never `.`/`..`.
    ///
    /// The EMPTY path answers nothing: `normalize` maps every relative
    /// cwd spelling (".", "./", "..") to "", and that spelling names the
    /// HOST's working directory — the namespace root's boundary answer
    /// belongs to the absolute "/" spelling alone. Claiming it for ""
    /// serves the synthesized root listing for the host's own cwd: the
    /// armed in-exe IO family (spec 22 §3.6) hands consumer spellings to
    /// the engine verbatim, so Dir.children(".") on a host cwd came back
    /// as the VFS root and mkmf's Dir["*.c"] source glob read empty —
    /// native-extension builds silently produced no library
    /// (tebako-runtime-ruby#326).
    fn synthesized_children(&self, path: &str) -> Vec<String> {
        if path.is_empty() {
            return Vec::new();
        }
        // The point-join keeps a trailing slash the path already has:
        // the drive root `A:/` prefixes as `A:/` — never `A://`, which
        // no point starts with and the boundary names would vanish
        // behind.
        let prefix = if path.ends_with('/') {
            path.to_string()
        } else {
            format!("{path}/")
        };
        let mut names: Vec<String> = self
            .mounts
            .values()
            .filter_map(|m| {
                let rest = m.mount_point.strip_prefix(prefix.as_str())?;
                if rest.is_empty() {
                    return None;
                }
                match rest.split('/').next() {
                    Some(first) if !first.is_empty() => Some(first.to_string()),
                    _ => None,
                }
            })
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// The synthesized directory answer for a mount-boundary ancestor:
    /// read-only like every VFS entry, zero times (images own no clock).
    fn synth_dir_stat() -> RawStat {
        RawStat {
            entry_type: EntryType::Directory,
            perms: 0o555,
            size: 0,
            mtime: 0,
        }
    }

    /// Strip the mount point: the in-image path for `path` under `mount`
    /// ("" for the mount root).
    fn relative_path<'a>(mount: &Mount, path: &'a str) -> &'a str {
        let rest = &path[mount.mount_point.len()..];
        rest.trim_start_matches('/')
    }

    /// Lexical normalization of a VFS path: `.` components dropped,
    /// `a/../` resolved (no symlink semantics — an image backend keys
    /// its entries by clean path), `..` at the root clamped. The host
    /// resolves `..` at the syscall layer; the mounts must see the same
    /// answer (ruby passes literal `lib/../x.yaml` paths through).
    ///
    /// A drive-qualified root (`A:/…` — the windows spelling of the
    /// mount namespace, spec 17 §1) is ABSOLUTE: the drive prefix is the
    /// root itself, so `A:/` normalizes to `A:/` — never to the
    /// relative-looking `A:`, which no mount holds and whose dispatch
    /// would fall off the table (a sibling mount at `A:/t` then answered
    /// in the drive root's place: the xml2rfc#18 materialize walk
    /// extracted the env image under the payload's tree and the
    /// payload's `bin/` never landed).
    fn normalize(path: &str) -> String {
        let drive = drive_prefix(path);
        let rest = &path[drive.len()..];
        let absolute = !drive.is_empty() || rest.starts_with('/');
        let mut out: Vec<&str> = Vec::new();
        for component in rest.split('/') {
            match component {
                "" | "." => {}
                ".." => {
                    out.pop();
                }
                c => out.push(c),
            }
        }
        let joined = out.join("/");
        if absolute {
            format!("{drive}/{joined}")
        } else {
            joined
        }
    }

    /// The memfs tail of a dlmap-cache path. `dlmap2file` materializes a
    /// memfs file at `<tmp>/tebako-dl-<hex>/<full memfs path>` (the
    /// per-process leaf) or — the persistent tier, tebako#1026 —
    /// `<base>/tebako-dlcache/<image-key>/<full memfs path>`; a
    /// consumer that computes paths relative to a materialized binary
    /// (dyld's @rpath probes, a dlopen'd library's own dependencies)
    /// presents paths under the marker directory. Strip it: the
    /// remainder, normalized, is the memfs original. None when no
    /// marker component is present or nothing follows it.
    fn dlmap_tail(path: &str) -> Option<String> {
        let mut components = path.split('/');
        while let Some(component) = components.next() {
            // The persistent spelling carries one extra component — the
            // segregation key — between the marker and the memfs tail.
            let skip_key = component == DLCACHE_MARKER;
            if skip_key || is_dlmap_marker(component) {
                if skip_key && components.next().is_none() {
                    return None;
                }
                let tail: Vec<&str> = components.collect();
                if tail.is_empty() {
                    return None;
                }
                return Some(Self::normalize(&format!("/{}", tail.join("/"))));
            }
        }
        None
    }

    /// The host answer for a dlmap spelling the image does not serve as
    /// a FILE (tebako#502): an unheld tail is the materialized host copy
    /// itself, and a directory tail (the mount root included) is the
    /// extraction tree's real host directory — a tree walk of our own
    /// cache (the exit cleanup's remove_dir_all proved it) must not die
    /// on the materialize answer's EISDIR. Ungated: those bytes are
    /// process-internal and the hex leaf is unauthorable as a grant.
    /// ENOENT is the open-path's host-passthrough token (the caller's
    /// real open answers for the literal path).
    fn dlmap_tree_host_answer(
        &self,
        path: &str,
        trace_start: Option<trace::Start>,
    ) -> Result<i32, i32> {
        if let Some(start) = trace_start {
            trace::emit(
                trace::Event::new(trace::Op::Open, path, "host")
                    .detail("reason", Value::String("dlmap-tree".to_string()))
                    .dur(start),
            );
        }
        Err(libc::ENOENT)
    }

    /// The host-side tail of a memfs path under an extraction root (the
    /// dlmap/exec-cache layout `<root>/<tail>`). A drive-letter memfs
    /// root (msys: `A:/t`) makes the raw join operand drive-prefixed —
    /// `Path::join` REPLACES the root on such an operand and the
    /// extraction would target the nonexistent `A:` drive, failing EIO
    /// (the msys native-extension extraction failure class the runtime
    /// factory worked around C-side, `tfs_dlmap_extract`). A
    /// drive-letter first component flattens its colon so the tail is a
    /// RELATIVE host path. Every other shape is byte-stable: `:` is a
    /// legal POSIX name and the layout is pinned. For a flattened tail
    /// the dlmap-prefix redirect (`dlmap_tail`) names a memfs path the
    /// mounts do not hold, so it falls through to the host — the
    /// extracted file answers from the host, exactly the factory
    /// helper's contract.
    fn host_tail(path: &str) -> String {
        let tail = path.trim_start_matches('/');
        let mut parts = tail.splitn(2, '/');
        let first = parts.next().unwrap_or("");
        let rest = parts.next();
        let first = if first.len() == 2
            && first.ends_with(':')
            && first
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
        {
            format!("{}_", &first[..1])
        } else {
            first.to_string()
        };
        match rest {
            Some(rest) => format!("{first}/{rest}"),
            None => first,
        }
    }

    // ---------------------------------------------------------------
    // File operations
    // ---------------------------------------------------------------

    /// tebako_fs_open: dispatch + fd allocation. Returns the public fd
    /// (with TEBAKO_FD_FLAG). One `open` trace event per call when the
    /// bus is armed (spec 25 §2): `image:<mount>` (with
    /// `dlmap_redirect`/`materialized` details when the dlmap-prefix
    /// redirect served a raw host fd — the §4 materialize-candidate
    /// signal), `host` (passthrough), `denied:<rule>` (jail source or
    /// the spec 24 §5 write gate), or `error:<errno>`.
    ///
    /// A symlink is followed (spec 11 §9) unless `O_NOFOLLOW` is set;
    /// the target is then opened as if the caller had named it.
    pub fn open(&mut self, path: &str, flags: i32) -> Result<i32, i32> {
        if crate::open_flags::translate_caller(flags).nofollow {
            let path = Self::normalize(path);
            // POSIX: O_NOFOLLOW makes a final-component link fail ELOOP
            // rather than a link entry opening as a zero-length file.
            if let Some(mount) = self.find_mount(&path) {
                let rel = Self::relative_path(mount, &path);
                if matches!(mount.backend.stat(rel), Ok(st) if st.entry_type == EntryType::Symlink)
                {
                    return Err(libc::ELOOP);
                }
            }
            return self.open_entry(&path, flags);
        }
        let resolved = self.follow_links(path)?;
        self.open_entry(&resolved, flags)
    }

    /// `open`'s dispatch body: the path is already symlink-resolved.
    fn open_entry(&mut self, path: &str, flags: i32) -> Result<i32, i32> {
        let normalized = crate::open_flags::translate_caller(flags);
        crate::metrics::record_open();
        let trace_start = trace::Start::now();
        if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
            eprintln!("[tfs] open: {path}");
        }
        if self.mounts.is_empty() {
            if let Some(start) = trace_start {
                trace::emit(
                    trace::Event::new(trace::Op::Open, path, "host")
                        .detail("reason", Value::String("no-mounts".to_string()))
                        .dur(start),
                );
            }
            return Err(libc::ENODEV);
        }
        // dlmap-prefix redirect: a path under the dlmap cache
        // (<tmp>/tebako-dl-<hex>/<memfs path>) names the materialized
        // form of a memfs path. Consumers that compute paths relative to
        // a materialized binary — dyld's @rpath probes, a dlopen'd
        // library's own dependencies — land here. Materialize the
        // original and answer with a REAL host fd: mmap-capable, unlike
        // a token fd (dyld maps what it opens). A tail the image does
        // not answer falls through to the dlmap-tree host answer below
        // (the host copy, ungated — tebako#502).
        // tebako#1196: the tier's OWN book-keeping — the digest record
        // `<copy>.tfs-digest` and the atomic-install staging file
        // `<copy>.part-<pid>` — is a HOST file written next to a landed
        // copy, never a memfs form of anything. Redirecting it re-spells
        // a cache path into the memfs namespace, where the image does
        // not hold it; the materialize path then asks the jail about a
        // memfs-spelled HOST path, and a deny jail refuses it (EACCES
        // -> the driver's "cannot be materialized"). Unjailed the same
        // fall-through is the ENOENT the caller expects, which is why
        // this only ever failed under TEBAKO_JAIL. Not a redirect: the
        // dlmap-tree host answer below serves it, ungated, exactly the
        // tebako#502 contract.
        //
        // The redirect only fires when the image ANSWERS the tail —
        // `stat` (below) and `opendir` already hold this rule; `open`
        // matched mount COVERAGE alone, and under a root-mounted
        // payload every tail is covered. Host-owned scratch inside the
        // per-process tree (the driver's `<leaf>/wrap-bin/<name>`
        // launchers, the dlcache book-keeping above) then re-spelled
        // into the memfs namespace and the covered-but-not-held
        // fall-through asked the jail about the memfs path: EACCES
        // under a deny jail (the tight-jail dogfood's launcher write,
        // tebako#1196). The image does not answer → the host copy
        // answers, ungated (spec 08 §3's dlmap-tree rule).
        let bookkeeping = path.rsplit('/').next().is_some_and(is_dlcache_bookkeeping);
        if let Some(tail) = Self::dlmap_tail(path).filter(|_| !bookkeeping) {
            let held = self.find_mount(&tail).is_some_and(|mount| {
                let rel = Self::relative_path(mount, &tail);
                mount.backend.stat(rel).is_ok()
            });
            if held {
                if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
                    eprintln!("[tfs] dlmap redirect: {path} -> {tail}");
                }
                let host = match self.dlmap2file_inner(&tail) {
                    Ok(host) => host,
                    // A dlmap spelling of a DIRECTORY (the mount root
                    // included) names the extraction tree's real host
                    // directory — a consumer walking the materialized
                    // tree (the exit cleanup's remove_dir_all proved it)
                    // must not die on the materialize answer's EISDIR.
                    // The host copy answers, exactly the tebako#502
                    // contract below.
                    Err(e) if e == libc::EISDIR => {
                        return self.dlmap_tree_host_answer(path, trace_start);
                    }
                    Err(e) => {
                        if let Some(start) = trace_start {
                            trace::emit(
                                trace::Event::new(trace::Op::Open, path, format!("error:{e}"))
                                    .detail("dlmap_redirect", Value::String(tail.clone()))
                                    .with_errno(e)
                                    .dur(start),
                            );
                        }
                        return Err(e);
                    }
                };
                return match real_open(&host, flags) {
                    Ok(fd) => {
                        if let Some(start) = trace_start {
                            let point = self
                                .find_mount(&tail)
                                .map(|m| m.mount_point.clone())
                                .unwrap_or_default();
                            trace::emit(
                                trace::Event::new(trace::Op::Open, path, format!("image:{point}"))
                                    .detail("dlmap_redirect", Value::String(tail))
                                    .detail(
                                        "materialized",
                                        Value::String(host.to_string_lossy().into_owned()),
                                    )
                                    .dur(start),
                            );
                        }
                        Ok(fd)
                    }
                    Err(e) => {
                        if let Some(start) = trace_start {
                            trace::emit(
                                trace::Event::new(trace::Op::Open, path, format!("error:{e}"))
                                    .detail("dlmap_redirect", Value::String(tail))
                                    .with_errno(e)
                                    .dur(start),
                            );
                        }
                        Err(e)
                    }
                };
            }
        }
        // tebako#502: a dlmap spelling the image did not answer above
        // names our own per-process materialized tree (the home-tree
        // layout `tebako-home-<handle>/…` or a flattened drive-letter
        // tail). Those bytes are process-internal — they rode in
        // through the extraction writes, which are likewise ungated —
        // and the per-process hex leaf is unauthorable as a grant
        // (bind canonicalizes; the path does not exist at bind time).
        // The host copy answers without the policy gate; the routing
        // below could only gate-and-ENOENT it (a tmpdir host path
        // matches no VFS mount point).
        if Self::dlmap_tail(path).is_some() {
            return self.dlmap_tree_host_answer(path, trace_start);
        }
        let Some(mount) = self.find_mount(path) else {
            // Host-passthrough decision (spec 08): the policy gates the
            // consumer's fall-through to the host fs, for reads AND writes
            // alike — Ok => ENOENT ("not ours, pass through", today's
            // answer); Err => EACCES (outside every grant under deny) or
            // EROFS (write against an ro grant).
            let need = if normalized.is_read_only() {
                HostAccess::Ro
            } else {
                HostAccess::Rw
            };
            if let Err(e) = self.host_check(path, need) {
                if let Some(start) = trace_start {
                    trace::emit(
                        trace::Event::new(
                            trace::Op::Open,
                            path,
                            format!("denied:{}", self.host_policy.source()),
                        )
                        .detail("need", Value::String(need_token(need).to_string()))
                        .with_errno(e)
                        .dur(start),
                    );
                }
                return Err(e);
            }
            if let Some(start) = trace_start {
                trace::emit(
                    trace::Event::new(trace::Op::Open, path, "host")
                        .detail("need", Value::String(need_token(need).to_string()))
                        .dur(start),
                );
            }
            return Err(libc::ENOENT);
        };
        let rel = Self::relative_path(mount, path);
        let st = match mount.backend.stat(rel) {
            Ok(st) => st,
            // A write naming a file the image does not hold: the held-tree
            // rule decides. An ancestor the image DOES hold means the write
            // lands in image territory — EROFS (never a host passthrough
            // with the wrong errno; on msys the host answer for a path on
            // a nonexistent drive is EBADF, which bundler's ProcessLock
            // does not tolerate — the 2026-08-01 boot-smoke class). Only
            // with NO held ancestor is the path a host path (spec 08):
            // the policy gates the consumer's fall-through exactly as if
            // no mount claimed it. With the app payload mounted at "/",
            // this is what keeps the host filesystem reachable.
            Err(e) if e == libc::ENOENT => {
                if !normalized.is_read_only() && self.path_is_held(path) {
                    // The spec 24 §5 write gate: EROFS, journaled.
                    self.journal_write_denial(path, &mount.mount_point);
                    if let Some(start) = trace_start {
                        trace::emit(
                            trace::Event::new(trace::Op::Open, path, "denied:write-gate")
                                .with_errno(libc::EROFS)
                                .dur(start),
                        );
                    }
                    return Err(libc::EROFS);
                }
                let need = if normalized.is_read_only() {
                    HostAccess::Ro
                } else {
                    HostAccess::Rw
                };
                if let Err(e) = self.host_check(path, need) {
                    if let Some(start) = trace_start {
                        trace::emit(
                            trace::Event::new(
                                trace::Op::Open,
                                path,
                                format!("denied:{}", self.host_policy.source()),
                            )
                            .detail("need", Value::String(need_token(need).to_string()))
                            .with_errno(e)
                            .dur(start),
                        );
                    }
                    return Err(e);
                }
                if let Some(start) = trace_start {
                    trace::emit(
                        trace::Event::new(trace::Op::Open, path, "host")
                            .detail("need", Value::String(need_token(need).to_string()))
                            .dur(start),
                    );
                }
                return Err(libc::ENOENT);
            }
            Err(e) => {
                if let Some(start) = trace_start {
                    trace::emit(
                        trace::Event::new(trace::Op::Open, path, format!("error:{e}"))
                            .with_errno(e)
                            .dur(start),
                    );
                }
                return Err(e);
            }
        };
        // Only O_RDONLY is supported: mounted content is read-only
        // (fd-based writes land with the spec 11 §7 write family;
        // path-level writes (pwrite_path & co) are gated by the mount
        // mode). A write open of an in-image file is a write into a held
        // tree by construction — the spec 24 §5 gate: EROFS, journaled.
        if !normalized.is_read_only() {
            self.journal_write_denial(path, &mount.mount_point);
            if let Some(start) = trace_start {
                trace::emit(
                    trace::Event::new(trace::Op::Open, path, "denied:write-gate")
                        .with_errno(libc::EROFS)
                        .dur(start),
                );
            }
            return Err(libc::EROFS);
        }
        match st.entry_type {
            EntryType::File => {}
            // C++ maps NotAFile -> EISDIR for any non-regular open.
            _ => {
                if let Some(start) = trace_start {
                    trace::emit(
                        trace::Event::new(trace::Op::Open, path, format!("error:{}", libc::EISDIR))
                            .with_errno(libc::EISDIR)
                            .dur(start),
                    );
                }
                return Err(libc::EISDIR);
            }
        }
        let owner = mount.handle;
        let trace_point = trace_start.map(|_| mount.mount_point.clone());
        // Alias numbers (the dup class) are live fds too — skip them.
        let mut fd = self.next_fd;
        while self.fd_alias.contains_key(&fd) {
            fd += 1;
        }
        if fd > TEBAKO_FD_MAX {
            if let Some(start) = trace_start {
                trace::emit(
                    trace::Event::new(trace::Op::Open, path, format!("error:{}", libc::EMFILE))
                        .with_errno(libc::EMFILE)
                        .dur(start),
                );
            }
            return Err(libc::EMFILE);
        }
        self.next_fd = fd + 1;
        self.fd_table.insert(
            fd,
            FdEntry {
                path: path.to_string(),
                size: st.size.max(0) as u64,
                pos: 0,
                owner,
            },
        );
        if let (Some(start), Some(point)) = (trace_start, trace_point) {
            trace::emit(
                trace::Event::new(trace::Op::Open, path, format!("image:{point}")).dur(start),
            );
        }
        Ok(fd | TEBAKO_FD_FLAG)
    }

    /// The canonical internal number for an internal number: a dup alias
    /// resolves to the description holder, anything else is its own
    /// canonical.
    fn canonical_fd(&self, internal: i32) -> i32 {
        self.fd_alias.get(&internal).copied().unwrap_or(internal)
    }

    fn lookup_fd(&self, fd: i32) -> Option<(i32, &FdEntry)> {
        if (fd & TEBAKO_FD_FLAG) == 0 {
            return None;
        }
        let internal = self.canonical_fd(fd & !TEBAKO_FD_FLAG);
        self.fd_table.get(&internal).map(|e| (internal, e))
    }

    fn lookup_fd_mut(&mut self, fd: i32) -> Option<(i32, &mut FdEntry)> {
        if (fd & TEBAKO_FD_FLAG) == 0 {
            return None;
        }
        let internal = self.canonical_fd(fd & !TEBAKO_FD_FLAG);
        self.fd_table.get_mut(&internal).map(|e| (internal, e))
    }

    /// tebako_fs_read.
    pub fn read(&mut self, fd: i32, buf: &mut [u8]) -> Result<usize, i32> {
        let (internal, path, owner, pos, size) = {
            let (internal, entry) = self.lookup_fd(fd).ok_or(libc::EBADF)?;
            (
                internal,
                entry.path.clone(),
                entry.owner,
                entry.pos,
                entry.size,
            )
        };
        let mount = self.mounts.get(&owner).ok_or(libc::EBADF)?;
        let rel = Self::relative_path(mount, &path).to_string();
        if pos >= size || buf.is_empty() {
            return Ok(0);
        }
        let want = std::cmp::min(buf.len() as u64, size - pos) as usize;
        let n = mount.backend.pread(&rel, &mut buf[..want], pos)?;
        crate::metrics::record_read(n as u64);
        let entry = self.fd_table.get_mut(&internal).ok_or(libc::EBADF)?;
        entry.pos += n as u64;
        Ok(n)
    }

    /// tebako_fs_pread (position untouched).
    pub fn pread(&self, fd: i32, buf: &mut [u8], offset: i64) -> Result<usize, i32> {
        if offset < 0 {
            return Err(libc::EINVAL);
        }
        let (_, entry) = self.lookup_fd(fd).ok_or(libc::EBADF)?;
        let mount = self.mounts.get(&entry.owner).ok_or(libc::EBADF)?;
        let rel = Self::relative_path(mount, &entry.path);
        let offset = offset as u64;
        if offset >= entry.size || buf.is_empty() {
            return Ok(0);
        }
        let want = std::cmp::min(buf.len() as u64, entry.size - offset) as usize;
        let n = mount.backend.pread(rel, &mut buf[..want], offset)?;
        crate::metrics::record_read(n as u64);
        Ok(n)
    }

    /// The POSIX map tier's direct-map answer for an open memfs fd
    /// (spec 20 §10.3, `tebako_fs_map_extent`): the mount's archive file
    /// and the absolute host file offset of a page-aligned image extent
    /// covering `[offset, offset + len)` of the fd's file. `ENOTSUP` is
    /// the NAMED fallback — the caller keeps the read-and-fill
    /// (materialize) mapping — for a memory mount, an image without the
    /// index, a file without an aligned extent (inlined or compressed
    /// content), a transform above the image (COW overlay, ENC, union),
    /// a range crossing the extent, or an offset the OS page size
    /// cannot map.
    pub fn map_extent(
        &self,
        fd: i32,
        offset: u64,
        len: u64,
    ) -> Result<(String, crate::backend::MapExtent), i32> {
        if len == 0 {
            return Err(libc::EINVAL);
        }
        let (_, entry) = self.lookup_fd(fd).ok_or(libc::EBADF)?;
        let mount = self.mounts.get(&entry.owner).ok_or(libc::EBADF)?;
        let rel = Self::relative_path(mount, &entry.path);
        let Some(extent) = mount.backend.map_extent(rel) else {
            return Err(libc::ENOTSUP);
        };
        let Some(archive) = mount.archive_path.as_ref() else {
            return Err(libc::ENOTSUP); // a memory mount has no file to map
        };
        let end = offset.checked_add(len).ok_or(libc::ENOTSUP)?;
        if end > extent.len {
            return Err(libc::ENOTSUP);
        }
        let host_offset = mount
            .region_offset
            .checked_add(extent.offset)
            .and_then(|base| base.checked_add(offset))
            .ok_or(libc::ENOTSUP)?;
        #[cfg(unix)]
        if host_offset % crate::map_tier::page_size() != 0 {
            return Err(libc::ENOTSUP);
        }
        let archive = archive.to_string_lossy().into_owned();
        Ok((
            archive,
            crate::backend::MapExtent {
                offset: host_offset,
                len,
            },
        ))
    }

    /// tebako_fs_lseek.
    pub fn lseek(&mut self, fd: i32, offset: i64, whence: i32) -> Result<i64, i32> {
        let (_, entry) = self.lookup_fd_mut(fd).ok_or(libc::EBADF)?;
        let size = entry.size as i64;
        let target = match whence {
            libc::SEEK_SET => offset,
            libc::SEEK_CUR => entry.pos as i64 + offset,
            libc::SEEK_END => size + offset,
            _ => return Err(libc::EINVAL),
        };
        if !(0..=size).contains(&target) {
            return Err(libc::EINVAL);
        }
        entry.pos = target as u64;
        Ok(target)
    }

    /// tebako_fs_close. An alias close drops only the alias (the
    /// description lives on); closing the description holder while
    /// aliases live PROMOTES the lowest-numbered alias — POSIX's "the
    /// description dies with its last fd".
    pub fn close(&mut self, fd: i32) -> Result<(), i32> {
        if (fd & TEBAKO_FD_FLAG) == 0 {
            return Err(libc::EBADF);
        }
        let internal = fd & !TEBAKO_FD_FLAG;
        if self.fd_alias.remove(&internal).is_some() {
            return Ok(());
        }
        match self.fd_table.remove(&internal) {
            Some(entry) => {
                let promoted = self
                    .fd_alias
                    .iter()
                    .find(|(_, canon)| **canon == internal)
                    .map(|(alias, _)| *alias);
                if let Some(alias) = promoted {
                    self.fd_alias.remove(&alias);
                    // The remaining clones follow the description to its
                    // new holder number.
                    for canon in self.fd_alias.values_mut() {
                        if *canon == internal {
                            *canon = alias;
                        }
                    }
                    self.fd_table.insert(alias, entry);
                }
                Ok(())
            }
            None => Err(libc::EBADF),
        }
    }

    /// The dup class (tebako#534, spec 07 §8): clone `fd`'s open-file
    /// description onto the lowest free internal number ≥ `min` (the
    /// fcntl(F_DUPFD) shape; the shim's plain dup passes 0). The clone is
    /// an alias record, not a second FdEntry — the description's
    /// position is shared. Errors: EBADF (`fd` is not a live memfs fd),
    /// EINVAL (negative `min` — the kernel's F_DUPFD answer), EMFILE
    /// (the flagged fd space is exhausted).
    pub fn dup(&mut self, fd: i32, min: i32) -> Result<i32, i32> {
        let (canonical, _) = self.lookup_fd(fd).ok_or(libc::EBADF)?;
        if min < 0 {
            return Err(libc::EINVAL);
        }
        let mut n = min.max(1);
        while self.fd_table.contains_key(&n) || self.fd_alias.contains_key(&n) {
            n += 1;
        }
        if n > TEBAKO_FD_MAX {
            return Err(libc::EMFILE);
        }
        self.fd_alias.insert(n, canonical);
        Ok(n | TEBAKO_FD_FLAG)
    }

    /// dup2: `new` (a flagged number the shim chose) is atomically closed
    /// when live and rebound as an alias of `old`'s description; the
    /// target resolves to the SAME VFS file. `new == old` is the POSIX
    /// no-op, EBADF-checked first. An unflagged `new` is EINVAL here —
    /// the shim answers ENOTSUP for a HOST-numbered target before the
    /// engine is consulted (a host number cannot carry the flag bit the
    /// fd routing keys on, spec 07 §8).
    pub fn dup2(&mut self, old: i32, new: i32) -> Result<i32, i32> {
        let _ = self.lookup_fd(old).ok_or(libc::EBADF)?;
        if new == old {
            return Ok(new);
        }
        if (new & TEBAKO_FD_FLAG) == 0 {
            return Err(libc::EINVAL);
        }
        let internal_new = new & !TEBAKO_FD_FLAG;
        if internal_new == 0 {
            return Err(libc::EINVAL);
        }
        // Close a live target with full alias/promotion semantics. In the
        // edge where the target HELD old's description, the close
        // promoted an alias — re-resolve through old afterwards so the
        // rebind lands on the description wherever it now lives.
        let _ = self.close(new);
        let (canonical, _) = self.lookup_fd(old).ok_or(libc::EBADF)?;
        self.fd_alias.insert(internal_new, canonical);
        Ok(new)
    }

    // ---------------------------------------------------------------
    // Directory operations
    // ---------------------------------------------------------------

    /// tebako_fs_opendir. Returns the raw dir-handle id. A symlink to a
    /// directory is followed (spec 11 §9), as POSIX opendir(3) does.
    pub fn opendir(&mut self, path: &str) -> Result<usize, i32> {
        let resolved = self.follow_links(path)?;
        self.opendir_entry(&resolved)
    }

    /// `opendir`'s body: the path is already symlink-resolved.
    fn opendir_entry(&mut self, path: &str) -> Result<usize, i32> {
        let path = &Self::normalize(path);
        if self.mounts.is_empty() {
            return Err(libc::ENODEV);
        }
        // tebako#502 (see open()): a dlmap spelling names our own
        // materialized tree — the host directory answers, ungated.
        if Self::dlmap_tail(path).is_some() {
            return Err(libc::ENOENT);
        }
        let (entries, owner) = match self.find_mount(path) {
            Some(mount) => {
                let rel = Self::relative_path(mount, path);
                let entries = match mount.backend.read_dir(rel) {
                    Ok(mut entries) => {
                        // The mount-boundary merge: mount points BELOW this
                        // dir join the image's own listing (a point dir the
                        // image also holds keeps its entry — the name
                        // dedupes).
                        for name in self.synthesized_children(path) {
                            if !entries.iter().any(|e| e.name == name) {
                                entries.push(RawDirEntry { name, is_dir: true });
                            }
                        }
                        entries
                    }
                    // Covered but not held: a host path (see open()) —
                    // unless a mount lives BELOW, in which case the
                    // boundary answers with the synthesized listing of its
                    // mounted children.
                    Err(e) if e == libc::ENOENT => {
                        let synth = self.synthesized_children(path);
                        if synth.is_empty() {
                            self.host_check(path, HostAccess::Ro)?;
                            return Err(libc::ENOENT);
                        }
                        synth
                            .into_iter()
                            .map(|name| RawDirEntry { name, is_dir: true })
                            .collect()
                    }
                    Err(e) => return Err(e),
                };
                (entries, mount.handle)
            }
            // No mount owns the path: a mount-boundary ancestor answers
            // with the synthesized listing of its mounted children — the
            // same materialization stat() performs, reachable now that
            // path_is_embedded claims the boundary (tebako#615). The
            // listing owns no mount: owner -1 never matches the unmount
            // sweep. Anything else is the host-passthrough decision
            // (spec 08), see open().
            None => {
                let synth = self.synthesized_children(path);
                if synth.is_empty() {
                    self.host_check(path, HostAccess::Ro)?;
                    return Err(libc::ENOENT);
                }
                let entries = synth
                    .into_iter()
                    .map(|name| RawDirEntry { name, is_dir: true })
                    .collect();
                (entries, -1)
            }
        };
        let id = self.next_dir_id;
        self.next_dir_id += 1;
        self.dir_table.insert(
            id,
            DirState {
                entries,
                position: 0,
                owner,
                current: Box::default(),
            },
        );
        Ok(id)
    }

    /// The image's OWN directory listing at `path`: the owning mount's
    /// backend entries, unmerged — no mount-boundary names, no host
    /// fallthrough. The materialize tier's tree walk extracts one
    /// image's own bytes into its own tree; a sibling mount BELOW the
    /// point (`A:/t` beside the drive root `A:/`) owns a DIFFERENT
    /// image with its own extraction, so its boundary name must never
    /// join this listing (the interpreter-facing [`opendir`] keeps the
    /// spec 17 §1 merge). Unsorted — callers own their determinism.
    pub fn image_read_dir(&mut self, path: &str) -> Result<Vec<String>, i32> {
        let path = &Self::normalize(path);
        if self.mounts.is_empty() {
            return Err(libc::ENODEV);
        }
        let mount = self.find_mount(path).ok_or(libc::ENODEV)?;
        let rel = Self::relative_path(mount, path);
        mount
            .backend
            .read_dir(rel)
            .map(|entries| entries.into_iter().map(|e| e.name).collect())
    }

    /// tebako_fs_readdir: fill the handle's current-entry buffer; Ok(false)
    /// at end of directory.
    pub fn readdir_abi(&mut self, dir: usize) -> Result<bool, i32> {
        let state = self.dir_table.get_mut(&dir).ok_or(libc::EBADF)?;
        if state.position >= state.entries.len() {
            return Ok(false);
        }
        let entry = state.entries[state.position].clone();
        state.position += 1;
        state.current.fill_from(&entry);
        Ok(true)
    }

    /// Pointer to the handle's current-entry buffer (NULL when unknown).
    pub fn dir_current_ptr(&self, dir: usize) -> *const TebakoCDirent {
        self.dir_table
            .get(&dir)
            .map(|s| std::ptr::from_ref(s.current.as_ref()))
            .unwrap_or(std::ptr::null())
    }

    /// Owned copy of the handle's current entry (additive; the preload
    /// shim's readdir fills a native `struct dirent` from it without
    /// touching raw pointers).
    pub fn dir_current(&self, dir: usize) -> Option<TebakoCDirent> {
        self.dir_table.get(&dir).map(|s| s.current.as_ref().clone())
    }

    /// tebako_fs_closedir.
    pub fn closedir(&mut self, dir: usize) -> Result<(), i32> {
        match self.dir_table.remove(&dir) {
            Some(_) => Ok(()),
            None => Err(libc::EBADF),
        }
    }

    /// tebako_fs_dir_is_embedded: registry-membership test.
    pub fn dir_is_embedded(&self, dir: usize) -> bool {
        self.dir_table.contains_key(&dir)
    }

    /// tebako_fs_telldir: ordinal of the entry the next readdir returns.
    pub fn telldir(&self, dir: usize) -> Result<i64, i32> {
        let state = self.dir_table.get(&dir).ok_or(libc::EBADF)?;
        Ok(state.position as i64)
    }

    /// tebako_fs_rewinddir.
    pub fn rewinddir(&mut self, dir: usize) -> Result<(), i32> {
        let state = self.dir_table.get_mut(&dir).ok_or(libc::EBADF)?;
        state.position = 0;
        Ok(())
    }

    /// tebako_fs_seekdir (index-based cookies; seeking past the end leaves
    /// the stream at end-of-directory).
    pub fn seekdir(&mut self, dir: usize, pos: i64) -> Result<(), i32> {
        if pos < 0 {
            return Err(libc::EINVAL);
        }
        let state = self.dir_table.get_mut(&dir).ok_or(libc::EBADF)?;
        state.position = (pos as usize).min(state.entries.len());
        Ok(())
    }

    // ---------------------------------------------------------------
    // Symlinks (spec 11 §9)
    // ---------------------------------------------------------------

    /// Read a symlink entry's stored target. Never followed: `EINVAL`
    /// when `path` holds an entry that is not a link, `ENOENT` when no
    /// mount owns the path or the entry is missing.
    pub fn readlink(&self, path: &str) -> Result<String, i32> {
        let path = Self::normalize(path);
        let mount = self.find_mount(&path).ok_or(libc::ENOENT)?;
        let rel = Self::relative_path(mount, &path);
        mount.backend.read_link(rel)
    }

    /// Where a link at `link` points: a relative target joins the link's
    /// own directory, an absolute one keeps its root (a drive-qualified
    /// link stays in its drive — `/y` inside `A:/t` means `A:/y`).
    fn link_destination(link: &str, target: &str) -> String {
        if target.starts_with('/') {
            let drive = drive_prefix(link);
            return Self::normalize(&format!("{drive}{target}"));
        }
        if !drive_prefix(target).is_empty() {
            return Self::normalize(target);
        }
        let dir = link.rsplit_once('/').map_or("", |(d, _)| d);
        Self::normalize(&format!("{dir}/{target}"))
    }

    /// Resolve `path` through its symlink hops (spec 11 §9): relative
    /// targets stay in the link's tree, absolute targets go through the
    /// router, so a cross-mount link lands in the mount that owns its
    /// target. A target outside every mount is a host path and is left
    /// to the caller's ordinary routing (and the jail). `ELOOP` past
    /// [`SYMLINK_MAX_HOPS`], like POSIX.
    fn follow_links(&self, path: &str) -> Result<String, i32> {
        let mut current = Self::normalize(path);
        for _ in 0..SYMLINK_MAX_HOPS {
            let Some(mount) = self.find_mount(&current) else {
                return Ok(current);
            };
            let rel = Self::relative_path(mount, &current);
            match mount.backend.stat(rel) {
                Ok(st) if st.entry_type == EntryType::Symlink => {}
                _ => return Ok(current),
            }
            let target = mount.backend.read_link(rel)?;
            current = Self::link_destination(&current, &target);
        }
        Err(libc::ELOOP)
    }

    /// The canonical spelling of `path` (spec 11 §9): the link hops are
    /// followed — `stat`'s resolution — and the RESOLVED spelling is
    /// returned rather than the link's. A dangling link answers `ENOENT`
    /// (its target does not exist) and a cycle `ELOOP`, which is what
    /// `realpath(3)` owes its callers. A path outside every mount comes
    /// back unchanged, so the caller's host routing still applies.
    pub fn canonical(&self, path: &str) -> Result<String, i32> {
        let resolved = self.follow_links(path)?;
        self.stat(&resolved)?;
        Ok(resolved)
    }

    /// tebako_fs_stat: POSIX stat — the link is followed.
    pub fn stat_following(&self, path: &str) -> Result<RawStat, i32> {
        let resolved = self.follow_links(path)?;
        self.stat(&resolved)
    }

    // ---------------------------------------------------------------
    // Metadata
    // ---------------------------------------------------------------

    /// tebako_fs_lstat: the entry itself, links never followed.
    pub fn stat(&self, path: &str) -> Result<RawStat, i32> {
        let path = &Self::normalize(path);
        crate::metrics::record_stat();
        let trace_start = trace::Start::now();
        if self.mounts.is_empty() {
            if let Some(start) = trace_start {
                trace::emit(
                    trace::Event::new(trace::Op::Stat, path, "host")
                        .detail("reason", Value::String("no-mounts".to_string()))
                        .dur(start),
                );
            }
            return Err(libc::ENODEV);
        }
        // dlmap-prefix redirect (see open()): answer with the memfs
        // original's metadata — the materialized copy open() hands out
        // carries the same content and permissions.
        if let Some(tail) = Self::dlmap_tail(path) {
            if let Some(mount) = self.find_mount(&tail) {
                let rel = Self::relative_path(mount, &tail);
                if let Ok(st) = mount.backend.stat(rel) {
                    if let Some(start) = trace_start {
                        trace::emit(
                            trace::Event::new(
                                trace::Op::Stat,
                                path,
                                format!("image:{}", mount.mount_point),
                            )
                            .detail("dlmap_redirect", Value::String(tail))
                            .dur(start),
                        );
                    }
                    return Ok(st);
                }
            }
        }
        // tebako#502 (see open()): a dlmap spelling the image did not
        // answer is our own materialized tree — the host copy answers,
        // ungated.
        if Self::dlmap_tail(path).is_some() {
            if let Some(start) = trace_start {
                trace::emit(
                    trace::Event::new(trace::Op::Stat, path, "host")
                        .detail("reason", Value::String("dlmap-tree".to_string()))
                        .dur(start),
                );
            }
            return Err(libc::ENOENT);
        }
        let Some(mount) = self.find_mount(path) else {
            // A mount-boundary ancestor: no mount owns the path, but a
            // mount lives BELOW it — the synthesized directory answers
            // (see opendir).
            if !self.synthesized_children(path).is_empty() {
                if let Some(start) = trace_start {
                    trace::emit(
                        trace::Event::new(trace::Op::Stat, path, "synth")
                            .detail("reason", Value::String("mount-ancestor".to_string()))
                            .dur(start),
                    );
                }
                return Ok(Self::synth_dir_stat());
            }
            // Host-passthrough decision (spec 08), see open().
            if let Err(e) = self.host_check(path, HostAccess::Ro) {
                if let Some(start) = trace_start {
                    trace::emit(
                        trace::Event::new(
                            trace::Op::Stat,
                            path,
                            format!("denied:{}", self.host_policy.source()),
                        )
                        .with_errno(e)
                        .dur(start),
                    );
                }
                return Err(e);
            }
            if let Some(start) = trace_start {
                trace::emit(trace::Event::new(trace::Op::Stat, path, "host").dur(start));
            }
            return Err(libc::ENOENT);
        };
        let rel = Self::relative_path(mount, path);
        match mount.backend.stat(rel) {
            // Covered but not held: a host path (see open()) — unless a
            // mount lives BELOW, in which case the boundary answers with
            // the synthesized directory (the image's own entry always
            // wins: it answers Ok above and never reaches this arm).
            Err(e) if e == libc::ENOENT => {
                if !self.synthesized_children(path).is_empty() {
                    if let Some(start) = trace_start {
                        trace::emit(
                            trace::Event::new(trace::Op::Stat, path, "synth")
                                .detail("reason", Value::String("mount-ancestor".to_string()))
                                .dur(start),
                        );
                    }
                    return Ok(Self::synth_dir_stat());
                }
                if let Err(e) = self.host_check(path, HostAccess::Ro) {
                    if let Some(start) = trace_start {
                        trace::emit(
                            trace::Event::new(
                                trace::Op::Stat,
                                path,
                                format!("denied:{}", self.host_policy.source()),
                            )
                            .with_errno(e)
                            .dur(start),
                        );
                    }
                    return Err(e);
                }
                if let Some(start) = trace_start {
                    trace::emit(trace::Event::new(trace::Op::Stat, path, "host").dur(start));
                }
                Err(libc::ENOENT)
            }
            Err(e) => {
                if let Some(start) = trace_start {
                    trace::emit(
                        trace::Event::new(trace::Op::Stat, path, format!("error:{e}"))
                            .with_errno(e)
                            .dur(start),
                    );
                }
                Err(e)
            }
            Ok(st) => {
                if let Some(start) = trace_start {
                    trace::emit(
                        trace::Event::new(
                            trace::Op::Stat,
                            path,
                            format!("image:{}", mount.mount_point),
                        )
                        .dur(start),
                    );
                }
                Ok(st)
            }
        }
    }

    /// tebako_fs_fstat (re-dispatched by the fd's path, like C++).
    pub fn fstat(&self, fd: i32) -> Result<RawStat, i32> {
        let (_, entry) = self.lookup_fd(fd).ok_or(libc::EBADF)?;
        let path = entry.path.clone();
        self.stat(&path)
    }

    // ---------------------------------------------------------------
    // Write operations (mount-mode gated; spec 11 §3/§4)
    //
    // Path-level writes route to the backend's WritableBackend view:
    // RO mounts fail EROFS (unchanged behavior), mounts whose backend
    // has no write view fail ENOTSUP. fd-based writes (the spec 11 §7
    // write family) are a later, additive milestone.
    //
    // The spec 24 §5 write gate: a denied write into a HELD tree is
    // journaled `event=vfs-deny op=write` (best-effort — only when a
    // journal rides the installed policy; the EROFS answer never
    // depends on it). Two denials journal: an RO mount's EROFS on a
    // held path, and a gated COW mount's out-of-area EROFS.
    // ---------------------------------------------------------------

    /// Journal one write-gate denial (spec 24 §5) — best-effort, silent
    /// when no journal is installed.
    fn journal_write_denial(&self, path: &str, mount_point: &str) {
        if let Some(journal) = &self.journal {
            crate::journal::journal_vfs_deny(
                journal,
                std::path::Path::new(path),
                HostAccess::Rw,
                mount_point,
                None,
            );
        }
    }

    /// The writable backend owning `path`, with its mount and the
    /// in-image path.
    fn writable_for(&self, path: &str) -> Result<(&Mount, &dyn WritableBackend, String), i32> {
        let path = &Self::normalize(path);
        if self.mounts.is_empty() {
            return Err(libc::ENODEV);
        }
        let mount = self.find_mount(path).ok_or(libc::ENOENT)?;
        if mount.mode == MountMode::ReadOnly {
            // The write gate (spec 24 §5): a write into a held tree is
            // EROFS and journaled. A covered-but-not-held path is host
            // territory — the same EROFS (the path write family does no
            // passthrough) but never a vfs-deny line.
            if self.path_is_held(path) {
                self.journal_write_denial(path, &mount.mount_point);
            }
            return Err(libc::EROFS);
        }
        let rel = Self::relative_path(mount, path).to_string();
        let w = mount.backend.writable().ok_or(libc::ENOTSUP)?;
        Ok((mount, w, rel))
    }

    /// Dispatch one write verb, journaling the gated COW mount's
    /// out-of-area EROFS (spec 24 §5 — on a COW mount EROFS comes only
    /// from the declared-area gate; the overlay's own host failures
    /// surface as their own errnos).
    fn write_gated<T>(&self, mount: &Mount, path: &str, result: Result<T, i32>) -> Result<T, i32> {
        match result {
            Err(e) if e == libc::EROFS && mount.mode == MountMode::Cow => {
                self.journal_write_denial(path, &mount.mount_point);
                Err(e)
            }
            r => r,
        }
    }

    /// Write `data` at `offset` in `path` (COW: copy-up into the overlay).
    pub fn pwrite_path(&self, path: &str, data: &[u8], offset: u64) -> Result<usize, i32> {
        let (mount, w, rel) = self.writable_for(path)?;
        self.write_gated(mount, path, w.pwrite(&rel, data, offset))
    }

    /// Truncate `path` to `len` bytes.
    pub fn truncate_path(&self, path: &str, len: u64) -> Result<(), i32> {
        let (mount, w, rel) = self.writable_for(path)?;
        self.write_gated(mount, path, w.truncate(&rel, len))
    }

    /// Create a single directory.
    pub fn mkdir_path(&self, path: &str, perms: u32) -> Result<(), i32> {
        let (mount, w, rel) = self.writable_for(path)?;
        self.write_gated(mount, path, w.mkdir(&rel, perms))
    }

    /// Remove a file, symlink or empty directory (COW: whiteouts the
    /// base entry).
    pub fn remove_path(&self, path: &str) -> Result<(), i32> {
        let (mount, w, rel) = self.writable_for(path)?;
        self.write_gated(mount, path, w.remove(&rel))
    }

    // ---------------------------------------------------------------
    // Utility
    // ---------------------------------------------------------------

    /// tebako_path_is_embedded. Coverage is the mount table's claim on
    /// the NAMESPACE, not only the points below a mount: a mount-boundary
    /// ancestor (no mount owns it, but a mount lives BELOW it — spec 17
    /// §1's synthesized directories) is covered too, so the interpreter's
    /// route gate hands stat/opendir to the engine for the boundary walk
    /// even when nothing mounts at `/` (tebako#615).
    pub fn path_is_embedded(&self, path: &str) -> bool {
        self.find_mount(path).is_some() || !self.synthesized_children(path).is_empty()
    }

    /// tebako_fs_mount_of: the mount point of the longest-prefix mount
    /// covering `path` — the coverage answer behind `path_is_embedded`,
    /// in string form (spec 22 phase 1's mount-decision helper: an
    /// interposed load names the mount that owns the path). Same lexical
    /// discipline as the coverage check — no normalization; the caller's
    /// spelling is the dispatch input, so a Some here is exactly the
    /// `path_is_embedded` == true case.
    pub fn mount_point_of(&self, path: &str) -> Option<String> {
        self.find_mount(path).map(|m| m.mount_point.clone())
    }

    /// A mount HOLDS `path` — the write gate's discriminator. An entry
    /// existing at `path` in the image is held; so is a path whose
    /// deepest EXISTING in-image ancestor is held (a write into a held
    /// tree writes into the image's territory — EROFS, never a silent
    /// host passthrough with the wrong errno). A covered path with NO
    /// existing in-image ancestor is a host path (the spec 08
    /// passthrough, same as open/stat): with a `/` mount in play, this
    /// is what keeps host writes legal.
    pub fn path_is_held(&self, path: &str) -> bool {
        let path = &Self::normalize(path);
        let Some(mount) = self.find_mount(path) else {
            return false;
        };
        let mut relative = Self::relative_path(mount, path).to_string();
        loop {
            let held_here = mount.backend.has_entry_or_children(&relative);
            tebako_log::log!(
                tebako_log::Level::Trace,
                "tfs",
                "path_is_held path={path} probe={relative} held_here={held_here}"
            );
            if held_here {
                return true;
            }
            let Some((parent, _)) = relative.rsplit_once('/') else {
                return false;
            };
            relative = parent.to_string();
        }
    }

    /// The mount table as structured decls (spec 17 §2.1) — the same
    /// establishment order [`mounts_env`](Self::mounts_env) serializes.
    /// Spec 30's spawn planner composes child `--tebako-image` triples
    /// from these directly.
    pub fn mount_decls(&self) -> Vec<crate::mount_spec::MountDecl> {
        let mut decls: Vec<crate::mount_spec::MountDecl> = Vec::new();
        for mount in self.mounts.values() {
            if let Some(archive) = mount.archive_path.as_ref() {
                decls.push(crate::mount_spec::MountDecl {
                    image: archive.to_string_lossy().into_owned(),
                    slot: mount.slot,
                    mount: mount.mount_point.clone(),
                });
            }
            for member in &mount.union_tail {
                if let Some(archive) = member.archive_path.as_ref() {
                    decls.push(crate::mount_spec::MountDecl {
                        image: archive.to_string_lossy().into_owned(),
                        slot: member.slot,
                        mount: mount.mount_point.clone(),
                    });
                }
            }
        }
        decls
    }

    /// The mount table in the `TEBAKO_TFS_MOUNTS` grammar
    /// ("image[:slot]:mount,image[:slot]:mount,…" — spec 17 §2.1) — the
    /// env a spawned child needs to re-establish this namespace through
    /// the preload shim. Only file-backed mounts serialize; memory mounts
    /// have no image path and are skipped (a child cannot remount them
    /// anyway). A mount established from a package slot carries its slot
    /// field, so the child mounts the same region — never the whole
    /// package file.
    pub fn mounts_env(&self) -> Option<std::ffi::CString> {
        // Establishment order (handles ascend in mount order); a union's
        // members follow their incumbent in shadow order, so the child's
        // repeated-point-as-union rebuild (spec 17 §2.1) layers exactly
        // this union.
        let decls = self.mount_decls();
        if decls.is_empty() {
            None
        } else {
            std::ffi::CString::new(crate::mount_spec::to_env_spec(&decls)).ok()
        }
    }

    // ---------------------------------------------------------------
    // Extraction
    // ---------------------------------------------------------------

    /// tebako_fs_extract_all: one mount extracts directly into `dest`;
    /// multiple mounts each extract into `<dest>/<mount-point-basename>`.
    /// Returns the count of SKIPPED symlinks (no backend carries
    /// readlink today — skipped, counted, never silent).
    pub fn extract_all(&mut self, dest: &std::path::Path) -> Result<usize, i32> {
        if self.mounts.is_empty() {
            return Err(libc::ENODEV);
        }
        // The destination is a host-WRITE decision (spec 08): the policy
        // must grant it before any memfs content lands on the host.
        self.host_check(dest, HostAccess::Rw)?;
        if std::fs::create_dir_all(dest).is_err() {
            return Err(libc::EIO);
        }
        let mut skipped = 0usize;
        if self.mounts.len() == 1 {
            // Single mount: historic behavior — tree directly into dest.
            let mount = self.mounts.values().next().unwrap();
            extract_dir_recursive(mount.backend.as_ref(), "", dest, &mut skipped)?;
        } else {
            let mounts: Vec<&Mount> = self.mounts.values().collect();
            for mount in mounts {
                let subtree = dest.join(mount_point_basename(&mount.mount_point));
                if std::fs::create_dir_all(&subtree).is_err() {
                    return Err(libc::EIO);
                }
                extract_dir_recursive(mount.backend.as_ref(), "", &subtree, &mut skipped)?;
            }
        }
        Ok(skipped)
    }

    // ---------------------------------------------------------------
    // Library aliases (spec 22 §2.1, phase W2)
    // ---------------------------------------------------------------

    /// Install the boot's library-alias table: plain (declared bare
    /// name, boot-materialized absolute host path) pairs from the
    /// driver's class-L extraction pass — the channel's only writer
    /// (windows boots gate the call site; the channel itself is
    /// platform-neutral). The driver registers only manifest-validated
    /// declarations, so the pairs are trusted as-is — tfs stays
    /// tpkg-free. Replaces any previous table; the default empty table
    /// answers every name HOST.
    pub fn register_dlaliases(&mut self, pairs: Vec<(String, std::path::PathBuf)>) {
        self.dlaliases = pairs
            .into_iter()
            .map(|(name, host)| DlAlias { name, host })
            .collect();
    }

    /// tebako_fs_dlalias2file: the bare-name alias verdict at LOAD time
    /// — the covered surface's decision point (the patched msys `dln.c`
    /// calls this for a presented name; spec 22 §2.1, phase W2).
    ///
    /// - A BARE name (no path separator, no drive qualifier — the byte
    ///   grammar is this entry's own test, the same rule the manifest's
    ///   `library_aliases:` validation enforces) matching a registered
    ///   alias VERBATIM, case-insensitively (never extension-completed:
    ///   `foo` does not match `foo.dll`) answers the alias's
    ///   boot-materialized absolute host path — the `alias` verdict.
    /// - A path-carrying name never reaches the alias rule (the path
    ///   surface is Rule L1's): ENOENT, and NO verdict exists — nothing
    ///   is journaled (the spec journals bare-name verdicts only).
    /// - An undeclared bare name is HOST by default: ENOENT, the
    ///   `host` verdict — the consumer passes the presented name to the
    ///   OS loader untouched.
    /// - A registered alias whose materialized path VANISHED under the
    ///   process is the cache tampered with: EIO — deliberately NOT
    ///   ENOENT, so the C side raises the §5 verdict LoadError instead
    ///   of falling through to a host shadow (the verdict was `alias`;
    ///   the failure is post-verdict).
    ///
    /// The verdict line (`event=lib-load name=<n> verdict=host|alias`)
    /// is journaled where the verdict is MADE — here — under the RECORD
    /// policy only (spec 23 §8's discovery instrument; production stays
    /// silent), on the pre-opened audit file: a bare write(2), never a
    /// path operation under the lock (the journal module's fd
    /// discipline). The tamper failure's reporting channel is the §5
    /// LoadError, not the journal. The covered path's existence probe
    /// under the guard is safe: a non-empty table exists only on
    /// windows boots, where no syscall interposition can re-enter.
    pub fn dlalias2file(&self, name: &str) -> Result<std::ffi::CString, i32> {
        if name.bytes().any(|b| b == b'/' || b == b'\\' || b == b':') {
            // Not a bare name — the alias rule never engages; no
            // bare-name verdict exists, so nothing is journaled (and no
            // dlopen event either — the same bare-name-only rule).
            return Err(libc::ENOENT);
        }
        let trace_start = trace::Start::now();
        let Some(alias) = self
            .dlaliases
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(name))
        else {
            self.journal_lib_load(name, "host");
            if let Some(start) = trace_start {
                trace::emit(
                    trace::Event::new(trace::Op::Dlopen, name, "host")
                        .detail("alias", Value::Bool(false))
                        .dur(start),
                );
            }
            return Err(libc::ENOENT);
        };
        self.journal_lib_load(name, "alias");
        if !alias.host.exists() {
            if let Some(start) = trace_start {
                trace::emit(
                    trace::Event::new(trace::Op::Dlopen, name, format!("error:{}", libc::EIO))
                        .detail("alias", Value::Bool(true))
                        .with_errno(libc::EIO)
                        .dur(start),
                );
            }
            return Err(libc::EIO);
        }
        let result = std::ffi::CString::new(alias.host.to_string_lossy().into_owned())
            .map_err(|_| libc::EIO);
        if let Some(start) = trace_start {
            let event = match &result {
                Ok(_) => trace::Event::new(
                    trace::Op::Dlopen,
                    name,
                    format!("materialized:{}", alias.host.display()),
                ),
                Err(e) => {
                    trace::Event::new(trace::Op::Dlopen, name, format!("error:{e}")).with_errno(*e)
                }
            };
            trace::emit(event.detail("alias", Value::Bool(true)).dur(start));
        }
        result
    }

    /// One lib-load verdict line on the audit journal, under the record
    /// policy only — the helper keeps `dlalias2file` to one journal call
    /// site per verdict.
    fn journal_lib_load(&self, name: &str, verdict: &str) {
        if self.host_policy.is_record() {
            if let Some(journal) = &self.journal {
                crate::journal::journal_lib_load(journal, name, verdict);
            }
        }
    }

    // ---------------------------------------------------------------
    // dlmap2file
    // ---------------------------------------------------------------

    /// tebako_fs_dlmap2file: extract a memfs file to a host path for
    /// dlopen, with per-process cache and tmpdir. The extraction layout
    /// is `<tmp>/tebako-dl-<hex>/<full memfs path>` (a deviation from the
    /// C++ oracle's mount-basename layout, which collided across mounts
    /// sharing a basename): the full path makes the dlmap-prefix
    /// redirect (open/stat) an exact inverse and lets paths computed
    /// relative to a materialized binary resolve back to their memfs
    /// originals. A drive-letter memfs root (msys `A:/t`) flattens its
    /// colon in the tail (`host_tail`) so the host join stays relative —
    /// the redirect inverse degrades to host-serve there.
    ///
    /// The dlopen surface's trace event (spec 25 §2): verdict
    /// `materialized:<host>` / `host` / `error:<errno>`, the closure
    /// walk's format + per-dep verdicts in the detail.
    pub fn dlmap2file(&mut self, path: &str) -> Result<std::ffi::CString, i32> {
        self.dlmap2file_traced(path, DlSurface::Dlopen)
    }

    /// The LOAD surface's answer (spec 22 §6's load tier, tebako#1444):
    /// the dlopen consumer's path — the interpreter's `dln_load` (the
    /// `tebako_fs_dlmap2file` C entry) and the preload shim's dlopen
    /// route. On the Linux memfd tier a self-contained load module is
    /// served from an anonymous memfd as `/proc/self/fd/<N>`: the bytes
    /// never land on a filesystem. Every other case — another tier, an
    /// ineligible module (not a load module, or one with an in-image
    /// dependency `/proc/self/fd` cannot resolve `$ORIGIN`-relative to),
    /// a refused `memfd_create` — answers exactly like [`Self::dlmap2file`]:
    /// the materialized copy, by name. `dlmap2file` itself is unchanged —
    /// the driver's own callers (the preload-shim export, the wrapper
    /// mechanism) keep their real host path.
    pub fn dlopen_load(&mut self, path: &str) -> Result<std::ffi::CString, i32> {
        self.dlmap2file_traced(path, DlSurface::DlopenLoad)
    }

    /// The preload's fopen routing (libtfs-preload `vfs_fopen`): the same
    /// engine answer, but the surface is stdio — the event is the `open`
    /// op carrying the `materialized` detail (the §4 materialize-
    /// candidate signal), never a dlopen event.
    pub fn dlmap2file_for_open(&mut self, path: &str) -> Result<std::ffi::CString, i32> {
        self.dlmap2file_traced(path, DlSurface::Open)
    }

    /// open()'s dlmap-prefix redirect and exec_materialize's fallback:
    /// the caller emits its own op event — no surface event here.
    fn dlmap2file_inner(&mut self, path: &str) -> Result<std::ffi::CString, i32> {
        self.dlmap2file_traced(path, DlSurface::Silent)
    }

    /// The load tier in force: the context's pinned tier (tests), else the
    /// process default resolved once (`load_tier::current` — the platform's
    /// tier with the `TEBAKO_NO_LOAD_TIER` knob honored).
    fn effective_load_tier(&self) -> LoadTier {
        self.load_tier.unwrap_or_else(load_tier::current)
    }

    /// The memfd arm of the load surface (spec 22 §6, tebako#1444): stream
    /// a self-contained load module's bytes from the mount into an
    /// anonymous memfd, verify the digest on the written copy, and answer
    /// `/proc/self/fd/<N>` for the consumer's `dlopen` — the module never
    /// lands on a filesystem.
    ///
    /// `Ok(None)` is the fallback-by-name verdict: every refusal that
    /// leaves the materialized copy in charge — the path already cached
    /// from a file answer, not a mounted regular file, not a load module,
    /// an in-image dependency (a `/proc/self/fd` origin cannot resolve
    /// `$ORIGIN`-relative probes), or a refused `memfd_create` (seccomp,
    /// a hardened kernel, a non-Linux host). `Err` is the one hard
    /// failure: a written memfd whose re-read does not hash to the
    /// streamed digest (EIO) — never a silently served corruption.
    fn memfd_load(
        &mut self,
        path: &str,
        closure: Option<&mut trace::ClosureTrace>,
    ) -> Result<Option<std::path::PathBuf>, i32> {
        use sha2::Digest as _;
        use std::io::Write as _;
        let trace_start = trace::Start::now();
        if let Some(cached) = self.dl_cache.get(path) {
            return Ok(Some(cached.clone()));
        }
        let Some(mount) = self.find_mount(path) else {
            return Ok(None);
        };
        let owner = mount.handle;
        let rel_owned = Self::relative_path(mount, path).to_string();
        if rel_owned.is_empty() {
            return Ok(None);
        }
        match mount.backend.stat(&rel_owned) {
            Ok(st) if st.entry_type == EntryType::File => {}
            _ => return Ok(None),
        }
        let mount = self.mounts.get(&owner).unwrap();
        let Ok(fd) = load_tier::memfd_create("tebako-ext") else {
            return Ok(None);
        };
        // Stream the image's bytes into the memfd, hashing in flight, then
        // re-read the written copy through the `/proc/self/fd` spelling —
        // the persistent tier's digest discipline (`dlcache_install`),
        // minus the host file: a write-path lie is EIO, never an installed
        // corruption.
        let mut hasher = sha2::Sha256::new();
        let mut offset = 0u64;
        {
            let mut out = &fd;
            let mut buf = vec![0u8; 8192];
            loop {
                let n = mount.backend.pread(&rel_owned, &mut buf, offset)?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n]).map_err(|_| libc::EIO)?;
                hasher.update(&buf[..n]);
                offset += n as u64;
            }
        }
        let digest = load_tier::finalize_digest(&hasher.finalize());
        let fd_path = load_tier::memfd_dlopen_path(&fd);
        if fd_path.is_empty() {
            return Ok(None);
        }
        if load_tier::file_digest(std::path::Path::new(&fd_path)).as_deref()
            != Some(digest.as_str())
        {
            return Err(libc::EIO);
        }
        // A kernel that admits memfd_create but refuses to map the file
        // executable (a hardened `vm.memfd_noexec` policy, a seccomp
        // filter): the loader would fail — fall back by name to the copy.
        if !load_tier::memfd_is_executable(&fd) {
            return Ok(None);
        }
        // Not a load module: the copy path owns data files (sibling rule).
        let Some(parsed) = parse_exec_closure(std::path::Path::new(&fd_path)) else {
            return Ok(None);
        };
        // An in-image dependency the walk would materialize beside the
        // module cannot be found from `/proc/self/fd` (the loader's
        // `$ORIGIN`/`@loader_path` probes resolve against the module's
        // directory): fall back by name to the copy.
        let referrer_dir = memfs_dirname(path);
        let in_image = parsed.deps.iter().any(|dep| match parsed.format {
            exec_closure::ImageFormat::Pe => self.resolve_pe_dep(dep, &referrer_dir).is_some(),
            exec_closure::ImageFormat::MachO | exec_closure::ImageFormat::Elf => self
                .resolve_dep(dep, &referrer_dir, &referrer_dir, &parsed.rpaths, &[])
                .is_some(),
        });
        if in_image {
            return Ok(None);
        }
        if let Some(ct) = closure {
            ct.format = Some(
                match parsed.format {
                    exec_closure::ImageFormat::MachO => "macho",
                    exec_closure::ImageFormat::Elf => "elf",
                    exec_closure::ImageFormat::Pe => "pe",
                }
                .to_string(),
            );
            for dep in &parsed.deps {
                ct.deps.push(trace::ClosureDep {
                    name: dep.clone(),
                    resolved: None,
                    verdict: "host-system".to_string(),
                });
            }
        }
        let answer = std::path::PathBuf::from(&fd_path);
        self.dl_cache.insert(path.to_string(), answer.clone());
        // The fd must stay open for the loader's read: retain it for the
        // process's life (process exit releases it).
        load_tier::retain(fd);
        if let Some(start) = trace_start {
            trace::emit(
                trace::Event::new(trace::Op::Materialize, path, format!("ok:{fd_path}"))
                    .detail("dest", Value::String("memfd".to_string()))
                    .detail(
                        "load_tier",
                        Value::String(LoadTier::Memfd.name().to_string()),
                    )
                    .detail("bytes", trace::num(offset))
                    .dur(start),
            );
        }
        Ok(Some(answer))
    }

    fn dlmap2file_traced(
        &mut self,
        path: &str,
        surface: DlSurface,
    ) -> Result<std::ffi::CString, i32> {
        let path = &Self::normalize(path);
        let trace_start = trace::Start::now();
        // The closure walk's trace record, filled by the top
        // extract_for_exec frame only (recursion passes None).
        let mut closure = trace_start.map(|_| trace::ClosureTrace::default());
        // dlmap-prefix redirect (see open()): the dlmap spelling of a
        // memfs path materializes the original — stdio (`fopen`) and
        // dlopen consumers of loader-computed paths land here.
        let tail = Self::dlmap_tail(path);
        let effective = tail.as_deref().unwrap_or(path);
        if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
            eprintln!("[tfs] dlmap2file: {path} (effective {effective})");
        }
        let mut visited = std::collections::HashSet::new();
        // tebako#502: a dlmap spelling whose tail the mounts do not
        // hold IS the materialized host copy already (the home-tree
        // layout or a flattened drive-letter tail) — the consumer's
        // fallback answers it from the host. Never gated:
        // extract_for_exec's host_check exists for GENUINE host paths
        // (spec 08 §3), and the per-process hex leaf is unauthorable
        // as a grant.
        // The load tier's memfd arm (spec 22 §6, tebako#1444): on the
        // Linux memfd tier a self-contained load module is served from an
        // anonymous memfd (`/proc/self/fd/<N>`), never a file. Any
        // refusal — an ineligible module, a refused syscall, a non-Linux
        // host — answers None and the materialized copy serves by name.
        let memfd = matches!(surface, DlSurface::DlopenLoad)
            && self.effective_load_tier() == LoadTier::Memfd;
        let result = if tail.is_some() && self.find_mount(effective).is_none() {
            Err(libc::ENOENT)
        } else if memfd {
            match self.memfd_load(effective, closure.as_mut()) {
                Ok(Some(host)) => Ok(host),
                Ok(None) => self.extract_for_exec(
                    effective,
                    effective,
                    &ClosureDest::Dlcache,
                    &[],
                    &mut visited,
                    closure.as_mut(),
                ),
                Err(e) => Err(e),
            }
        } else {
            self.extract_for_exec(
                effective,
                effective,
                &ClosureDest::Dlcache,
                &[],
                &mut visited,
                closure.as_mut(),
            )
        };
        if let Ok(host) = &result {
            if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
                eprintln!("[tfs] dlmap2file: {effective} -> {}", host.display());
            }
        }
        let result = result.and_then(|host| {
            std::ffi::CString::new(host.to_string_lossy().into_owned()).map_err(|_| libc::EIO)
        });
        if let (Some(start), Some(closure)) = (trace_start, closure) {
            let event = match (surface, &result) {
                // No surface event — the caller emits its own op event.
                (DlSurface::Silent, _) => None,
                (DlSurface::Dlopen | DlSurface::DlopenLoad, Ok(host)) => Some(trace::Event::new(
                    trace::Op::Dlopen,
                    path,
                    format!("materialized:{}", host.to_string_lossy()),
                )),
                (DlSurface::Dlopen | DlSurface::DlopenLoad, Err(e)) if *e == libc::ENOENT => {
                    Some(trace::Event::new(trace::Op::Dlopen, path, "host"))
                }
                (DlSurface::Dlopen | DlSurface::DlopenLoad, Err(e)) => Some(
                    trace::Event::new(trace::Op::Dlopen, path, format!("error:{e}")).with_errno(*e),
                ),
                (DlSurface::Open, Ok(host)) => {
                    let point = self
                        .find_mount(effective)
                        .map(|m| m.mount_point.clone())
                        .unwrap_or_default();
                    Some(
                        trace::Event::new(trace::Op::Open, path, format!("image:{point}")).detail(
                            "materialized",
                            Value::String(host.to_string_lossy().into_owned()),
                        ),
                    )
                }
                (DlSurface::Open, Err(e)) if *e == libc::ENOENT => {
                    Some(trace::Event::new(trace::Op::Open, path, "host"))
                }
                (DlSurface::Open, Err(e)) => Some(
                    trace::Event::new(trace::Op::Open, path, format!("error:{e}")).with_errno(*e),
                ),
            };
            if let Some(event) = event {
                let event = if effective == path.as_str() {
                    event
                } else {
                    event.detail("effective", Value::String(effective.to_string()))
                };
                trace::emit(event.detail("closure", closure.into_value()).dur(start));
            }
        }
        result
    }

    /// The per-process dl tmpdir, created and cleanup-registered on
    /// first use (the dlmap2file root). Exposed for the driver's PATH
    /// launchers (spec 22 §3.2): the self-injecting wrappers live under
    /// the same root, so the process-exit cleanup takes them with the
    /// extractions.
    pub fn ensure_dl_tmpdir(&mut self) -> Result<std::path::PathBuf, i32> {
        ensure_dl_tmpdir(&mut self.dl_tmpdir)
    }

    /// The exec surface's answer for a memfs path (the preload's
    /// execve routing): a mount whose in-image manifest
    /// declares the home annotation (`identity.annotations.home`, or the
    /// shipped `java_home` alias — the payload root IS a tool home,
    /// spec 03's free-form annotations; kind-agnostic — an
    /// unpatched-interpreter payload whose entries derive sibling paths
    /// from `__dir__` declares it too, spec 22 §6)
    /// materializes WHOLE once per process and the answer is the host
    /// twin of `path` inside that tree. A home's data files
    /// (lib/modules, lib/jvm.cfg) never ride a linked-library closure,
    /// so the closure walk's answer boots a java that cannot find its
    /// boot class path (the metanorma dogfood's jing failure). The
    /// mount ROOT itself answers the tree root (never EISDIR) — spec 33
    /// §3's template bridge splices it for tokens naming the depending
    /// runtime's mount (`-D…home={mount}`). A mount whose manifest is
    /// `identity.kind: app` keeps the closure walk for the operand but a
    /// HELD FILE operand first carries its parent directory subtree into
    /// the same root (tebako#1139, spec 22 §3 Rule E5 — the apphost-
    /// relative install prefix). Any other mount answers via
    /// dlmap2file's closure walk, unchanged.
    /// The `exec` trace event (spec 25 §2): `routed:<host>` with the
    /// `route` detail (`home-tree` | `dlmap-closure`), `host` on the
    /// ENOENT fallthrough (the §4 entrypoint-note signal), or
    /// `error:<errno>`.
    pub fn exec_materialize(&mut self, path: &str) -> Result<std::ffi::CString, i32> {
        self.exec_materialize_op(path, trace::Op::Exec)
    }

    /// The posix_spawn surface's answer (spec 25 §2, phase T2): the
    /// identical routing decision, emitted as `spawn` — the op token is
    /// the process-tree signal (execve replaces the process, a spawn
    /// creates a child whose events carry a new pid).
    pub fn exec_materialize_for_spawn(&mut self, path: &str) -> Result<std::ffi::CString, i32> {
        self.exec_materialize_op(path, trace::Op::Spawn)
    }

    /// The shared exec/spawn routing: one decision, the op naming the
    /// syscall surface it serves (the §2 table's single exec/spawn row).
    fn exec_materialize_op(&mut self, path: &str, op: trace::Op) -> Result<std::ffi::CString, i32> {
        let normalized = Self::normalize(path);
        let trace_start = trace::Start::now();
        if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
            eprintln!("[tfs] exec_materialize: path={path} normalized={normalized}");
        }
        let probe = self.find_mount(&normalized).map(|mount| {
            (
                mount.handle,
                Self::relative_path(mount, &normalized).to_string(),
            )
        });
        if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
            eprintln!("[tfs] exec_materialize: path={path} probe={probe:?}");
        }
        let Some((handle, rel)) = probe
            .clone()
            .filter(|(handle, _)| self.mount_is_home(*handle))
        else {
            // tebako#1139 (spec 22 §3 Rule E5): before the closure walk,
            // a FILE operand held by an APP-kind mount carries its parent
            // directory subtree — the app dir is the application's
            // install prefix (the payload analog of the home tree), and
            // apphost-relative resolution files (the .NET muxer's
            // `<name>.runtimeconfig.json` beside the entry dll) must land
            // beside the host twin.
            if let Some((handle, rel)) = &probe {
                self.sweep_app_operand_dir(&normalized, *handle, rel);
            }
            if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
                eprintln!(
                    "[tfs] exec_materialize: path={path} -> dlmap2file fallback (no home mount)"
                );
            }
            let result = self.dlmap2file_inner(path);
            if let Some(start) = trace_start {
                let event = match &result {
                    Ok(host) => trace::Event::new(
                        op,
                        &normalized,
                        format!("routed:{}", host.to_string_lossy()),
                    )
                    .detail("route", Value::String("dlmap-closure".to_string())),
                    // ENOENT: nothing held — the consumer execs the host
                    // path (the §4 entrypoint/runtime-dep note signal).
                    Err(e) if *e == libc::ENOENT => trace::Event::new(op, &normalized, "host"),
                    Err(e) => {
                        trace::Event::new(op, &normalized, format!("error:{e}")).with_errno(*e)
                    }
                };
                trace::emit(event.dur(start));
            }
            return result;
        };
        // Covered but not held (the materialize path's discipline): the
        // home mount COVERS rel but its tree never held it — a payload
        // mounted at / covering /bin/sh is exactly the case that broke
        // every spawn on the truffleruby runtime (#553). Check BEFORE
        // extracting the tree: the host check, then ENOENT, so the
        // consumer execs the host answer and never a twin that does not
        // exist.
        if !rel.is_empty() {
            let stat = match self.mounts.get(&handle) {
                Some(mount) => mount.backend.stat(&rel),
                None => {
                    if let Some(start) = trace_start {
                        trace::emit(
                            trace::Event::new(op, &normalized, format!("error:{}", libc::ENODEV))
                                .with_errno(libc::ENODEV)
                                .dur(start),
                        );
                    }
                    return Err(libc::ENODEV);
                }
            };
            match stat {
                Ok(_) => {}
                Err(e) if e == libc::ENOENT => {
                    if let Err(e) = self.host_check(path, HostAccess::Ro) {
                        if let Some(start) = trace_start {
                            trace::emit(
                                trace::Event::new(op, &normalized, format!("error:{e}"))
                                    .with_errno(e)
                                    .dur(start),
                            );
                        }
                        return Err(e);
                    }
                    if let Some(start) = trace_start {
                        trace::emit(trace::Event::new(op, &normalized, "host").dur(start));
                    }
                    return Err(libc::ENOENT);
                }
                Err(e) => {
                    if let Some(start) = trace_start {
                        trace::emit(
                            trace::Event::new(op, &normalized, format!("error:{e}"))
                                .with_errno(e)
                                .dur(start),
                        );
                    }
                    return Err(e);
                }
            }
        }
        let root = match self.home_tree_root(handle) {
            Ok(root) => root,
            Err(e) => {
                if let Some(start) = trace_start {
                    trace::emit(
                        trace::Event::new(op, &normalized, format!("error:{e}"))
                            .with_errno(e)
                            .dur(start),
                    );
                }
                return Err(e);
            }
        };
        if self.home_trees.insert(handle) {
            let Some(mount) = self.mounts.get(&handle) else {
                if let Some(start) = trace_start {
                    trace::emit(
                        trace::Event::new(op, &normalized, format!("error:{}", libc::ENODEV))
                            .with_errno(libc::ENODEV)
                            .dur(start),
                    );
                }
                return Err(libc::ENODEV);
            };
            let mut skipped = 0usize;
            if let Err(e) = extract_dir_recursive(mount.backend.as_ref(), "", &root, &mut skipped) {
                if let Some(start) = trace_start {
                    trace::emit(
                        trace::Event::new(op, &normalized, format!("error:{e}"))
                            .with_errno(e)
                            .dur(start),
                    );
                }
                return Err(e);
            }
        }
        // spec 33 §3: the mount ROOT itself answers the tree root (the
        // depending runtime's home is the template's `{mount}` expansion
        // unit) — `root.join("")` would trail a separator the splice
        // then doubles.
        let host = if rel.is_empty() {
            root.clone()
        } else {
            root.join(&rel)
        };
        let result =
            std::ffi::CString::new(host.to_string_lossy().into_owned()).map_err(|_| libc::EIO);
        if let Some(start) = trace_start {
            let event = match &result {
                Ok(_) => trace::Event::new(op, &normalized, format!("routed:{}", host.display()))
                    .detail("route", Value::String("home-tree".to_string())),
                Err(e) => trace::Event::new(op, &normalized, format!("error:{e}")).with_errno(*e),
            };
            trace::emit(event.dur(start));
        }
        result
    }

    /// The spawn-chdir surface (tamatebako/ruby#152): an in-image
    /// DIRECTORY's host twin, for the spawn hook's `chdir:` option — a
    /// child execing a materialized exe still dies ENOENT when its
    /// chdir names the VFS. A home-layout mount answers the whole-tree
    /// twin (the tree is extracted already, the exec target's own pull);
    /// any other mount extracts the subtree under `path` into the
    /// per-process dl tmpdir (`<tmp>/tebako-dl-<hex>/<full memfs path>/`,
    /// the dlmap layout's own discipline) once per process and answers
    /// that. A path no mount covers is ENOENT — the spawn keeps its
    /// spelling and the child answers honestly, exec_materialize's own
    /// rule. A path a mount COVERS but nothing HOLDS is host territory
    /// by the mount law (spec 08): coverage is the namespace claim and
    /// `path_is_held`'s deepest-existing-ancestor walk finds no in-image
    /// claim — with the setup image mounted at `/` this is EVERY host
    /// dir, and rubygems' ext builder spawns extconf with `chdir:`
    /// naming exactly one (tebako-runtime-ruby#387's acceptance — the
    /// spec22-gems sassc leg). The arm gates the fall-through through
    /// host_check (open()/stat()'s own spec-08 discipline — never a
    /// silent passthrough) and answers the caller's spelling unchanged;
    /// ENOENT is never the answer there, the fail-closed spawn consumer
    /// (tamatebako/ruby#157) would raise it. Not traced on its own
    /// surface: the extraction's reads ride the read/exec trace as
    /// their own events.
    pub fn exec_materialize_dir(&mut self, path: &str) -> Result<std::ffi::CString, i32> {
        let normalized = Self::normalize(path);
        let probe = self.find_mount(&normalized).map(|mount| {
            (
                mount.handle,
                Self::relative_path(mount, &normalized).to_string(),
            )
        });
        let Some((handle, rel)) = probe else {
            return Err(libc::ENOENT);
        };
        // Covered but not held: host territory by the mount law (spec 08
        // — with a `/`-shaped mount this is every host dir). Gate the
        // fall-through exactly like open()/stat() do, then answer the
        // caller's own spelling: the child chdirs the genuine host dir.
        // Never the in-image stat's ENOENT below — the fail-closed spawn
        // consumer (tamatebako/ruby#157) raises it. Before the home
        // branch: a home mount's tree never held the path either, so no
        // twin exists to answer (exec_materialize's own covered-not-held
        // rule — never a twin that does not exist).
        if !self.path_is_held(&normalized) {
            self.host_check(path, HostAccess::Ro)?;
            return std::ffi::CString::new(path).map_err(|_| libc::EIO);
        }
        // The home-layout answer is exec_materialize's own: the tree
        // root plus rel (the mount ROOT answers the tree root).
        if self.mount_is_home(handle) {
            return self.exec_materialize_op(&normalized, trace::Op::Exec);
        }
        // The path must be a directory the image holds — a file rides
        // exec_materialize (the caller's dirname fallback), an absent
        // path answers ENOENT. The stat's borrow scopes short: the
        // tmpdir and the extract take the context mutably.
        match self.mounts.get(&handle) {
            None => return Err(libc::ENODEV),
            Some(mount) => match mount.backend.stat(&rel) {
                Ok(st) if st.entry_type == crate::EntryType::Directory => {}
                Ok(_) => return Err(libc::ENOTDIR),
                Err(e) => return Err(e),
            },
        }
        let tmp = self.ensure_dl_tmpdir()?;
        // The drive-qualified windows spelling (`A:/probe`) is absolute
        // to Path::join — the tmpdir would be replaced outright and the
        // twin would target the VFS path itself, the extraction would
        // write nowhere sane, and the spawn's chdir would fall through
        // to the raw VFS path (tebako-runtime-ruby#344's windows leg).
        // Flatten through the same host_tail the dlcache path uses.
        let host = tmp.join(Self::host_tail(&normalized));
        if self.dl_dirs.insert(normalized.clone()) {
            let mut skipped = 0usize;
            let mount = self.mounts.get(&handle).ok_or(libc::ENODEV)?;
            extract_dir_recursive(mount.backend.as_ref(), &rel, &host, &mut skipped)?;
        }
        std::ffi::CString::new(host.to_string_lossy().into_owned()).map_err(|_| libc::EIO)
    }

    /// `identity.annotations.home` (the runtime-neutral key, spec 22 §6)
    /// or the already-shipped back-compat alias
    /// `identity.annotations.java_home` (#548) — with a string value
    /// naming the mount-relative home dir (the whole mount tree
    /// materializes — the shim's install-time
    /// reading of the same annotation, #388). The read is kind-agnostic:
    /// a runtime's env image and an unpatched-interpreter PAYLOAD whose
    /// entries derive sibling paths from `__dir__` (spec 22 §6 — the
    /// bench-2b finding) answer identically. The read itself is
    /// a tolerant value walk, never the validating model parse: a
    /// schema newer than this runtime must still answer (spec 03's
    /// compat rule — consumers ignore what they predate). An absent,
    /// unreadable, or malformed manifest answers false: the closure
    /// walk stays the default.
    fn mount_is_home(&mut self, handle: i32) -> bool {
        if let Some(verdict) = self.home_memos.get(&handle) {
            return *verdict;
        }
        let mount = self.mounts.get(&handle);
        if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
            eprintln!(
                "[tfs] mount_is_home: handle={} mount_present={}",
                handle,
                mount.is_some()
            );
        }
        let verdict = mount
            .and_then(|mount| {
                let text = read_backend_file(
                    mount.backend.as_ref(),
                    tpkg::PAYLOAD_MANIFEST_PATH.trim_start_matches('/'),
                );
                if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
                    eprintln!(
                        "[tfs] mount_is_home: handle={} manifest_read={}",
                        handle,
                        text.is_some()
                    );
                    if let Some(ref t) = text {
                        eprintln!(
                            "[tfs] mount_is_home: handle={} manifest_len={} first100={:?}",
                            handle,
                            t.len(),
                            &t[..t.len().min(100)]
                        );
                    }
                }
                text
            })
            .and_then(|text| serde_norway::from_str::<serde_norway::Value>(&text).ok())
            .and_then(|yaml| {
                let annotations = yaml.get("identity")?.get("annotations")?;
                // spec 22 §6's whole-tree signal: the runtime-neutral
                // `home` key, else the shipped `java_home` alias (#548).
                let result = annotations
                    .get("home")
                    .or_else(|| annotations.get("java_home"))?
                    .as_str()
                    .map(str::to_owned);
                if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
                    eprintln!("[tfs] mount_is_home: handle={} home={:?}", handle, result);
                }
                result
            })
            .is_some();
        if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
            eprintln!("[tfs] mount_is_home: handle={} verdict={}", handle, verdict);
        }
        self.home_memos.insert(handle, verdict);
        verdict
    }

    /// The app-dir rule's gate (tebako#1139, spec 22 §3 Rule E5):
    /// `identity.kind == "app"` in the mount's in-image manifest — the
    /// mount IS an application payload, so a file operand's parent
    /// directory is the application's install prefix. The same tolerant
    /// value walk as [`Self::mount_is_home`] (tfs stays tpkg-free; a
    /// schema newer than this engine must still answer — spec 03's
    /// compat rule). An absent, unreadable, or malformed manifest
    /// answers false: the per-file closure walk stays the default.
    fn mount_is_app(&mut self, handle: i32) -> bool {
        if let Some(verdict) = self.app_memos.get(&handle) {
            return *verdict;
        }
        let verdict = self
            .mounts
            .get(&handle)
            .and_then(|mount| {
                read_backend_file(
                    mount.backend.as_ref(),
                    tpkg::PAYLOAD_MANIFEST_PATH.trim_start_matches('/'),
                )
            })
            .and_then(|text| serde_norway::from_str::<serde_norway::Value>(&text).ok())
            .and_then(|yaml| {
                yaml.get("identity")?
                    .get("kind")?
                    .as_str()
                    .map(str::to_owned)
            })
            .is_some_and(|kind| kind == "app");
        self.app_memos.insert(handle, verdict);
        verdict
    }

    /// The app-dir rule's sweep (tebako#1139, spec 22 §3 Rule E5): a
    /// HELD FILE operand under an app-kind mount carries its parent
    /// directory subtree into the exec-materialization root — the root
    /// the closure walk then answers the operand's twin from, so twin
    /// and siblings share one tree. Extract-once per directory per
    /// process (`app_dirs`); per-file failures and an armed quota
    /// crossing follow Rule E4's sibling discipline (debug-noted, never
    /// fatal to the operand's own materialization — the consumer's own
    /// error stands).
    fn sweep_app_operand_dir(&mut self, normalized: &str, handle: i32, rel: &str) {
        let debug = std::env::var_os("TEBAKO_DEBUG_TFS").is_some();
        // Only a HELD FILE sweeps: a covered-but-unheld path is host
        // territory (the fallback's own host_check answers — never a
        // swept tree for content the image does not hold), and a
        // directory rides the fallback's EISDIR discipline, never a
        // sweep.
        if rel.is_empty() || !self.path_is_held(normalized) {
            return;
        }
        let held_file = self
            .mounts
            .get(&handle)
            .and_then(|mount| mount.backend.stat(rel).ok())
            .is_some_and(|st| st.entry_type == EntryType::File);
        if !held_file || !self.mount_is_app(handle) {
            return;
        }
        let parent = memfs_dirname(normalized);
        if !self.app_dirs.insert(parent.clone()) {
            return;
        }
        // extract_for_exec's own root selection for the dlcache
        // destination: the persistent, image-key-segregated tier where
        // armed, else the per-process dl tmpdir. The swept bytes grow
        // the same namespace, so the persistent tier's quota accounting
        // covers them exactly as it covers Rule E4's siblings.
        let (root, mut tracker) = if self.dl_persist {
            let Some(mount) = self.mounts.get(&handle) else {
                return;
            };
            let key = dlcache_image_key(mount);
            let point = mount.mount_point.clone();
            let Some(root) = dlcache_root_under(dl_base(), &key) else {
                if debug {
                    eprintln!(
                        "[tfs] app-dir: {parent} — no persistent root; the operand rides alone"
                    );
                }
                return;
            };
            let tracker = match crate::quota::QuotaTracker::begin(&key, &point) {
                // Ok(None) is the unenforced arm (unarmed or `off`) —
                // the sweep writes unchecked, the pre-quota behavior.
                Ok(tracker) => tracker,
                // The measurement could not answer — the pass skips
                // rather than writes unmeasured (the ceiling's
                // fail-closed rule, materialize_data_siblings' own).
                Err(e) => {
                    if debug {
                        eprintln!("[tfs] app-dir: the quota measure failed ({e}); the pass skips");
                    }
                    return;
                }
            };
            (root, tracker)
        } else {
            match ensure_dl_tmpdir(&mut self.dl_tmpdir) {
                Ok(root) => (root, None),
                Err(_) => return,
            }
        };
        let (parent_rel, host_dir) = {
            let Some(mount) = self.mounts.get(&handle) else {
                return;
            };
            (
                Self::relative_path(mount, &parent).to_string(),
                root.join(Self::host_tail(&parent)),
            )
        };
        let Some(mount) = self.mounts.get(&handle) else {
            return;
        };
        // The operand's own name — the closure walk owns the operand's
        // host twin; the sweep skips it at the top level (Rule E4's own
        // `own` basename comparison).
        let own_name = rel.rsplit('/').next().unwrap_or(rel);
        sweep_app_subtree(
            mount.backend.as_ref(),
            &parent_rel,
            &host_dir,
            Some(own_name),
            &mut tracker,
            debug,
        );
    }

    /// The per-process whole-tree root for a home mount
    /// (`<dl tmpdir>/tebako-home-<handle>`), creating the dl tmpdir on
    /// first use — the same lifecycle as dlmap2file's cache (registered
    /// for cleanup at exit).
    fn home_tree_root(&mut self, handle: i32) -> Result<std::path::PathBuf, i32> {
        if self.dl_tmpdir.is_none() {
            let dir = create_dl_tmpdir().ok_or(libc::EIO)?;
            register_dl_cleanup(&dir);
            self.dl_tmpdir = Some(dir);
        }
        let tmp = self.dl_tmpdir.as_ref().ok_or(libc::EIO)?;
        Ok(tmp.join(format!("tebako-home-{handle}")))
    }

    /// The store-side sibling of dlmap2file (tebako install's
    /// zero-runtime materialization): extract `path` plus its exec
    /// dependency closure to `<dest>/<full memfs path>` and return the
    /// host path of the file itself. No cache, no cleanup — the store
    /// tree is permanent and mirrors the memfs layout so the platform
    /// loader's `@executable_path`-relative probes land on real files.
    pub fn extract_exec_closure(
        &mut self,
        path: &str,
        dest: &std::path::Path,
    ) -> Result<std::path::PathBuf, i32> {
        let mut visited = std::collections::HashSet::new();
        self.extract_for_exec(
            path,
            path,
            &ClosureDest::Store(dest.to_path_buf()),
            &[],
            &mut visited,
            None,
        )
    }

    /// One closure-extraction step: materialize `path` under the
    /// destination root, then walk its Mach-O/ELF/PE dependency closure
    /// recursively. `exe` is the original exec target
    /// (`@executable_path` anchor), `chain_rpaths` the rpaths
    /// accumulated down the load chain, `visited` the cycle-breaking
    /// set of memfs paths already extracted in this walk.
    ///
    /// The `materialize` trace event (spec 25 §2): `ok:<host>` after the
    /// write, `cache-hit` off the dl cache, `error:<errno>` on a real
    /// failure. The ENOENT host-passthrough answers stay silent (the
    /// caller's dlopen/exec event carries the `host` verdict — no
    /// materialization was decided). `closure_trace`, when Some, records
    /// the walk — format + per-dep verdicts — for the top frame's
    /// dlopen event (recursion passes None; only the top frame records).
    /// The data-file companion rule: a bridged data file carries no
    /// parseable dependency closure, but its consumer can resolve
    /// sibling resources by RELATIVE path — a RelaxNG `<include
    /// href="other.rng">` against the schema's directory (the
    /// packed-mn#251 jing failure: `isostandard-compile.rng` materialized
    /// alone, its same-dir includes absent, jing answered `fatal: file
    /// not found`). Materialize the parent directory's FILES into the
    /// same mirrored host tree so relative resolution lands.
    /// Non-recursive, count/byte-capped; an over-cap dir or a failing
    /// sibling is a debug note, never the token's failure — the primary
    /// file already landed and the consumer's own error stands.
    /// `quota_key` is the persistent tier's (image key, mount point)
    /// when `root` IS the keyed namespace: the sibling bytes grow that
    /// namespace, so they write against the armed per-mount ceiling
    /// (tebako#1102) — one tracker for the pass, the first crossing
    /// journals `event=quota-exceeded` and stops the pass. The
    /// per-process leaf and the store destination carry no key: they
    /// are out of the ceiling's scope and write unchecked.
    fn materialize_data_siblings(
        &self,
        path: &str,
        owner: i32,
        root: &std::path::Path,
        quota_key: Option<(String, String)>,
    ) {
        const MAX_DATA_SIBLINGS: usize = 512;
        const MAX_DATA_SIBLING_BYTES: u64 = 64 * 1024 * 1024;
        let debug = std::env::var_os("TEBAKO_DEBUG_TFS").is_some();
        let mut tracker = match quota_key {
            Some((key, point)) => match crate::quota::QuotaTracker::begin(&key, &point) {
                Ok(tracker) => tracker,
                // The measurement could not answer — the pass skips
                // rather than writes unmeasured (the ceiling's
                // fail-closed rule, best-effort arm).
                Err(e) => {
                    if debug {
                        eprintln!("[tfs] siblings: the quota measure failed ({e}); the pass skips");
                    }
                    return;
                }
            },
            None => None,
        };
        let parent = memfs_dirname(path);
        let Some(mount) = self.mounts.get(&owner) else {
            return;
        };
        let parent_rel = Self::relative_path(mount, &parent);
        let entries = match mount.backend.read_dir(parent_rel) {
            Ok(entries) => entries,
            Err(e) => {
                if debug {
                    eprintln!(
                        "[tfs] siblings: {parent} — readdir failed errno={e}, the data file rides alone"
                    );
                }
                return;
            }
        };
        let own = path.rsplit('/').next().unwrap_or("");
        let mut written = 0usize;
        let mut bytes = 0u64;
        for entry in entries {
            if entry.is_dir || entry.name == own {
                continue;
            }
            if written >= MAX_DATA_SIBLINGS {
                if debug {
                    eprintln!(
                        "[tfs] siblings: {parent} — count cap ({MAX_DATA_SIBLINGS}); the rest stay image-only"
                    );
                }
                break;
            }
            let sib_rel = if parent_rel.is_empty() {
                entry.name.clone()
            } else {
                format!("{parent_rel}/{}", entry.name)
            };
            let size = mount
                .backend
                .stat(&sib_rel)
                .map(|st| st.size.max(0) as u64)
                .unwrap_or(0);
            if bytes.saturating_add(size) > MAX_DATA_SIBLING_BYTES {
                if debug {
                    eprintln!(
                        "[tfs] siblings: {parent}/{} — {size} bytes over the {MAX_DATA_SIBLING_BYTES}-byte cap, skipped",
                        entry.name
                    );
                }
                continue;
            }
            let sib_vfs = format!("{parent}/{}", entry.name);
            let host = root.join(Self::host_tail(&sib_vfs));
            let dir_ok = host
                .parent()
                .is_some_and(|dir| std::fs::create_dir_all(dir).is_ok());
            if !dir_ok {
                continue;
            }
            match extract_file(mount.backend.as_ref(), &sib_rel, &host, tracker.as_mut()) {
                Ok(ExtractStep::Written) => {
                    written += 1;
                    bytes += size;
                    if debug {
                        eprintln!("[tfs] siblings: {sib_vfs} -> {}", host.display());
                    }
                }
                Ok(ExtractStep::SkippedSymlink) => {}
                Err(e) => {
                    if debug {
                        eprintln!(
                            "[tfs] siblings: {sib_vfs} — extraction failed errno={e} (the consumer's own error stands)"
                        );
                    }
                    // The ceiling's answer: the crossing is journaled
                    // (once, by the tracker) and ends the pass — every
                    // further sibling could only refuse too.
                    if tracker.as_ref().is_some_and(|t| t.exceeded()) {
                        break;
                    }
                }
            }
        }
    }

    fn extract_for_exec(
        &mut self,
        path: &str,
        exe: &str,
        dest: &ClosureDest,
        chain_rpaths: &[String],
        visited: &mut std::collections::HashSet<String>,
        mut closure_trace: Option<&mut trace::ClosureTrace>,
    ) -> Result<std::path::PathBuf, i32> {
        let path = &Self::normalize(path);
        let trace_start = trace::Start::now();
        let dest_token = match dest {
            ClosureDest::Dlcache => "dlcache",
            ClosureDest::Store(_) => "store",
        };
        let Some(mount) = self.find_mount(path) else {
            // Host-passthrough decision (spec 08), see open(). The
            // extraction writes themselves are process-internal and
            // not policy-gated.
            if let Err(e) = self.host_check(path, HostAccess::Ro) {
                if let Some(start) = trace_start {
                    trace::emit(
                        trace::Event::new(trace::Op::Materialize, path, format!("error:{e}"))
                            .detail("dest", Value::String(dest_token.to_string()))
                            .with_errno(e)
                            .dur(start),
                    );
                }
                return Err(e);
            }
            return Err(libc::ENOENT);
        };
        let owner = mount.handle;
        let rel_owned = Self::relative_path(mount, path).to_string();
        let mount = self.mounts.get(&owner).unwrap();

        if matches!(dest, ClosureDest::Dlcache) {
            if let Some(cached) = self.dl_cache.get(path) {
                let cached = cached.clone();
                if let Some(start) = trace_start {
                    trace::emit(
                        trace::Event::new(trace::Op::Materialize, path, "cache-hit")
                            .detail("dest", Value::String(dest_token.to_string()))
                            .detail("host", Value::String(cached.display().to_string()))
                            .dur(start),
                    );
                }
                return Ok(cached);
            }
        }

        if rel_owned.is_empty() {
            if let Some(start) = trace_start {
                trace::emit(
                    trace::Event::new(
                        trace::Op::Materialize,
                        path,
                        format!("error:{}", libc::EISDIR),
                    )
                    .detail("dest", Value::String(dest_token.to_string()))
                    .with_errno(libc::EISDIR)
                    .dur(start),
                );
            }
            return Err(libc::EISDIR);
        }
        // The error-verdict one-liner: the gate stays the Start token —
        // disarmed, the closure body costs one branch and no builds.
        let trace_err = |e: i32| {
            if let Some(start) = trace_start {
                trace::emit(
                    trace::Event::new(trace::Op::Materialize, path, format!("error:{e}"))
                        .detail("dest", Value::String(dest_token.to_string()))
                        .with_errno(e)
                        .dur(start),
                );
            }
        };
        let st = match mount.backend.stat(&rel_owned) {
            Ok(st) => st,
            // Covered but not held: a host path (see open()) — the
            // consumer falls back to the host answer.
            Err(e) if e == libc::ENOENT => {
                if let Err(e) = self.host_check(path, HostAccess::Ro) {
                    trace_err(e);
                    return Err(e);
                }
                return Err(libc::ENOENT);
            }
            Err(e) => {
                trace_err(e);
                return Err(e);
            }
        };
        if st.entry_type != EntryType::File {
            trace_err(libc::EISDIR);
            return Err(libc::EISDIR);
        }

        // The persistent dlcache tier (tebako#1026): on macOS the
        // extraction lands in the leave-in-place, image-key-segregated
        // `tebako-dlcache/<image-key>` namespace under the exec-cache
        // base, with the Rule-R3 write-once/digest-record discipline —
        // a path STABLE across boots, so the platform loader's
        // first-seen scan (XProtect/syspolicyd) prices once per image
        // build instead of once per launch. Elsewhere the per-process
        // `tebako-dl-<hex>` leaf serves (Linux has no scan cost; the
        // windows tier extracts whole trees).
        let persistent = matches!(dest, ClosureDest::Dlcache) && self.dl_persist;
        let root = match dest {
            ClosureDest::Dlcache if persistent => {
                match dlcache_root_under(dl_base(), &dlcache_image_key(mount)) {
                    Some(root) => root,
                    None => {
                        trace_err(libc::EIO);
                        return Err(libc::EIO);
                    }
                }
            }
            ClosureDest::Dlcache => match ensure_dl_tmpdir(&mut self.dl_tmpdir) {
                Ok(root) => root,
                Err(e) => {
                    trace_err(e);
                    return Err(e);
                }
            },
            ClosureDest::Store(root) => root.clone(),
        };

        let host_path = root.join(Self::host_tail(path));

        // Persistent-tier reuse: a copy whose record re-verifies skips
        // the write entirely. The closure walk below STILL runs — it is
        // the completeness check, healing a previous boot's mid-closure
        // crash member by member. The ephemeral tier's verdict is the
        // size-exact witness (tebako#1112, see install_atomic) — the
        // store destination always re-extracts (an install's freshness)
        // but lands atomically too.
        let served = if persistent {
            dlcache_serve_verified(&host_path)
        } else {
            matches!(dest, ClosureDest::Dlcache) && serve_existing(&host_path, &st)
        };
        let mut offset = 0u64;
        // How the Clone tier delivered the namespace copy (the trace
        // detail's `delivery`); None when the baseline copy installed.
        let mut delivery: Option<load_tier::Delivery> = None;
        if served {
            self.dl_cache.insert(path.to_string(), host_path.clone());
            if let Some(start) = trace_start {
                trace::emit(
                    trace::Event::new(trace::Op::Materialize, path, "cache-hit")
                        .detail("dest", Value::String(dest_token.to_string()))
                        .detail("host", Value::String(host_path.display().to_string()))
                        .detail(
                            "tier",
                            Value::String(
                                if persistent {
                                    "persistent"
                                } else {
                                    "per-process"
                                }
                                .to_string(),
                            ),
                        )
                        .dur(start),
                );
            }
        } else {
            if let Some(parent) = host_path.parent() {
                if std::fs::create_dir_all(parent).is_err() {
                    trace_err(libc::EIO);
                    return Err(libc::EIO);
                }
            }

            if persistent {
                // Stage per-process, hash in flight, verify the staged
                // copy, record then content (dlcache_install's
                // write-once protocol). The stream is one step, shared by
                // the clone tier's blob install and the baseline copy.
                let mut stream = |part: &std::path::Path| -> Result<String, i32> {
                    use sha2::Digest as _;
                    let mut hasher = sha2::Sha256::new();
                    // tebako#1102: the per-mount materialization ceiling
                    // (tfs::quota) — in-flight accounting of the staged
                    // bytes against the armed ceiling; unarmed (a bare
                    // consumer, or the config's `off`) writes unchecked.
                    // A measurement failure refuses named (EIO), never
                    // an unmeasured write.
                    let mut tracker = crate::quota::QuotaTracker::begin(
                        &dlcache_image_key(mount),
                        &mount.mount_point,
                    )
                    .map_err(|_| libc::EIO)?;
                    let mut out = std::fs::File::create(part).map_err(|_| libc::EIO)?;
                    let mut buf = vec![0u8; 8192];
                    offset = 0;
                    loop {
                        let n = mount.backend.pread(&rel_owned, &mut buf, offset)?;
                        if n == 0 {
                            break;
                        }
                        if let Some(tracker) = tracker.as_mut() {
                            tracker
                                .account(n as u64)
                                .map_err(|_| crate::quota::exceeded_errno())?;
                        }
                        use std::io::Write as _;
                        out.write_all(&buf[..n]).map_err(|_| libc::EIO)?;
                        hasher.update(&buf[..n]);
                        offset += n as u64;
                    }
                    Ok(load_tier::finalize_digest(&hasher.finalize()))
                };
                // The load tier's clone delivery (spec 22 §6, tebako#1444):
                // on the Clone tier the verified bytes land once in the
                // content-addressed blob store and the namespace copy is
                // a clonefile/hardlink of that blob. Any refusal falls
                // back by name to the copy install — the tier is an
                // optimization, never a new failure mode.
                let install = if self.effective_load_tier() == LoadTier::Clone {
                    let blobs = self.blobs_root.clone().unwrap_or_else(dlcache_blobs_root);
                    match dlcache_install_cloned(&host_path, st.perms, &blobs, &mut stream) {
                        Ok(how) => {
                            delivery = Some(how);
                            Ok(())
                        }
                        // The bytes themselves were refused (the quota
                        // ceiling, an IO failure, a write-path lie): the
                        // copy install would only repeat the refusal —
                        // propagate it, never re-stream.
                        Err(CloneInstallError::Refused(e)) => Err(e),
                        // The blob store or the delivery mechanism was
                        // unavailable: fall back by name to the copy
                        // install.
                        Err(CloneInstallError::Unavailable) => {
                            dlcache_install(&host_path, st.perms, |part| stream(part))
                        }
                    }
                } else {
                    dlcache_install(&host_path, st.perms, |part| stream(part))
                };
                if let Err(e) = install {
                    trace_err(e);
                    return Err(e);
                }
            } else {
                // tebako#1112: install atomically (stage + rename,
                // install_atomic's contract) — never an in-place
                // File::create rewrite of a target another process may
                // be demand-paging right now (the aarch64 java-child
                // franken-mapping SIGSEGV).
                let install = install_atomic(&host_path, |part| {
                    let mut out = std::fs::File::create(part).map_err(|_| libc::EIO)?;
                    let mut buf = vec![0u8; 8192];
                    loop {
                        let n = mount.backend.pread(&rel_owned, &mut buf, offset)?;
                        if n == 0 {
                            break;
                        }
                        use std::io::Write as _;
                        out.write_all(&buf[..n]).map_err(|_| libc::EIO)?;
                        offset += n as u64;
                    }
                    // Final mode on the STAGED copy, before the rename
                    // (dlcache_install's tebako#1083 discipline): an
                    // inode at the final path carries its final mode
                    // from the first instant it is visible (dlopen needs
                    // a readable file).
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt as _;
                        let _ = std::fs::set_permissions(
                            part,
                            std::fs::Permissions::from_mode(st.perms),
                        );
                    }
                    Ok(())
                });
                if let Err(e) = install {
                    trace_err(e);
                    return Err(e);
                }
            }

            if matches!(dest, ClosureDest::Dlcache) {
                self.dl_cache.insert(path.to_string(), host_path.clone());
            }
            if let Some(start) = trace_start {
                let event = trace::Event::new(
                    trace::Op::Materialize,
                    path,
                    format!("ok:{}", host_path.display()),
                )
                .detail("dest", Value::String(dest_token.to_string()))
                .detail("bytes", trace::num(offset));
                let event = match delivery {
                    Some(how) => event.detail("load_tier", Value::String(how.name().to_string())),
                    None => event,
                };
                trace::emit(event.dur(start));
            }
        }
        // Eager dependency closure: the platform loader's probes are
        // raw syscalls no userland hook can serve (dyld proven on
        // macOS 15), so the image's dylibs must exist as real files
        // under the same root before exec/dlopen runs. Unresolvable
        // names are host/system libraries — the loader answers for
        // them exactly as before.
        visited.insert(path.to_string());
        let Some(parsed) = parse_exec_closure(&host_path) else {
            let debug = std::env::var_os("TEBAKO_DEBUG_TFS").is_some();
            if debug {
                eprintln!("[tfs] closure: {path} — header parse unsupported, no dep walk");
            }
            // A file the parser REJECTS splits two ways on its magic
            // (spec 22 Rule E4 — the data-file sibling rule): a genuine data file has no parseable
            // closure, but its consumer can address sibling resources
            // RELATIVE to it (a RelaxNG `<include href="other.rng">`
            // against the schema's dir — the packed-mn#251 jing
            // failure), so the parent directory's files materialize
            // into the same mirrored host tree. A file WITH load-module
            // magic that failed to parse is a malformed module — its
            // consumer is a platform loader that raises its own error;
            // it rides alone exactly as before the sibling rule.
            let magic = std::fs::File::open(&host_path)
                .and_then(|mut f| {
                    use std::io::Read as _;
                    let mut b = [0u8; 4];
                    f.read_exact(&mut b).map(|()| b)
                })
                .unwrap_or([0u8; 4]);
            if exec_closure::sniffs_load_module(&magic) {
                if debug {
                    eprintln!(
                        "[tfs] closure: {path} — load-module magic but malformed, rides alone"
                    );
                }
            } else {
                // tebako#1102: the persistent tier's sibling bytes grow
                // the keyed namespace — they write against the armed
                // ceiling; the per-process leaf and the store
                // destination are out of the ceiling's scope.
                let quota_key =
                    persistent.then(|| (dlcache_image_key(mount), mount.mount_point.clone()));
                self.materialize_data_siblings(path, owner, &root, quota_key);
            }
            return Ok(host_path);
        };
        if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
            eprintln!(
                "[tfs] closure: {path} format={:?} deps={:?}",
                parsed.format, parsed.deps
            );
        }
        if let Some(ct) = closure_trace.as_deref_mut() {
            ct.format = Some(
                match parsed.format {
                    exec_closure::ImageFormat::MachO => "macho",
                    exec_closure::ImageFormat::Elf => "elf",
                    exec_closure::ImageFormat::Pe => "pe",
                }
                .to_string(),
            );
        }
        let referrer_dir = memfs_dirname(path);
        let exe_dir = memfs_dirname(exe);
        let mut chain: Vec<String> = chain_rpaths.to_vec();
        for rp in &parsed.rpaths {
            if !chain.contains(rp) {
                chain.push(rp.clone());
            }
        }
        for dep in &parsed.deps {
            let resolved = match parsed.format {
                exec_closure::ImageFormat::Pe => self.resolve_pe_dep(dep, &referrer_dir),
                exec_closure::ImageFormat::MachO | exec_closure::ImageFormat::Elf => {
                    self.resolve_dep(dep, &referrer_dir, &exe_dir, &parsed.rpaths, &chain)
                }
            };
            let Some(memfs) = resolved else {
                if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
                    eprintln!(
                        "[tfs] closure dep: {dep} — not held at the importer's dir (host/system)"
                    );
                }
                if let Some(ct) = closure_trace.as_deref_mut() {
                    ct.deps.push(trace::ClosureDep {
                        name: dep.clone(),
                        resolved: None,
                        verdict: "host-system".to_string(),
                    });
                }
                continue;
            };
            if visited.contains(&memfs) {
                // Already extracted earlier in this walk — materialized.
                if let Some(ct) = closure_trace.as_deref_mut() {
                    ct.deps.push(trace::ClosureDep {
                        name: dep.clone(),
                        resolved: Some(memfs),
                        verdict: "materialized".to_string(),
                    });
                }
                continue;
            }
            // The dep's own closure rides its extraction (same exe,
            // same destination).
            if let Err(e) = self.extract_for_exec(&memfs, exe, dest, &chain, visited, None) {
                // The OS load fails on its own with the loader's error;
                // the trace names the dep the walk could not serve.
                if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
                    eprintln!("[tfs] closure dep: {dep} -> {memfs} — extraction failed errno={e}");
                }
                if let Some(ct) = closure_trace.as_deref_mut() {
                    ct.deps.push(trace::ClosureDep {
                        name: dep.clone(),
                        resolved: Some(memfs),
                        verdict: format!("error:{e}"),
                    });
                }
            } else {
                if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
                    eprintln!("[tfs] closure dep: {dep} -> {memfs} materialized");
                }
                if let Some(ct) = closure_trace.as_deref_mut() {
                    ct.deps.push(trace::ClosureDep {
                        name: dep.clone(),
                        resolved: Some(memfs),
                        verdict: "materialized".to_string(),
                    });
                }
            }
        }
        Ok(host_path)
    }

    /// Resolve one dependency name to a memfs path the mounts hold
    /// (dyld semantics, simplified): `@rpath` names try each rpath of
    /// the referencing image then the chain's; `@executable_path` /
    /// `@loader_path` / `$ORIGIN` expand against the exec target and
    /// the referrer; absolute paths are taken verbatim; bare names take
    /// the rpath lookup.
    fn resolve_dep(
        &self,
        name: &str,
        referrer_dir: &str,
        exe_dir: &str,
        own_rpaths: &[String],
        chain_rpaths: &[String],
    ) -> Option<String> {
        let mut candidates: Vec<String> = Vec::new();
        let mut push = |c: String| {
            if !candidates.contains(&c) {
                candidates.push(c);
            }
        };
        if let Some(rest) = name.strip_prefix("@rpath/") {
            for rp in own_rpaths.iter().chain(chain_rpaths) {
                push(Self::normalize(&format!(
                    "{}/{rest}",
                    expand_loader_vars(rp, referrer_dir, exe_dir)
                )));
            }
        } else if name.starts_with('@') || name.contains('$') {
            push(Self::normalize(&expand_loader_vars(
                name,
                referrer_dir,
                exe_dir,
            )));
        } else if name.starts_with('/') {
            push(Self::normalize(name));
        } else {
            for rp in own_rpaths.iter().chain(chain_rpaths) {
                push(Self::normalize(&format!(
                    "{}/{name}",
                    expand_loader_vars(rp, referrer_dir, exe_dir)
                )));
            }
        }
        candidates.into_iter().find(|c| self.held_file(c))
    }

    /// Resolve one PE import name (spec 22 §2.1 — no rpath exists on
    /// PE). API-set contracts (`api-ms-win-*` / `ext-ms-win-*`) are
    /// pseudo-modules the OS resolves internally — host surface by
    /// construction, skipped unconditionally. The runtime's own DLL
    /// (the PE name the handoff env names via `TEBAKO_RUNTIME_DLL`) is
    /// never materialized from a payload: the OS's basename-reuse rule
    /// binds the already-loaded copy, and a vendored copy would be a
    /// dead file written for no binding. A bare name resolves against
    /// the IMPORTING image's own in-image directory only (the $ORIGIN
    /// analogue — never a cross-mount basename probe); a
    /// separator-carrying name resolves verbatim when rooted,
    /// referrer-relative otherwise, normalized. A name the mounts do
    /// not hold at that candidate is a HOST import (None) — the OS
    /// loader answers for it exactly as before.
    fn resolve_pe_dep(&self, name: &str, referrer_dir: &str) -> Option<String> {
        let lower = name.to_ascii_lowercase();
        if lower.starts_with("api-ms-win-") || lower.starts_with("ext-ms-win-") {
            return None;
        }
        if runtime_dll_name().as_deref() == Some(lower.as_str()) {
            return None;
        }
        // The windows loader's separator is '\\' as often as '/'; the
        // memfs tree spells only '/'.
        let name = &name.replace('\\', "/");
        let rooted = name.starts_with('/')
            || (name.len() >= 3
                && name.as_bytes()[0].is_ascii_alphabetic()
                && name.as_bytes()[1] == b':'
                && name.as_bytes()[2] == b'/');
        let candidate = if rooted {
            Self::normalize(name)
        } else {
            // Bare and relative names alike anchor at the importer's
            // own directory — the one and only PE candidate.
            Self::normalize(&format!("{referrer_dir}/{name}"))
        };
        self.held_file(&candidate).then_some(candidate)
    }

    /// True when `path` is held by a mount as a regular file.
    fn held_file(&self, path: &str) -> bool {
        let Some(mount) = self.find_mount(path) else {
            return false;
        };
        matches!(
            mount.backend.stat(Self::relative_path(mount, path)),
            Ok(st) if st.entry_type == EntryType::File
        )
    }

    /// Compat getters (report on the legacy init mount).
    pub fn compat_mount_point(&self) -> Option<&std::ffi::CString> {
        let handle = self.compat_handle?;
        let mount = self.mounts.get(&handle)?;
        Some(mount.mount_point_c.as_ref())
    }

    pub fn compat_archive_path(&self) -> Option<&std::ffi::CString> {
        let handle = self.compat_handle?;
        self.mounts.get(&handle)?.archive_path.as_deref()
    }

    pub fn compat_backend_name(&self) -> Option<&'static std::ffi::CStr> {
        let handle = self.compat_handle?;
        Some(self.mounts.get(&handle)?.backend.name())
    }
}

/// The drive qualifier of a VFS path (`"A:"` for `A:/t` and for `A:/`
/// itself; `""` when none): an ASCII letter and a colon, ending the path
/// or followed by `/` — anywhere else a colon is an ordinary name
/// character. The windows-qualified mount namespace (spec 17 §1) spells
/// every point on the runtime root's drive, so a drive prefix makes a
/// path absolute even though no `/` leads it.
fn drive_prefix(path: &str) -> &str {
    let b = path.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'/')
    {
        &path[..2]
    } else {
        ""
    }
}

/// Mount-point membership with path-component boundaries
/// (mirrors the C++ `path_is_in_mount`).
fn path_is_in_mount(path: &str, mount: &str) -> bool {
    if mount.is_empty() || path.len() < mount.len() || !path.starts_with(mount) {
        return false;
    }
    if path.len() == mount.len() {
        return true;
    }
    if mount.ends_with('/') {
        return true;
    }
    path.as_bytes()[mount.len()] == b'/'
}

/// Basename of a mount point for per-mount extraction subtrees
/// (mirrors the C++ `mount_point_basename`): strips trailing slashes and
/// takes the last component; "root" when nothing usable remains. A bare
/// memfs drive root (`A:/` — the windows-qualified root mount) has no
/// name of its own either: joining a `A:` component onto the destination
/// would drive-swap the path, so it slugs like the POSIX root.
fn mount_point_basename(mount_point: &str) -> &str {
    let mp = mount_point.trim_end_matches('/');
    let base = mp.rsplit('/').next().unwrap_or(mp);
    if base.is_empty() || base.ends_with(':') {
        "root"
    } else {
        base
    }
}

/// Parse the exec closure of a materialized load module at `path` (the
/// `extract_for_exec` probe, and its memfd twin's): the header window, a
/// PE read whole (incident 13), the bounded ELF region reader (tebako#1096).
/// None when the bytes parse as none of the formats.
fn parse_exec_closure(path: &std::path::Path) -> Option<exec_closure::ImageDeps> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let mut head = Vec::new();
    let mut file = std::fs::File::open(path).ok()?;
    (&file)
        .take(exec_closure::HEADER_WINDOW as u64)
        .read_to_end(&mut head)
        .ok()?;
    // Incident 13: a PE import directory is section-resident (.rdata),
    // past the header window in a multi-MiB module (a -static-libstdc++
    // libsass.so) — a windowed parse silently answers an empty closure
    // and the OS load then 126s on the vendored siblings that never
    // materialized. A dlmap target is a load module by construction, so
    // PE images are parsed WHOLE.
    if head.starts_with(b"MZ") {
        if let Ok(full) = std::fs::read(path) {
            head = full;
        }
    }
    // tebako#1096: an ELF's PT_DYNAMIC and its string table are ordinary
    // allocated segments and can sit ANYWHERE in the file — numpy's
    // manylinux _multiarray_umath.so carries PT_DYNAMIC at ~9.4 MiB of a
    // 10.6 MB image, past the probe window; a window-only parse answered
    // None, the module rode alone, and numpy.libs/libscipy_openblas64
    // never materialized. The window stays the probe (the ELF header and
    // program-header table ride the first bytes of any real image); the
    // regions the program headers name beyond it are read from the file,
    // bounded by the parser's region cap and clipped at EOF — read only
    // what the headers name.
    let flen = file.metadata().ok().map(|m| m.len()).unwrap_or(0);
    exec_closure::parse_backed(&head, &mut |off, size| {
        let want = usize::try_from(size.min(flen.saturating_sub(off))).ok()?;
        let mut buf = vec![0u8; want];
        file.seek(SeekFrom::Start(off))
            .and_then(|_| file.read_exact(&mut buf))
            .ok()
            .map(|_| buf)
    })
}

/// A `tebako-dl-<hex>` path component (the create_dl_tmpdir marker).
/// A dlmap-cache spelling's component (either marker form) — the
/// crate's one test of "this path names our own materialized tree", the
/// fast path's exclusion (tebako#1447) sharing the engine's grammar.
pub(crate) fn is_dlmap_component(component: &str) -> bool {
    component == DLCACHE_MARKER || is_dlmap_marker(component)
}

fn is_dlmap_marker(component: &str) -> bool {
    let Some(hex) = component.strip_prefix("tebako-dl-") else {
        return false;
    };
    !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Where an exec-closure extraction lands.
enum ClosureDest {
    /// The per-process dlmap tmpdir (dlmap2file): cached, cleaned at exit.
    Dlcache,
    /// A permanent store root (tebako install's zero-runtime
    /// materialization): never cleaned, never cached.
    Store(std::path::PathBuf),
}

/// The parent directory of a memfs path (`/a/b/c` → `/a/b`, `/a` → `/`).
fn memfs_dirname(path: &str) -> String {
    match path.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(i) => path[..i].to_string(),
    }
}

/// Expand the loader variables in a dependency or rpath template:
/// `@executable_path` (the exec target's memfs dir), `@loader_path` and
/// `$ORIGIN` (the referencing image's memfs dir).
fn expand_loader_vars(template: &str, referrer_dir: &str, exe_dir: &str) -> String {
    template
        .replace("@executable_path", exe_dir)
        .replace("@loader_path", referrer_dir)
        .replace("$ORIGIN", referrer_dir)
}

/// The runtime's own windows DLL name (the PE name the factory owns —
/// spec 22 §2.1's closure-walk exclusion), named by the handoff env,
/// lowercased for the windows loader's case-insensitive comparison.
/// None when the leg never names one (every POSIX leg; windows legs
/// before the driver wires the flow) — no exclusion then.
fn runtime_dll_name() -> Option<String> {
    std::env::var("TEBAKO_RUNTIME_DLL")
        .ok()
        .filter(|v| !v.is_empty())
        .map(|v| v.to_ascii_lowercase())
}

/// The trace detail's read/write token for a [`HostAccess`].
pub(crate) fn need_token(need: HostAccess) -> &'static str {
    match need {
        HostAccess::Ro => "read",
        HostAccess::Rw => "write",
    }
}

/// Emit one `mount` event (spec 25 §2) when the bus is armed — the
/// shared shape for init/insert/union/remove: the mount point is the
/// event's path; `action`, the Ok handle, and the image path ride the
/// detail. Errors render `error:<errno>` with the errno field set.
fn trace_mount(
    start: Option<trace::Start>,
    action: &str,
    mount_point: &str,
    image: Option<&str>,
    result: &Result<i32, i32>,
) {
    let Some(start) = start else {
        return;
    };
    let mut event = match result {
        Ok(handle) => trace::Event::new(trace::Op::Mount, mount_point, "ok")
            .detail("action", Value::String(action.to_string()))
            .detail("handle", trace::num(handle)),
        Err(e) => trace::Event::new(trace::Op::Mount, mount_point, format!("error:{e}"))
            .detail("action", Value::String(action.to_string()))
            .with_errno(*e),
    };
    if let Some(image) = image {
        event = event.detail("image", Value::String(image.to_string()));
    }
    trace::emit(event.dur(start));
}

/// Open a materialized dlmap copy for real (no TEBAKO_FD_FLAG): the
/// consumer's is-embedded check answers false and treats the fd as a
/// plain host descriptor — which it is. O_CREAT/O_TRUNC are masked:
/// the copy exists by construction and truncating a shared mmap source
/// is never the caller's intent.
fn real_open(path: &std::ffi::CString, flags: i32) -> Result<i32, i32> {
    let flags = flags & !(libc::O_CREAT | libc::O_TRUNC);
    // SAFETY: path is a valid CString that outlives the call; no
    // O_CREAT means the variadic mode argument is not read.
    let fd = unsafe { libc::open(path.as_ptr(), flags) };
    if fd < 0 {
        Err(std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO))
    } else {
        Ok(fd)
    }
}

/// The per-process dl tmpdir behind `Context::ensure_dl_tmpdir`, as a
/// field-disjoint free function — the exec walk holds an immutable
/// borrow of `self.mounts` while the tmpdir slot rotates.
fn ensure_dl_tmpdir(slot: &mut Option<std::path::PathBuf>) -> Result<std::path::PathBuf, i32> {
    match slot {
        Some(d) => Ok(d.clone()),
        None => {
            let d = create_dl_tmpdir().ok_or(libc::EIO)?;
            register_dl_cleanup(&d);
            *slot = Some(d.clone());
            Ok(d)
        }
    }
}

/// Create the per-process temporary directory for dlmap2file extractions
/// (mirrors the legacy C++ semantics: a unique subdirectory of the system
/// temp dir; a handful of attempts before giving up). spec 22 §6: when
/// the driver named `TEBAKO_EXEC_CACHE`, the leaf lands UNDER it — the
/// `tebako-dl-<hex>` marker keeps the dlmap-prefix redirect and the
/// exit cleanup untouched.
fn create_dl_tmpdir() -> Option<std::path::PathBuf> {
    create_dl_tmpdir_under(dl_base())
}

/// The base-keyed body of [`create_dl_tmpdir`], split out so the
/// rebasing test exercises the naming/creation WITHOUT the process
/// env: a `set_var("TEBAKO_EXEC_CACHE")` in one threaded test races
/// every concurrent materialization into a tree the mutator then
/// removes (the exec_materialize home-key flake).
fn create_dl_tmpdir_under(base: std::path::PathBuf) -> Option<std::path::PathBuf> {
    // The named exec-cache root may not exist yet — the driver names it,
    // the first materialization creates it.
    std::fs::create_dir_all(&base).ok()?;
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    for _ in 0..16 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let dir = base.join(format!("tebako-dl-{:x}", (seed >> 33) as u64));
        if std::fs::create_dir(&dir).is_ok() {
            return Some(dir);
        }
    }
    None
}

/// The exec-cache base for every dlmap extraction: the driver's named
/// `TEBAKO_EXEC_CACHE` when present, else the system temp dir.
fn dl_base() -> std::path::PathBuf {
    std::env::var_os("TEBAKO_EXEC_CACHE")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

/// The persistent dlcache tier's namespace marker (tebako#1026): on macOS
/// the dlmap closure lands at `<base>/tebako-dlcache/<image-key>/<full
/// memfs path>` — leave-in-place and image-key-segregated, so the path is
/// STABLE across boots and the platform loader's first-seen scan
/// (XProtect/syspolicyd, ~350–650 ms per native extension per launch with
/// the per-process leaf) prices once per image build, not once per boot.
const DLCACHE_MARKER: &str = "tebako-dlcache";

/// The dlcache tier's digest-record suffix — the one owner of the
/// spelling (tebako-driver's materialize tier flows it; `dlcache_record`
/// and the open path's book-keeping exclusion read it).
pub const DLCACHE_RECORD_SUFFIX: &str = ".tfs-digest";

/// Whether `file_name` is the dlcache tier's OWN book-keeping: a digest
/// record (`<copy>.tfs-digest`) or an atomic-install staging file the
/// CALLING process wrote (`<copy>.part-<pid>`, `<copy>.tfs-digest.part-
/// <pid>` — every writer names its own pid, so an image file merely
/// SPELLED `*.part-<digits>` by some other pid is not claimed). Host
/// files the tier writes next to a materialized copy — the memfs never
/// holds them (tebako#1196).
pub fn is_dlcache_bookkeeping(file_name: &str) -> bool {
    if let Some(stem) = file_name.strip_suffix(DLCACHE_RECORD_SUFFIX) {
        return !stem.is_empty();
    }
    let Some((stem, pid)) = file_name.rsplit_once(".part-") else {
        return false;
    };
    !stem.is_empty()
        && pid
            .parse::<u32>()
            .is_ok_and(|pid| pid == std::process::id())
}

/// The persistent tier's platform gate: macOS carries the first-seen
/// scan cost; Linux does not (its per-process leaf stays). The engine
/// beneath the gate is platform-free — tests drive it on every leg
/// through the `dl_persist` field, never through this predicate.
const fn dlcache_persistent() -> bool {
    cfg!(target_os = "macos")
}

/// Lowercase hex sha256 — the same idiom as exec_cache.rs and
/// ffi::interpose (layering forbids sharing those copies).
fn dlcache_sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push(char::from_digit((b >> 4) as u32, 16).unwrap());
        out.push(char::from_digit((b & 0xf) as u32, 16).unwrap());
    }
    out
}

/// A mount's segregation key for the persistent tier (the exec_cache.rs
/// rule, mirrored): the backing image's `.sha256` store sidecar prefix
/// (Rule L3 — a rebuilt image never serves a stale extraction), else a
/// key of the image's path string (a dev boot), else `host` for a mount
/// with no archive path at all.
fn dlcache_image_key(mount: &Mount) -> String {
    let Some(archive) = mount.archive_path.as_deref() else {
        return "host".to_string();
    };
    let archive = std::path::PathBuf::from(archive.to_string_lossy().into_owned());
    let mut sidecar = archive.as_os_str().to_os_string();
    sidecar.push(".sha256");
    if let Ok(text) = std::fs::read_to_string(sidecar) {
        if let Some(token) = text.split_whitespace().next() {
            if token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()) {
                return token[..16].to_string();
            }
        }
    }
    dlcache_sha256_hex(archive.to_string_lossy().as_bytes())[..16].to_string()
}

/// The persistent namespace root for one mount: `<base>/tebako-dlcache/
/// <image-key>`, created on first use, NEVER registered for the exit
/// cleanup — leave-in-place is the point.
fn dlcache_root_under(base: std::path::PathBuf, image_key: &str) -> Option<std::path::PathBuf> {
    let dir = base.join(DLCACHE_MARKER).join(image_key);
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// The digest record next to a persistent-tier file (the resources
/// tier's Rule-R3 bookkeeping — the shared `DLCACHE_RECORD_SUFFIX`).
fn dlcache_record(host_path: &std::path::Path) -> std::path::PathBuf {
    let mut record = host_path.as_os_str().to_os_string();
    record.push(DLCACHE_RECORD_SUFFIX);
    std::path::PathBuf::from(record)
}

/// Hash a host file with the tfs-merkle-1 file construction (the same
/// digest the resources tier's records pin). The spelling lives once, in
/// `load_tier::file_digest` — the blob store's content address and the
/// namespace records are the same value by construction.
fn dlcache_hash_file(path: &std::path::Path) -> Option<String> {
    load_tier::file_digest(path)
}

/// The persistent tier's reuse verdict (tebako#1026, the tree tier's
/// heal discipline lifted to files): `true` serves the cached copy —
/// the record exists, parses, and the host file rehashes to it.
/// Anything else wipes the pair and answers `false` (the caller
/// re-extracts once; a cache that cannot heal fails named at the
/// write). A missing file or record is the ordinary miss, also `false`.
fn dlcache_serve_verified(host_path: &std::path::Path) -> bool {
    let record_path = dlcache_record(host_path);
    let (Ok(record), true) = (std::fs::read_to_string(&record_path), host_path.is_file()) else {
        return false;
    };
    let Some(expected) = record.split_whitespace().next() else {
        let _ = std::fs::remove_file(&record_path);
        return false;
    };
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        let _ = std::fs::remove_file(&record_path);
        return false;
    }
    match dlcache_hash_file(host_path).as_deref() == Some(expected) {
        true => true,
        false => {
            // Tampered or corrupt: wipe both halves; the caller's
            // re-extraction writes the honest copy.
            let _ = std::fs::remove_file(host_path);
            let _ = std::fs::remove_file(&record_path);
            false
        }
    }
}

/// The ephemeral tier's reuse verdict (tebako#1112): a file at the
/// extraction target whose byte count matches the image's stat is a
/// COMPLETE earlier installation — installation is atomic
/// ([`install_atomic`]), so size-exactness is the finished-write
/// witness — and is served as-is. Anything else (absent, or the torn
/// product of a crashed installer) is re-extracted. Rewriting a live
/// target in place is never the answer: a process demand-paging it
/// right then — an LD_PRELOAD shim mid-boot, a materialized exe
/// mid-execve — would watch the kernel serve it mixed-generation pages
/// (the aarch64 Open3.capture3 java-child franken-mapping SIGSEGV).
fn serve_existing(host_path: &std::path::Path, st: &RawStat) -> bool {
    std::fs::metadata(host_path).is_ok_and(|m| m.is_file() && m.len() == st.size.max(0) as u64)
}

/// Atomically install one extracted file at `host_path`: stage at a
/// unique sibling name, then rename over the target. The per-process dl
/// leaf is shared across fork (the FsContext copy carries the tmpdir),
/// and the exe shape runs sibling engine copies against one exec cache,
/// so an extraction target can be demand-paged by ANOTHER process's
/// loader while a second materialization lands (tebako#1112). Staging +
/// rename gives every reader a complete inode — the previous one or the
/// new one, never a partially streamed file — and the final mode rides
/// the staged copy (the writer sets it pre-rename, dlcache_install's
/// tebako#1083 discipline). Concurrent installers race benignly:
/// distinct part names, identical bytes, last rename wins. The
/// persistent tier's [`dlcache_install`] is the same protocol plus the
/// digest record the ephemeral leaf does not carry.
fn install_atomic(
    host_path: &std::path::Path,
    write_staged: impl FnOnce(&std::path::Path) -> Result<(), i32>,
) -> Result<(), i32> {
    let part = {
        let mut p = host_path.as_os_str().to_os_string();
        p.push(format!(".part-{}", std::process::id()));
        std::path::PathBuf::from(p)
    };
    if let Err(e) = write_staged(&part) {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, host_path).map_err(|_| {
        let _ = std::fs::remove_file(&part);
        libc::EIO
    })
}

/// Why a clone-tier install did not deliver (`dlcache_install_cloned`) —
/// the verdict the fallback decision keys on.
enum CloneInstallError {
    /// The bytes could not be streamed or verified (the quota ceiling, an
    /// IO failure, a write-path lie): propagate, never re-stream.
    Refused(i32),
    /// The blob store or the clone delivery could not be used (a broken
    /// store, a non-APFS volume, a failed `clonefile`): fall back by name
    /// to the copy install.
    Unavailable,
}

/// The content-addressed blob store's root: `<exec-cache
/// base>/tebako-blobs` (the Clone tier's delivery source, spec 22 §6's
/// load-tier bullet). The base is the dlcache namespace's own (`dl_base`),
/// so the blob store and the namespaces it serves sit on one volume —
/// `clonefile` is same-volume by construction.
fn dlcache_blobs_root() -> std::path::PathBuf {
    dl_base().join(load_tier::BLOBS_MARKER)
}

/// Install one extracted file under the persistent tier's write-once
/// protocol THROUGH the content-addressed blob store (the Clone load
/// tier, spec 22 §6, tebako#1444): stage + hash in flight + re-read the
/// staged copy (the `dlcache_install` discipline), land the verified bytes
/// in the store under their sha256 (`<blobs>/<digest>`, read-only — an
/// existing blob that re-hashes to its name IS the copy, one that does not
/// is replaced by the fresh bytes), then DELIVER the namespace copy from
/// the blob — APFS `clonefile`, hardlink, or byte copy
/// ([`load_tier::deliver`]) — under the same record-before-content rename
/// as [`dlcache_install`]. Every failure is `Err(errno)`: the caller falls
/// back by name to the copy install. The delivered bytes are the verified
/// blob's by construction.
fn dlcache_install_cloned(
    host_path: &std::path::Path,
    perms: u32,
    blobs_root: &std::path::Path,
    write_staged: &mut dyn FnMut(&std::path::Path) -> Result<String, i32>,
) -> Result<load_tier::Delivery, CloneInstallError> {
    use CloneInstallError::{Refused, Unavailable};
    if std::fs::create_dir_all(blobs_root).is_err() {
        return Err(Unavailable);
    }
    let stage = load_tier::blob_stage_path(blobs_root);
    let digest = match write_staged(&stage) {
        Ok(d) => d,
        Err(e) => {
            let _ = std::fs::remove_file(&stage);
            return Err(Refused(e));
        }
    };
    // Content-addressed reuse: a stored blob that re-verifies IS the copy
    // (re-hashed, never trusted by name) — the staged bytes are discarded
    // unread, since the verified blob is what gets delivered. A missing or
    // tampered blob takes the fresh bytes instead: the staged copy must
    // re-read to the bytes the image served (never trust the in-flight
    // tally — the resources tier's Rule R3) and is read-only (Rule R3)
    // before it is visible under its content address. Concurrent
    // installers race benignly: identical bytes.
    let blob = load_tier::blob_path(blobs_root, &digest);
    if load_tier::blob_verified(&blob, &digest) {
        let _ = std::fs::remove_file(&stage);
    } else {
        if dlcache_hash_file(&stage).as_deref() != Some(digest.as_str()) {
            let _ = std::fs::remove_file(&stage);
            return Err(Refused(libc::EIO));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if std::fs::set_permissions(&stage, std::fs::Permissions::from_mode(0o444)).is_err() {
                let _ = std::fs::remove_file(&stage);
                return Err(Unavailable);
            }
        }
        if std::fs::rename(&stage, &blob).is_err() {
            let _ = std::fs::remove_file(&stage);
            return Err(Unavailable);
        }
    }
    let part = {
        let mut p = host_path.as_os_str().to_os_string();
        p.push(format!(".part-{}", std::process::id()));
        std::path::PathBuf::from(p)
    };
    let delivery = match load_tier::deliver(&blob, &part) {
        Ok(d) => d,
        Err(_) => {
            let _ = std::fs::remove_file(&part);
            return Err(Unavailable);
        }
    };
    #[cfg(not(unix))]
    let _ = perms;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        // The namespace copy carries the image's own mode with the write
        // bits stripped (Rule R3), applied to the STAGED copy before the
        // rename (dlcache_install's tebako#1083 discipline).
        if std::fs::set_permissions(&part, std::fs::Permissions::from_mode(perms & !0o222)).is_err()
        {
            let _ = std::fs::remove_file(&part);
            return Err(Unavailable);
        }
    }
    let record_path = dlcache_record(host_path);
    let record_part = {
        let mut p = record_path.as_os_str().to_os_string();
        p.push(format!(".part-{}", std::process::id()));
        std::path::PathBuf::from(p)
    };
    if std::fs::write(&record_part, format!("{digest}\n")).is_err() {
        let _ = std::fs::remove_file(&part);
        return Err(Unavailable);
    }
    if std::fs::rename(&record_part, &record_path).is_err() {
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_file(&record_part);
        return Err(Unavailable);
    }
    if std::fs::rename(&part, host_path).is_err() {
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_file(&record_path);
        return Err(Unavailable);
    }
    Ok(delivery)
}

/// Install one extracted file under the persistent tier's write-once
/// protocol: stage per-process, hash in flight, re-read the staged copy
/// (a write-path lie is EIO, never an installed corruption), record
/// renamed into place BEFORE the content (content without a record is
/// foreign by construction), staged copy chmod'ed read-only BEFORE its
/// rename — an inode at the final path carries its final mode from the
/// first instant it is visible, so a racing installer's replace-rename
/// can never swap a pre-chmod inode under a consumer's execve
/// (tebako#1083). Concurrent boots race benignly: distinct part files,
/// identical bytes, identical modes, last rename wins.
/// `write_staged` streams the file's bytes to the staged path and
/// answers the in-flight digest (or the errno the stream failed with).
fn dlcache_install(
    host_path: &std::path::Path,
    perms: u32,
    write_staged: impl FnOnce(&std::path::Path) -> Result<String, i32>,
) -> Result<(), i32> {
    let part = {
        let mut p = host_path.as_os_str().to_os_string();
        p.push(format!(".part-{}", std::process::id()));
        std::path::PathBuf::from(p)
    };
    let cleanup = |part: &std::path::Path, record_part: Option<&std::path::Path>| {
        let _ = std::fs::remove_file(part);
        if let Some(r) = record_part {
            let _ = std::fs::remove_file(r);
        }
    };
    let record_path = dlcache_record(host_path);
    let staged_digest = match write_staged(&part) {
        Ok(d) => d,
        Err(e) => {
            cleanup(&part, None);
            return Err(e);
        }
    };
    // The staged copy must hash to the bytes the image served — re-read,
    // never trust the in-flight tally (the resources tier's Rule R3).
    match dlcache_hash_file(&part).as_deref() {
        Some(d) if d == staged_digest => {}
        _ => {
            cleanup(&part, None);
            return Err(libc::EIO);
        }
    }
    let record_part = {
        let mut p = record_path.as_os_str().to_os_string();
        p.push(format!(".part-{}", std::process::id()));
        std::path::PathBuf::from(p)
    };
    if std::fs::write(&record_part, format!("{staged_digest}\n")).is_err() {
        cleanup(&part, None);
        return Err(libc::EIO);
    }
    if std::fs::rename(&record_part, &record_path).is_err() {
        cleanup(&part, Some(&record_part));
        return Err(libc::EIO);
    }
    #[cfg(not(unix))]
    let _ = perms;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        // Rule R3: installed content is read-only (the image's own
        // perms with the write bits stripped) — applied to the STAGED
        // copy, before the content rename: an inode at the final path
        // carries its final mode from the first instant it is visible.
        // A post-rename chmod leaves a creation-mode window in which a
        // concurrent serve execs fine, but a racing installer's
        // replace-rename then swaps in ITS pre-chmod inode under the
        // already-chmod'ed consumer's execve — EACCES (tebako#1083).
        if std::fs::set_permissions(&part, std::fs::Permissions::from_mode(perms & !0o222)).is_err()
        {
            cleanup(&part, None);
            return Err(libc::EIO);
        }
    }
    if std::fs::rename(&part, host_path).is_err() {
        cleanup(&part, None);
        let _ = std::fs::remove_file(&record_path);
        return Err(libc::EIO);
    }
    Ok(())
}

/// Register process-teardown removal of the dl tmpdir (the C++ FsContext
/// destructor semantics), once per process. The persistent dlcache tier
/// (DLCACHE_MARKER) is never registered — leave-in-place is its point.
fn register_dl_cleanup(dir: &std::path::Path) {
    use std::sync::{Mutex, Once};
    static CLEANUP_DIR: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        *CLEANUP_DIR.lock().unwrap() = Some(dir.to_path_buf());
        extern "C" fn cleanup() {
            if let Some(d) = CLEANUP_DIR.lock().unwrap().take() {
                let _ = std::fs::remove_dir_all(d);
            }
        }
        unsafe { libc::atexit(cleanup) };
    });
}

/// Recursively extract a backend tree (`rel_dir` is in-image, "" = root)
/// into `host_dir` (created). Errors are errno values (EIO on host
/// failures).
fn extract_dir_recursive(
    backend: &dyn Backend,
    rel_dir: &str,
    host_dir: &std::path::Path,
    skipped_symlinks: &mut usize,
) -> Result<(), i32> {
    std::fs::create_dir_all(host_dir).map_err(|_| libc::EIO)?;
    for entry in backend.read_dir(rel_dir)? {
        let child_rel = if rel_dir.is_empty() {
            entry.name.clone()
        } else {
            format!("{rel_dir}/{}", entry.name)
        };
        let child_host = host_dir.join(&entry.name);
        if entry.is_dir {
            extract_dir_recursive(backend, &child_rel, &child_host, skipped_symlinks)?;
        } else if extract_file(backend, &child_rel, &child_host, None)?
            == ExtractStep::SkippedSymlink
        {
            *skipped_symlinks += 1;
        }
    }
    Ok(())
}

/// The recursive half of the app-dir sweep (tebako#1139, spec 22 §3
/// Rule E5): extract `rel_dir`'s subtree through `backend` into
/// `host_dir`, skipping `own_name` at the top level (the operand
/// itself — the closure walk's own extraction owns it; a nested file
/// of the same name is legitimate content and sweeps). Per-file
/// failures are debug-noted and the walk continues (Rule E4's sibling
/// discipline: never fatal to the operand's own materialization — the
/// consumer's own error stands); an armed quota crossing journals once
/// and ends the pass.
fn sweep_app_subtree(
    backend: &dyn Backend,
    rel_dir: &str,
    host_dir: &std::path::Path,
    own_name: Option<&str>,
    tracker: &mut Option<crate::quota::QuotaTracker>,
    debug: bool,
) {
    if std::fs::create_dir_all(host_dir).is_err() {
        if debug {
            eprintln!("[tfs] app-dir: cannot create {}", host_dir.display());
        }
        return;
    }
    let entries = match backend.read_dir(rel_dir) {
        Ok(entries) => entries,
        Err(e) => {
            if debug {
                eprintln!(
                    "[tfs] app-dir: readdir of {rel_dir} failed errno={e}; the subtree stays image-only"
                );
            }
            return;
        }
    };
    for entry in entries {
        // The ceiling's answer: the crossing is journaled (once, by the
        // tracker) and ends the pass — every further file could only
        // refuse too.
        if tracker.as_ref().is_some_and(|t| t.exceeded()) {
            return;
        }
        let child_rel = if rel_dir.is_empty() {
            entry.name.clone()
        } else {
            format!("{rel_dir}/{}", entry.name)
        };
        let child_host = host_dir.join(&entry.name);
        if entry.is_dir {
            sweep_app_subtree(backend, &child_rel, &child_host, None, tracker, debug);
            continue;
        }
        if own_name.is_some_and(|own| entry.name == own) {
            continue;
        }
        if let Err(e) = extract_file(backend, &child_rel, &child_host, tracker.as_mut()) {
            if debug {
                eprintln!(
                    "[tfs] app-dir: {child_rel} — extraction failed errno={e} (the consumer's own error stands)"
                );
            }
        }
    }
}

/// Read a small in-image file whole (the manifest probe): pread chunks
/// to EOF. Any backend error — the absent file included — answers None
/// (the probe's caller decides what absence means; it is never an exec
/// failure of its own).
fn read_backend_file(backend: &dyn Backend, rel: &str) -> Option<String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut offset = 0u64;
    loop {
        match backend.pread(rel, &mut chunk, offset) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                offset += n as u64;
            }
            Err(_) => return None,
        }
    }
    String::from_utf8(buf).ok()
}

/// What one walk step did with a non-directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtractStep {
    /// File content written to the host.
    Written,
    /// A symlink the walk cannot materialize (no backend carries
    /// readlink today — the C ABI has no target surface). Skipped,
    /// counted, never silent: the CLI reports the count.
    SkippedSymlink,
}

/// Stream one file out of a backend onto the host (permissions and
/// modification time preserved, best effort). A complete earlier copy
/// is served, never rewritten (tebako#1112); the write itself lands
/// atomically ([`install_atomic`]) since a mirrored-tree file can be
/// another process's live exe or dylib.
fn extract_file(
    backend: &dyn Backend,
    rel: &str,
    host: &std::path::Path,
    mut quota: Option<&mut crate::quota::QuotaTracker>,
) -> Result<ExtractStep, i32> {
    use std::io::Write as _;
    let st = backend.stat(rel)?;
    if st.entry_type == EntryType::Symlink {
        return Ok(ExtractStep::SkippedSymlink);
    }
    if serve_existing(host, &st) {
        return Ok(ExtractStep::Written);
    }
    install_atomic(host, |part| {
        let mut out = std::fs::File::create(part).map_err(|_| libc::EIO)?;
        let mut offset = 0u64;
        let mut buf = vec![0u8; 8192];
        loop {
            let n = backend.pread(rel, &mut buf, offset)?;
            if n == 0 {
                break;
            }
            // tebako#1102: account the chunk BEFORE it lands; on the
            // crossing the staged copy is removed (install_atomic) — the
            // mirrored tree grows only whole siblings, never past the
            // armed ceiling.
            if let Some(tracker) = quota.as_deref_mut() {
                if tracker.account(n as u64).is_err() {
                    return Err(crate::quota::exceeded_errno());
                }
            }
            out.write_all(&buf[..n]).map_err(|_| libc::EIO)?;
            offset += n as u64;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(part, std::fs::Permissions::from_mode(st.perms));
            let _ = out.set_modified(
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(st.mtime.max(0) as u64),
            );
        }
        Ok(())
    })?;
    Ok(ExtractStep::Written)
}

/// The process-global context. Public C API functions lock it for the
/// duration of each call (exactly like the C++ implementation's mutex).
pub fn context() -> &'static RwLock<FsContext> {
    static CONTEXT: RwLock<FsContext> = RwLock::new(FsContext::new());
    &CONTEXT
}

/// Test-only serialization for tests that touch the process-global
/// context (`context()` or the `tebako_fs_*` C API): hold the guard for
/// the test's whole body; acquiring resets the mount table so each
/// holder starts empty. It must be ONE lock crate-wide — a
/// module-private lock serializes a module only against itself, and a
/// global `unmount()` taken under it then deletes other modules' mounts
/// mid-test (backends_cow's C-ABI test lost `h_cow` to backends_union's
/// private LOCK exactly so — ubuntu --no-default-features, tebako run
/// 31718292665).
#[cfg(test)]
pub(crate) fn lock_global_context() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let g = LOCK.lock().unwrap();
    context().write().unwrap().unmount();
    g
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "backend-zip")]
    use std::io::Write as _;

    #[test]
    fn mount_point_basename_slugs_the_bare_roots_alike() {
        assert_eq!(mount_point_basename("/"), "root");
        assert_eq!(mount_point_basename("/tfs"), "tfs");
        assert_eq!(mount_point_basename("/opt/tool/"), "tool");
        // The windows-qualified root mount: a bare drive qualifier owns
        // no name — it slugs like the POSIX root (joining a `A:`
        // component onto the destination would drive-swap the path).
        assert_eq!(mount_point_basename("A:/"), "root");
        assert_eq!(mount_point_basename("A:/t"), "t");
        assert_eq!(mount_point_basename("A:/opt/tool"), "tool");
    }

    /// A zip holding ONLY "data/secret.txt" — no explicit "data/" entry:
    /// the zip backend's implied-parent case (production dwarfs images
    /// always carry dir entries; zips usually do not).
    #[cfg(feature = "backend-zip")]
    fn fixture_zip(dir: &std::path::Path) -> std::path::PathBuf {
        let path = dir.join("img.zip");
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("data/secret.txt", options).unwrap();
        writer.write_all(b"hush").unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// A context with the fixture zip mounted at /tfs: (ctx, handle).
    #[cfg(feature = "backend-zip")]
    fn ctx_with_fixture(dir: &std::path::Path) -> (FsContext, i32) {
        let image = fixture_zip(dir);
        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(image.to_str().unwrap(), "/tfs").unwrap();
        let handle = ctx.mount_checked(mount).unwrap();
        (ctx, handle)
    }

    /// Collect one directory's entry names through the ABI (opendir →
    /// readdir → closedir). The zip-fixture tests are its only callers.
    #[cfg(feature = "backend-zip")]
    fn dir_names(ctx: &mut FsContext, path: &str) -> Vec<String> {
        let d = ctx.opendir(path).unwrap();
        let mut names = Vec::new();
        while ctx.readdir_abi(d).unwrap() {
            let cur = ctx.dir_current(d).unwrap();
            let end = cur
                .d_name
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(cur.d_name.len());
            names.push(
                cur.d_name[..end]
                    .iter()
                    // c_char's signedness is arch-dependent; routing
                    // through c_int keeps the conversion real (and the
                    // bits identical) on every target.
                    .map(|&c| c as libc::c_int as u8 as char)
                    .collect(),
            );
        }
        ctx.closedir(d).unwrap();
        names
    }

    #[test]
    fn normalize_keeps_a_drive_qualified_root_absolute() {
        // The windows-qualified mount namespace (spec 17 §1): the drive
        // prefix IS the root — `A:/` normalizes to itself, never to the
        // relative-looking `A:` no mount holds. (The xml2rfc#18
        // materialize walk once fell off the mount table that way and
        // served a sibling mount's boundary listing in the drive root's
        // place — the payload's `bin/` never extracted.)
        assert_eq!(FsContext::normalize("A:/"), "A:/");
        assert_eq!(FsContext::normalize("A:/t"), "A:/t");
        assert_eq!(FsContext::normalize("A:/lib//x/../y"), "A:/lib/y");
        assert_eq!(FsContext::normalize("A:/.."), "A:/");
        assert_eq!(FsContext::normalize("Z:/a/./b"), "Z:/a/b");
        // A colon that does not open a drive root is an ordinary name
        // character of a relative path.
        assert_eq!(FsContext::normalize("A:name"), "A:name");
        // POSIX shapes are untouched.
        assert_eq!(FsContext::normalize("/"), "/");
        assert_eq!(FsContext::normalize("/a/../b"), "/b");
        assert_eq!(FsContext::normalize("a/b/./../c"), "a/c");
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn the_drive_root_serves_its_own_image_beside_a_descendant_mount() {
        // The windows boot's table (spec 17 §7 as fired by xml2rfc#18):
        // the env image at the qualified runtime root `A:/t`, the
        // payload at the drive ROOT `A:/` — a descendant-prefix sibling.
        // The drive root must stat and list as the PAYLOAD mount's, and
        // the tier's extraction walk must read the image's OWN entries:
        // the sibling's boundary name merges into the interpreter-facing
        // listing (spec 17 §1) but never into the extraction's.
        let dir = std::env::temp_dir().join(format!("tfs-drive-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let payload = dir.join("payload.zip");
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.add_directory("bin/", options).unwrap();
        writer.start_file("bin/xml2rfc", options).unwrap();
        writer.write_all(b"#!/usr/bin/env python3\n").unwrap();
        std::fs::write(&payload, writer.finish().unwrap().into_inner()).unwrap();
        let env = dir.join("env.zip");
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        writer.add_directory("lib/", options).unwrap();
        writer.start_file("lib/core.txt", options).unwrap();
        writer.write_all(b"core\n").unwrap();
        std::fs::write(&env, writer.finish().unwrap().into_inner()).unwrap();

        let mut ctx = FsContext::new();
        ctx.mount_checked(crate::mount::build_from_file(payload.to_str().unwrap(), "A:/").unwrap())
            .unwrap();
        ctx.mount_checked(crate::mount::build_from_file(env.to_str().unwrap(), "A:/t").unwrap())
            .unwrap();

        // The drive root stats and lists as the payload's own (the `t`
        // boundary joins the interpreter-facing listing, spec 17 §1).
        assert_eq!(ctx.stat("A:/").unwrap().entry_type, EntryType::Directory);
        assert_eq!(dir_names(&mut ctx, "A:/"), ["bin", "t"]);
        // The extraction walk's native listing carries no sibling
        // boundary — each image extracts into its own tree.
        assert_eq!(ctx.image_read_dir("A:/").unwrap(), ["bin"]);
        assert_eq!(ctx.image_read_dir("A:/t").unwrap(), ["lib"]);
        // Drive-root children resolve into the payload image…
        assert_eq!(
            ctx.stat("A:/bin/xml2rfc").unwrap().entry_type,
            EntryType::File
        );
        // …and the runtime root still resolves into the env image.
        assert_eq!(
            ctx.stat("A:/t/lib/core.txt").unwrap().entry_type,
            EntryType::File
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn mount_boundary_ancestors_synthesize_directories() {
        // spec 17 §1's multi-mount: a mount at /flavors.d/hello-flavor-acme
        // over a root image holding no `flavors.d` entry — the point dir
        // still stats as a directory, lists its mounted child, and merges
        // into the parent's listing (GEM_PATH expansion realpaths each
        // mounted home component-wise; spec 03 §2.8's gem-home layout
        // needs the walk).
        let dir = std::env::temp_dir().join(format!("tfs-synth-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // The root image, with an EXPLICIT "data/" entry so its own
        // listing is non-empty (fixture_zip deliberately omits it).
        let image = dir.join("root.zip");
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.add_directory("data/", options).unwrap();
        writer.start_file("data/secret.txt", options).unwrap();
        writer.write_all(b"hush").unwrap();
        std::fs::write(&image, writer.finish().unwrap().into_inner()).unwrap();
        let mut ctx = FsContext::new();
        ctx.mount_checked(crate::mount::build_from_file(image.to_str().unwrap(), "/").unwrap())
            .unwrap();
        ctx.mount_checked(
            crate::mount::build_from_file(image.to_str().unwrap(), "/flavors.d/hello-flavor-acme")
                .unwrap(),
        )
        .unwrap();

        // The boundary ancestor stats as a read-only directory…
        let st = ctx.stat("/flavors.d").unwrap();
        assert_eq!(st.entry_type, EntryType::Directory);
        assert_eq!(st.perms & 0o222, 0);
        // …the nested mount's own content resolves through it…
        let st = ctx
            .stat("/flavors.d/hello-flavor-acme/data/secret.txt")
            .unwrap();
        assert_eq!(st.entry_type, EntryType::File);
        // …the point dir lists its mounted child…
        assert_eq!(dir_names(&mut ctx, "/flavors.d"), ["hello-flavor-acme"]);
        // …and the parent's listing merges the boundary name with the
        // image's own entries.
        assert_eq!(dir_names(&mut ctx, "/"), ["data", "flavors.d"]);
        // A non-ancestor still answers ENOENT (the host fallthrough).
        assert_eq!(ctx.stat("/nope"), Err(libc::ENOENT));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn mount_boundary_ancestors_route_without_a_root_mount() {
        // tebako#615: spec 17 §1's boundary materialization is not
        // conditioned on a `/` mount. With mounts at /x and
        // /flavors.d/hello-flavor-acme and NOTHING at /, the interpreter's
        // coverage gate (tebako_path_is_embedded) must still claim the
        // boundary ancestors — else the patched interpreter never routes
        // stat/opendir for them and the host's ENOENT answers instead —
        // and opendir must synthesize the listing the way stat does.
        let dir = std::env::temp_dir().join(format!("tfs-synth-noroot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = fixture_zip(&dir);
        let mut ctx = FsContext::new();
        ctx.mount_checked(crate::mount::build_from_file(image.to_str().unwrap(), "/x").unwrap())
            .unwrap();
        ctx.mount_checked(
            crate::mount::build_from_file(image.to_str().unwrap(), "/flavors.d/hello-flavor-acme")
                .unwrap(),
        )
        .unwrap();

        // The coverage gate claims the boundary ancestors…
        assert!(ctx.path_is_embedded("/flavors.d"));
        assert!(ctx.path_is_embedded("/"));
        // …without claiming component-misaligned or unrelated paths.
        assert!(!ctx.path_is_embedded("/flavors.deeper"));
        assert!(!ctx.path_is_embedded("/nope"));
        // stat walks the boundary (the pre-existing arm)…
        let st = ctx.stat("/flavors.d").unwrap();
        assert_eq!(st.entry_type, EntryType::Directory);
        // …and opendir synthesizes the listing: the point dir enumerates
        // its mounted child, the root enumerates both mount tops.
        assert_eq!(dir_names(&mut ctx, "/flavors.d"), ["hello-flavor-acme"]);
        assert_eq!(dir_names(&mut ctx, "/"), ["flavors.d", "x"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn relative_cwd_spellings_never_answer_the_namespace_root() {
        // The armed in-exe IO family (spec 22 §3.6) hands the consumer's
        // spelling to the engine verbatim, and normalize() drops every
        // "." / ".." component — a relative cwd spelling (".", "./",
        // "..") reduces to the empty path. The mount-boundary synthesis
        // must not claim that spelling: the namespace root's answer
        // belongs to "/" alone, while a relative spelling names the
        // HOST's working directory. Answering it with the synthesized
        // root listing turns Dir.children(".") on a host cwd into the
        // VFS root's contents — mkmf's Dir["*.c"] source glob then reads
        // empty and a native-extension build silently produces no
        // library (tebako-runtime-ruby#326).
        let dir = std::env::temp_dir().join(format!("tfs-relcwd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = fixture_zip(&dir);
        let mut ctx = FsContext::new();
        ctx.mount_checked(
            crate::mount::build_from_file(image.to_str().unwrap(), "/__tfs__").unwrap(),
        )
        .unwrap();

        // Every relative cwd spelling passes through to the host (ENOENT
        // is the route layer's "not ours" answer).
        for spelling in [".", "./", "..", "../sub/..", ""] {
            assert_eq!(
                ctx.opendir(spelling).unwrap_err(),
                libc::ENOENT,
                "opendir({spelling:?})"
            );
            assert_eq!(
                ctx.stat(spelling).unwrap_err(),
                libc::ENOENT,
                "stat({spelling:?})"
            );
            assert!(
                !ctx.path_is_embedded(spelling),
                "path_is_embedded({spelling:?})"
            );
        }
        // The root boundary keeps its own spelling (tebako#615): the
        // interpreter's route gate still hands "/" to the engine.
        assert!(ctx.path_is_embedded("/"));
        assert_eq!(dir_names(&mut ctx, "/"), ["__tfs__"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn dup_shares_the_open_file_description() {
        // tebako#534: a dup'd fd is the SAME open-file description — the
        // offset is shared (libxml2's xmlInputFromFd reads through the
        // clone and expects the original's position to move with it).
        let dir = std::env::temp_dir().join(format!("tfs-dup-share-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut ctx, _h) = ctx_with_fixture(&dir);
        let a = ctx.open("/tfs/data/secret.txt", libc::O_RDONLY).unwrap();
        let b = ctx.dup(a, 0).unwrap();
        assert_ne!(a, b);
        assert_eq!(b & TEBAKO_FD_FLAG, TEBAKO_FD_FLAG);
        // "hush": read "hu" through the original…
        let mut buf = [0u8; 2];
        assert_eq!(ctx.read(a, &mut buf).unwrap(), 2);
        assert_eq!(&buf, b"hu");
        // …the clone continues at "sh": the position is shared.
        assert_eq!(ctx.read(b, &mut buf).unwrap(), 2);
        assert_eq!(&buf, b"sh");
        // An lseek through the clone moves the original's position too.
        assert_eq!(ctx.lseek(b, 0, libc::SEEK_SET).unwrap(), 0);
        let mut buf = [0u8; 1];
        assert_eq!(ctx.read(a, &mut buf).unwrap(), 1);
        assert_eq!(&buf, b"h");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn dup_answers_ebadf_on_host_and_dead_fds() {
        let dir = std::env::temp_dir().join(format!("tfs-dup-ebadf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut ctx, _h) = ctx_with_fixture(&dir);
        // A host fd (no flag bit) is not the engine's to clone.
        assert_eq!(ctx.dup(3, 0), Err(libc::EBADF));
        // A flagged number nobody holds.
        assert_eq!(ctx.dup(7 | TEBAKO_FD_FLAG, 0), Err(libc::EBADF));
        let a = ctx.open("/tfs/data/secret.txt", libc::O_RDONLY).unwrap();
        ctx.close(a).unwrap();
        assert_eq!(ctx.dup(a, 0), Err(libc::EBADF));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn dup_min_is_honored_fcntl_shape() {
        // fcntl(F_DUPFD, min): the clone lands on the lowest free internal
        // number ≥ min; a negative min is EINVAL (the kernel's answer).
        let dir = std::env::temp_dir().join(format!("tfs-dup-min-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut ctx, _h) = ctx_with_fixture(&dir);
        let a = ctx.open("/tfs/data/secret.txt", libc::O_RDONLY).unwrap();
        let b = ctx.dup(a, 10).unwrap();
        assert_eq!(b & !TEBAKO_FD_FLAG, 10);
        let c = ctx.dup(a, 10).unwrap();
        assert_eq!(c & !TEBAKO_FD_FLAG, 11);
        assert_eq!(ctx.dup(a, -1), Err(libc::EINVAL));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn close_of_the_original_promotes_the_lowest_alias() {
        // POSIX: the description dies with its LAST fd. Closing the
        // original while clones live promotes the lowest-numbered clone
        // to description holder; reads keep flowing through every clone.
        let dir = std::env::temp_dir().join(format!("tfs-dup-promote-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut ctx, _h) = ctx_with_fixture(&dir);
        let a = ctx.open("/tfs/data/secret.txt", libc::O_RDONLY).unwrap();
        let b = ctx.dup(a, 0).unwrap();
        let c = ctx.dup(a, 0).unwrap();
        ctx.close(a).unwrap();
        let mut buf = [0u8; 2];
        assert_eq!(ctx.read(c, &mut buf).unwrap(), 2, "alias c reads on");
        assert_eq!(&buf, b"hu");
        assert_eq!(ctx.read(b, &mut buf).unwrap(), 2, "promoted b reads on");
        assert_eq!(&buf, b"sh");
        // Closing the promoted holder promotes the next alias in turn.
        ctx.close(b).unwrap();
        assert_eq!(ctx.lseek(c, 0, libc::SEEK_SET).unwrap(), 0);
        ctx.close(c).unwrap();
        assert_eq!(ctx.read(c, &mut buf), Err(libc::EBADF));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn close_of_an_alias_keeps_the_original() {
        let dir = std::env::temp_dir().join(format!("tfs-dup-closealias-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut ctx, _h) = ctx_with_fixture(&dir);
        let a = ctx.open("/tfs/data/secret.txt", libc::O_RDONLY).unwrap();
        let b = ctx.dup(a, 0).unwrap();
        ctx.close(b).unwrap();
        let mut buf = [0u8; 1];
        assert_eq!(ctx.read(a, &mut buf).unwrap(), 1, "the original reads on");
        assert_eq!(ctx.close(b), Err(libc::EBADF), "a dead alias stays dead");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn dup2_replaces_a_live_memfs_target() {
        // The #534 regression pin: dup2 onto a live memfs fd closes the
        // target's own description and rebinds the number to the
        // SOURCE's — the target resolves to the same VFS file, sharing
        // its position.
        let dir = std::env::temp_dir().join(format!("tfs-dup2-target-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut ctx, _h) = ctx_with_fixture(&dir);
        let a = ctx.open("/tfs/data/secret.txt", libc::O_RDONLY).unwrap();
        let b = ctx.open("/tfs/data/secret.txt", libc::O_RDONLY).unwrap();
        let mut buf = [0u8; 1];
        assert_eq!(ctx.read(a, &mut buf).unwrap(), 1);
        assert_eq!(ctx.dup2(a, b), Ok(b));
        // b now shares a's description: the next byte is "u", not "h".
        assert_eq!(ctx.read(b, &mut buf).unwrap(), 1);
        assert_eq!(&buf, b"u");
        // b's own description died: closing the alias leaves a live.
        ctx.close(b).unwrap();
        assert_eq!(ctx.read(a, &mut buf).unwrap(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn dup2_fresh_and_unflagged_targets_and_the_noop() {
        let dir = std::env::temp_dir().join(format!("tfs-dup2-misc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut ctx, _h) = ctx_with_fixture(&dir);
        let a = ctx.open("/tfs/data/secret.txt", libc::O_RDONLY).unwrap();
        // dup2(a, a) is the POSIX no-op — still EBADF-checked.
        assert_eq!(ctx.dup2(a, a), Ok(a));
        // A fresh flagged number is aliased outright.
        let n = 42 | TEBAKO_FD_FLAG;
        assert_eq!(ctx.dup2(a, n), Ok(n));
        let mut buf = [0u8; 1];
        assert_eq!(ctx.read(n, &mut buf).unwrap(), 1);
        // An unflagged target is EINVAL here (the shim answers ENOTSUP
        // for a host-numbered target before the engine is consulted).
        assert_eq!(ctx.dup2(a, 42), Err(libc::EINVAL));
        // A dead source is EBADF, no-op shape or not.
        ctx.close(n).unwrap();
        assert_eq!(ctx.dup2(n, n), Err(libc::EBADF));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn unmount_drops_aliases_with_their_description() {
        let dir = std::env::temp_dir().join(format!("tfs-dup-unmount-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut ctx, h) = ctx_with_fixture(&dir);
        let a = ctx.open("/tfs/data/secret.txt", libc::O_RDONLY).unwrap();
        let b = ctx.dup(a, 0).unwrap();
        ctx.unmount_handle(h).unwrap();
        let mut buf = [0u8; 1];
        assert_eq!(ctx.read(a, &mut buf), Err(libc::EBADF));
        assert_eq!(ctx.read(b, &mut buf), Err(libc::EBADF));
        assert_eq!(ctx.dup(a, 0), Err(libc::EBADF));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn open_never_allocates_an_alias_number() {
        // An alias number stays out of the open allocator's way even when
        // it sits at next_fd.
        let dir = std::env::temp_dir().join(format!("tfs-dup-alloc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut ctx, _h) = ctx_with_fixture(&dir);
        let a = ctx.open("/tfs/data/secret.txt", libc::O_RDONLY).unwrap();
        let b = ctx.dup(a, 2).unwrap();
        assert_eq!(b & !TEBAKO_FD_FLAG, 2);
        let c = ctx.open("/tfs/data/secret.txt", libc::O_RDONLY).unwrap();
        assert_eq!(c & !TEBAKO_FD_FLAG, 3, "open skips the alias at 2");
        let d = ctx.dup(a, 0).unwrap();
        assert_eq!(
            d & !TEBAKO_FD_FLAG,
            4,
            "dup skips 1/2/3 (entry, alias, entry)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn path_is_held_walks_to_the_deepest_existing_in_image_ancestor() {
        let dir = std::env::temp_dir().join(format!("tfs-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = fixture_zip(&dir);
        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(image.to_str().unwrap(), "/tfs").unwrap();
        ctx.mount_checked(mount).unwrap();

        // an implied parent of real content is territory
        assert!(ctx.path_is_held("/tfs/data"));
        // a NEW path inside a held tree: the deepest existing ancestor
        // ("data", via its children) is in-image — EROFS, never a silent
        // host passthrough with the wrong errno
        assert!(ctx.path_is_held("/tfs/data/newdir"));
        assert!(ctx.path_is_held("/tfs/data/deeper/still-new"));
        // the mount root itself holds
        assert!(ctx.path_is_held("/tfs"));
        // a covered path with NO in-image ancestor stays a host path
        assert!(!ctx.path_is_held("/tfs/elsewhere/x"));
        // outside every mount
        assert!(!ctx.path_is_held("/elsewhere"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn write_gate_denials_journal_vfs_deny() {
        // Spec 24 §5: writes into held trees are EROFS and journaled
        // `event=vfs-deny op=write path=<p> mount=<mp>` — across the RO
        // mount, the write-open path, and the gated COW's out-of-area
        // gate; allowed and ungated writes journal nothing.
        let dir = tempfile::tempdir().unwrap();
        let image = fixture_zip(dir.path());
        let log = dir.path().join("journal.log");
        let journal = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .unwrap();

        let mut ctx = FsContext::new();
        ctx.set_host_policy(HostPolicy::open(), Some(journal));

        // The RO mount: write opens and path-level writes on held paths.
        let ro = crate::mount::build_from_file(image.to_str().unwrap(), "/ro").unwrap();
        ctx.mount_checked(ro).unwrap();
        assert_eq!(
            ctx.open("/ro/data/secret.txt", libc::O_WRONLY).unwrap_err(),
            libc::EROFS
        );
        assert_eq!(
            ctx.open("/ro/data/new.txt", libc::O_WRONLY).unwrap_err(),
            libc::EROFS
        );
        assert_eq!(
            ctx.pwrite_path("/ro/data/secret.txt", b"x", 0).unwrap_err(),
            libc::EROFS
        );
        // A covered-but-not-held path-level write: the same EROFS (the
        // path write family does no passthrough) but NO vfs-deny line —
        // it is host territory, not the image's.
        assert_eq!(
            ctx.pwrite_path("/ro/elsewhere/x", b"x", 0).unwrap_err(),
            libc::EROFS
        );

        // The gated COW mount: in-area writes land (no line), out-of-area
        // writes are EROFS and journaled.
        let store = dir.path().join("store");
        let cow = crate::mount::build_from_file_with_mode(
            image.to_str().unwrap(),
            "/cow",
            crate::mount::MountMode::Cow,
            Some(&crate::mount::Overlay::gated(
                store.to_str().unwrap(),
                vec!["/data".to_string()],
            )),
        )
        .unwrap();
        ctx.mount_checked(cow).unwrap();
        ctx.pwrite_path("/cow/data/secret.txt", b"x", 0).unwrap();
        assert_eq!(
            ctx.pwrite_path("/cow/other.txt", b"x", 0).unwrap_err(),
            libc::EROFS
        );

        let text = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        // Two write-open denials + one RO path-write denial + one gated
        // out-of-area denial; the unheld and in-area writes journal none.
        assert_eq!(lines.len(), 4, "{text}");
        assert!(
            text.contains("event=vfs-deny op=write path=/ro/data/secret.txt mount=/ro"),
            "{text}"
        );
        assert!(
            text.contains("event=vfs-deny op=write path=/ro/data/new.txt mount=/ro"),
            "{text}"
        );
        assert!(
            text.contains("event=vfs-deny op=write path=/cow/other.txt mount=/cow"),
            "{text}"
        );
        assert!(!text.contains("elsewhere"), "{text}");
        assert!(!text.contains("/cow/data"), "{text}");
    }

    #[cfg(unix)]
    #[test]
    fn extract_all_skips_symlinks_counted_and_lands_the_real_files() {
        // A hostdir mount carrying a symlink: the walk skips it, COUNTED
        // (no backend carries readlink — the C ABI has no target
        // surface), and the real files all land. 2026-08-11: the walk
        // died on exactly this with EINVAL in release builds (the
        // openjdk linux leg's mute failure).
        let dir = std::env::temp_dir().join(format!("tfs-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("lib")).unwrap();
        std::fs::write(img.join("lib/real.txt"), b"data").unwrap();
        std::os::unix::fs::symlink("real.txt", img.join("lib/link.txt")).unwrap();
        let dest = dir.join("out");

        let mut ctx = FsContext::new();
        let backend = crate::backends_hostdir::HostDirBackend::new(&img).unwrap();
        let mount = Mount {
            handle: 0,
            mount_point: "/tfs".to_string(),
            mount_point_c: Box::new(std::ffi::CString::new("/tfs").unwrap()),
            archive_path: None,
            slot: None,
            region_offset: 0,
            union_tail: Vec::new(),
            backend: Box::new(backend),
            mode: crate::mount::MountMode::ReadOnly,
        };
        ctx.mount_checked(mount).unwrap();
        let skipped = ctx.extract_all(&dest).unwrap();
        assert_eq!(skipped, 1, "the symlink is counted");
        assert!(dest.join("lib/real.txt").is_file(), "the real file lands");
        assert!(
            !dest.join("lib/link.txt").exists(),
            "the symlink is not materialized"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn record_policy_journals_allows_and_open_policy_does_not() {
        // spec 23 §8: under a record policy every ALLOWED host access is
        // journaled (event=jail-allow) — the `tfs needs` generator's input.
        // Under the default open policy allows stay silent (no noise).
        let dir = std::env::temp_dir().join(format!("tfs-record-ctx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("journal.log");
        let journal = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .unwrap();

        let mut ctx = FsContext::new();
        ctx.set_host_policy(
            crate::policy::HostPolicy::bind(
                crate::policy::PolicyDefault::Record,
                vec![],
                vec![],
                vec![],
            )
            .unwrap(),
            Some(journal),
        );
        assert_eq!(ctx.host_check("/etc/hosts", HostAccess::Ro), Ok(()));
        assert_eq!(ctx.host_check("/tmp/x", HostAccess::Rw), Ok(()));
        drop(ctx);

        let text = std::fs::read_to_string(&log).unwrap();
        let mut lines = text.lines();
        assert!(
            lines
                .next()
                .unwrap()
                .contains("event=jail-allow path=/etc/hosts op=read"),
            "{text}"
        );
        assert!(
            lines
                .next()
                .unwrap()
                .contains("event=jail-allow path=/tmp/x op=write"),
            "{text}"
        );
        assert!(lines.next().is_none(), "{text}");

        // The open policy journals no allows (today's behavior, no noise).
        let journal2 = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .unwrap();
        let mut ctx2 = FsContext::new();
        ctx2.set_host_policy(crate::policy::HostPolicy::open(), Some(journal2));
        assert_eq!(ctx2.host_check("/etc/hosts", HostAccess::Ro), Ok(()));
        drop(ctx2);
        let text2 = std::fs::read_to_string(&log).unwrap();
        assert_eq!(
            text2.lines().count(),
            2,
            "open policy journals nothing: {text2}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A fresh context with one registered alias whose materialized host
    /// copy is a real temp file (the covered verdict re-probes the host
    /// path — the tamper case's discriminator).
    fn ctx_with_one_alias(dir: &std::path::Path) -> (FsContext, std::path::PathBuf) {
        std::fs::create_dir_all(dir).unwrap();
        let host = dir.join("libfoo-3.dll");
        std::fs::write(&host, b"pe").unwrap();
        let mut ctx = FsContext::new();
        ctx.register_dlaliases(vec![("libfoo-3.dll".to_string(), host.clone())]);
        (ctx, host)
    }

    #[test]
    fn dlalias2file_matches_verbatim_case_insensitively() {
        let dir = std::env::temp_dir().join(format!("tfs-dlalias-match-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (ctx, host) = ctx_with_one_alias(&dir);
        let want = host.to_string_lossy().into_owned();
        // The windows loader's own comparison: case-insensitive…
        assert_eq!(
            ctx.dlalias2file("LIBFOO-3.DLL").unwrap().to_str().unwrap(),
            want
        );
        assert_eq!(
            ctx.dlalias2file("LibFoo-3.Dll").unwrap().to_str().unwrap(),
            want
        );
        // …but verbatim: never extension-completed, never a basename
        // probe, never a prefix.
        assert_eq!(ctx.dlalias2file("libfoo-3"), Err(libc::ENOENT));
        assert_eq!(ctx.dlalias2file("libfoo-3.dll.dll"), Err(libc::ENOENT));
        // An undeclared bare name is host-by-default — the rule's whole
        // point.
        assert_eq!(ctx.dlalias2file("user32"), Err(libc::ENOENT));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dlalias2file_only_bare_names_reach_the_rule() {
        let dir = std::env::temp_dir().join(format!("tfs-dlalias-bare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (ctx, _host) = ctx_with_one_alias(&dir);
        // A separator or a drive qualifier makes the name path surface
        // (Rule L1) — never an alias, even when the basename matches.
        assert_eq!(
            ctx.dlalias2file("/vendor/lib/libfoo-3.dll"),
            Err(libc::ENOENT)
        );
        assert_eq!(ctx.dlalias2file("lib\\libfoo-3.dll"), Err(libc::ENOENT));
        assert_eq!(ctx.dlalias2file("C:\\lib\\libfoo-3.dll"), Err(libc::ENOENT));
        assert_eq!(ctx.dlalias2file("C:libfoo-3.dll"), Err(libc::ENOENT));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dlalias2file_empty_table_answers_everything_host() {
        // The default state (no driver registration — every POSIX boot):
        // every name is HOST, no probe, no journal.
        let ctx = FsContext::new();
        assert_eq!(ctx.dlalias2file("user32"), Err(libc::ENOENT));
        assert_eq!(ctx.dlalias2file("libfoo-3.dll"), Err(libc::ENOENT));
    }

    #[test]
    fn dlalias2file_vanished_materialization_is_eio_never_enoent() {
        // A registered alias whose materialized copy vanished under the
        // process is the cache tampered with: EIO — deliberately NOT
        // ENOENT, so the C side raises the §5 verdict LoadError instead
        // of falling through to a host shadow.
        let dir = std::env::temp_dir().join(format!("tfs-dlalias-eio-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (ctx, host) = ctx_with_one_alias(&dir);
        std::fs::remove_file(&host).unwrap();
        assert_eq!(ctx.dlalias2file("libfoo-3.dll"), Err(libc::EIO));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dlalias2file_journals_verdicts_under_record_only() {
        // The lib-load verdict line is the record mode's discovery
        // instrument (spec 23 §8's idiom): under a record policy both
        // verdicts journal; under the default open policy nothing does
        // (production stays silent — the tamper case's reporting channel
        // is the §5 LoadError, not the journal).
        let dir = std::env::temp_dir().join(format!("tfs-dlalias-journal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("journal.log");
        let journal = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .unwrap();

        let (mut ctx, host) = ctx_with_one_alias(&dir);
        ctx.set_host_policy(
            crate::policy::HostPolicy::bind(
                crate::policy::PolicyDefault::Record,
                vec![],
                vec![],
                vec![],
            )
            .unwrap(),
            Some(journal),
        );
        let covered = ctx.dlalias2file("libfoo-3.dll").unwrap();
        assert_eq!(covered.to_str().unwrap(), host.to_string_lossy().as_ref());
        assert_eq!(ctx.dlalias2file("user32"), Err(libc::ENOENT));
        // A path-carrying name has no bare-name verdict at all — the
        // spec journals bare-name verdicts only.
        assert_eq!(
            ctx.dlalias2file("/vendor/lib/libfoo-3.dll"),
            Err(libc::ENOENT)
        );
        drop(ctx);
        let text = std::fs::read_to_string(&log).unwrap();
        let mut lines = text.lines();
        assert!(
            lines
                .next()
                .unwrap()
                .contains("event=lib-load name=libfoo-3.dll verdict=alias"),
            "{text}"
        );
        assert!(
            lines
                .next()
                .unwrap()
                .contains("event=lib-load name=user32 verdict=host"),
            "{text}"
        );
        assert!(lines.next().is_none(), "{text}");

        // The open policy journals no verdicts (the jail-allow precedent:
        // no noise outside record mode).
        let journal2 = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .unwrap();
        let (mut ctx2, _host2) = ctx_with_one_alias(&dir);
        ctx2.set_host_policy(crate::policy::HostPolicy::open(), Some(journal2));
        assert!(ctx2.dlalias2file("libfoo-3.dll").is_ok());
        assert_eq!(ctx2.dlalias2file("user32"), Err(libc::ENOENT));
        drop(ctx2);
        let text2 = std::fs::read_to_string(&log).unwrap();
        assert_eq!(
            text2.lines().count(),
            2,
            "open policy journals nothing: {text2}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A zip with explicit dir entries (the zip backend's readdir is
    /// explicit-only) carrying a fake tool home: bin/tool + lib/modules,
    /// and the in-image manifest when `annotation` names a home key (the
    /// tolerant exec probe reads `identity.annotations.home`, else the
    /// shipped `java_home` alias — spec 22 §6, #548).
    #[cfg(feature = "backend-zip")]
    fn fixture_home_zip(dir: &std::path::Path, annotation: Option<&str>) -> std::path::PathBuf {
        let name = match annotation {
            Some(key) => format!("home-{key}.zip"),
            None => "plain.zip".to_string(),
        };
        let path = dir.join(name);
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        for d in ["__tpkg__/", "bin/", "lib/"] {
            writer.add_directory(d, options).unwrap();
        }
        if let Some(key) = annotation {
            writer
                .start_file("__tpkg__/manifest.yaml", options)
                .unwrap();
            writer
                .write_all(format!("identity:\n  annotations:\n    {key}: \"/\"\n").as_bytes())
                .unwrap();
        }
        writer.start_file("bin/tool", options).unwrap();
        writer.write_all(b"#!/bin/fake\n").unwrap();
        writer.start_file("lib/modules", options).unwrap();
        writer.write_all(b"jimage-bytes").unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_lands_the_whole_tree_for_a_home_layout_mount() {
        let dir = std::env::temp_dir().join(format!("tfs-home-exec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = fixture_home_zip(&dir, Some("java_home"));
        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(image.to_str().unwrap(), "/tfs").unwrap();
        ctx.mount_checked(mount).unwrap();

        let answer = ctx.exec_materialize("/tfs/bin/tool").unwrap();
        let host = std::path::PathBuf::from(answer.to_string_lossy().into_owned());
        assert!(host.is_file(), "the exec twin lands: {host:?}");
        assert_eq!(std::fs::read(&host).unwrap(), b"#!/bin/fake\n");
        assert!(
            host.to_string_lossy().contains("tebako-home-"),
            "home-layout answers from the whole-tree root, not the closure cache: {host:?}"
        );
        // The point of the branch: the home's data files exist next to
        // the binary (lib/modules — never in a linked closure).
        let root = host.parent().unwrap().parent().unwrap();
        assert_eq!(
            std::fs::read(root.join("lib/modules")).unwrap(),
            b"jimage-bytes"
        );

        // Idempotent within the process: a second exec reuses the tree.
        let again = ctx.exec_materialize("/tfs/bin/tool").unwrap();
        assert_eq!(again, answer);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_treats_the_neutral_home_key_as_the_whole_tree_signal() {
        // spec 22 §6 (#548): `identity.annotations.home` is the
        // runtime-neutral spelling of the home annotation — a ruby home
        // is not a java_home. Either key triggers; the alias keeps the
        // already-shipped openjdk images working.
        let dir = std::env::temp_dir().join(format!("tfs-home-neutral-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = fixture_home_zip(&dir, Some("home"));
        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(image.to_str().unwrap(), "/tfs").unwrap();
        ctx.mount_checked(mount).unwrap();

        let answer = ctx.exec_materialize("/tfs/bin/tool").unwrap();
        let host = std::path::PathBuf::from(answer.to_string_lossy().into_owned());
        assert!(host.is_file(), "the exec twin lands: {host:?}");
        assert!(
            host.to_string_lossy().contains("tebako-home-"),
            "the neutral home key answers from the whole-tree root: {host:?}"
        );
        let root = host.parent().unwrap().parent().unwrap();
        assert_eq!(
            std::fs::read(root.join("lib/modules")).unwrap(),
            b"jimage-bytes"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// tamatebako/ruby#152: the spawn-chdir surface. A directory under a
    /// NON-home mount extracts its subtree into the per-process dl
    /// tmpdir and answers the host dir; a file answers ENOTDIR (the
    /// caller's dirname fallback); an uncovered path answers ENOENT (the
    /// spawn keeps its spelling, the child answers honestly); a
    /// home-layout mount answers the whole-tree twin (the exec pull's
    /// own tree).
    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_dir_extracts_the_subtree_for_a_non_home_mount() {
        use std::io::Write as _;
        let dir = std::env::temp_dir().join(format!("tfs-dir-exec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A plain zip (no home annotation) carrying a sass-shaped tree.
        let path = dir.join("img.zip");
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        // The zip backend stats a directory only through its explicit
        // `path/` entry (production images are limnifs, which records
        // them) — declare the tree's dirs.
        for d in [
            "lib/",
            "lib/sass/",
            "lib/sass/compiler/",
            "lib/sass/dart-sass/",
            "lib/sass/dart-sass/src/",
        ] {
            writer.add_directory(d, options).unwrap();
        }
        writer
            .start_file("lib/sass/compiler/connection.rb", options)
            .unwrap();
        writer.write_all(b"# conn\n").unwrap();
        writer
            .start_file("lib/sass/dart-sass/src/dart", options)
            .unwrap();
        writer.write_all(b"#!/bin/fake\n").unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        std::fs::write(&path, bytes).unwrap();

        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(path.to_str().unwrap(), "/tfs").unwrap();
        ctx.mount_checked(mount).unwrap();

        // The directory's subtree lands under the dl tmpdir, once.
        let answer = ctx.exec_materialize_dir("/tfs/lib/sass/compiler").unwrap();
        let host = std::path::PathBuf::from(answer.to_string_lossy().into_owned());
        assert!(host.is_dir(), "the dir twin is a host dir: {host:?}");
        assert_eq!(
            std::fs::read(host.join("connection.rb")).unwrap(),
            b"# conn\n"
        );
        assert!(
            host.to_string_lossy().contains("tebako-dl-"),
            "a non-home mount answers from the per-process dl tmpdir: {host:?}"
        );
        // Idempotent within the process.
        let again = ctx.exec_materialize_dir("/tfs/lib/sass/compiler").unwrap();
        assert_eq!(again, answer);

        // The extract-once set keys on the path — the parent dir is its
        // own subtree.
        let parent = ctx.exec_materialize_dir("/tfs/lib/sass").unwrap();
        assert!(
            std::path::PathBuf::from(parent.to_string_lossy().into_owned())
                .join("compiler/connection.rb")
                .is_file()
        );

        // A file is ENOTDIR (the spawn hook falls back to the file's
        // materialized dirname); an uncovered path is ENOENT.
        let e = ctx
            .exec_materialize_dir("/tfs/lib/sass/dart-sass/src/dart")
            .unwrap_err();
        assert_eq!(e, libc::ENOTDIR, "{e}");
        let e = ctx.exec_materialize_dir("/elsewhere").unwrap_err();
        assert_eq!(e, libc::ENOENT, "{e}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// tebako-runtime-ruby#387's acceptance (the spec22-gems sassc
    /// leg): a `/`-shaped mount covers the whole POSIX namespace, so a
    /// chdir target in a host temp dir — rubygems' ext builder spawns
    /// extconf with `chdir:` naming the host's gem ext dir — is COVERED
    /// but held by nothing: host territory by the mount law. The verb
    /// answers the caller's spelling unchanged (gated through
    /// host_check), never the in-image stat's ENOENT — the fail-closed
    /// consumer (tamatebako/ruby#157) raises any NULL. A held in-image
    /// dir still extracts; a held file stays ENOTDIR (the caller's
    /// dirname fallback).
    #[cfg(unix)]
    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_dir_passes_a_covered_but_unheld_host_dir_through() {
        use std::io::Write as _;
        let dir = std::env::temp_dir().join(format!("tfs-dir-pass-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("img.zip");
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        // The zip backend stats a directory only through its explicit
        // `path/` entry (production images are limnifs, which records
        // them) — declare it.
        writer.add_directory("setup/", options).unwrap();
        writer.start_file("setup/gem.rb", options).unwrap();
        writer.write_all(b"# gem\n").unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        std::fs::write(&path, bytes).unwrap();

        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(path.to_str().unwrap(), "/").unwrap();
        ctx.mount_checked(mount).unwrap();

        // The probe: the host ext dir sits under the `/` mount's
        // coverage and nothing in the image holds it — the caller's
        // spelling comes back unchanged and the child chdirs the
        // genuine host dir (the spawn succeeds).
        let host_ext = dir.join("gems/sassc-2.4.0/ext");
        std::fs::create_dir_all(&host_ext).unwrap();
        let spelled = host_ext.to_str().unwrap();
        let answer = ctx.exec_materialize_dir(spelled).unwrap();
        assert_eq!(answer.to_string_lossy(), spelled);

        // A held in-image dir still answers from the image: the
        // extracted subtree lands its files.
        let extracted = ctx.exec_materialize_dir("/setup").unwrap();
        let host = std::path::PathBuf::from(extracted.to_string_lossy().into_owned());
        assert!(host.join("gem.rb").is_file(), "the twin lands: {host:?}");

        // A held file is ENOTDIR, the caller's dirname fallback.
        let e = ctx.exec_materialize_dir("/setup/gem.rb").unwrap_err();
        assert_eq!(e, libc::ENOTDIR, "{e}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The passthrough is never silent: covered-but-unheld is host
    /// territory only past the host-policy gate — under a deny jail the
    /// same chdir target is refused by name (EACCES), exactly like
    /// open()/stat()'s fall-through.
    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_dir_gates_the_host_passthrough_through_the_policy() {
        use std::io::Write as _;
        let dir = std::env::temp_dir().join(format!("tfs-dir-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("img.zip");
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.add_directory("setup/", options).unwrap();
        writer.start_file("setup/gem.rb", options).unwrap();
        writer.write_all(b"# gem\n").unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        std::fs::write(&path, bytes).unwrap();

        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(path.to_str().unwrap(), "/").unwrap();
        ctx.mount_checked(mount).unwrap();
        ctx.set_host_policy(
            crate::policy::HostPolicy::bind(
                crate::policy::PolicyDefault::Deny,
                vec![],
                vec![],
                vec![],
            )
            .unwrap(),
            None,
        );

        // The covered-but-unheld target a permissive policy passes
        // through is REFUSED under the jail — no silent host visibility.
        let e = ctx
            .exec_materialize_dir("/host/gems/sassc-2.4.0/ext")
            .unwrap_err();
        assert_eq!(e, libc::EACCES, "{e}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The pre-passthrough rule stands where no mount claims the path:
    /// an uncovered spelling keeps the honest ENOENT (the spawn keeps
    /// its spelling, the child answers honestly). Windows is unaffected
    /// by construction: the drive-qualified host spellings sit outside
    /// the mount table's coverage — under the shipped `A:/` table AND
    /// under a POSIX `/` mount alike — so the consumer's own gate
    /// (path_is_embedded) never routes them to the verb, and the verb's
    /// uncovered answer is the pre-#387 ENOENT.
    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_dir_keeps_the_uncovered_spellings_honest_enoent() {
        use std::io::Write as _;
        let dir = std::env::temp_dir().join(format!("tfs-dir-uncov-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("img.zip");
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.add_directory("setup/", options).unwrap();
        writer.start_file("setup/gem.rb", options).unwrap();
        writer.write_all(b"# gem\n").unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        std::fs::write(&path, bytes).unwrap();

        // A POSIX mount at a non-root point: the host spelling outside
        // it is uncovered — ENOENT, exactly the pre-#387 answer.
        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(path.to_str().unwrap(), "/tfs").unwrap();
        ctx.mount_checked(mount).unwrap();
        let e = ctx.exec_materialize_dir("/elsewhere").unwrap_err();
        assert_eq!(e, libc::ENOENT, "{e}");

        // The shipped windows table (`A:/…` points): the drive-qualified
        // HOST spelling is never covered — the consumer gate never
        // routes it to the verb, and the verb itself answers ENOENT.
        let mut ctx_dl = FsContext::new();
        let mount_dl = crate::mount::build_from_file(path.to_str().unwrap(), "A:/t").unwrap();
        ctx_dl.mount_checked(mount_dl).unwrap();
        assert!(!ctx_dl.path_is_embedded("C:/Users/gems/ext"));
        let e = ctx_dl
            .exec_materialize_dir("C:/Users/gems/ext")
            .unwrap_err();
        assert_eq!(e, libc::ENOENT, "{e}");

        // Even a `/`-shaped mount never claims a drive-qualified
        // spelling — the POSIX-root coverage is a no-op on windows host
        // paths by construction.
        let mut ctx_root = FsContext::new();
        let mount_root = crate::mount::build_from_file(path.to_str().unwrap(), "/").unwrap();
        ctx_root.mount_checked(mount_root).unwrap();
        assert!(!ctx_root.path_is_embedded("C:/Users/gems/ext"));
        let e = ctx_root
            .exec_materialize_dir("C:/Users/gems/ext")
            .unwrap_err();
        assert_eq!(e, libc::ENOENT, "{e}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_dir_of_a_drive_letter_mount_stays_under_the_dl_root() {
        // tebako-runtime-ruby#344's windows leg: a chdir into an in-image
        // dir died ENOENT on the raw VFS path because the twin's join —
        // tmp.join("A:/probe") — takes the drive-qualified argument as
        // absolute and REPLACES the tmpdir, so the extraction targeted
        // the VFS path itself and the arm fell through NULL. The twin
        // must ride the flattened host_tail (A:/probe -> A_/probe), the
        // same flattening the dlcache path proved (tebako#502).
        let dir = std::env::temp_dir().join(format!("tfs-dir-drive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("img.zip");
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.add_directory("sub/", options).unwrap();
        writer.start_file("sub/tool.dll", options).unwrap();
        writer.write_all(b"MZ").unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        std::fs::write(&path, bytes).unwrap();

        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(path.to_str().unwrap(), "A:/probe").unwrap();
        ctx.mount_checked(mount).unwrap();

        let answer = ctx.exec_materialize_dir("A:/probe/sub").unwrap();
        let host = std::path::PathBuf::from(answer.to_string_lossy().into_owned());
        assert!(host.is_dir(), "the dir twin is a host dir: {host:?}");
        assert!(
            std::path::Path::new(&host).join("tool.dll").is_file(),
            "the subtree landed: {host:?}"
        );
        assert!(
            !host.to_string_lossy().starts_with("A:"),
            "never the drive itself: {host:?}"
        );
        assert!(
            host.to_string_lossy().contains("A_/probe"),
            "the flattened tail mirrors the memfs path: {host:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_treats_a_payload_home_annotation_as_the_whole_tree_signal() {
        // spec 22 §6 (#548, the bench-2b finding): the home annotation is
        // kind-agnostic — an unpatched-interpreter PAYLOAD (a
        // truffleruby/jruby app whose entries derive sibling paths from
        // __dir__) declares it on its own payload manifest with a
        // mount-relative value, and its mount extracts whole the same way.
        let dir = std::env::temp_dir().join(format!("tfs-home-payload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("payload-home.zip");
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        // Every level carries its explicit record — the zip backend's
        // read_dir (C++ parity) enumerates explicit "name/" entries
        // only; implicit parents are never synthesized.
        for d in ["__tpkg__/", "app/", "app/bin/", "app/lib/"] {
            writer.add_directory(d, options).unwrap();
        }
        writer
            .start_file("__tpkg__/manifest.yaml", options)
            .unwrap();
        writer
            .write_all(b"identity:\n  kind: app\n  annotations:\n    home: /app\n")
            .unwrap();
        writer.start_file("app/bin/tool", options).unwrap();
        writer.write_all(b"#!/bin/fake\n").unwrap();
        writer.start_file("app/lib/data.txt", options).unwrap();
        writer.write_all(b"sibling-bytes").unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        std::fs::write(&path, bytes).unwrap();

        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(path.to_str().unwrap(), "/tfs").unwrap();
        ctx.mount_checked(mount).unwrap();

        let answer = ctx.exec_materialize("/tfs/app/bin/tool").unwrap();
        let host = std::path::PathBuf::from(answer.to_string_lossy().into_owned());
        assert!(
            host.is_file(),
            "the payload entry's exec twin lands: {host:?}"
        );
        assert!(
            host.to_string_lossy().contains("tebako-home-"),
            "a payload home answers from the whole-tree root: {host:?}"
        );
        // The __dir__ case: the entry's derived sibling landed with it.
        let root = host.parent().unwrap().parent().unwrap().parent().unwrap();
        assert_eq!(
            std::fs::read(root.join("app/lib/data.txt")).unwrap(),
            b"sibling-bytes"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_answers_the_tree_root_for_the_home_mount_root() {
        // spec 33 §3's bridge: a runtime-on-runtime template token naming
        // the depending mount ROOT (the `-Dorg.graalvm.language.ruby.home=
        // {mount}` form) materializes the whole home tree and answers its
        // root — the host-plain owner reads the home arbitrarily, so the
        // tree is the honest unit; EISDIR is never the answer.
        let dir = std::env::temp_dir().join(format!("tfs-home-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = fixture_home_zip(&dir, Some("java_home"));
        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(image.to_str().unwrap(), "/tfs").unwrap();
        ctx.mount_checked(mount).unwrap();

        let answer = ctx.exec_materialize("/tfs").unwrap();
        let text = answer.to_string_lossy().into_owned();
        let root = std::path::PathBuf::from(&text);
        assert!(root.is_dir(), "the home tree root lands: {root:?}");
        assert!(
            !text.ends_with(std::path::MAIN_SEPARATOR),
            "the root answer carries no trailing separator (template splices append their own): {text:?}"
        );
        assert_eq!(
            std::fs::read(root.join("bin/tool")).unwrap(),
            b"#!/bin/fake\n"
        );
        assert_eq!(
            std::fs::read(root.join("lib/modules")).unwrap(),
            b"jimage-bytes"
        );

        // Idempotent within the process: the tree extracts once.
        let again = ctx.exec_materialize("/tfs").unwrap();
        assert_eq!(again, answer);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_falls_to_the_host_for_a_covered_not_held_path() {
        // #553: a home mount COVERS paths its tree never held (a
        // payload mounted at / covers /bin/sh) — the answer is the
        // host-fallback ENOENT (the consumer execs the host binary),
        // never an extracted twin path that does not exist.
        let dir = std::env::temp_dir().join(format!("tfs-home-notheld-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = fixture_home_zip(&dir, Some("java_home"));
        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(image.to_str().unwrap(), "/tfs").unwrap();
        ctx.mount_checked(mount).unwrap();

        // The fixture holds bin/tool and lib/modules — never bin/sh.
        let answer = ctx.exec_materialize("/tfs/bin/sh");
        assert!(
            matches!(answer, Err(e) if e == libc::ENOENT),
            "a covered-not-held path answers the host-fallback ENOENT, not a twin: {answer:?}"
        );

        // The held sibling still answers the extracted twin.
        let held = ctx.exec_materialize("/tfs/bin/tool").unwrap();
        let twin = std::path::PathBuf::from(held.to_string_lossy().into_owned());
        assert_eq!(std::fs::read(twin).unwrap(), b"#!/bin/fake\n");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_exec_cache_env_rebases_the_dl_tmpdir() {
        // spec 22 §6: when the driver named TEBAKO_EXEC_CACHE, the
        // closure walk's extractions live UNDER it — in the same
        // tebako-dl-<hex> per-process leaf (the dlmap-prefix redirect
        // and the exit cleanup are untouched). The base-taking body is
        // exercised directly: the env var is process-wide, and a
        // set_var here raced every concurrent materialization into a
        // tree this test then removed (the exec_materialize home-key
        // flake); the wrapper's env read is the four-line glue above.
        let base =
            std::env::temp_dir().join(format!("tebako-exec-cache-ut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = create_dl_tmpdir_under(base.clone());
        let dir = dir.expect("the tmpdir is created");
        assert!(
            dir.starts_with(&base),
            "{dir:?} is not under the named exec cache {base:?}"
        );
        assert!(
            dir.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("tebako-dl-"),
            "the per-process leaf keeps its marker: {dir:?}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_keeps_the_closure_walk_for_a_plain_mount() {
        let dir = std::env::temp_dir().join(format!("tfs-plain-exec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = fixture_home_zip(&dir, None);
        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(image.to_str().unwrap(), "/tfs").unwrap();
        ctx.mount_checked(mount).unwrap();

        let answer = ctx.exec_materialize("/tfs/bin/tool").unwrap();
        let host = std::path::PathBuf::from(answer.to_string_lossy().into_owned());
        assert!(host.is_file(), "the closure-walk twin lands: {host:?}");
        assert!(
            !host.to_string_lossy().contains("tebako-home-"),
            "a manifest-less mount keeps the closure walk: {host:?}"
        );
        // No whole-tree: the home's data file never materializes.
        let root = host.parent().unwrap().parent().unwrap();
        assert!(!root.join("lib/modules").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// tebako#502: the per-process dl tree (dlmap-marker paths) is
    /// process-internal storage — the policy NEVER gates it. A deny
    /// jail cannot name the tree (the hex leaf is per-process and bind
    /// canonicalizes a not-yet-existing path), and the tree's content
    /// rode in through the ungated extraction writes. The
    /// wrapper-runtime pattern (a home-layout mount's materialized
    /// interpreter reading its own `lib/jvm.cfg` by the host spelling)
    /// therefore composes with a deny jail — the spec 22 §3.4 authored
    /// JRE grant is the spelling for an operator-HOST JRE, not for the
    /// runtime's own materialized home.
    #[test]
    #[cfg(feature = "backend-zip")]
    fn deny_jail_never_gates_the_dlmap_tree() {
        let dir = std::env::temp_dir().join(format!("tfs-dlmap-jail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = fixture_home_zip(&dir, None);
        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(image.to_str().unwrap(), "/tfs").unwrap();
        ctx.mount_checked(mount).unwrap();
        ctx.set_host_policy(
            crate::policy::HostPolicy::bind(
                crate::policy::PolicyDefault::Deny,
                vec![],
                vec![],
                vec![],
            )
            .unwrap(),
            None,
        );

        // The java/04 dogfood's failing read: the materialized
        // interpreter's own data file by its host spelling. "Not ours,
        // pass through" — never a policy verdict.
        let jvm_cfg = "/tmp/tebako-dl-abcd1234/tebako-home-0/lib/jvm.cfg";
        assert_eq!(ctx.open(jvm_cfg, libc::O_RDONLY), Err(libc::ENOENT));
        assert_eq!(ctx.open(jvm_cfg, libc::O_WRONLY), Err(libc::ENOENT));
        assert_eq!(ctx.stat(jvm_cfg).unwrap_err(), libc::ENOENT);
        assert_eq!(ctx.opendir(jvm_cfg).unwrap_err(), libc::ENOENT);
        // The dlopen/fopen route respells to the tail — same verdict.
        assert_eq!(ctx.dlmap2file(jvm_cfg).unwrap_err(), libc::ENOENT);

        // A genuine host path stays gated under the same policy.
        assert_eq!(ctx.open("/etc/passwd", libc::O_RDONLY), Err(libc::EACCES));
        // And a HELD tail still answers from the image under deny — the
        // dlmap-prefix redirect itself is untouched. The redirect serves
        // a RAW host fd (mmap-capable — dyld maps what it opens), not a
        // token fd, so the engine's close() does not own it; process
        // exit reaps it.
        ctx.open("/tmp/tebako-dl-abcd1234/tfs/bin/tool", libc::O_RDONLY)
            .expect("a held tail materializes and serves a real fd");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// tebako#502 × spec 23 §8: under a record policy the journal is the
    /// `tfs needs` generator's input — it records what the PAYLOAD
    /// touched on the host. Our own materialized tree is not a need, so
    /// a dlmap-marker path leaves no journal line.
    #[test]
    #[cfg(feature = "backend-zip")]
    fn record_policy_does_not_journal_the_dlmap_tree() {
        let dir = std::env::temp_dir().join(format!("tfs-dlmap-rec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = fixture_home_zip(&dir, None);
        let log = dir.join("journal.log");
        let journal = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .unwrap();
        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(image.to_str().unwrap(), "/tfs").unwrap();
        ctx.mount_checked(mount).unwrap();
        ctx.set_host_policy(
            crate::policy::HostPolicy::bind(
                crate::policy::PolicyDefault::Record,
                vec![],
                vec![],
                vec![],
            )
            .unwrap(),
            Some(journal),
        );

        let jvm_cfg = "/tmp/tebako-dl-abcd1234/tebako-home-0/lib/jvm.cfg";
        assert_eq!(ctx.open(jvm_cfg, libc::O_RDONLY), Err(libc::ENOENT));
        // Control: a genuine host read journals as today.
        assert_eq!(ctx.open("/etc/hosts", libc::O_RDONLY), Err(libc::ENOENT));
        drop(ctx);

        let text = std::fs::read_to_string(&log).unwrap();
        assert!(
            text.contains("event=jail-allow path=/etc/hosts op=read"),
            "{text}"
        );
        assert!(
            !text.contains("tebako-dl"),
            "the dl tree is not a host need: {text}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The data-file companion rule: a bridged data file's consumer can
    /// resolve sibling resources relative to it (RelaxNG `<include
    /// href>` — the packed-mn#251 jing failure), so materialization
    /// brings the parent directory's files along into the mirrored host
    /// tree. Non-recursive: a nested subdirectory stays image-only.
    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_brings_a_data_files_siblings() {
        let dir = std::env::temp_dir().join(format!("tfs-data-sib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join("data.zip");
        {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            let options = zip::write::SimpleFileOptions::default();
            for d in ["schemas/", "schemas/nested/"] {
                writer.add_directory(d, options).unwrap();
            }
            writer.start_file("schemas/main.rng", options).unwrap();
            writer
                .write_all(b"<grammar><include href=\"included.rng\"/></grammar>\n")
                .unwrap();
            writer.start_file("schemas/included.rng", options).unwrap();
            writer.write_all(b"<grammar/>\n").unwrap();
            writer
                .start_file("schemas/nested/deep.rng", options)
                .unwrap();
            writer
                .write_all(b"<grammar><!-- nested --></grammar>\n")
                .unwrap();
            let bytes = writer.finish().unwrap().into_inner();
            std::fs::write(&image, bytes).unwrap();
        }
        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(image.to_str().unwrap(), "/tfs").unwrap();
        ctx.mount_checked(mount).unwrap();

        let answer = ctx.exec_materialize("/tfs/schemas/main.rng").unwrap();
        let host = std::path::PathBuf::from(answer.to_string_lossy().into_owned());
        assert!(host.is_file(), "the data twin lands: {host:?}");
        let host_dir = host.parent().unwrap();
        assert_eq!(
            std::fs::read(host_dir.join("included.rng")).unwrap(),
            b"<grammar/>\n",
            "the same-dir include resolves against the host twin"
        );
        assert!(
            !host_dir.join("nested/deep.rng").exists() && !host_dir.join("nested").exists(),
            "non-recursive: a nested subdirectory stays image-only"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---------------------------------------------------------------
    // Rule E5 — the app-dir rule (tebako#1139, spec 22 §3)
    // ---------------------------------------------------------------

    /// The .NET-shaped app fixture: `kind: app` (or `manifest` None for
    /// the gate pin's other-kind image), the entry dll carrying PE magic
    /// (the closure walk parses it — Rule E4 never fires, tebako#1139's
    /// gap), the muxer's apphost-relative resolution files beside it,
    /// and a nested native-probe subtree (the recursion pin).
    #[cfg(feature = "backend-zip")]
    fn fixture_appdir_zip(
        dir: &std::path::Path,
        name: &str,
        manifest: Option<&[u8]>,
    ) -> std::path::PathBuf {
        let path = dir.join(name);
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        // Every level carries its explicit record — the zip backend's
        // read_dir enumerates explicit "name/" entries only; implicit
        // parents are never synthesized. The files sit at the image
        // root: the published .NET payload's own layout — mounted at
        // `/app`, the entry's VFS spelling is `/app/hello.dll` with
        // its resolution files beside it.
        for d in [
            "__tpkg__/",
            "runtimes/",
            "runtimes/osx-arm64/",
            "runtimes/osx-arm64/native/",
        ] {
            writer.add_directory(d, options).unwrap();
        }
        if let Some(manifest) = manifest {
            writer
                .start_file("__tpkg__/manifest.yaml", options)
                .unwrap();
            writer.write_all(manifest).unwrap();
        }
        writer.start_file("hello.dll", options).unwrap();
        writer
            .write_all(&pe64_fixture(&["mscoree.dll"], &[]))
            .unwrap();
        writer
            .start_file("hello.runtimeconfig.json", options)
            .unwrap();
        writer
            .write_all(br#"{"runtimeOptions":{"framework":{"name":"Microsoft.NETCore.App"}}}"#)
            .unwrap();
        writer.start_file("hello.deps.json", options).unwrap();
        writer
            .write_all(br#"{"runtimeTarget":{"name":".NETCoreApp"}}"#)
            .unwrap();
        writer
            .start_file("runtimes/osx-arm64/native/libnative.dylib", options)
            .unwrap();
        writer.write_all(b"dylib-bytes").unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// tebako#1139 (spec 22 §3 Rule E5): a load-module-magic FILE
    /// operand under an app-kind mount carries its parent subtree —
    /// the apphost-relative resolution files the .NET muxer probes
    /// land beside the host twin, recursively (the native-probe
    /// subtree included), once per directory per process.
    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_carries_the_parent_subtree_for_an_app_mount_operand() {
        let dir = std::env::temp_dir().join(format!("tfs-appdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = fixture_appdir_zip(
            &dir,
            "app.zip",
            Some(b"identity:\n  kind: app\n  name: hello\n"),
        );
        let mut ctx = FsContext::new();
        ctx.dl_persist = false;
        let mount = crate::mount::build_from_file(image.to_str().unwrap(), "/app").unwrap();
        ctx.mount_checked(mount).unwrap();

        let answer = ctx.exec_materialize("/app/hello.dll").unwrap();
        let host = std::path::PathBuf::from(answer.to_string_lossy().into_owned());
        assert!(host.is_file(), "the twin lands: {host:?}");
        let host_dir = host.parent().unwrap();
        // The Rule E5 payload: the apphost-relative resolution files
        // the muxer probes landed beside the twin.
        assert_eq!(
            std::fs::read(host_dir.join("hello.runtimeconfig.json")).unwrap(),
            br#"{"runtimeOptions":{"framework":{"name":"Microsoft.NETCore.App"}}}"#
        );
        assert_eq!(
            std::fs::read(host_dir.join("hello.deps.json")).unwrap(),
            br#"{"runtimeTarget":{"name":".NETCoreApp"}}"#
        );
        // The recursion reached the apphost-relative native probe
        // subtree — the sweep is the install PREFIX, not the flat dir
        // (Rule E4's non-recursive answer does not reach here).
        assert_eq!(
            std::fs::read(host_dir.join("runtimes/osx-arm64/native/libnative.dylib")).unwrap(),
            b"dylib-bytes"
        );

        // Extract-once per directory per process: a second exec of the
        // same operand answers the same twin, and an exec of a SIBLING
        // operand in the same dir answers from the same tree.
        let again = ctx.exec_materialize("/app/hello.dll").unwrap();
        assert_eq!(again, answer);
        let deps = ctx.exec_materialize("/app/hello.deps.json").unwrap();
        let deps_host = std::path::PathBuf::from(deps.to_string_lossy().into_owned());
        assert_eq!(deps_host.parent().unwrap(), host_dir);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The gate pin: the sweep is kind-gated — a mount whose manifest
    /// names another kind (a toolkit) sees its file operand ride its
    /// closure alone, exactly as before the rule.
    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_leaves_a_non_app_mounts_file_operand_riding_alone() {
        let dir = std::env::temp_dir().join(format!("tfs-appdir-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = fixture_appdir_zip(
            &dir,
            "toolkit.zip",
            Some(b"identity:\n  kind: toolkit\n  name: not-an-app\n"),
        );
        let mut ctx = FsContext::new();
        ctx.dl_persist = false;
        let mount = crate::mount::build_from_file(image.to_str().unwrap(), "/app").unwrap();
        ctx.mount_checked(mount).unwrap();

        let answer = ctx.exec_materialize("/app/hello.dll").unwrap();
        let host = std::path::PathBuf::from(answer.to_string_lossy().into_owned());
        assert!(host.is_file(), "the twin lands: {host:?}");
        let host_dir = host.parent().unwrap();
        assert!(
            !host_dir.join("hello.runtimeconfig.json").exists()
                && !host_dir.join("hello.deps.json").exists()
                && !host_dir.join("runtimes").exists(),
            "a non-app mount sweeps nothing — the operand rides alone: {host_dir:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The operand gate: a covered-but-unheld path under an app mount
    /// is host territory — no sweep, and the fallback's own honest
    /// ENOENT stands.
    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_app_mount_unheld_operand_answers_enoent_without_a_sweep() {
        let dir = std::env::temp_dir().join(format!("tfs-appdir-unheld-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = fixture_appdir_zip(
            &dir,
            "app.zip",
            Some(b"identity:\n  kind: app\n  name: hello\n"),
        );
        let mut ctx = FsContext::new();
        let mount = crate::mount::build_from_file(image.to_str().unwrap(), "/app").unwrap();
        ctx.mount_checked(mount).unwrap();

        let e = ctx.exec_materialize("/app/missing.dll").unwrap_err();
        assert_eq!(e, libc::ENOENT, "{e}");
        // Nothing materialized: the sweep never created the dl tmpdir.
        assert!(ctx.dl_tmpdir.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The tier pin (driven on every leg through the field, like the
    /// tebako#1026 tests): on the persistent dlcache tier the swept
    /// subtree lands in the image-keyed namespace beside the twin —
    /// the path stable across boots that the platform loader's
    /// first-seen scan prices once.
    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_sweeps_the_app_subtree_on_the_persistent_tier() {
        let dir = std::env::temp_dir().join(format!("tfs-appdir-persist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = fixture_appdir_zip(
            &dir,
            "app.zip",
            Some(b"identity:\n  kind: app\n  name: hello\n"),
        );
        let mut ctx = FsContext::new();
        ctx.dl_persist = true;
        let mount = crate::mount::build_from_file(image.to_str().unwrap(), "/app").unwrap();
        ctx.mount_checked(mount).unwrap();

        let answer = ctx.exec_materialize("/app/hello.dll").unwrap();
        let host = std::path::PathBuf::from(answer.to_string_lossy().into_owned());
        assert!(
            host.to_string_lossy().contains(DLCACHE_MARKER),
            "the persistent spelling: {host:?}"
        );
        let host_dir = host.parent().unwrap();
        assert!(host_dir.join("hello.runtimeconfig.json").is_file());
        assert!(
            host_dir
                .join("runtimes/osx-arm64/native/libnative.dylib")
                .is_file(),
            "the swept subtree landed in the keyed namespace: {host_dir:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
        sweep_dlcache(&host.to_string_lossy());
    }

    /// The drive-qualified spelling (the windows memfs shape): the
    /// sweep rides host_tail's flattening exactly as the closure walk
    /// does — twin and subtree share the `A_/…` host tree.
    #[test]
    #[cfg(feature = "backend-zip")]
    fn exec_materialize_flattens_a_drive_qualified_app_mounts_sweep() {
        let dir = std::env::temp_dir().join(format!("tfs-appdir-drive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = fixture_appdir_zip(
            &dir,
            "app.zip",
            Some(b"identity:\n  kind: app\n  name: hello\n"),
        );
        let mut ctx = FsContext::new();
        ctx.dl_persist = false;
        let mount = crate::mount::build_from_file(image.to_str().unwrap(), "A:/app").unwrap();
        ctx.mount_checked(mount).unwrap();

        let answer = ctx.exec_materialize("A:/app/hello.dll").unwrap();
        let host = std::path::PathBuf::from(answer.to_string_lossy().into_owned());
        assert!(
            host.to_string_lossy().contains("A_/app"),
            "the flattened tail mirrors the memfs path: {host:?}"
        );
        let host_dir = host.parent().unwrap();
        assert!(host_dir.join("hello.runtimeconfig.json").is_file());
        assert!(host_dir
            .join("runtimes/osx-arm64/native/libnative.dylib")
            .is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---------------------------------------------------------------
    // PE exec-closure walk (spec 22 §2.1)
    // ---------------------------------------------------------------

    /// A minimal PE32+ image with an import directory naming `imports`
    /// and a delay-load import directory naming `delay_imports` (the
    /// same byte construction as exec_closure's pe64_fixture — fixture
    /// builders stay local to their test module, like macho64_fixture).
    fn pe64_fixture(imports: &[&str], delay_imports: &[&str]) -> Vec<u8> {
        pe64_fixture_deep(0, imports, delay_imports)
    }

    /// The same fixture with `pad` zero bytes between the headers and
    /// the section body: the import directory's FILE offset lands at
    /// 0x200 + pad — a multi-MiB module's .rdata behind a big .text
    /// (incident 13's libsass.so).
    fn pe64_fixture_deep(pad: usize, imports: &[&str], delay_imports: &[&str]) -> Vec<u8> {
        const HEADERS: usize = 0x200;
        const SECTION_RVA: u32 = 0x1000;
        let raw_off = HEADERS + pad;
        let import_dir_size = (imports.len() + 1) * 20;
        // Section body: the import descriptors (+ all-zero terminator),
        // then the import name strings, then the delay-load descriptors
        // (+ terminator) and their name strings.
        let mut section = vec![0u8; import_dir_size];
        let mut import_name_rvas = Vec::new();
        for name in imports {
            import_name_rvas.push(SECTION_RVA + section.len() as u32);
            section.extend_from_slice(name.as_bytes());
            section.push(0);
        }
        let delay_base = section.len();
        let delay_dir_rva = SECTION_RVA + delay_base as u32;
        let mut delay_name_rvas = Vec::new();
        if !delay_imports.is_empty() {
            section.resize(section.len() + (delay_imports.len() + 1) * 20, 0);
            for name in delay_imports {
                delay_name_rvas.push(SECTION_RVA + section.len() as u32);
                section.extend_from_slice(name.as_bytes());
                section.push(0);
            }
        }
        let mut out = vec![0u8; HEADERS];
        out[0..2].copy_from_slice(b"MZ");
        out[0x3C..0x40].copy_from_slice(&0x80_u32.to_le_bytes()); // e_lfanew
        out[0x80..0x84].copy_from_slice(b"PE\0\0");
        let coff = 0x84;
        out[coff..coff + 2].copy_from_slice(&0x8664_u16.to_le_bytes()); // AMD64
        out[coff + 2..coff + 4].copy_from_slice(&1_u16.to_le_bytes()); // sections
        out[coff + 16..coff + 18].copy_from_slice(&240_u16.to_le_bytes()); // opt hdr
        let opt = coff + 20;
        out[opt..opt + 2].copy_from_slice(&0x20B_u16.to_le_bytes()); // PE32+
        out[opt + 60..opt + 64].copy_from_slice(&(HEADERS as u32).to_le_bytes());
        out[opt + 108..opt + 112].copy_from_slice(&16_u32.to_le_bytes()); // dirs count
        let dirs = opt + 112;
        out[dirs + 8..dirs + 12].copy_from_slice(&SECTION_RVA.to_le_bytes());
        out[dirs + 12..dirs + 16].copy_from_slice(&(import_dir_size as u32).to_le_bytes());
        // Delay-load import directory (index 13) — present, never read.
        if !delay_imports.is_empty() {
            let d = dirs + 13 * 8;
            out[d..d + 4].copy_from_slice(&delay_dir_rva.to_le_bytes());
            out[d + 4..d + 8]
                .copy_from_slice(&(((delay_imports.len() + 1) * 20) as u32).to_le_bytes());
        }
        // The one section header: .rdata, RVA 0x1000 → file raw_off.
        let sec = opt + 240;
        out[sec..sec + 6].copy_from_slice(b".rdata");
        out[sec + 8..sec + 12].copy_from_slice(&(section.len() as u32).to_le_bytes());
        out[sec + 12..sec + 16].copy_from_slice(&SECTION_RVA.to_le_bytes());
        out[sec + 16..sec + 20].copy_from_slice(&(section.len() as u32).to_le_bytes());
        out[sec + 20..sec + 24].copy_from_slice(&(raw_off as u32).to_le_bytes());
        out.resize(raw_off, 0);
        out.extend_from_slice(&section);
        for (i, rva) in import_name_rvas.iter().enumerate() {
            let at = raw_off + i * 20;
            out[at..at + 4].copy_from_slice(&1_u32.to_le_bytes()); // OriginalFirstThunk
            out[at + 12..at + 16].copy_from_slice(&rva.to_le_bytes()); // Name
            out[at + 16..at + 20].copy_from_slice(&1_u32.to_le_bytes()); // FirstThunk
        }
        for (i, rva) in delay_name_rvas.iter().enumerate() {
            let at = raw_off + delay_base + i * 20;
            out[at..at + 4].copy_from_slice(&1_u32.to_le_bytes());
            out[at + 12..at + 16].copy_from_slice(&rva.to_le_bytes());
            out[at + 16..at + 20].copy_from_slice(&1_u32.to_le_bytes());
        }
        out
    }

    /// A minimal 64-bit LE ELF with one PT_LOAD covering the whole
    /// file and a PT_DYNAMIC at `dynamic_at` (0 packs it after the
    /// program headers; larger zero-pads — the tebako#1096 manylinux
    /// shape: .dynamic riding behind MiBs of .text) holding the given
    /// DT_NEEDED / DT_RUNPATH strings. The same byte construction as
    /// exec_closure's elf64_deep — fixture builders stay local to their
    /// test module, like pe64_fixture.
    fn elf64_deep_fixture(dynamic_at: usize, needed: &[&str], runpath: Option<&str>) -> Vec<u8> {
        let phoff = 64usize;
        let phentsize = 56usize;
        let phnum = 2usize;
        let packed = (phoff + phentsize * phnum + 7) & !7;
        let dyn_off = if dynamic_at == 0 { packed } else { dynamic_at };
        let dyn_entries = needed.len() + usize::from(runpath.is_some()) + 3; // + STRSZ + STRTAB + NULL
        let strtab_off = dyn_off + dyn_entries * 16;
        let mut strings = vec![0u8];
        let mut offsets = Vec::new();
        for name in needed {
            offsets.push(strings.len() as u64);
            strings.extend_from_slice(name.as_bytes());
            strings.push(0);
        }
        let runpath_off = runpath.map(|rp| {
            let off = strings.len() as u64;
            strings.extend_from_slice(rp.as_bytes());
            strings.push(0);
            off
        });
        let total = strtab_off + strings.len();

        let mut out = vec![0u8; total];
        out[0..4].copy_from_slice(b"\x7fELF");
        out[4] = 2; // 64-bit
        out[5] = 1; // little-endian
        out[6] = 1; // version
        out[16..18].copy_from_slice(&3_u16.to_le_bytes()); // ET_DYN
        out[18..20].copy_from_slice(&62_u16.to_le_bytes()); // EM_X86_64
        out[32..40].copy_from_slice(&(phoff as u64).to_le_bytes());
        out[54..56].copy_from_slice(&(phentsize as u16).to_le_bytes());
        out[56..58].copy_from_slice(&(phnum as u16).to_le_bytes());
        // PT_LOAD covering the whole file at vaddr 0 (identity map).
        out[phoff..phoff + 4].copy_from_slice(&1_u32.to_le_bytes());
        out[phoff + 32..phoff + 40].copy_from_slice(&(total as u64).to_le_bytes());
        // PT_DYNAMIC.
        let dph = phoff + phentsize;
        out[dph..dph + 4].copy_from_slice(&2_u32.to_le_bytes());
        out[dph + 8..dph + 16].copy_from_slice(&(dyn_off as u64).to_le_bytes());
        out[dph + 32..dph + 40].copy_from_slice(&((dyn_entries * 16) as u64).to_le_bytes());
        let mut at = dyn_off;
        for off in &offsets {
            out[at..at + 8].copy_from_slice(&1_u64.to_le_bytes()); // DT_NEEDED
            out[at + 8..at + 16].copy_from_slice(&off.to_le_bytes());
            at += 16;
        }
        if let Some(off) = runpath_off {
            out[at..at + 8].copy_from_slice(&29_u64.to_le_bytes()); // DT_RUNPATH
            out[at + 8..at + 16].copy_from_slice(&off.to_le_bytes());
            at += 16;
        }
        out[at..at + 8].copy_from_slice(&10_u64.to_le_bytes()); // DT_STRSZ
        out[at + 8..at + 16].copy_from_slice(&(strings.len() as u64).to_le_bytes());
        at += 16;
        out[at..at + 8].copy_from_slice(&5_u64.to_le_bytes()); // DT_STRTAB
        out[at + 8..at + 16].copy_from_slice(&(strtab_off as u64).to_le_bytes());
        // DT_NULL rides the zero padding.
        out[strtab_off..strtab_off + strings.len()].copy_from_slice(&strings);
        out
    }

    /// Mount a host-dir fixture tree at `point` on a fresh context.
    fn mount_hostdir(ctx: &mut FsContext, dir: &std::path::Path, point: &str) {
        let backend = crate::backends_hostdir::HostDirBackend::new(dir).unwrap();
        let mount = Mount {
            handle: 0,
            mount_point: point.to_string(),
            mount_point_c: Box::new(std::ffi::CString::new(point).unwrap()),
            archive_path: None,
            slot: None,
            region_offset: 0,
            union_tail: Vec::new(),
            backend: Box::new(backend),
            mode: crate::mount::MountMode::ReadOnly,
        };
        ctx.mount_checked(mount).unwrap();
    }

    #[test]
    fn mounts_env_carries_the_slot_field_for_package_slot_mounts() {
        // spec 17 §2.1's emit rule: a mount established from a package
        // slot serializes as image:slot:mount; a whole-file mount stays
        // image:mount. The child re-mounts the same region, never the
        // whole package file.
        let dir = std::env::temp_dir().join(format!("tfs-mounts-env-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pkg = dir.join("pkg.tebako");
        let img = dir.join("img.tfs");
        let mut ctx = FsContext::new();
        for (archive, slot, point) in [(pkg.clone(), Some(0), "/app"), (img.clone(), None, "/data")]
        {
            let backend = crate::backends_hostdir::HostDirBackend::new(&dir).unwrap();
            let mount = Mount {
                handle: 0,
                mount_point: point.to_string(),
                mount_point_c: Box::new(std::ffi::CString::new(point).unwrap()),
                archive_path: Some(Box::new(
                    std::ffi::CString::new(archive.to_string_lossy().into_owned()).unwrap(),
                )),
                slot,
                region_offset: 0,
                union_tail: Vec::new(),
                backend: Box::new(backend),
                mode: crate::mount::MountMode::ReadOnly,
            };
            ctx.mount_checked(mount).unwrap();
        }
        let env = ctx.mounts_env().unwrap();
        assert_eq!(
            env.to_string_lossy(),
            format!("{}:0:/app,{}:/data", pkg.display(), img.display())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mounts_env_serializes_a_union_in_shadow_order() {
        // spec 17 §1/§2.1: the runtime root's union — the env image with
        // the app payload layered over it — serializes as BOTH members at
        // the same point, incumbent first (the child's shim rebuilds the
        // union from the member list; the packed-mn POSIX jing failure
        // was the payload half never reaching the child).
        let dir = std::env::temp_dir().join(format!("tfs-mounts-env-u-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env_img = dir.join("env.tfs");
        let pkg = dir.join("pkg.tebako");
        let mut ctx = FsContext::new();
        let file_mount = |archive: &std::path::Path, slot: Option<u32>, point: &str| {
            let backend = crate::backends_hostdir::HostDirBackend::new(&dir).unwrap();
            Mount {
                handle: 0,
                mount_point: point.to_string(),
                mount_point_c: Box::new(std::ffi::CString::new(point).unwrap()),
                archive_path: Some(Box::new(
                    std::ffi::CString::new(archive.to_string_lossy().into_owned()).unwrap(),
                )),
                slot,
                region_offset: 0,
                union_tail: Vec::new(),
                backend: Box::new(backend),
                mode: crate::mount::MountMode::ReadOnly,
            }
        };
        ctx.mount_checked(file_mount(&env_img, None, "/__tfs__"))
            .unwrap();
        ctx.mount_union(file_mount(&pkg, Some(0), "/__tfs__"))
            .unwrap();
        // A plain exclusive mount elsewhere keeps its single declaration.
        ctx.mount_checked(file_mount(&pkg, Some(1), "/opt/jdk"))
            .unwrap();

        let env = ctx.mounts_env().unwrap();
        assert_eq!(
            env.to_string_lossy(),
            format!(
                "{}:/__tfs__,{}:0:/__tfs__,{}:1:/opt/jdk",
                env_img.display(),
                pkg.display(),
                pkg.display()
            )
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pe_closure_walk_materializes_the_importer_dir_tree() {
        // spec 22 §2.1: bare imports resolve against the IMPORTING
        // image's own in-image directory (the $ORIGIN analogue);
        // separator-carrying names resolve referrer-relative, or
        // verbatim when rooted ('/' or '\', normalized); the closure
        // recurses with a visited set. Everything lands at its mirrored
        // path under the destination root.
        let dir = std::env::temp_dir().join(format!("tfs-pe-walk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("bin/sub")).unwrap();
        std::fs::write(img.join("rooted.dll"), pe64_fixture(&[], &[])).unwrap();
        std::fs::write(
            img.join("bin/tool.dll"),
            pe64_fixture(
                &[
                    "sibling.dll",
                    "sub/helper.dll",
                    "sub\\nested.dll",
                    "/tfs/rooted.dll",
                ],
                &[],
            ),
        )
        .unwrap();
        std::fs::write(
            img.join("bin/sibling.dll"),
            pe64_fixture(&["deeper.dll"], &[]),
        )
        .unwrap();
        std::fs::write(img.join("bin/deeper.dll"), pe64_fixture(&[], &[])).unwrap();
        std::fs::write(img.join("bin/sub/helper.dll"), pe64_fixture(&[], &[])).unwrap();
        std::fs::write(img.join("bin/sub/nested.dll"), pe64_fixture(&[], &[])).unwrap();
        let dest = dir.join("out");

        let mut ctx = FsContext::new();
        mount_hostdir(&mut ctx, &img, "/tfs");
        let host = ctx
            .extract_exec_closure("/tfs/bin/tool.dll", &dest)
            .unwrap();

        assert_eq!(host, dest.join("tfs/bin/tool.dll"));
        for p in [
            "tfs/bin/sibling.dll",    // bare, the importer's own dir
            "tfs/bin/deeper.dll",     // transitive (sibling's bare import)
            "tfs/bin/sub/helper.dll", // referrer-relative
            "tfs/bin/sub/nested.dll", // '\' separator, referrer-relative
            "tfs/rooted.dll",         // rooted, verbatim
        ] {
            assert!(dest.join(p).is_file(), "the closure lands at {p}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_tail_flattens_a_drive_letter_root() {
        // The msys memfs root carries a drive letter (A:/t): the
        // extraction tail must be a RELATIVE host path, or Path::join
        // replaces the cache root and the write targets the nonexistent
        // drive (EIO). Only the drive-letter first component flattens.
        assert_eq!(
            FsContext::host_tail("A:/t/lib/ruby/x.so"),
            "A_/t/lib/ruby/x.so"
        );
        assert_eq!(FsContext::host_tail("/A:/t/lib/x.so"), "A_/t/lib/x.so");
        assert_eq!(FsContext::host_tail("A:"), "A_");
        // Every other shape is byte-stable — ':' is a legal POSIX name
        // and the extraction layout is pinned.
        assert_eq!(
            FsContext::host_tail("/__tfs__/lib/x.so"),
            "__tfs__/lib/x.so"
        );
        assert_eq!(
            FsContext::host_tail("/__tfs__/lib/we:ird.so"),
            "__tfs__/lib/we:ird.so"
        );
        assert_eq!(FsContext::host_tail("foo:/bar"), "foo:/bar");
    }

    #[test]
    fn dlmap2file_of_a_drive_letter_mount_stays_under_the_dl_root() {
        // The msys shape end to end: a mount at A:/t, a dlmap of an
        // in-image library — the materialized copy lands UNDER the
        // per-process dl tmpdir (never on an A: drive) and exists.
        let dir = std::env::temp_dir().join(format!("tfs-dlmap-drive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("lib")).unwrap();
        std::fs::write(img.join("lib/x.so"), pe64_fixture(&[], &[])).unwrap();

        let mut ctx = FsContext::new();
        mount_hostdir(&mut ctx, &img, "A:/t");
        let host = ctx.dlmap2file("A:/t/lib/x.so").unwrap();
        let host = host.to_string_lossy().into_owned();

        // The persistent tier (tebako#1026) answers the dlcache spelling
        // on macOS; every other platform keeps the per-process leaf.
        let root_marker = if cfg!(target_os = "macos") {
            "tebako-dlcache"
        } else {
            "tebako-dl-"
        };
        assert!(
            host.contains(root_marker),
            "under the dl root ({root_marker}): {host}"
        );
        assert!(!host.starts_with("A:"), "never the drive itself: {host}");
        assert!(
            std::path::Path::new(&host).is_file(),
            "the materialized copy exists: {host}"
        );
        assert!(
            host.ends_with("A_/t/lib/x.so"),
            "the flattened tail mirrors the memfs path: {host}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- the persistent dlcache tier (tebako#1026) ----

    #[test]
    fn dlmap_tail_strips_the_persistent_marker_and_key() {
        assert_eq!(
            FsContext::dlmap_tail("/tmp/tebako-dlcache/0123456789abcdef/tfs/lib/x.so"),
            Some("/tfs/lib/x.so".to_string())
        );
        // The key without a tail, and the marker alone, answer None.
        assert_eq!(
            FsContext::dlmap_tail("/tmp/tebako-dlcache/0123456789abcdef"),
            None
        );
        assert_eq!(FsContext::dlmap_tail("/tmp/tebako-dlcache"), None);
        // The per-process spelling still resolves.
        assert_eq!(
            FsContext::dlmap_tail("/tmp/tebako-dl-ab12/tfs/lib/x.so"),
            Some("/tfs/lib/x.so".to_string())
        );
    }

    #[test]
    fn dlcache_bookkeeping_names_are_the_tiers_own() {
        // tebako#1196: the record, a record's staging file, an install's
        // staging file (dot-prefixed or not) — and nothing else.
        assert!(is_dlcache_bookkeeping("libtfs_preload.dylib.tfs-digest"));
        let me = std::process::id();
        assert!(is_dlcache_bookkeeping(&format!(
            "x{DLCACHE_RECORD_SUFFIX}.part-{me}"
        )));
        assert!(is_dlcache_bookkeeping(&format!("tool.so.part-{me}")));
        assert!(is_dlcache_bookkeeping(&format!(".tool.so.part-{me}")));
        assert!(!is_dlcache_bookkeeping("tool.so"));
        assert!(!is_dlcache_bookkeeping("tool.so.part-"));
        assert!(!is_dlcache_bookkeeping("tool.so.part-pid"));
        // Another pid's digits: an image file's own name, not the tier's.
        assert!(!is_dlcache_bookkeeping(&format!(
            "tool.so.part-{}",
            me.wrapping_add(1)
        )));
        assert!(!is_dlcache_bookkeeping("tool.so.partial"));
        assert!(!is_dlcache_bookkeeping(".tfs-digest"));
        assert!(!is_dlcache_bookkeeping("part-12"));
    }

    #[test]
    fn a_deny_jail_never_gates_the_dlcache_bookkeeping_siblings() {
        // tebako#1196, the engine half: under a deny jail the tier's own
        // digest record and staging file must take the dlmap-tree host
        // answer (ENOENT, ungated) — never the memfs redirect, whose
        // fall-through asks the jail about a memfs-spelled host path and
        // dies EACCES (surfacing as the driver's "cannot be
        // materialized"). The copy itself still redirects and opens.
        let dir = std::env::temp_dir().join(format!("tfs-dlbook-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("lib")).unwrap();
        std::fs::write(img.join("lib/tool.so"), b"generation-A").unwrap();
        let point = format!("/t1196b{}", std::process::id());

        let mut ctx = FsContext::new();
        ctx.dl_persist = true;
        let key = format!("{:016x}", std::process::id());
        mount_hostdir_keyed(&mut ctx, &img, &point, &key);
        let host = ctx
            .dlmap2file(&format!("{point}/lib/tool.so"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(host.contains(DLCACHE_MARKER), "the persistent tier: {host}");

        let policy = crate::policy::HostPolicy::bind(
            crate::policy::PolicyDefault::Deny,
            vec![],
            vec![],
            vec![],
        )
        .unwrap();
        ctx.set_host_policy(policy, None);

        // The copy: the redirect still serves it (cache hit -> real fd).
        assert!(ctx.open(&host, libc::O_RDONLY).is_ok(), "the copy opens");
        // The book-keeping: the host answer, never the jail's.
        assert_eq!(
            ctx.open(&format!("{host}.tfs-digest"), libc::O_RDONLY),
            Err(libc::ENOENT)
        );
        assert_eq!(
            ctx.open(
                &format!("{host}.part-{}", std::process::id()),
                libc::O_WRONLY | libc::O_CREAT
            ),
            Err(libc::ENOENT)
        );
        sweep_dlcache(&host);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "backend-zip")]
    fn a_deny_jail_never_gates_host_scratch_in_the_dlmap_tree() {
        // tebako#1196: the driver's PATH launchers live under the
        // per-process dlmap leaf (<exec-cache>/tebako-dl-<hex>/wrap-bin/
        // <name>) as host-owned scratch. Under a root-mounted payload
        // the open redirect matched mount COVERAGE alone, re-spelled the
        // path to the memfs tail /wrap-bin/<name>, and the
        // covered-but-not-held fall-through asked the deny jail about
        // that memfs path — EACCES on the launcher write (the tight-jail
        // dogfood's aarch64-macos leg). The image does not answer the
        // tail: the host copy answers (ENOENT pass-through, ungated —
        // spec 08 §3's dlmap-tree rule).
        let dir = std::env::temp_dir().join(format!("tfs-dlscratch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = fixture_zip(&dir);
        let mut ctx = FsContext::new();
        ctx.dl_persist = false;
        let mount = crate::mount::build_from_file(image.to_str().unwrap(), "/").unwrap();
        ctx.mount_checked(mount).unwrap();
        let policy = crate::policy::HostPolicy::bind(
            crate::policy::PolicyDefault::Deny,
            vec![],
            vec![],
            vec![],
        )
        .unwrap();
        ctx.set_host_policy(policy, None);

        let leaf = dir.join(format!("tebako-dl-{:x}", 0xabcdefu32));
        let wrap = leaf.join("wrap-bin/java");
        std::fs::create_dir_all(wrap.parent().unwrap()).unwrap();
        std::fs::write(&wrap, b"#!/bin/sh\n").unwrap();
        let wrap_s = wrap.to_string_lossy().into_owned();
        assert_eq!(
            ctx.open(&wrap_s, libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC),
            Err(libc::ENOENT),
            "a write to the host-owned scratch takes the ungated pass-through"
        );
        assert_eq!(
            ctx.open(&wrap_s, libc::O_RDONLY),
            Err(libc::ENOENT),
            "a read of the host-owned scratch takes the ungated pass-through"
        );

        // A tail the image DOES answer keeps the redirect (a real host
        // fd of the materialized copy — raw, not an engine-tracked one).
        let copy = leaf.join("data/secret.txt").to_string_lossy().into_owned();
        assert!(
            ctx.open(&copy, libc::O_RDONLY).is_ok(),
            "the held tail redirects"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dlcache_image_key_prefers_the_sidecar_then_the_path() {
        let dir = std::env::temp_dir().join(format!("tfs-dlkey-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let img = dir.join("runtime.tfs");
        std::fs::write(&img, b"image").unwrap();
        let mut mount = Mount {
            handle: 0,
            mount_point: "/tfs".to_string(),
            mount_point_c: Box::new(std::ffi::CString::new("/tfs").unwrap()),
            archive_path: Some(Box::new(
                std::ffi::CString::new(img.to_string_lossy().into_owned()).unwrap(),
            )),
            slot: None,
            region_offset: 0,
            union_tail: Vec::new(),
            backend: Box::new(crate::backends_hostdir::HostDirBackend::new(&dir).unwrap()),
            mode: crate::mount::MountMode::ReadOnly,
        };
        // No sidecar: the path key (16 hex).
        let path_key = dlcache_image_key(&mount);
        assert_eq!(path_key.len(), 16);
        assert!(path_key.bytes().all(|b| b.is_ascii_hexdigit()));
        // A sidecar pins the content key.
        std::fs::write(
            dir.join("runtime.tfs.sha256"),
            format!("{}  runtime.tfs\n", "ab".repeat(32)),
        )
        .unwrap();
        assert_eq!(dlcache_image_key(&mount), "abababababababab");
        // A mount with no archive at all keys `host`.
        mount.archive_path = None;
        assert_eq!(dlcache_image_key(&mount), "host");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- the native-extension load tier (spec 22 §6, tebako#1444) ----

    #[test]
    fn the_clone_tier_lands_verified_bytes_in_the_blob_store_and_delivers_a_clone() {
        // macOS's Clone tier: the verified bytes land ONCE in the
        // content-addressed store (`<base>/tebako-blobs/<sha256>`,
        // read-only) and the namespace copy is delivered from it — an APFS
        // clone where the volume allows, a hardlink where it does not.
        // The delivered copy is byte-identical and its digest record
        // verifies; a stripped namespace copy re-delivers from the blob.
        let dir = std::env::temp_dir().join(format!("tfs-loadtier-clone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("lib")).unwrap();
        let bytes = format!("clone-tier-payload-{}\n", std::process::id()).into_bytes();
        std::fs::write(img.join("lib/ext.so"), &bytes).unwrap();
        let point = format!("/t1444c{}", std::process::id());
        let blobs = dir.join(load_tier::BLOBS_MARKER);

        let mut ctx = FsContext::new();
        ctx.dl_persist = true;
        ctx.load_tier = Some(LoadTier::Clone);
        ctx.blobs_root = Some(blobs.clone());
        mount_hostdir_keyed(&mut ctx, &img, &point, &point);
        let host = ctx
            .dlmap2file(&format!("{point}/lib/ext.so"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(std::path::Path::new(&host).is_file(), "{host}");
        assert_eq!(std::fs::read(&host).unwrap(), bytes);
        let digest = load_tier::file_digest(std::path::Path::new(&host)).unwrap();
        let blob = load_tier::blob_path(&blobs, &digest);
        assert!(
            blob.is_file(),
            "the content-addressed blob landed: {blob:?}"
        );
        assert_eq!(std::fs::read(&blob).unwrap(), bytes);
        assert!(
            dlcache_serve_verified(std::path::Path::new(&host)),
            "the digest record verifies the delivered copy"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            use std::os::unix::fs::PermissionsExt as _;
            let host_ino = std::fs::metadata(&host).unwrap().ino();
            let blob_ino = std::fs::metadata(&blob).unwrap().ino();
            if cfg!(target_os = "macos") {
                assert_ne!(host_ino, blob_ino, "an APFS clone is its own inode");
            } else {
                assert_eq!(host_ino, blob_ino, "a hardlink shares the blob's inode");
            }
            assert_eq!(
                std::fs::metadata(&host).unwrap().permissions().mode() & 0o222,
                0,
                "the delivered copy is read-only (Rule R3)"
            );
        }

        // Strip the namespace copy (and its record) — a fresh boot
        // re-delivers it FROM the blob: same path, byte-identical.
        std::fs::remove_file(&host).unwrap();
        std::fs::remove_file(dlcache_record(std::path::Path::new(&host))).unwrap();
        let mut ctx = FsContext::new();
        ctx.dl_persist = true;
        ctx.load_tier = Some(LoadTier::Clone);
        ctx.blobs_root = Some(blobs.clone());
        mount_hostdir_keyed(&mut ctx, &img, &point, &point);
        let again = ctx
            .dlmap2file(&format!("{point}/lib/ext.so"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(again, host);
        assert_eq!(std::fs::read(&again).unwrap(), bytes);
        let _ = std::fs::remove_dir_all(&dir);
        sweep_dlcache(&host);
    }

    #[test]
    fn a_tampered_blob_is_replaced_by_the_freshly_verified_bytes() {
        // The blob's name is its content address and is re-hashed before
        // reuse: a corrupt/tampered blob is replaced by the bytes the
        // mounted image served — the delivered copy is never the forgery.
        let dir = std::env::temp_dir().join(format!("tfs-loadtier-heal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("lib")).unwrap();
        let bytes = format!("heal-the-blob-{}\n", std::process::id()).into_bytes();
        std::fs::write(img.join("lib/ext.so"), &bytes).unwrap();
        let point = format!("/t1444h{}", std::process::id());
        let blobs = dir.join(load_tier::BLOBS_MARKER);
        std::fs::create_dir_all(&blobs).unwrap();
        let digest = {
            use sha2::Digest as _;
            load_tier::finalize_digest(sha2::Sha256::digest(&bytes).as_slice())
        };
        std::fs::write(load_tier::blob_path(&blobs, &digest), b"FORGED").unwrap();

        let mut ctx = FsContext::new();
        ctx.dl_persist = true;
        ctx.load_tier = Some(LoadTier::Clone);
        ctx.blobs_root = Some(blobs.clone());
        mount_hostdir_keyed(&mut ctx, &img, &point, &point);
        let host = ctx
            .dlmap2file(&format!("{point}/lib/ext.so"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(
            std::fs::read(&host).unwrap(),
            bytes,
            "the honest bytes serve"
        );
        assert_eq!(
            std::fs::read(load_tier::blob_path(&blobs, &digest)).unwrap(),
            bytes,
            "the forged blob was replaced"
        );
        let _ = std::fs::remove_dir_all(&dir);
        sweep_dlcache(&host);
    }

    #[test]
    fn a_broken_blob_store_falls_back_by_name_to_the_copy_install() {
        // The Clone tier is an optimization, never a new failure mode: a
        // blob store that cannot exist (a file where the store's root
        // belongs) falls back to the baseline copy — the materialized
        // file still serves, byte-identical, record verified.
        let dir =
            std::env::temp_dir().join(format!("tfs-loadtier-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("lib")).unwrap();
        let bytes = format!("fallback-copy-{}\n", std::process::id()).into_bytes();
        std::fs::write(img.join("lib/ext.so"), &bytes).unwrap();
        let point = format!("/t1444f{}", std::process::id());
        let blocker = dir.join("not-a-dir");
        std::fs::write(&blocker, b"a file, not a store root").unwrap();

        let mut ctx = FsContext::new();
        ctx.dl_persist = true;
        ctx.load_tier = Some(LoadTier::Clone);
        ctx.blobs_root = Some(blocker.join(load_tier::BLOBS_MARKER));
        mount_hostdir_keyed(&mut ctx, &img, &point, &point);
        let host = ctx
            .dlmap2file(&format!("{point}/lib/ext.so"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(std::path::Path::new(&host).is_file(), "{host}");
        assert_eq!(std::fs::read(&host).unwrap(), bytes);
        assert!(dlcache_serve_verified(std::path::Path::new(&host)));
        let _ = std::fs::remove_dir_all(&dir);
        sweep_dlcache(&host);
    }

    #[test]
    fn the_baseline_tier_writes_no_blob_and_the_copy_is_the_answer() {
        // `TEBAKO_NO_LOAD_TIER=1`'s resolved tier: the baseline copy path
        // exactly as before — no blob store touched, the namespace copy
        // is the answer.
        let dir =
            std::env::temp_dir().join(format!("tfs-loadtier-baseline-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("lib")).unwrap();
        let bytes = format!("baseline-copy-{}\n", std::process::id()).into_bytes();
        std::fs::write(img.join("lib/ext.so"), &bytes).unwrap();
        let point = format!("/t1444b{}", std::process::id());
        let blobs = dir.join(load_tier::BLOBS_MARKER);

        let mut ctx = FsContext::new();
        ctx.dl_persist = true;
        ctx.load_tier = Some(LoadTier::Baseline);
        ctx.blobs_root = Some(blobs.clone());
        mount_hostdir_keyed(&mut ctx, &img, &point, &point);
        let host = ctx
            .dlmap2file(&format!("{point}/lib/ext.so"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(std::path::Path::new(&host).is_file(), "{host}");
        assert_eq!(std::fs::read(&host).unwrap(), bytes);
        assert!(
            !blobs.exists(),
            "the baseline path never touches the blob store: {blobs:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
        sweep_dlcache(&host);
    }

    #[test]
    fn the_load_surface_answers_the_copy_by_name_when_memfd_is_refused() {
        // A host that refuses memfd (this macOS leg; a Linux boot under a
        // seccomp filter or a hardened `vm.memfd_noexec` policy): the load
        // surface falls back by name to the materialized copy — the same
        // answer `dlmap2file` gives, byte-identical.
        let dir =
            std::env::temp_dir().join(format!("tfs-loadtier-memfd-fb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("lib")).unwrap();
        let bytes = elf64_deep_fixture(0, &["libc.so.6"], None);
        std::fs::write(img.join("lib/ext.so"), &bytes).unwrap();
        let point = format!("/t1444m{}", std::process::id());

        let mut ctx = FsContext::new();
        ctx.dl_persist = false;
        ctx.load_tier = Some(LoadTier::Memfd);
        mount_hostdir(&mut ctx, &img, &point);
        let answer = ctx
            .dlopen_load(&format!("{point}/lib/ext.so"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(
            std::fs::read(&answer).unwrap(),
            bytes,
            "the bytes read back through the answer are the image's"
        );
        if cfg!(target_os = "linux") {
            assert!(
                answer.starts_with("/proc/self/fd/"),
                "the memfd tier serves an eligible module from the fd: {answer}"
            );
        } else {
            assert!(
                std::path::Path::new(&answer).is_file(),
                "no memfd here: the materialized copy answers by name: {answer}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The measurement harness (not a gate — timings are the host's, never
    /// an assertion): two identical 64 MiB materializations from one mount,
    /// baseline copy vs the Clone tier (one blob, the second delivered from
    /// it). `cargo test -p tfs --lib -- --ignored measure_dedupe_tier
    /// --nocapture`
    #[ignore = "measurement harness; run explicitly with --ignored --nocapture"]
    #[test]
    fn measure_dedupe_tier() {
        use std::io::Write as _;

        let dir = std::env::temp_dir().join(format!("tfs-loadtier-measure-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("lib")).unwrap();
        let chunk = vec![0x5a_u8; 1 << 20];
        for name in ["lib/ext-a.so", "lib/ext-b.so"] {
            let mut file = std::fs::File::create(img.join(name)).unwrap();
            for _ in 0..64 {
                file.write_all(&chunk).unwrap();
            }
        }
        for tier in [LoadTier::Baseline, LoadTier::Clone] {
            let point = format!("/t1444x{}{}", tier.name(), std::process::id());
            let blobs = dir.join(format!("blobs-{}", tier.name()));
            let mut ctx = FsContext::new();
            ctx.dl_persist = true;
            ctx.load_tier = Some(tier);
            ctx.blobs_root = Some(blobs.clone());
            mount_hostdir_keyed(&mut ctx, &img, &point, &point);
            let first = std::time::Instant::now();
            let a = ctx
                .dlmap2file(&format!("{point}/lib/ext-a.so"))
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let one = first.elapsed();
            let second = std::time::Instant::now();
            let b = ctx
                .dlmap2file(&format!("{point}/lib/ext-b.so"))
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let two = second.elapsed();
            let blobs_in_store = std::fs::read_dir(&blobs)
                .map(|entries| entries.filter_map(|e| e.ok()).count())
                .unwrap_or(0);
            println!(
                "{}: first 64 MiB materialization {one:.1?}, identical second {two:.1?}, blobs stored {blobs_in_store}",
                tier.name()
            );
            sweep_dlcache(&a);
            sweep_dlcache(&b);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_in_image_dependency_falls_back_to_the_materialized_copy() {
        // A module whose DT_NEEDED resolves in-image through its RPATH:
        // `/proc/self/fd` has no directory for `$ORIGIN` to resolve
        // against, so the memfd tier declines and the copy materializes
        // with its dependency beside it in the mirrored tree.
        let dir =
            std::env::temp_dir().join(format!("tfs-loadtier-memfd-dep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("lib")).unwrap();
        std::fs::create_dir_all(img.join("vendor")).unwrap();
        std::fs::write(
            img.join("lib/ext.so"),
            elf64_deep_fixture(0, &["libdep.so"], Some("$ORIGIN/../vendor")),
        )
        .unwrap();
        std::fs::write(img.join("vendor/libdep.so"), b"the vendored dependency").unwrap();
        let point = format!("/t1444d{}", std::process::id());

        let mut ctx = FsContext::new();
        ctx.dl_persist = false;
        ctx.load_tier = Some(LoadTier::Memfd);
        mount_hostdir(&mut ctx, &img, &point);
        let answer = ctx
            .dlopen_load(&format!("{point}/lib/ext.so"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(
            std::path::Path::new(&answer).is_file(),
            "the in-image dep declines the memfd tier: {answer}"
        );
        assert_eq!(
            std::fs::read(&answer).unwrap(),
            elf64_deep_fixture(0, &["libdep.so"], Some("$ORIGIN/../vendor"))
        );
        let dep = std::path::Path::new(&answer)
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("vendor/libdep.so");
        assert_eq!(
            std::fs::read(&dep).unwrap(),
            b"the vendored dependency",
            "the dependency materialized beside the module's tree: {dep:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Mount a host dir with a per-test UNIQUE archive identity — the
    /// persistent tier keys its namespace on the mount's image key, and
    /// the default hostdir mount's `host` key would let parallel tests
    /// share (and sweep) each other's namespace.
    fn mount_hostdir_keyed(ctx: &mut FsContext, dir: &std::path::Path, point: &str, key: &str) {
        let backend = crate::backends_hostdir::HostDirBackend::new(dir).unwrap();
        let mount = Mount {
            handle: 0,
            mount_point: point.to_string(),
            mount_point_c: Box::new(std::ffi::CString::new(point).unwrap()),
            archive_path: Some(Box::new(
                std::ffi::CString::new(format!("/dev/null/{key}.tfs")).unwrap(),
            )),
            slot: None,
            region_offset: 0,
            union_tail: Vec::new(),
            backend: Box::new(backend),
            mode: crate::mount::MountMode::ReadOnly,
        };
        ctx.mount_checked(mount).unwrap();
    }

    /// Remove ONE keyed namespace a persistent-tier test populated (the
    /// tier is leave-in-place by design) — never the shared marker root,
    /// which parallel tests are using.
    fn sweep_dlcache(host: &str) {
        let marker = std::ffi::OsStr::new(DLCACHE_MARKER);
        let root = std::path::Path::new(host)
            .ancestors()
            .find(|a| a.parent().is_some_and(|p| p.file_name() == Some(marker)))
            .map(|a| a.to_path_buf());
        if let Some(root) = root {
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn the_persistent_tier_reuses_across_process_lifetimes() {
        // Two FRESH contexts (two "boots"), one image: the second boot
        // serves the first boot's file — same path, same inode, no
        // rewrite. The per-boot rehash is the price; the platform
        // loader's first-seen scan is what disappears.
        let dir = std::env::temp_dir().join(format!("tfs-dlpersist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("data")).unwrap();
        std::fs::write(img.join("data/payload.dat"), b"persist-me\n").unwrap();
        let point = format!("/t1026r{}", std::process::id());

        let first = {
            let mut ctx = FsContext::new();
            ctx.dl_persist = true;
            mount_hostdir_keyed(&mut ctx, &img, &point, &point);
            ctx.dlmap2file(&format!("{point}/data/payload.dat"))
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        assert!(
            first.contains(DLCACHE_MARKER),
            "the persistent spelling: {first}"
        );
        assert!(std::path::Path::new(&first).is_file(), "{first}");
        let meta_before = std::fs::metadata(&first).unwrap();
        let record = dlcache_record(std::path::Path::new(&first));
        assert!(record.is_file(), "the digest record landed: {record:?}");

        let second = {
            let mut ctx = FsContext::new();
            ctx.dl_persist = true;
            mount_hostdir_keyed(&mut ctx, &img, &point, &point);
            ctx.dlmap2file(&format!("{point}/data/payload.dat"))
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        assert_eq!(first, second, "the path is stable across boots");
        let meta_after = std::fs::metadata(&second).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            assert_eq!(
                meta_before.ino(),
                meta_after.ino(),
                "no rewrite on reuse — the loader's scan cache holds"
            );
        }
        assert_eq!(
            meta_before.modified().unwrap(),
            meta_after.modified().unwrap()
        );
        let _ = std::fs::remove_dir_all(&dir);
        sweep_dlcache(&second);
    }

    #[test]
    fn the_persistent_tier_heals_a_tampered_copy() {
        let dir = std::env::temp_dir().join(format!("tfs-dlheal-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("data")).unwrap();
        std::fs::write(img.join("data/payload.dat"), b"honest bytes\n").unwrap();
        let point = format!("/t1026t{}", std::process::id());

        let host = {
            let mut ctx = FsContext::new();
            ctx.dl_persist = true;
            mount_hostdir_keyed(&mut ctx, &img, &point, &point);
            ctx.dlmap2file(&format!("{point}/data/payload.dat"))
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        // Tamper: the installed copy is read-only, so restore the write
        // bit first (a real tamperer in the user's own cache can).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&host, std::fs::Permissions::from_mode(0o644));
        }
        std::fs::write(&host, b"FORGED").unwrap();

        let healed = {
            let mut ctx = FsContext::new();
            ctx.dl_persist = true;
            mount_hostdir_keyed(&mut ctx, &img, &point, &point);
            ctx.dlmap2file(&format!("{point}/data/payload.dat"))
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        assert_eq!(host, healed);
        assert_eq!(std::fs::read(&healed).unwrap(), b"honest bytes\n");
        let _ = std::fs::remove_dir_all(&dir);
        sweep_dlcache(&healed);
    }

    #[test]
    fn the_persistent_tier_reextracts_a_missing_record() {
        let dir = std::env::temp_dir().join(format!("tfs-dlnorec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("data")).unwrap();
        std::fs::write(img.join("data/payload.dat"), b"recorded\n").unwrap();
        let point = format!("/t1026n{}", std::process::id());

        let host = {
            let mut ctx = FsContext::new();
            ctx.dl_persist = true;
            mount_hostdir_keyed(&mut ctx, &img, &point, &point);
            ctx.dlmap2file(&format!("{point}/data/payload.dat"))
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        let record = dlcache_record(std::path::Path::new(&host));
        std::fs::remove_file(&record).unwrap();
        // Content without a record is foreign by construction: the next
        // boot re-extracts and rewrites the record.
        let again = {
            let mut ctx = FsContext::new();
            ctx.dl_persist = true;
            mount_hostdir_keyed(&mut ctx, &img, &point, &point);
            ctx.dlmap2file(&format!("{point}/data/payload.dat"))
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        assert_eq!(host, again);
        assert!(record.is_file(), "the record was rewritten");
        assert_eq!(std::fs::read(&again).unwrap(), b"recorded\n");
        let _ = std::fs::remove_dir_all(&dir);
        sweep_dlcache(&again);
    }

    #[test]
    fn the_ephemeral_tier_serves_a_complete_copy_and_never_rewrites_it() {
        // tebako#1112: the per-process leaf's extraction targets can be
        // ANOTHER process's live LD_PRELOAD shim or exe (fork shares the
        // leaf; the exe shape runs sibling engine copies against one
        // exec cache). A second materialization serves the complete
        // earlier copy — an in-place File::create rewrite hands the
        // reader's loader a mixed-generation franken-mapping (the
        // aarch64 Open3.capture3 java-child SIGSEGV).
        let dir = std::env::temp_dir().join(format!("tfs-dlserve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("lib")).unwrap();
        std::fs::write(img.join("lib/tool.so"), b"generation-A").unwrap();
        let point = format!("/t1112s{}", std::process::id());

        let mut ctx = FsContext::new();
        // The ephemeral tier on every leg (macOS boots default to the
        // persistent one, which installs read-only by design).
        ctx.dl_persist = false;
        mount_hostdir_keyed(&mut ctx, &img, &point, &point);
        let host = ctx
            .dlmap2file(&format!("{point}/lib/tool.so"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        #[cfg(unix)]
        let ino_before = {
            use std::os::unix::fs::MetadataExt as _;
            std::fs::metadata(&host).unwrap().ino()
        };
        // The fork-shared-leaf re-extraction shape (the cache miss in a
        // second engine copy): served, never rewritten — same path,
        // same inode.
        ctx.dl_cache.clear();
        let again = ctx
            .dlmap2file(&format!("{point}/lib/tool.so"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(host, again);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            assert_eq!(
                ino_before,
                std::fs::metadata(&again).unwrap().ino(),
                "no rewrite on the size-exact serve"
            );
        }
        // A size-mismatched leftover is the torn product of a crashed
        // installer: re-extracted, and no staged residue either way.
        std::fs::write(&host, b"torn").unwrap();
        ctx.dl_cache.clear();
        let healed = ctx
            .dlmap2file(&format!("{point}/lib/tool.so"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(std::fs::read(&healed).unwrap(), b"generation-A");
        let staged: Vec<_> = std::fs::read_dir(std::path::Path::new(&healed).parent().unwrap())
            .unwrap()
            .filter_map(|e| {
                let name = e.unwrap().file_name().to_string_lossy().into_owned();
                name.contains(".part-").then_some(name)
            })
            .collect();
        assert!(staged.is_empty(), "staging residue: {staged:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_ephemeral_tiers_serve_never_reopens_the_copy_for_writing() {
        // tebako#1112's load-safety pin — the observable the same-inode
        // verdict above cannot give (an in-place O_TRUNC rewrite KEEPS
        // the inode): the serve must not open the target for writing at
        // all. A served copy with every write bit dropped fails an
        // O_TRUNC rewrite with EACCES while a stat-only serve answers
        // straight through it. (A root-run leg's DAC override lets the
        // old write through regardless — the pin bites on the
        // ordinary-user legs, dev and CI alike.)
        let dir = std::env::temp_dir().join(format!("tfs-dlro-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("lib")).unwrap();
        std::fs::write(img.join("lib/tool.so"), b"generation-A").unwrap();
        let point = format!("/t1112r{}", std::process::id());

        let mut ctx = FsContext::new();
        ctx.dl_persist = false;
        mount_hostdir_keyed(&mut ctx, &img, &point, &point);
        let host = ctx
            .dlmap2file(&format!("{point}/lib/tool.so"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&host, std::fs::Permissions::from_mode(0o444)).unwrap();
        }
        ctx.dl_cache.clear();
        let again = ctx
            .dlmap2file(&format!("{point}/lib/tool.so"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(host, again);
        assert_eq!(std::fs::read(&again).unwrap(), b"generation-A");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&host, std::fs::Permissions::from_mode(0o644));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_store_destination_reextracts_but_lands_atomically() {
        // tebako install's permanent tree keeps its always-fresh write
        // (the serve-once verdict is the ephemeral leaf's), but the
        // write stages + renames like every extraction (tebako#1112).
        let dir = std::env::temp_dir().join(format!("tfs-dlstore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("lib")).unwrap();
        std::fs::write(img.join("lib/tool.so"), b"store-gen-A").unwrap();
        let dest = dir.join("store");
        let point = format!("/t1112d{}", std::process::id());

        let mut ctx = FsContext::new();
        mount_hostdir_keyed(&mut ctx, &img, &point, &point);
        let host = ctx
            .extract_exec_closure(&format!("{point}/lib/tool.so"), &dest)
            .unwrap();
        assert_eq!(std::fs::read(&host).unwrap(), b"store-gen-A");
        // Freshness despite equal size: the install verb re-extracts.
        std::fs::write(img.join("lib/tool.so"), b"store-gen-B").unwrap();
        let again = ctx
            .extract_exec_closure(&format!("{point}/lib/tool.so"), &dest)
            .unwrap();
        assert_eq!(host, again);
        assert_eq!(std::fs::read(&again).unwrap(), b"store-gen-B");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_atomic_preserves_a_live_readers_complete_inode() {
        // The load-safety property itself: a reader holding the earlier
        // copy open (ld.so's demand-paged mapping's userspace shadow)
        // keeps ITS complete inode across an install; fresh opens land
        // the new complete copy. A failed write stages nothing and
        // leaves the target untouched.
        use std::io::Read as _;
        let dir = std::env::temp_dir().join(format!("tfs-dlatomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let host = dir.join("tool.so");
        std::fs::write(&host, b"generation-A").unwrap();
        let mut reader = std::fs::File::open(&host).unwrap();
        install_atomic(&host, |part| {
            std::fs::write(part, b"generation-B").map_err(|_| libc::EIO)
        })
        .unwrap();
        let mut served = Vec::new();
        reader.read_to_end(&mut served).unwrap();
        assert_eq!(served, b"generation-A", "the live reader's inode stands");
        assert_eq!(std::fs::read(&host).unwrap(), b"generation-B");
        assert_eq!(install_atomic(&host, |_| Err(libc::EIO)), Err(libc::EIO));
        assert_eq!(std::fs::read(&host).unwrap(), b"generation-B");
        let staged: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| {
                let name = e.unwrap().file_name().to_string_lossy().into_owned();
                name.contains(".part-").then_some(name)
            })
            .collect();
        assert!(staged.is_empty(), "staging residue: {staged:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_persistent_tier_refuses_past_the_mount_quota_and_stays_consistent() {
        // tebako#1102: filling to the ceiling fails with the named
        // errno (EDQUOT where the platform names it), installs nothing
        // partial (no content, no record, no staging litter), journals
        // event=quota-exceeded with the mount identity and the byte
        // counts, and leaves the store consistent — the under-ceiling
        // control then installs and re-verifies on the tier's own
        // reuse path.
        let dir = std::env::temp_dir().join(format!("tfs-dlquota-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // The armed state is process-global — serialize against the
        // quota module's own tests driving it.
        let _armed = crate::quota::ARMED_TEST_LOCK.lock().unwrap();
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("data")).unwrap();
        std::fs::write(img.join("data/big.dat"), vec![b'x'; 2048]).unwrap();
        std::fs::write(img.join("data/small.dat"), vec![b'y'; 512]).unwrap();
        let point = format!("/t1102q{}", std::process::id());
        let image_key =
            dlcache_sha256_hex(format!("/dev/null/{point}.tfs").as_bytes())[..16].to_string();
        let namespace = std::env::temp_dir().join(DLCACHE_MARKER).join(&image_key);
        let journal = dir.join("journal.log");
        let jf = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&journal)
            .unwrap();
        crate::quota::arm_with_journal(
            tpkg::mount_quota::MountQuota::Limited(1024),
            std::env::temp_dir(),
            Some(std::sync::Arc::new(jf)),
        );

        // The fill: the first chunk already crosses.
        let refused = {
            let mut ctx = FsContext::new();
            ctx.dl_persist = true;
            mount_hostdir_keyed(&mut ctx, &img, &point, &point);
            ctx.dlmap2file(&format!("{point}/data/big.dat"))
                .map(|c| c.to_string_lossy().into_owned())
        };
        let err = refused.expect_err("the fill must cross the ceiling");
        assert_eq!(err, crate::quota::exceeded_errno(), "the named errno");
        // …and nothing partial reached the namespace (the tmp+rename
        // discipline held under the failure): no content, no digest
        // record, no staging litter. The empty parent-directory chain
        // the create opened is the residue ANY mid-write failure leaves
        // (the pre-quota EIO shape) — zero bytes, unattributed.
        let mut files = Vec::new();
        let mut stack = vec![namespace.clone()];
        while let Some(dir) = stack.pop() {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.filter_map(|e| e.ok()) {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else {
                        files.push(path);
                    }
                }
            }
        }
        assert!(files.is_empty(), "no partial install: {files:?}");

        // The control installs under the ceiling — its own bytes fit.
        // The data-sibling companion rule (spec 22 Rule E4) then tries
        // the sibling big.dat against the same ceiling and refuses it:
        // the sibling write is quota-tracked too, its partial copy is
        // removed, and the journal records the crossing — while the
        // control's own answer stands (a sibling never fails the token).
        let small = {
            let mut ctx = FsContext::new();
            ctx.dl_persist = true;
            mount_hostdir_keyed(&mut ctx, &img, &point, &point);
            ctx.dlmap2file(&format!("{point}/data/small.dat"))
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        assert!(std::path::Path::new(&small).is_file());
        // …and the ceiling now counts the installed bytes: the same
        // fill refuses again, measured against the grown footprint.
        let refused_again = {
            let mut ctx = FsContext::new();
            ctx.dl_persist = true;
            mount_hostdir_keyed(&mut ctx, &img, &point, &point);
            ctx.dlmap2file(&format!("{point}/data/big.dat"))
                .map(|c| c.to_string_lossy().into_owned())
        };
        assert_eq!(
            refused_again.expect_err("the grown footprint still refuses"),
            crate::quota::exceeded_errno()
        );
        crate::quota::disarm();

        // The journal carries one line per refusal, mount identity and
        // byte counts included. Lines two and three measure the
        // control's installed bytes (512 content + 65 record): line two
        // is the control's SIBLING pass refusing big.dat, line three
        // the explicit re-fill — and line three's installed=577 proves
        // the sibling refusal removed its partial copy.
        let text = std::fs::read_to_string(&journal).unwrap();
        let bodies: Vec<String> = text
            .lines()
            .map(|l| l.split_once(' ').unwrap().1.to_string())
            .collect();
        assert_eq!(
            bodies,
            vec![
                format!(
                    "event=quota-exceeded key={image_key} mount={point} installed=0 delta=2048 ceiling=1024"
                ),
                format!(
                    "event=quota-exceeded key={image_key} mount={point} installed=577 delta=2048 ceiling=1024"
                ),
                format!(
                    "event=quota-exceeded key={image_key} mount={point} installed=577 delta=2048 ceiling=1024"
                ),
            ],
            "{text}"
        );

        // fsck-class: the control's install still verifies on the
        // tier's own reuse path (content rehashes to its record), and
        // with the ceiling off the fill installs cleanly.
        assert!(dlcache_serve_verified(std::path::Path::new(&small)));
        let big = {
            let mut ctx = FsContext::new();
            ctx.dl_persist = true;
            mount_hostdir_keyed(&mut ctx, &img, &point, &point);
            ctx.dlmap2file(&format!("{point}/data/big.dat"))
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        assert!(dlcache_serve_verified(std::path::Path::new(&big)));
        let _ = std::fs::remove_dir_all(&dir);
        sweep_dlcache(&big);
    }

    #[test]
    fn pe_closure_with_a_deep_import_directory_still_walks() {
        // Incident 13: the import directory past the 1-MiB header
        // window (a multi-MiB module's .rdata — a -static-libstdc++
        // libsass.so) must still walk. A windowed parse silently
        // answers no imports, the importer materializes ALONE, and the
        // OS load then misses the vendored siblings (the msys 126).
        let dir = std::env::temp_dir().join(format!("tfs-pe-deep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("bin")).unwrap();
        std::fs::write(
            img.join("bin/tool.dll"),
            pe64_fixture_deep(exec_closure::HEADER_WINDOW + 0x400, &["sibling.dll"], &[]),
        )
        .unwrap();
        std::fs::write(img.join("bin/sibling.dll"), pe64_fixture(&[], &[])).unwrap();
        let dest = dir.join("out");

        let mut ctx = FsContext::new();
        mount_hostdir(&mut ctx, &img, "/tfs");
        let host = ctx
            .extract_exec_closure("/tfs/bin/tool.dll", &dest)
            .unwrap();

        assert_eq!(host, dest.join("tfs/bin/tool.dll"));
        assert!(
            dest.join("tfs/bin/sibling.dll").is_file(),
            "the deep import table's sibling materializes beside the importer"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn elf_closure_with_a_deep_dynamic_segment_still_walks() {
        // tebako#1096 — the manylinux numpy shape: PT_DYNAMIC past the
        // 1-MiB probe window (numpy's 10.6 MB _multiarray_umath.so
        // carries it at ~9.4 MiB). The windowed parse answered None,
        // the module "rode alone", and ld.so's raw-syscall probe missed
        // the vendored sibling (numpy.libs/libscipy_openblas64) at
        // import. The region reads the program headers name must walk.
        let dir = std::env::temp_dir().join(format!("tfs-elf-deep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let core = dir.join("img/py/numpy/_core");
        std::fs::create_dir_all(&core).unwrap();
        std::fs::create_dir_all(dir.join("img/py/numpy/numpy.libs")).unwrap();
        std::fs::write(
            core.join("_multiarray_umath.cpython-314-x86_64-linux-gnu.so"),
            elf64_deep_fixture(
                exec_closure::HEADER_WINDOW + 0x400,
                &["libscipy_openblas64_-4b78795a.so"],
                Some("$ORIGIN/../numpy.libs"),
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("img/py/numpy/numpy.libs/libscipy_openblas64_-4b78795a.so"),
            elf64_deep_fixture(0, &[], None),
        )
        .unwrap();
        let dest = dir.join("out");

        let mut ctx = FsContext::new();
        mount_hostdir(&mut ctx, &dir.join("img"), "/tfs");
        let host = ctx
            .extract_exec_closure(
                "/tfs/py/numpy/_core/_multiarray_umath.cpython-314-x86_64-linux-gnu.so",
                &dest,
            )
            .unwrap();

        assert_eq!(
            host,
            dest.join("tfs/py/numpy/_core/_multiarray_umath.cpython-314-x86_64-linux-gnu.so")
        );
        assert!(
            dest.join("tfs/py/numpy/numpy.libs/libscipy_openblas64_-4b78795a.so")
                .is_file(),
            "the deep dynamic segment's openblas sibling materializes via $ORIGIN/../numpy.libs"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dlmap2file_drive_root_closure_materializes_siblings() {
        // Incident 13 round 4 repro — the msys dogfood's exact shape:
        // the payload mounted at the DRIVE ROOT (A:/), the importer
        // dlopen'd by full drive-spelled path, the import directory
        // past the 1-MiB header window, the vendored ucrt sibling
        // beside it in-image. The closure walk must materialize the
        // sibling next to the importer or the OS load 126s.
        let dir = std::env::temp_dir().join(format!("tfs-dlmap-deep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sassc = dir.join("img/probe/gemhome/gems/sassc-2.4.0/lib/sassc");
        std::fs::create_dir_all(&sassc).unwrap();
        std::fs::write(
            sassc.join("libsass.so"),
            pe64_fixture_deep(
                exec_closure::HEADER_WINDOW + 0x400,
                &["libgcc_s_seh-1.dll"],
                &[],
            ),
        )
        .unwrap();
        std::fs::write(sassc.join("libgcc_s_seh-1.dll"), pe64_fixture(&[], &[])).unwrap();

        let mut ctx = FsContext::new();
        mount_hostdir(&mut ctx, &dir.join("img"), "A:/");
        let host = ctx
            .dlmap2file("A:/probe/gemhome/gems/sassc-2.4.0/lib/sassc/libsass.so")
            .unwrap();
        let host = host.to_string_lossy().into_owned();
        let sibling = std::path::Path::new(&host).with_file_name("libgcc_s_seh-1.dll");
        assert!(
            sibling.is_file(),
            "the vendored sibling materializes beside the importer: {sibling:?} (importer at {host})"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pe_closure_bare_import_never_probes_beyond_the_importers_dir() {
        // spec 22 §2.1: importer-dir-only — a bare import the mounts do
        // not hold AT the importer's own directory is a HOST import (the
        // OS loader answers for it). Never a sibling-directory guess,
        // never a cross-mount basename probe: /tfs-b/bin/lonely.dll
        // (the same in-image relative dir in a SECOND image) must not
        // serve /tfs-a/bin/tool.dll's import.
        let dir = std::env::temp_dir().join(format!("tfs-pe-neg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img_a = dir.join("img-a");
        let img_b = dir.join("img-b");
        std::fs::create_dir_all(img_a.join("bin")).unwrap();
        std::fs::create_dir_all(img_a.join("lib")).unwrap();
        std::fs::create_dir_all(img_b.join("bin")).unwrap();
        std::fs::write(
            img_a.join("bin/tool.dll"),
            pe64_fixture(&["lonely.dll"], &[]),
        )
        .unwrap();
        // The wrong directory of the SAME image…
        std::fs::write(img_a.join("lib/lonely.dll"), pe64_fixture(&[], &[])).unwrap();
        // …and the SAME relative directory of another image.
        std::fs::write(img_b.join("bin/lonely.dll"), pe64_fixture(&[], &[])).unwrap();
        let dest = dir.join("out");

        let mut ctx = FsContext::new();
        mount_hostdir(&mut ctx, &img_a, "/tfs-a");
        mount_hostdir(&mut ctx, &img_b, "/tfs-b");
        let host = ctx
            .extract_exec_closure("/tfs-a/bin/tool.dll", &dest)
            .unwrap();

        assert!(host.is_file());
        assert!(
            !dest.join("tfs-a/bin/lonely.dll").exists(),
            "the bare import is not satisfied from the other image's bin/"
        );
        assert!(
            !dest.join("tfs-a/lib/lonely.dll").exists(),
            "the bare import is not satisfied from a sibling directory"
        );
        assert!(!dest.join("tfs-b/bin/lonely.dll").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pe_closure_skips_api_set_contracts_even_when_held() {
        // spec 22 §2.1: api-ms-win-* / ext-ms-win-* pseudo-modules are
        // host surface by construction — skipped unconditionally, even
        // when the image HOLDS a file by that name next to the importer
        // (a vendored trap file must never materialize). The comparison
        // is case-insensitive, like the windows loader's own.
        let dir = std::env::temp_dir().join(format!("tfs-pe-apiset-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("bin")).unwrap();
        std::fs::write(
            img.join("bin/tool.dll"),
            pe64_fixture(
                &[
                    "api-ms-win-core-file-l1-1-0.dll",
                    "EXT-MS-WIN-NTUSER-STRING-L1-1-0.DLL",
                    "real.dll",
                ],
                &[],
            ),
        )
        .unwrap();
        std::fs::write(
            img.join("bin/api-ms-win-core-file-l1-1-0.dll"),
            pe64_fixture(&[], &[]),
        )
        .unwrap();
        std::fs::write(
            img.join("bin/EXT-MS-WIN-NTUSER-STRING-L1-1-0.DLL"),
            pe64_fixture(&[], &[]),
        )
        .unwrap();
        std::fs::write(img.join("bin/real.dll"), pe64_fixture(&[], &[])).unwrap();
        let dest = dir.join("out");

        let mut ctx = FsContext::new();
        mount_hostdir(&mut ctx, &img, "/tfs");
        ctx.extract_exec_closure("/tfs/bin/tool.dll", &dest)
            .unwrap();

        assert!(dest.join("tfs/bin/real.dll").is_file());
        assert!(!dest
            .join("tfs/bin/api-ms-win-core-file-l1-1-0.dll")
            .exists());
        assert!(!dest
            .join("tfs/bin/EXT-MS-WIN-NTUSER-STRING-L1-1-0.DLL")
            .exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pe_closure_ignores_delay_load_imports() {
        // spec 22 §2.1: delay-load is out of phase W — the delay
        // directory is never read, so a planted delayed.dll never
        // materializes (an honest OS failure at load, never a guess).
        let dir = std::env::temp_dir().join(format!("tfs-pe-delay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("bin")).unwrap();
        std::fs::write(
            img.join("bin/tool.dll"),
            pe64_fixture(&[], &["delayed.dll"]),
        )
        .unwrap();
        std::fs::write(img.join("bin/delayed.dll"), pe64_fixture(&[], &[])).unwrap();
        let dest = dir.join("out");

        let mut ctx = FsContext::new();
        mount_hostdir(&mut ctx, &img, "/tfs");
        ctx.extract_exec_closure("/tfs/bin/tool.dll", &dest)
            .unwrap();

        assert!(dest.join("tfs/bin/tool.dll").is_file());
        assert!(!dest.join("tfs/bin/delayed.dll").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pe_closure_never_materializes_the_runtime_dll() {
        // spec 22 §2.1: the runtime's own ruby DLL (the PE name the
        // handoff env names via TEBAKO_RUNTIME_DLL) is never
        // materialized from a payload — the OS's basename-reuse rule
        // binds the already-loaded copy, so a vendored copy would be a
        // dead file written for no binding. Case-insensitive, like the
        // windows loader's own comparison.
        std::env::set_var("TEBAKO_RUNTIME_DLL", "x64-ucrt-ruby999.dll");
        let dir = std::env::temp_dir().join(format!("tfs-pe-rubydll-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("bin")).unwrap();
        std::fs::write(
            img.join("bin/tool.dll"),
            pe64_fixture(
                &["x64-ucrt-ruby999.dll", "X64-UCRT-RUBY999.DLL", "real.dll"],
                &[],
            ),
        )
        .unwrap();
        std::fs::write(img.join("bin/x64-ucrt-ruby999.dll"), pe64_fixture(&[], &[])).unwrap();
        std::fs::write(img.join("bin/real.dll"), pe64_fixture(&[], &[])).unwrap();
        let dest = dir.join("out");

        let mut ctx = FsContext::new();
        mount_hostdir(&mut ctx, &img, "/tfs");
        ctx.extract_exec_closure("/tfs/bin/tool.dll", &dest)
            .unwrap();
        std::env::remove_var("TEBAKO_RUNTIME_DLL");

        assert!(dest.join("tfs/bin/real.dll").is_file());
        assert!(
            !dest.join("tfs/bin/x64-ucrt-ruby999.dll").exists(),
            "the runtime's own DLL stays off disk even when a payload vendors it"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pe_closure_treats_a_malformed_image_as_dependency_free() {
        // The named answer for a malformed PE is no-dependencies (the
        // parse answers None): the image itself still materializes and
        // the OS loader answers for its imports — never a panic, never
        // a parse error surfaced on the extraction path.
        let dir = std::env::temp_dir().join(format!("tfs-pe-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let img = dir.join("img");
        std::fs::create_dir_all(img.join("bin")).unwrap();
        let mut bad = pe64_fixture(&["sibling.dll"], &[]);
        bad[0x80..0x84].copy_from_slice(b"PX\0\0"); // a broken PE signature
        std::fs::write(img.join("bin/tool.dll"), &bad).unwrap();
        std::fs::write(img.join("bin/sibling.dll"), pe64_fixture(&[], &[])).unwrap();
        let dest = dir.join("out");

        let mut ctx = FsContext::new();
        mount_hostdir(&mut ctx, &img, "/tfs");
        let host = ctx
            .extract_exec_closure("/tfs/bin/tool.dll", &dest)
            .unwrap();

        assert!(host.is_file(), "the malformed image itself still lands");
        assert!(
            !dest.join("tfs/bin/sibling.dll").exists(),
            "no dependencies are read from a malformed image"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
