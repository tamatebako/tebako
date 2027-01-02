//! The kernel-hardened jail tier (spec 08 §2.3, tebako#1349).
//!
//! An ADDITIVE tier on top of the cooperative host policy: when the jail
//! spec selects the `hardened` profile (`deny;...;hardened`), the runtime
//! driver maps the bound policy's grants into a kernel-enforcement plan
//! and arms it before the interpreter handoff. The cooperative preload /
//! rlimit jail is unchanged when the profile is absent (the compatibility
//! mode).
//!
//! Linux arm (SHIPPED): Landlock (filesystem allow-list from the effective
//! grants, the loader floor, the device-node set, argument files and the
//! audit journal; TCP port rules when `net:` grants pin ports) + seccomp-bpf
//! (namespace creation, privileged syscalls, clone3 forced to ENOSYS, socket
//! family deny when no `net:` grants, single-process when
//! `resources:processes=1`) + `no_new_privs`. An unsupported kernel
//! primitive is a named fail-closed error — never a silent downgrade.
//!
//! macOS (Seatbelt) and Windows (AppContainer/restricted token + Job
//! Object) are named fail-closed refusals until their arms land: the
//! driver returns the jail exit code 73 naming the follow-up rather than
//! pretending the cooperative preload layer is kernel confinement.

#![cfg_attr(target_os = "linux", allow(unsafe_code))]

use std::path::{Path, PathBuf};

use tfs::policy::{
    HardenedProfile, HostAccess, HostPolicy, JailSpec, NetnsIsolation, PolicyDefault,
};

use crate::driver::Env;

/// The internal contract marker the driver exports after the kernel arm
/// armed, so a preload constructor in the interpreter (or a spawned child)
/// can tell an inherited kernel sandbox from a preload-only downgrade.
pub(crate) const HARDENED_ENV: &str = "TEBAKO_HARDENED";

/// The Linux loader floor: the system surfaces a dynamically linked
/// interpreter physically cannot boot without (shared libraries, the
/// dynamic loader's cache, resolver tables). Read-only, never serialized
/// (like the cooperative platform floor — re-derived at every plan build).
const LINUX_LOADER_FLOOR: &[(&str, bool)] = &[
    ("/usr", true),
    ("/usr/local", true),
    ("/bin", true),
    ("/sbin", true),
    ("/lib", true),
    ("/lib32", true),
    ("/lib64", true),
    ("/etc/ld.so.cache", false),
    ("/etc/ld.so.conf", false),
    ("/etc/ld.so.conf.d", false),
    ("/etc/localtime", false),
    ("/etc/hosts", false),
    ("/etc/resolv.conf", false),
    ("/etc/nsswitch.conf", false),
];

/// One filesystem rule of the kernel allow-list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FsRule {
    pub path: PathBuf,
    pub access: HostAccess,
    /// Whether `EXECUTE` is granted (authored/floor/sidecar grants yes;
    /// argument files and the audit journal no).
    pub allow_exec: bool,
}

/// The network arm derived from the net grants (spec 08 §1's `net:` axis).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NetworkPlan {
    /// No `net:` grants: the kernel denies external sockets outright.
    DenyAll,
    /// Port-pinned grants: the kernel allows only these TCP ports (and UDP
    /// connect/send on Landlock ABI ≥ 10); host-name filtering stays the
    /// cooperative layer's.
    PortAllow(Vec<u16>),
    /// `netns: loopback` (spec 08 §2.5): the namespace carries the
    /// isolation — loopback is up and nothing else exists — so NO kernel
    /// network rule may deny loopback: Landlock handles no net access and
    /// the seccomp socket-family gate stays open (the namespace is the
    /// enforcement, and it cannot be reached around).
    NamespaceOnly,
}

/// The kernel-enforcement plan (pure — built identically on every OS so
/// the policy/plan mapping is testable without a Linux host).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HardenedPlan {
    pub profile: HardenedProfile,
    pub fs: Vec<FsRule>,
    pub network: NetworkPlan,
    pub single_process: bool,
    pub deny_namespaces: bool,
    /// `hardened=strict` (spec 08 §2.5): the cgroup bounds tier is armed
    /// beside this plan and the seccomp privilege deny list kills the
    /// process instead of returning EPERM.
    pub strict: bool,
    /// The `netns:` declaration carried into the plan so the socket gate
    /// and the network arm agree with it (see [`NetworkPlan`]).
    pub netns: Option<NetnsIsolation>,
}

fn push_rule(out: &mut Vec<FsRule>, path: PathBuf, access: HostAccess, allow_exec: bool) {
    if let Some(existing) = out.iter_mut().find(|r| r.path == path) {
        if access == HostAccess::Rw {
            existing.access = HostAccess::Rw;
        }
        existing.allow_exec |= allow_exec;
    } else {
        out.push(FsRule {
            path,
            access,
            allow_exec,
        });
    }
}

/// Map a parsed policy + bound host policy into the kernel plan. Fails
/// closed (named message) on any combination the kernel arm cannot express:
/// a non-deny default, or an unpinned `net:` grant (port `None`) whose
/// "any port" semantics the kernel port rules cannot spell.
pub(crate) fn build_plan(
    spec: &JailSpec,
    policy: &HostPolicy,
    journal: Option<&Path>,
) -> Result<HardenedPlan, String> {
    let profile = spec.hardened.ok_or_else(|| {
        "hardened plan requested for a cooperative policy (no hardened profile selected)"
            .to_string()
    })?;
    if spec.default != PolicyDefault::Deny {
        return Err(
            "hardened profile requires the deny default — only a deny allow-list maps into the kernel arm"
                .to_string(),
        );
    }
    let mut fs = Vec::new();
    for (path, access, allow_exec) in policy.kernel_grants() {
        push_rule(&mut fs, path, access, allow_exec);
    }
    for (path, allow_exec) in LINUX_LOADER_FLOOR {
        push_rule(&mut fs, PathBuf::from(path), HostAccess::Ro, *allow_exec);
    }
    #[cfg(unix)]
    for node in tfs::policy::device_nodes() {
        push_rule(&mut fs, PathBuf::from(node), HostAccess::Rw, false);
    }
    if let Some(journal) = journal {
        push_rule(&mut fs, journal.to_path_buf(), HostAccess::Rw, false);
    }
    let network = if spec.netns == Some(NetnsIsolation::Loopback) {
        // The namespace is the enforcement: loopback stays usable.
        NetworkPlan::NamespaceOnly
    } else if spec.airgap || spec.net_grants.is_empty() {
        NetworkPlan::DenyAll
    } else {
        let mut ports = Vec::new();
        for grant in &spec.net_grants {
            match grant.port {
                Some(port) => ports.push(port),
                None => {
                    return Err(format!(
                        "hardened network allow-list cannot express the port-open grant 'net:{}' in the kernel port rules — pin the port (net:{}:<port>) or omit `hardened`",
                        grant.host, grant.host
                    ))
                }
            }
        }
        ports.sort_unstable();
        ports.dedup();
        NetworkPlan::PortAllow(ports)
    };
    Ok(HardenedPlan {
        profile,
        fs,
        network,
        single_process: spec.resources.processes == Some(1),
        deny_namespaces: true,
        strict: profile == HardenedProfile::Strict,
        netns: spec.netns,
    })
}

/// Arm the kernel tier for a boot. `None` = cooperative compatibility mode
/// (no-op). On success the marker env var is exported for the preload
/// constructor's inherited-confinement check.
pub(crate) fn apply(plan: Option<&HardenedPlan>, env: &dyn Env) -> Result<(), String> {
    let Some(plan) = plan else {
        return Ok(());
    };
    apply_platform(plan)?;
    env.set_var(HARDENED_ENV, plan.profile.as_str());
    Ok(())
}

#[cfg(target_os = "linux")]
fn apply_platform(plan: &HardenedPlan) -> Result<(), String> {
    linux::apply(plan)
}

#[cfg(target_os = "macos")]
fn apply_platform(plan: &HardenedPlan) -> Result<(), String> {
    Err(format!(
        "hardened profile '{}' is unavailable on macos: the Seatbelt (sandbox_init) arm is a tracked follow-up (spec 08 §2.3); refusing rather than silently downgrading to the cooperative preload jail",
        plan.profile.as_str()
    ))
}

#[cfg(target_os = "windows")]
fn apply_platform(plan: &HardenedPlan) -> Result<(), String> {
    Err(format!(
        "hardened profile '{}' is unavailable on windows: the AppContainer/restricted-token + Job Object arm is a tracked follow-up (spec 08 §2.3); refusing rather than silently downgrading to the cooperative preload jail",
        plan.profile.as_str()
    ))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn apply_platform(plan: &HardenedPlan) -> Result<(), String> {
    Err(format!(
        "hardened profile '{}' is unsupported on this platform: the kernel arm exists only for Linux in this build (spec 08 §2.3); refusing rather than silently downgrading",
        plan.profile.as_str()
    ))
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    // Landlock UAPI (linux/landlock.h).
    const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
    const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;
    const LANDLOCK_RULE_NET_PORT: u32 = 2;

    const ACCESS_FS_EXECUTE: u64 = 1 << 0;
    const ACCESS_FS_WRITE_FILE: u64 = 1 << 1;
    const ACCESS_FS_READ_FILE: u64 = 1 << 2;
    const ACCESS_FS_READ_DIR: u64 = 1 << 3;
    const ACCESS_FS_REMOVE_DIR: u64 = 1 << 4;
    const ACCESS_FS_REMOVE_FILE: u64 = 1 << 5;
    const ACCESS_FS_MAKE_CHAR: u64 = 1 << 6;
    const ACCESS_FS_MAKE_DIR: u64 = 1 << 7;
    const ACCESS_FS_MAKE_REG: u64 = 1 << 8;
    const ACCESS_FS_MAKE_SOCK: u64 = 1 << 9;
    const ACCESS_FS_MAKE_FIFO: u64 = 1 << 10;
    const ACCESS_FS_MAKE_BLOCK: u64 = 1 << 11;
    const ACCESS_FS_MAKE_SYM: u64 = 1 << 12;
    const ACCESS_FS_REFER: u64 = 1 << 13;
    const ACCESS_FS_TRUNCATE: u64 = 1 << 14;
    const ACCESS_FS_IOCTL_DEV: u64 = 1 << 15;

    const ACCESS_NET_CONNECT_TCP: u64 = 1 << 1;
    const ACCESS_NET_CONNECT_SEND_UDP: u64 = 1 << 3;

    const ACCESS_FS_ABI1: u64 = ACCESS_FS_EXECUTE
        | ACCESS_FS_WRITE_FILE
        | ACCESS_FS_READ_FILE
        | ACCESS_FS_READ_DIR
        | ACCESS_FS_REMOVE_DIR
        | ACCESS_FS_REMOVE_FILE
        | ACCESS_FS_MAKE_CHAR
        | ACCESS_FS_MAKE_DIR
        | ACCESS_FS_MAKE_REG
        | ACCESS_FS_MAKE_SOCK
        | ACCESS_FS_MAKE_FIFO
        | ACCESS_FS_MAKE_BLOCK
        | ACCESS_FS_MAKE_SYM;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct RulesetAttr {
        handled_access_fs: u64,
        handled_access_net: u64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct PathBeneathAttr {
        allowed_access: u64,
        parent_fd: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct NetPortAttr {
        allowed_access: u64,
        port: u64,
    }

    fn last_error() -> std::io::Error {
        std::io::Error::last_os_error()
    }

    fn landlock_abi() -> Result<i64, String> {
        let r = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<libc::c_void>(),
                0usize,
                LANDLOCK_CREATE_RULESET_VERSION as libc::c_uint,
            )
        };
        if r < 0 {
            return Err(format!(
                "the kernel provides no Landlock (landlock_create_ruleset ABI probe failed: {}) — refusing to silently downgrade to the cooperative preload jail (spec 08 §2.3)",
                last_error()
            ));
        }
        Ok(r)
    }

    fn add_fs_rule(
        ruleset_fd: i32,
        rule: &FsRule,
        handled_fs: u64,
        abi: i64,
    ) -> Result<(), String> {
        let c = CString::new(rule.path.as_os_str().as_bytes()).map_err(|_| {
            format!(
                "hardened: allow-list path {:?} carries an interior NUL",
                rule.path
            )
        })?;
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        if fd < 0 {
            let e = last_error();
            // A floor/device/sidecar path that does not exist on this host
            // grants nothing — absence never widens the allow-list.
            if e.raw_os_error() == Some(libc::ENOENT) {
                return Ok(());
            }
            return Err(format!(
                "hardened: cannot open allow-list path {:?}: {e}",
                rule.path
            ));
        }
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        let is_dir = unsafe { libc::fstat(fd, &mut st) } == 0
            && (st.st_mode & libc::S_IFMT) == libc::S_IFDIR;
        let refer = if abi >= 2 { ACCESS_FS_REFER } else { 0 };
        let truncate = if abi >= 3 { ACCESS_FS_TRUNCATE } else { 0 };
        let ioctl_dev = if abi >= 5 { ACCESS_FS_IOCTL_DEV } else { 0 };
        let mut rights = match (is_dir, rule.access) {
            (true, HostAccess::Ro) => ACCESS_FS_READ_FILE | ACCESS_FS_READ_DIR,
            (true, HostAccess::Rw) => {
                ACCESS_FS_READ_FILE
                    | ACCESS_FS_READ_DIR
                    | ACCESS_FS_WRITE_FILE
                    | ACCESS_FS_REMOVE_DIR
                    | ACCESS_FS_REMOVE_FILE
                    | ACCESS_FS_MAKE_DIR
                    | ACCESS_FS_MAKE_REG
                    | ACCESS_FS_MAKE_SOCK
                    | ACCESS_FS_MAKE_FIFO
                    | ACCESS_FS_MAKE_SYM
                    | refer
                    | truncate
                    | ioctl_dev
            }
            // Device-node creation (MAKE_CHAR/MAKE_BLOCK) is never granted:
            // the handled mask denies it everywhere.
            (false, HostAccess::Ro) => ACCESS_FS_READ_FILE,
            (false, HostAccess::Rw) => {
                ACCESS_FS_READ_FILE | ACCESS_FS_WRITE_FILE | truncate | ioctl_dev
            }
        };
        if rule.allow_exec {
            rights |= ACCESS_FS_EXECUTE;
        }
        rights &= handled_fs;
        let attr = PathBeneathAttr {
            allowed_access: rights,
            parent_fd: fd,
        };
        let r = unsafe {
            libc::syscall(
                libc::SYS_landlock_add_rule,
                ruleset_fd,
                LANDLOCK_RULE_PATH_BENEATH as libc::c_uint,
                &attr as *const PathBeneathAttr,
                0u32,
            )
        };
        let _ = unsafe { libc::close(fd) };
        if r != 0 {
            return Err(format!(
                "hardened: landlock_add_rule for {:?} failed: {}",
                rule.path,
                last_error()
            ));
        }
        Ok(())
    }

    fn add_net_rule(ruleset_fd: i32, port: u16, allowed_access: u64) -> Result<(), String> {
        let attr = NetPortAttr {
            allowed_access,
            port: port as u64,
        };
        let r = unsafe {
            libc::syscall(
                libc::SYS_landlock_add_rule,
                ruleset_fd,
                LANDLOCK_RULE_NET_PORT as libc::c_uint,
                &attr as *const NetPortAttr,
                0u32,
            )
        };
        if r != 0 {
            return Err(format!(
                "hardened: landlock_add_rule for TCP port {port} failed: {}",
                last_error()
            ));
        }
        Ok(())
    }

    pub(super) fn apply(plan: &HardenedPlan) -> Result<(), String> {
        let abi = landlock_abi()?;
        if abi < 3 {
            return Err(format!(
                "hardened filesystem tier requires Landlock ABI >= 3 (TRUNCATE); this kernel reports ABI {abi} — refusing to silently downgrade (spec 08 §2.3)"
            ));
        }
        let mut handled_fs = ACCESS_FS_ABI1;
        if abi >= 2 {
            handled_fs |= ACCESS_FS_REFER;
        }
        if abi >= 3 {
            handled_fs |= ACCESS_FS_TRUNCATE;
        }
        if abi >= 5 {
            handled_fs |= ACCESS_FS_IOCTL_DEV;
        }
        let mut handled_net = 0u64;
        let mut port_rule_access = 0u64;
        match &plan.network {
            NetworkPlan::DenyAll => {
                if abi >= 4 {
                    handled_net |= ACCESS_NET_CONNECT_TCP;
                    if abi >= 10 {
                        handled_net |= ACCESS_NET_CONNECT_SEND_UDP;
                    }
                }
            }
            NetworkPlan::NamespaceOnly => {
                // No kernel network rule at all: the fresh network
                // namespace (netns.rs) is the enforcement.
            }
            NetworkPlan::PortAllow(_) => {
                if abi < 4 {
                    return Err(format!(
                        "hardened network allow-list (net: grants) requires Landlock ABI >= 4 (network port rules); this kernel reports ABI {abi} — refusing to silently downgrade (spec 08 §2.3)"
                    ));
                }
                handled_net = ACCESS_NET_CONNECT_TCP;
                if abi >= 10 {
                    handled_net |= ACCESS_NET_CONNECT_SEND_UDP;
                }
                port_rule_access = handled_net;
            }
        }
        let attr = RulesetAttr {
            handled_access_fs: handled_fs,
            handled_access_net: handled_net,
        };
        let attr_size = if handled_net != 0 {
            std::mem::size_of::<RulesetAttr>()
        } else {
            std::mem::size_of::<u64>()
        };
        let ruleset_fd = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                &attr as *const RulesetAttr,
                attr_size,
                0u32,
            )
        };
        if ruleset_fd < 0 {
            return Err(format!(
                "hardened: landlock_create_ruleset failed: {} — refusing to silently downgrade (spec 08 §2.3)",
                last_error()
            ));
        }
        let ruleset_fd = ruleset_fd as i32;
        let setup = (|| -> Result<(), String> {
            for rule in &plan.fs {
                add_fs_rule(ruleset_fd, rule, handled_fs, abi)?;
            }
            if let NetworkPlan::PortAllow(ports) = &plan.network {
                for &port in ports {
                    add_net_rule(ruleset_fd, port, port_rule_access)?;
                }
            }
            if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
                return Err(format!(
                    "hardened: PR_SET_NO_NEW_PRIVS failed: {} — refusing to silently downgrade (spec 08 §2.3)",
                    last_error()
                ));
            }
            let r = unsafe { libc::syscall(libc::SYS_landlock_restrict_self, ruleset_fd, 0u32) };
            if r != 0 {
                return Err(format!(
                    "hardened: landlock_restrict_self failed: {} — refusing to silently downgrade (spec 08 §2.3)",
                    last_error()
                ));
            }
            Ok(())
        })();
        let _ = unsafe { libc::close(ruleset_fd) };
        setup?;
        install_seccomp(plan)
    }

    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    mod seccomp {
        use super::*;

        const BPF_LD_W_ABS: u16 = 0x20;
        const BPF_JMP_JEQ_K: u16 = 0x15;
        const BPF_JMP_JSET_K: u16 = 0x45;
        const BPF_JMP_JA: u16 = 0x05;
        const BPF_RET_K: u16 = 0x06;

        const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
        const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
        const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;

        const CLONE_NEWTIME: u32 = 0x0000_0080;
        const CLONE_NEWNS: u32 = 0x0002_0000;
        const CLONE_NEWCGROUP: u32 = 0x0200_0000;
        const CLONE_NEWUTS: u32 = 0x0400_0000;
        const CLONE_NEWIPC: u32 = 0x0800_0000;
        const CLONE_NEWUSER: u32 = 0x1000_0000;
        const CLONE_NEWPID: u32 = 0x2000_0000;
        const CLONE_NEWNET: u32 = 0x4000_0000;
        const CLONE_THREAD: u32 = 0x0001_0000;

        const NAMESPACE_MASK: u32 = CLONE_NEWTIME
            | CLONE_NEWNS
            | CLONE_NEWCGROUP
            | CLONE_NEWUTS
            | CLONE_NEWIPC
            | CLONE_NEWUSER
            | CLONE_NEWPID
            | CLONE_NEWNET;

        #[cfg(target_arch = "x86_64")]
        const AUDIT_ARCH: u32 = 0xC000_003E;
        #[cfg(target_arch = "aarch64")]
        const AUDIT_ARCH: u32 = 0xC000_00B7;

        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Label {
            DenyPerm,
            DenyKill,
            DenyEnosys,
            AfterArch,
            AfterSocket,
            AfterClone,
        }

        enum Field {
            Jt,
            Jf,
            K,
        }

        struct Asm {
            insns: Vec<libc::sock_filter>,
            marks: Vec<(Label, usize)>,
            patches: Vec<(usize, Field, Label)>,
        }

        fn insn(code: u16, jt: u8, jf: u8, k: u32) -> libc::sock_filter {
            libc::sock_filter { code, jt, jf, k }
        }

        impl Asm {
            fn new() -> Self {
                Asm {
                    insns: Vec::new(),
                    marks: Vec::new(),
                    patches: Vec::new(),
                }
            }
            fn push(&mut self, code: u16, k: u32) {
                self.insns.push(insn(code, 0, 0, k));
            }
            fn ld_abs(&mut self, offset: u32) {
                self.push(BPF_LD_W_ABS, offset);
            }
            fn mark(&mut self, label: Label) {
                self.marks.push((label, self.insns.len()));
            }
            fn jeq(&mut self, k: u32, jt: Option<Label>, jf: Option<Label>) {
                let idx = self.insns.len();
                self.insns.push(insn(BPF_JMP_JEQ_K, 0, 0, k));
                if let Some(label) = jt {
                    self.patches.push((idx, Field::Jt, label));
                }
                if let Some(label) = jf {
                    self.patches.push((idx, Field::Jf, label));
                }
            }
            fn jset(&mut self, k: u32, jt: Option<Label>, jf: Option<Label>) {
                let idx = self.insns.len();
                self.insns.push(insn(BPF_JMP_JSET_K, 0, 0, k));
                if let Some(label) = jt {
                    self.patches.push((idx, Field::Jt, label));
                }
                if let Some(label) = jf {
                    self.patches.push((idx, Field::Jf, label));
                }
            }
            fn ja(&mut self, target: Label) {
                let idx = self.insns.len();
                self.insns.push(insn(BPF_JMP_JA, 0, 0, 0));
                self.patches.push((idx, Field::K, target));
            }
            fn finish(mut self) -> Result<Vec<libc::sock_filter>, String> {
                for (idx, field, label) in self.patches {
                    let target = self
                        .marks
                        .iter()
                        .find(|(l, _)| *l == label)
                        .map(|(_, i)| *i)
                        .ok_or_else(|| {
                            "hardened: internal seccomp label was never marked".to_string()
                        })?;
                    let delta = target as isize - idx as isize - 1;
                    match field {
                        Field::Jt => {
                            if !(0..=255).contains(&delta) {
                                return Err(
                                    "hardened: seccomp filter jump offset exceeds the BPF 8-bit range"
                                        .to_string(),
                                );
                            }
                            self.insns[idx].jt = delta as u8;
                        }
                        Field::Jf => {
                            if !(0..=255).contains(&delta) {
                                return Err(
                                    "hardened: seccomp filter jump offset exceeds the BPF 8-bit range"
                                        .to_string(),
                                );
                            }
                            self.insns[idx].jf = delta as u8;
                        }
                        Field::K => {
                            if delta < 0 || delta > u32::MAX as isize {
                                return Err("hardened: seccomp filter JA offset is out of range"
                                    .to_string());
                            }
                            self.insns[idx].k = delta as u32;
                        }
                    }
                }
                Ok(self.insns)
            }
        }

        fn denied_eperm(plan: &HardenedPlan) -> Vec<u32> {
            // libc defines SYS_kexec_file_load for x86_64 and aarch64-gnu but
            // omits it on aarch64-musl; the arm64 kernel number (294,
            // asm-generic) is identical on gnu and musl.
            #[cfg(target_arch = "x86_64")]
            const SYS_KEXEC_FILE_LOAD: libc::c_long = libc::SYS_kexec_file_load;
            #[cfg(not(target_arch = "x86_64"))]
            const SYS_KEXEC_FILE_LOAD: libc::c_long = 294;
            let syscalls: Vec<libc::c_long> = vec![
                libc::SYS_unshare,
                libc::SYS_setns,
                libc::SYS_mount,
                libc::SYS_umount2,
                libc::SYS_pivot_root,
                libc::SYS_chroot,
                libc::SYS_ptrace,
                libc::SYS_process_vm_readv,
                libc::SYS_process_vm_writev,
                libc::SYS_kexec_load,
                SYS_KEXEC_FILE_LOAD,
                libc::SYS_init_module,
                libc::SYS_finit_module,
                libc::SYS_delete_module,
                libc::SYS_bpf,
                libc::SYS_perf_event_open,
                libc::SYS_userfaultfd,
                libc::SYS_keyctl,
                libc::SYS_add_key,
                libc::SYS_request_key,
                libc::SYS_open_by_handle_at,
                libc::SYS_mount_setattr,
                libc::SYS_move_mount,
                libc::SYS_open_tree,
                libc::SYS_fsopen,
                libc::SYS_fsmount,
                libc::SYS_fspick,
                libc::SYS_swapon,
                libc::SYS_swapoff,
                libc::SYS_reboot,
                libc::SYS_sethostname,
                libc::SYS_setdomainname,
                libc::SYS_acct,
                libc::SYS_quotactl,
                libc::SYS_syslog,
                libc::SYS_personality,
                libc::SYS_io_uring_setup,
                libc::SYS_pidfd_getfd,
                libc::SYS_settimeofday,
                libc::SYS_clock_settime,
                libc::SYS_adjtimex,
                libc::SYS_clock_adjtime,
            ];
            #[cfg(target_arch = "x86_64")]
            let syscalls = {
                let mut syscalls = syscalls;
                syscalls.push(libc::SYS_iopl);
                syscalls.push(libc::SYS_ioperm);
                if plan.single_process {
                    syscalls.push(libc::SYS_fork);
                    syscalls.push(libc::SYS_vfork);
                }
                syscalls
            };
            #[cfg(target_arch = "aarch64")]
            {
                let _ = plan;
            }
            syscalls.into_iter().map(|n| n as u32).collect()
        }

        fn build_program(plan: &HardenedPlan) -> Result<Vec<libc::sock_filter>, String> {
            let mut asm = Asm::new();
            // Architecture guard: a foreign ABI kills the process.
            asm.ld_abs(4);
            asm.jeq(AUDIT_ARCH, Some(Label::AfterArch), None);
            asm.push(BPF_RET_K, SECCOMP_RET_KILL_PROCESS);
            asm.mark(Label::AfterArch);
            // Unconditional privilege/namespace syscall denies. Under
            // `hardened=strict` (§2.5) the attempt KILLS the process
            // (SECCOMP_RET_KILL_PROCESS): a payload has no business
            // loading kernel modules, ptracing siblings or mounting
            // filesystems, and a killed attempt cannot retry around a
            // returned EPERM.
            let deny = if plan.strict {
                Label::DenyKill
            } else {
                Label::DenyPerm
            };
            asm.ld_abs(0);
            for nr in denied_eperm(plan) {
                asm.jeq(nr, Some(deny), None);
            }
            // clone3 is forced to ENOSYS so glibc/rust fall back to clone,
            // whose flags the filter can inspect.
            asm.jeq(libc::SYS_clone3 as u32, Some(Label::DenyEnosys), None);
            // Socket-family gate: a deny-all network plan refuses AF_INET,
            // AF_INET6 and AF_PACKET; port-pinned grants refuse raw packet
            // sockets only (Landlock mediates the TCP ports).
            asm.ld_abs(0);
            asm.jeq(libc::SYS_socket as u32, None, Some(Label::AfterSocket));
            asm.ld_abs(16);
            if matches!(plan.network, NetworkPlan::DenyAll) {
                asm.jeq(libc::AF_INET as u32, Some(Label::DenyPerm), None);
                asm.jeq(libc::AF_INET6 as u32, Some(Label::DenyPerm), None);
            }
            asm.jeq(libc::AF_PACKET as u32, Some(Label::DenyPerm), None);
            asm.mark(Label::AfterSocket);
            // clone: namespace flags always denied; the single-process plan
            // allows only thread creation (CLONE_THREAD).
            asm.ld_abs(0);
            asm.jeq(libc::SYS_clone as u32, None, Some(Label::AfterClone));
            asm.ld_abs(16);
            asm.jset(NAMESPACE_MASK, Some(deny), None);
            if plan.single_process {
                asm.jset(CLONE_THREAD, Some(Label::AfterClone), None);
                asm.ja(Label::DenyPerm);
            }
            asm.mark(Label::AfterClone);
            asm.push(BPF_RET_K, SECCOMP_RET_ALLOW);
            asm.mark(Label::DenyPerm);
            asm.push(BPF_RET_K, SECCOMP_RET_ERRNO | libc::EPERM as u32);
            asm.mark(Label::DenyKill);
            asm.push(BPF_RET_K, SECCOMP_RET_KILL_PROCESS);
            asm.mark(Label::DenyEnosys);
            asm.push(BPF_RET_K, SECCOMP_RET_ERRNO | libc::ENOSYS as u32);
            asm.finish()
        }

        pub(super) fn install(plan: &HardenedPlan) -> Result<(), String> {
            let insns = build_program(plan)?;
            let mut fprog = libc::sock_fprog {
                len: insns.len() as u16,
                filter: insns.as_ptr() as *mut libc::sock_filter,
            };
            let r = unsafe {
                libc::syscall(
                    libc::SYS_seccomp,
                    1u32, /* SECCOMP_SET_MODE_FILTER */
                    0u32,
                    &mut fprog as *mut libc::sock_fprog,
                )
            };
            if r != 0 {
                return Err(format!(
                    "hardened: the seccomp-bpf filter could not be installed: {} — refusing to silently downgrade (spec 08 §2.3)",
                    last_error()
                ));
            }
            Ok(())
        }
    }

    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    fn install_seccomp(plan: &HardenedPlan) -> Result<(), String> {
        seccomp::install(plan)
    }

    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    fn install_seccomp(_plan: &HardenedPlan) -> Result<(), String> {
        Err(
            "hardened seccomp tier is not implemented for this linux architecture (x86_64/aarch64 only) — refusing to silently downgrade (spec 08 §2.3)"
                .to_string(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tfs::policy::HostMountSpec;

    fn temp_dir(tag: &str) -> PathBuf {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "tebako-hardened-plan-{tag}-{}-{uniq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::canonicalize(&path).unwrap_or(path)
    }

    fn plan_for(spec: &str, arg: Option<&Path>, journal: Option<&Path>) -> HardenedPlan {
        let spec = JailSpec::parse(spec).expect("parse jail spec");
        let mut arg_files = Vec::new();
        if let Some(a) = arg {
            std::fs::write(a, b"data").unwrap();
            arg_files.push(a.to_path_buf());
        }
        let mounts = spec
            .mounts
            .iter()
            .map(|m| HostMountSpec {
                host: m.host.clone(),
                mount: m.mount.clone(),
                access: m.access,
            })
            .collect();
        let policy = HostPolicy::bind(spec.default, mounts, arg_files, spec.net_grants.clone())
            .expect("bind policy");
        build_plan(&spec, &policy, journal).expect("build plan")
    }

    #[test]
    fn plan_maps_grants_floor_devices_and_journal_into_the_allow_list() {
        let dir = temp_dir("grants");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let arg = dir.join("input.csv");
        let journal = dir.join("journal.log");
        std::fs::write(&journal, b"").unwrap();
        let spec = format!("deny;{}:/work:ro;hardened", work.display());
        let plan = plan_for(&spec, Some(&arg), Some(&journal));

        fn rule<'a>(plan: &'a HardenedPlan, p: &Path) -> &'a FsRule {
            plan.fs
                .iter()
                .find(|r| r.path.as_path() == p)
                .unwrap_or_else(|| panic!("missing rule for {}", p.display()))
        }
        assert_eq!(rule(&plan, &work).access, HostAccess::Ro);
        assert!(
            rule(&plan, &work).allow_exec,
            "an authored mount grant may execute"
        );
        assert_eq!(rule(&plan, &arg).access, HostAccess::Ro);
        assert!(
            !rule(&plan, &arg).allow_exec,
            "argument files are data read-only"
        );
        assert_eq!(rule(&plan, &journal).access, HostAccess::Rw);
        for floor in ["/usr", "/lib", "/etc/ld.so.cache"] {
            assert!(
                plan.fs.iter().any(|r| r.path.as_path() == Path::new(floor)),
                "loader floor {floor} missing"
            );
        }
        #[cfg(unix)]
        for node in tfs::policy::device_nodes() {
            let r = rule(&plan, Path::new(node));
            assert_eq!(r.access, HostAccess::Rw);
            assert!(!r.allow_exec);
        }
        assert_eq!(plan.network, NetworkPlan::DenyAll);
        assert!(plan.deny_namespaces);
        assert!(!plan.single_process);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plan_carries_strict_and_the_netns_mode_with_namespace_only_loopback() {
        let dir = temp_dir("strict");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        // The kernel profile is not strict; the strict one is.
        let kernel = plan_for(
            &format!("deny;{}:/work:rw;hardened", work.display()),
            None,
            None,
        );
        assert!(!kernel.strict);
        assert_eq!(kernel.network, NetworkPlan::DenyAll);
        assert_eq!(kernel.netns, None);
        let strict = plan_for(
            &format!(
                "deny;{}:/work:rw;resources:cpu_max=150%,memory=64M,processes=8;hardened=strict",
                work.display()
            ),
            None,
            None,
        );
        assert!(strict.strict);
        assert_eq!(strict.profile, HardenedProfile::Strict);
        // netns: loopback hands the network arm to the namespace (no
        // Landlock network rule may deny loopback); netns: none keeps the
        // deny-all socket arm.
        let lo = plan_for(
            &format!(
                "deny;{}:/work:rw;netns=loopback;hardened=strict",
                work.display()
            ),
            None,
            None,
        );
        assert_eq!(lo.network, NetworkPlan::NamespaceOnly);
        assert_eq!(lo.netns, Some(NetnsIsolation::Loopback));
        let none = plan_for(
            &format!("deny;{}:/work:rw;netns=none;hardened", work.display()),
            None,
            None,
        );
        assert_eq!(none.network, NetworkPlan::DenyAll);
        assert_eq!(none.netns, Some(NetnsIsolation::None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plan_orders_and_dedupes_pinned_ports_and_refuses_port_open_grants() {
        let dir = temp_dir("net");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let spec = format!(
            "deny;{}:/work:rw;net:example.com:443;net:example.com:80;net:api.example.com:443;hardened",
            work.display()
        );
        let plan = plan_for(&spec, None, None);
        assert_eq!(plan.network, NetworkPlan::PortAllow(vec![80, 443]));

        let bad = format!("deny;{}:/work:rw;net:example.com;hardened", work.display());
        let parsed = JailSpec::parse(&bad).unwrap();
        let policy = HostPolicy::bind(
            parsed.default,
            parsed.mounts.clone(),
            parsed.arg_files.clone(),
            parsed.net_grants.clone(),
        )
        .unwrap();
        let err = build_plan(&parsed, &policy, None).unwrap_err();
        assert!(
            err.contains("port-open grant") && err.contains("example.com"),
            "{err}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plan_marks_single_process_and_refuses_a_non_deny_default() {
        let dir = temp_dir("proc");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let spec = format!(
            "deny;{}:/work:rw;resources:processes=1;hardened",
            work.display()
        );
        let plan = plan_for(&spec, None, None);
        assert!(plan.single_process);

        let parsed = JailSpec::parse(&format!("open;{}:/work:rw", work.display())).unwrap();
        let policy = HostPolicy::bind(
            parsed.default,
            parsed.mounts.clone(),
            parsed.arg_files.clone(),
            parsed.net_grants.clone(),
        )
        .unwrap();
        // `open` + a forged plan request: the builder still fails closed.
        let mut forged = parsed.clone();
        forged.hardened = Some(HardenedProfile::Kernel);
        let err = build_plan(&forged, &policy, None).unwrap_err();
        assert!(err.contains("deny default"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_without_a_plan_is_the_unchanged_compatibility_mode() {
        struct NoEnv;
        impl Env for NoEnv {
            fn var(&self, _: &str) -> Option<String> {
                None
            }
            fn set_var(&self, _: &str, _: &str) {}
            fn names_with_prefix(&self, _: &str) -> Vec<String> {
                Vec::new()
            }
        }
        apply(None, &NoEnv).expect("no plan is a no-op");
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn apply_refuses_the_hardened_profile_by_name_on_this_platform() {
        struct NoEnv;
        impl Env for NoEnv {
            fn var(&self, _: &str) -> Option<String> {
                None
            }
            fn set_var(&self, _: &str, _: &str) {}
            fn names_with_prefix(&self, _: &str) -> Vec<String> {
                Vec::new()
            }
        }
        let dir = temp_dir("refuse");
        let work = dir.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let plan = plan_for(
            &format!("deny;{}:/work:rw;hardened", work.display()),
            None,
            None,
        );
        let err = apply(Some(&plan), &NoEnv).unwrap_err();
        assert!(err.contains("hardened profile 'kernel'"), "{err}");
        assert!(err.contains("tracked follow-up"), "{err}");
        assert!(err.contains("refusing"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    mod linux_probe {
        use super::*;

        const CHILD_ENV: &str = "TEBAKO_HARDENED_UNIT_PROBE";
        const WORK_ENV: &str = "TEBAKO_HARDENED_UNIT_WORK";
        const SECRET_ENV: &str = "TEBAKO_HARDENED_UNIT_SECRET";
        const DENIED_EXEC_ENV: &str = "TEBAKO_HARDENED_UNIT_DENIED_EXEC";
        const ALLOWED_EXEC_ENV: &str = "TEBAKO_HARDENED_UNIT_ALLOWED_EXEC";
        const PORT_ENV: &str = "TEBAKO_HARDENED_UNIT_PORT";
        const DENIED_PORT_ENV: &str = "TEBAKO_HARDENED_UNIT_DENIED_PORT";
        const PROBE_TEST: &str = "hardened::tests::linux_probe::probe_child_entry";

        fn raw_openat(path: &str, flags: i32) -> Result<i32, i32> {
            let c = std::ffi::CString::new(path).unwrap();
            let fd = unsafe {
                libc::syscall(libc::SYS_openat, libc::AT_FDCWD, c.as_ptr(), flags, 0o600) as i32
            };
            if fd < 0 {
                Err(std::io::Error::last_os_error()
                    .raw_os_error()
                    .unwrap_or(libc::EIO))
            } else {
                Ok(fd)
            }
        }

        fn raw_stat(path: &str) -> Result<(), i32> {
            let c = std::ffi::CString::new(path).unwrap();
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            let r = unsafe {
                libc::syscall(
                    libc::SYS_newfstatat,
                    libc::AT_FDCWD,
                    c.as_ptr(),
                    &mut st as *mut libc::stat,
                    0u32,
                ) as i32
            };
            if r < 0 {
                Err(std::io::Error::last_os_error()
                    .raw_os_error()
                    .unwrap_or(libc::EIO))
            } else {
                Ok(())
            }
        }

        fn raw_socket(domain: i32) -> Result<i32, i32> {
            let fd =
                unsafe { libc::syscall(libc::SYS_socket, domain, libc::SOCK_STREAM, 0) } as i32;
            if fd < 0 {
                Err(std::io::Error::last_os_error()
                    .raw_os_error()
                    .unwrap_or(libc::EIO))
            } else {
                Ok(fd)
            }
        }

        fn raw_connect(port: u16, expected_ok: bool) -> Result<(), i32> {
            let fd = raw_socket(libc::AF_INET)?;
            let mut addr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
            addr.sin_family = libc::AF_INET as libc::sa_family_t;
            addr.sin_port = port.to_be();
            addr.sin_addr.s_addr = u32::from_ne_bytes([127, 0, 0, 1]);
            let r = unsafe {
                libc::syscall(
                    libc::SYS_connect,
                    fd,
                    &addr as *const libc::sockaddr_in,
                    std::mem::size_of::<libc::sockaddr_in>() as u32,
                ) as i32
            };
            let err = if r < 0 {
                Some(
                    std::io::Error::last_os_error()
                        .raw_os_error()
                        .unwrap_or(libc::EIO),
                )
            } else {
                None
            };
            unsafe { libc::close(fd) };
            if expected_ok {
                match err {
                    None => Ok(()),
                    Some(e) => Err(e),
                }
            } else {
                match err {
                    Some(e) => Err(e),
                    None => Err(0),
                }
            }
        }

        fn env_path(key: &str) -> PathBuf {
            PathBuf::from(std::env::var(key).unwrap_or_else(|_| panic!("{key} unset")))
        }

        /// Runs inside a FRESH subprocess (spawned by the test below), so
        /// Landlock/seccomp apply to this process alone and never to the
        /// test harness. Performs raw syscalls — no preload shim involved —
        /// proving the kernel arm covers static/native code.
        #[test]
        fn probe_child_entry() {
            if std::env::var_os(CHILD_ENV).is_none() {
                return;
            }
            let work = env_path(WORK_ENV);
            let secret = env_path(SECRET_ENV);
            let denied_exec = env_path(DENIED_EXEC_ENV);
            let allowed_exec = env_path(ALLOWED_EXEC_ENV);
            let port: u16 = std::env::var(PORT_ENV).unwrap().parse().unwrap();
            let denied_port: u16 = std::env::var(DENIED_PORT_ENV).unwrap().parse().unwrap();

            let spec = format!(
                "deny;{}:/work:rw;{}:/work2:ro;net:127.0.0.1:{};hardened",
                work.display(),
                work.display(),
                port
            );
            let parsed = JailSpec::parse(&spec).unwrap();
            let policy = HostPolicy::bind(
                parsed.default,
                parsed.mounts.clone(),
                parsed.arg_files.clone(),
                parsed.net_grants.clone(),
            )
            .unwrap();
            let plan = build_plan(&parsed, &policy, None).expect("plan");
            linux::apply(&plan).expect(
                "the kernel arm must arm (a host without Landlock ABI>=3/4 is a named refusal; CI's Linux legs provide it)",
            );

            // Direct open outside the grant is refused with EACCES.
            let secret_s = secret.to_string_lossy().into_owned();
            assert_eq!(raw_openat(&secret_s, libc::O_RDONLY), Err(libc::EACCES));
            // A grant-covered file opens read-write in the work dir; a
            // write-create there succeeds.
            let ok = work.join("ok.txt");
            std::fs::write(&ok, b"ok").unwrap();
            let ok_s = ok.to_string_lossy().into_owned();
            let fd = raw_openat(&ok_s, libc::O_RDONLY).expect("grant-covered open");
            unsafe { libc::close(fd) };
            let created = work.join("created.txt");
            let created_s = created.to_string_lossy().into_owned();
            let fd = raw_openat(&created_s, libc::O_WRONLY | libc::O_CREAT)
                .expect("grant-covered create");
            unsafe { libc::close(fd) };
            // Write escape outside the grant is refused.
            let escape = secret.parent().unwrap().join("escape.txt");
            assert_eq!(
                raw_openat(&escape.to_string_lossy(), libc::O_WRONLY | libc::O_CREAT),
                Err(libc::EACCES)
            );
            // Named kernel boundary (spec 08 §2.3): Landlock does not hook
            // getattr, so direct stat metadata of a denied path is NOT
            // mediated; only content/exec/network are. The cooperative
            // preload layer still denies stat for interposed calls.
            assert!(
                raw_stat(&secret_s).is_ok(),
                "named boundary pinned: Landlock does not mediate direct stat/getattr"
            );

            // Direct exec of a denied path is refused EACCES; a granted
            // executable runs (via a grandchild so this process survives).
            let empty_envp: [*const libc::c_char; 1] = [std::ptr::null()];
            let pid = unsafe { libc::fork() };
            assert!(pid >= 0);
            if pid == 0 {
                let path =
                    std::ffi::CString::new(denied_exec.to_string_lossy().as_bytes()).unwrap();
                let argv = [path.as_ptr(), std::ptr::null()];
                unsafe {
                    let r = libc::syscall(
                        libc::SYS_execve,
                        path.as_ptr(),
                        argv.as_ptr(),
                        empty_envp.as_ptr(),
                    ) as i32;
                    let err = if r < 0 {
                        std::io::Error::last_os_error()
                            .raw_os_error()
                            .unwrap_or(libc::EIO)
                    } else {
                        0
                    };
                    libc::_exit(if err == libc::EACCES { 42 } else { 126 });
                }
            }
            let mut status = 0;
            unsafe { libc::waitpid(pid, &mut status, 0) };
            assert!(
                libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 42,
                "the denied executable must be refused EACCES (status {status:#x})"
            );

            let pid = unsafe { libc::fork() };
            assert!(pid >= 0);
            if pid == 0 {
                let path =
                    std::ffi::CString::new(allowed_exec.to_string_lossy().as_bytes()).unwrap();
                let argv = [path.as_ptr(), std::ptr::null()];
                unsafe {
                    libc::syscall(
                        libc::SYS_execve,
                        path.as_ptr(),
                        argv.as_ptr(),
                        empty_envp.as_ptr(),
                    );
                    libc::_exit(126);
                }
            }
            let mut status = 0;
            unsafe { libc::waitpid(pid, &mut status, 0) };
            assert!(
                libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
                "the granted executable must run (status {status:#x})"
            );

            // Network: the granted port connects (listeners are held by the
            // parent test process); another port is refused by Landlock.
            raw_connect(port, true).expect("the port-pinned grant must connect");
            assert!(
                matches!(raw_connect(denied_port, false), Err(e) if e == libc::EACCES || e == libc::EPERM),
                "an ungranted TCP port must be refused"
            );

            // Namespace creation is denied by seccomp (EPERM).
            let r = unsafe { libc::syscall(libc::SYS_unshare, CLONE_NEWUSER_TEST) } as i32;
            assert_eq!(r, -1);
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::EPERM)
            );
        }

        const CLONE_NEWUSER_TEST: u32 = 0x1000_0000;

        fn run_child(envs: &[(&str, String)]) -> std::process::Output {
            let exe = std::env::current_exe().unwrap();
            let mut cmd = std::process::Command::new(exe);
            cmd.arg(PROBE_TEST).arg("--exact").arg("--nocapture");
            cmd.env(CHILD_ENV, "1");
            for (k, v) in envs {
                cmd.env(k, v);
            }
            cmd.output().expect("spawn probe child")
        }

        #[test]
        fn linux_kernel_arm_denies_direct_syscall_probes_and_honors_grants() {
            use std::os::unix::fs::PermissionsExt;
            let dir = temp_dir("probe");
            let work = dir.join("work");
            std::fs::create_dir_all(&work).unwrap();
            let secret = dir.join("secret.txt");
            std::fs::write(&secret, b"SECRET").unwrap();
            let denied_exec = dir.join("denied-exec");
            let allowed_exec = work.join("allowed-exec");
            let true_bin = ["/bin/true", "/usr/bin/true"]
                .iter()
                .map(Path::new)
                .find(|p| p.is_file());
            match true_bin {
                Some(bin) => {
                    std::fs::copy(bin, &denied_exec).unwrap();
                    std::fs::copy(bin, &allowed_exec).unwrap();
                }
                None => {
                    for p in [&denied_exec, &allowed_exec] {
                        std::fs::write(p, b"#!/bin/sh\nexit 0\n").unwrap();
                    }
                }
            }
            for p in [&denied_exec, &allowed_exec] {
                std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            let granted = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let denied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = granted.local_addr().unwrap().port();
            let denied_port = denied.local_addr().unwrap().port();
            let out = run_child(&[
                (WORK_ENV, work.display().to_string()),
                (SECRET_ENV, secret.display().to_string()),
                (DENIED_EXEC_ENV, denied_exec.display().to_string()),
                (ALLOWED_EXEC_ENV, allowed_exec.display().to_string()),
                (PORT_ENV, port.to_string()),
                (DENIED_PORT_ENV, denied_port.to_string()),
            ]);
            if !out.status.success() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let stderr = String::from_utf8_lossy(&out.stderr);
                // A host kernel without Landlock ABI>=3/4 is the named
                // refusal — surface it loudly, never as a silent pass.
                if stderr.contains("refusing to silently downgrade") {
                    eprintln!(
                        "SKIP (named): this Linux host cannot arm the hardened tier:\n{stderr}"
                    );
                    return;
                }
                panic!("probe child failed:\nstdout:\n{stdout}\nstderr:\n{stderr}");
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
