//! The cgroup v2 bounds tier (spec 08 §2.5, tebako#1464).
//!
//! The `hardened=strict` profile adds the KERNEL-ENFORCED consumption
//! bounds to the §2.2 rlimit arm: the driver creates a child cgroup
//! under the delegated cgroup v2 directory it runs in, writes the limit
//! files (`memory.max`, `memory.swap.max`, `memory.oom.group`, `cpu.max`,
//! `pids.max`), places itself in it — so the interpreter and every
//! descendant it spawns are in the cgroup by construction — and forks a
//! reaper that records the limit verdict in the audit journal and removes
//! the cgroup when the root exits.
//!
//! The mapping (spec 08 §2.5's table):
//!
//! - `memory` → `memory.max` (+ `memory.swap.max=0` so the bound is the
//!   whole footprint, + `memory.oom.group=1` so the OOM killer takes the
//!   whole tree): a memory hog is OOM-killed by the kernel — SIGKILL,
//!   exit 137, journaled `bound=memory ... cause=cgroup-oom`;
//! - `processes` → `pids.max`: a fork bomb's fork fails `EAGAIN` at the
//!   ceiling — the PER-TREE bound POSIX userland lacks (`RLIMIT_NPROC`
//!   is per-real-uid) — journaled `bound=processes ... cause=cgroup-pids`;
//! - `cpu_max` → `cpu.max`: the CPU-RATE ceiling (quota per 100 ms
//!   period) — throttling, not death: a throttled payload is still
//!   running, so no limit-hit journal event exists for this bound.
//!
//! `cpu_seconds` and `wall_seconds` are NOT cgroup-expressible (cgroup v2
//! has no cumulative CPU-time ceiling and no wall clock): they keep the
//! §2.2 rlimit/watchdog arm.
//!
//! Every step is fail-closed with a named message (the boot returns the
//! jail exit code 73): no cgroup v2 mount, no delegated directory, a
//! missing controller, a `cgroup.procs` write the kernel refuses — the
//! run is refused rather than run unbounded. Never a silent downgrade to
//! the rlimit-only arm.

#![cfg_attr(target_os = "linux", allow(unsafe_code))]
// The portable plan/refusal helpers are exercised by the tests on every
// host; the Linux arm calls them at boot. A non-Linux build keeps them
// compiled for the tests, so silence the dead-code lint there.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::path::{Path, PathBuf};

use tfs::policy::ResourceBounds;

/// The delegated-root override (`TEBAKO_CGROUP_ROOT`): an operator/test
/// seam naming the cgroup v2 directory the run may create a child cgroup
/// in. Absent, the root is derived from `/proc/self/cgroup` under
/// `/sys/fs/cgroup` (the standard cgroup v2 delegation model).
pub(crate) const ROOT_VAR: &str = "TEBAKO_CGROUP_ROOT";

/// Exported once the boot placed itself in a tebako cgroup: the child
/// cgroup's path. A descendant driver boot reads it and honors the
/// inherited cgroup (the bound holds across the whole tree; a nested
/// child cgroup would only duplicate it).
pub(crate) const MARKER_VAR: &str = "TEBAKO_CGROUP";

/// The event name of the reaper's audit-journal line (the §2.2 resource
/// axis's violation record — one event name across the arms).
#[cfg(any(target_os = "linux", test))]
const JAIL_RESOURCE_EVENT: &str = "jail-resource";

/// The cgroup v2 `cpu.max` period, microseconds (the kernel's default).
const PERIOD_US: u64 = 100_000;

/// The cgroup v2 mount point (the unified hierarchy).
const DEFAULT_ROOT: &str = "/sys/fs/cgroup";

/// One limit file the plan writes: `(name, content)`.
pub(crate) type LimitFile = (&'static str, String);

/// The plan for one run's child cgroup: the directory name and the limit
/// files to write into it, in write order. Pure — built identically on
/// every host so the mapping is testable without a Linux runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CgroupPlan {
    /// The child cgroup's directory name (`tebako-<pid>`).
    pub dir: String,
    /// The control files written into the child cgroup.
    pub files: Vec<LimitFile>,
}

/// The `cpu.max` quota in microseconds for a per-mille-of-a-core bound:
/// one full core (1000) is the whole `PERIOD_US` period.
pub(crate) fn cpu_quota_us(millis: u64) -> u64 {
    millis.saturating_mul(PERIOD_US / 1000)
}

/// Map the declared bounds to a cgroup plan. `None` when no
/// cgroup-expressible bound is declared (a run with only `cpu_seconds` /
/// `wall_seconds` — or no bounds at all — creates no cgroup).
pub(crate) fn plan(bounds: &ResourceBounds, pid: u32) -> Option<CgroupPlan> {
    let mut files: Vec<LimitFile> = Vec::new();
    if let Some(v) = bounds.memory_bytes {
        files.push(("memory.max", v.to_string()));
        // The declared memory bound is the WHOLE footprint: swap capped
        // at zero, or the kernel pages the hog out instead of killing it.
        files.push(("memory.swap.max", "0".to_string()));
        // The OOM killer takes the whole tree, never one innocent
        // sibling (the §2.2 die-with-root closure's cgroup spelling).
        files.push(("memory.oom.group", "1".to_string()));
    }
    if let Some(v) = bounds.cpu_max_millis {
        files.push(("cpu.max", format!("{} {}", cpu_quota_us(v), PERIOD_US)));
    }
    if let Some(v) = bounds.processes {
        files.push(("pids.max", v.to_string()));
    }
    if files.is_empty() {
        return None;
    }
    Some(CgroupPlan {
        dir: format!("tebako-{pid}"),
        files,
    })
}

/// The controllers the plan needs enabled (MECE with [`plan`]'s files).
pub(crate) fn controllers_needed(bounds: &ResourceBounds) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    if bounds.memory_bytes.is_some() {
        out.push("memory");
    }
    if bounds.cpu_max_millis.is_some() {
        out.push("cpu");
    }
    if bounds.processes.is_some() {
        out.push("pids");
    }
    out
}

/// The controllers a `cgroup.controllers` file offers, as a token list.
pub(crate) fn parse_controllers(text: &str) -> Vec<&str> {
    text.split_whitespace().collect()
}

/// The needed controllers the available set does NOT offer.
pub(crate) fn missing_controllers<'a>(available: &str, needed: &[&'a str]) -> Vec<&'a str> {
    let have = parse_controllers(available);
    needed
        .iter()
        .copied()
        .filter(|c| !have.contains(c))
        .collect()
}

/// The `cgroup.subtree_control` line enabling the needed controllers.
pub(crate) fn subtree_control_line(controllers: &[&str]) -> String {
    controllers
        .iter()
        .map(|c| format!("+{c}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Parse `/proc/self/cgroup` and return this process's cgroup v2 path (the
/// `0::<path>` line). `None` when the file carries no cgroup v2 line
/// (cgroup v1 or a hybrid mount) — the caller refuses by name.
pub(crate) fn parse_self_cgroup(text: &str) -> Option<String> {
    for line in text.lines() {
        if let Some(path) = line.strip_prefix("0::") {
            let path = path.trim();
            if path.starts_with('/') {
                return Some(path.to_string());
            }
        }
    }
    None
}

/// The delegated cgroup v2 root this run may create a child cgroup in:
/// `TEBAKO_CGROUP_ROOT` when set, else `/sys/fs/cgroup` + this process's
/// own cgroup path.
pub(crate) fn resolve_root(
    override_root: Option<&str>,
    self_cgroup_text: &str,
) -> Result<PathBuf, String> {
    if let Some(dir) = override_root.map(str::trim).filter(|d| !d.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    let path = parse_self_cgroup(self_cgroup_text).ok_or_else(|| {
        "the cgroup v2 bounds tier (hardened=strict) is unavailable: /proc/self/cgroup carries no cgroup v2 (unified, `0::`) line — this host is not running the cgroup v2 hierarchy; refusing to arm a bound that cannot hold"
            .to_string()
    })?;
    let base = PathBuf::from(DEFAULT_ROOT);
    Ok(if path == "/" {
        base
    } else {
        base.join(path.trim_start_matches('/'))
    })
}

/// Validate a candidate delegated root: it must be a cgroup v2 directory
/// (`cgroup.controllers` readable) whose controller set covers the
/// needed ones. Returns the available controller line for the caller's
/// subtree-control write; a named refusal otherwise.
pub(crate) fn check_delegated_root(base: &Path, needed: &[&str]) -> Result<String, String> {
    let controllers_path = base.join("cgroup.controllers");
    let available = std::fs::read_to_string(&controllers_path).map_err(|e| {
        format!(
            "the cgroup v2 bounds tier (hardened=strict) is unavailable: {} is not a readable cgroup v2 directory ({e}) — delegate a cgroup v2 directory to this user (systemd: Delegate=yes on the unit or User= in user@.service, or point TEBAKO_CGROUP_ROOT at one); refusing to arm a bound that cannot hold",
            base.display()
        )
    })?;
    let missing = missing_controllers(&available, needed);
    if !missing.is_empty() {
        return Err(format!(
            "the cgroup v2 bounds tier (hardened=strict) is unavailable: {} offers controllers [{}], missing [{}] — enable the controllers in the parent's cgroup.subtree_control (delegation); refusing to arm a bound that cannot hold",
            base.display(),
            parse_controllers(&available).join(" "),
            missing.join(" "),
        ));
    }
    Ok(available)
}

/// Create the child cgroup directory under `base` and write the plan's
/// limit files into it. The filesystem half only (mkdir + file writes —
/// cgroupfs answers the same syscalls a temp directory does, so the
/// sequence is exercised by the portable tests). Returns the child path.
pub(crate) fn write_tree(base: &Path, plan: &CgroupPlan) -> Result<PathBuf, String> {
    let dir = base.join(&plan.dir);
    std::fs::create_dir(&dir).map_err(|e| {
        format!(
            "cgroup: cannot create the child cgroup {}: {e} — refusing to arm a bound that cannot hold",
            dir.display()
        )
    })?;
    for (name, content) in &plan.files {
        let path = dir.join(name);
        std::fs::write(&path, content).map_err(|e| {
            format!(
                "cgroup: cannot write {} = {content:?}: {e} — refusing to arm a bound that cannot hold",
                path.display()
            )
        })?;
    }
    Ok(dir)
}

/// Arm the cgroup tier for a boot. Called under `hardened=strict`; a run
/// with no cgroup-expressible bound is a no-op. `source` is the jail's
/// audit source label for the reaper's journal line. Named errors ride
/// the jail family (exit 73).
pub(crate) fn apply(
    bounds: &ResourceBounds,
    source: &str,
    env: &dyn crate::driver::Env,
) -> Result<(), String> {
    imp::apply(bounds, source, env)
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::*;
    use crate::driver::Env;

    /// A non-Linux host has no cgroup v2: a declared cgroup-expressible
    /// bound under the strict profile is refused by name (the strict
    /// profile itself is also refused by `hardened::apply` — either way
    /// the boot never pretends the bound holds).
    pub(super) fn apply(
        bounds: &ResourceBounds,
        _source: &str,
        _env: &dyn Env,
    ) -> Result<(), String> {
        if plan(bounds, 0).is_none() {
            return Ok(());
        }
        Err(format!(
            "the cgroup v2 bounds tier (hardened=strict) is Linux-only: this platform has no cgroup v2 to place the run's {} bound in — refusing rather than declaring a bound that cannot hold (spec 08 §2.5)",
            controllers_needed(bounds).join("/")
        ))
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use tfs::policy::ResourceBounds;

    use super::{
        check_delegated_root, controllers_needed, plan, resolve_root, subtree_control_line,
        write_tree, JAIL_RESOURCE_EVENT, MARKER_VAR, ROOT_VAR,
    };
    use crate::driver::Env;

    /// Arm the cgroup tier (see the module docs). The reaper is forked
    /// BEFORE the process moves itself into the child cgroup, so the
    /// reaper stays in the parent cgroup and survives the root's exit to
    /// write the journal line and remove the cgroup.
    pub(super) fn apply(
        bounds: &ResourceBounds,
        source: &str,
        env: &dyn Env,
    ) -> Result<(), String> {
        let Some(plan) = plan(bounds, std::process::id()) else {
            return Ok(());
        };
        // An inherited cgroup covers this subtree already (the ancestor
        // boot armed it): honor it, never nest a second cgroup.
        if let Some(dir) = env.var(MARKER_VAR).filter(|d| !d.is_empty()) {
            env.set_var(MARKER_VAR, &dir);
            return Ok(());
        }
        let self_cgroup = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
        let base = resolve_root(env.var(ROOT_VAR).as_deref(), &self_cgroup)?;
        let needed = controllers_needed(bounds);
        check_delegated_root(&base, &needed)?;
        let enable = subtree_control_line(&needed);
        std::fs::write(base.join("cgroup.subtree_control"), &enable).map_err(|e| {
            format!(
                "cgroup: cannot enable [{enable}] in {}: {e} — the delegated cgroup must have no processes of its own (systemd Delegate=yes); refusing to arm a bound that cannot hold",
                base.join("cgroup.subtree_control").display()
            )
        })?;
        let dir = write_tree(&base, &plan)?;
        arm_reaper(&dir, bounds, source)?;
        std::fs::write(dir.join("cgroup.procs"), format!("{}\n", std::process::id()))
            .map_err(|e| {
                format!(
                    "cgroup: cannot place this process in {}: {e} — refusing to arm a bound that cannot hold",
                    dir.join("cgroup.procs").display()
                )
            })?;
        let dir_str = dir.to_string_lossy().into_owned();
        env.set_var(MARKER_VAR, &dir_str);
        Ok(())
    }

    /// Fork the reaper: a post-fork child that touches ONLY
    /// async-signal-safe libc entries (the §2.2 fork discipline), waits
    /// for the root's exit, journals the cgroup's limit verdict and
    /// removes the cgroup. Every path and message is rendered BEFORE the
    /// fork — nothing allocates or locks on the child side.
    fn arm_reaper(dir: &Path, bounds: &ResourceBounds, source: &str) -> Result<(), String> {
        let cstr = |p: &Path| -> Result<CString, String> {
            CString::new(p.as_os_str().as_bytes())
                .map_err(|_| format!("cgroup: path {p:?} carries an interior NUL"))
        };
        let dir_c = cstr(dir)?;
        let events_memory = cstr(&dir.join("memory.events"))?;
        let events_pids = cstr(&dir.join("pids.events"))?;
        let kill_c = cstr(&dir.join("cgroup.kill"))?;
        let journal_c = tfs::journal::journal_file().and_then(|p| cstr(&p).ok());
        let memory_msg = format!(
            " event={JAIL_RESOURCE_EVENT} bound=memory value={} op=kill cause=cgroup-oom source={source}\n",
            bounds.memory_bytes.unwrap_or(0)
        );
        let pids_msg = format!(
            " event={JAIL_RESOURCE_EVENT} bound=processes value={} op=refuse cause=cgroup-pids source={source}\n",
            bounds.processes.unwrap_or(0)
        );
        let one = CString::new("1").unwrap();
        // SAFETY: fork(2) is the last call before the child's
        // async-signal-safe loop; every path/string is rendered above.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(format!(
                "cgroup: cannot fork the reaper that records the limit verdict and removes {}: {} — refusing to arm a bound that cannot hold",
                dir.display(),
                std::io::Error::last_os_error()
            ));
        }
        if pid > 0 {
            return Ok(());
        }
        // The reaper child: async-signal-safe calls only.
        let parent = unsafe { libc::getppid() };
        loop {
            let ts = libc::timespec {
                tv_sec: 0,
                tv_nsec: 100_000_000,
            };
            unsafe { libc::nanosleep(&ts, std::ptr::null_mut()) };
            if unsafe { libc::getppid() } != parent {
                break;
            }
        }
        // The root is gone: read the cgroup's own verdicts first.
        if let Some(journal) = &journal_c {
            let mut buf = [0u8; 256];
            if events_count_c(events_memory.as_ptr(), &mut buf, b"oom_kill") > 0 {
                write_event(journal, memory_msg.as_bytes());
            }
            if events_count_c(events_pids.as_ptr(), &mut buf, b"max") > 0 {
                write_event(journal, pids_msg.as_bytes());
            }
        }
        // Kill any survivor still inside the cgroup, then remove it.
        let _ = write_file_at(&kill_c, &one);
        let mut tries = 0;
        loop {
            let r = unsafe { libc::rmdir(dir_c.as_ptr()) };
            if r == 0 || tries >= 50 {
                break;
            }
            tries += 1;
            let ts = libc::timespec {
                tv_sec: 0,
                tv_nsec: 20_000_000,
            };
            unsafe { libc::nanosleep(&ts, std::ptr::null_mut()) };
        }
        unsafe { libc::_exit(0) }
    }

    /// Read `<key> <count>` from a cgroup events file through raw
    /// syscalls (post-fork safe: no allocation).
    fn events_count_c(path: *const libc::c_char, buf: &mut [u8; 256], key: &[u8]) -> u64 {
        let fd = unsafe { libc::open(path, libc::O_RDONLY | libc::O_CLOEXEC) };
        if fd < 0 {
            return 0;
        }
        let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len() - 1) };
        let _ = unsafe { libc::close(fd) };
        if n <= 0 {
            return 0;
        }
        let mut count = 0u64;
        let mut i = 0usize;
        let n = n as usize;
        while i < n {
            // Skip to the line's first token.
            while i < n && (buf[i] == b' ' || buf[i] == b'\t') {
                i += 1;
            }
            let start = i;
            while i < n && buf[i] != b' ' && buf[i] != b'\n' {
                i += 1;
            }
            let token = &buf[start..i];
            // The value token of the matching line.
            while i < n && buf[i] == b' ' {
                i += 1;
            }
            let vstart = i;
            while i < n && buf[i].is_ascii_digit() {
                i += 1;
            }
            let value = &buf[vstart..i];
            while i < n && buf[i] != b'\n' {
                i += 1;
            }
            i += 1;
            if token == key {
                for &d in value {
                    count = count.saturating_mul(10).saturating_add((d - b'0') as u64);
                }
                break;
            }
        }
        count
    }

    fn write_file_at(path: &CString, content: &CString) -> bool {
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC) };
        if fd < 0 {
            return false;
        }
        let bytes = content.as_bytes();
        let n = unsafe { libc::write(fd, bytes.as_ptr() as *const libc::c_void, bytes.len()) };
        let _ = unsafe { libc::close(fd) };
        n == bytes.len() as isize
    }

    /// Append one journal event: the current unix time, then the
    /// pre-rendered ` event=...` body. The timestamp renders into a
    /// stack buffer — no allocation on the post-fork side.
    fn write_event(journal: &CString, msg: &[u8]) {
        let fd = unsafe {
            libc::open(
                journal.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_APPEND | libc::O_CLOEXEC,
                0o644,
            )
        };
        if fd < 0 {
            return;
        }
        let now = unsafe { libc::time(std::ptr::null_mut()) } as u64;
        let mut stamp = [0u8; 24];
        let mut i = stamp.len();
        let mut v = now;
        if v == 0 {
            i -= 1;
            stamp[i] = b'0';
        }
        while v > 0 {
            i -= 1;
            stamp[i] = b'0' + (v % 10) as u8;
            v /= 10;
        }
        let _ = unsafe {
            libc::write(
                fd,
                stamp[i..].as_ptr() as *const libc::c_void,
                stamp.len() - i,
            )
        };
        let _ = unsafe { libc::write(fd, msg.as_ptr() as *const libc::c_void, msg.len()) };
        let _ = unsafe { libc::close(fd) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(mem: Option<u64>, cpu_millis: Option<u64>, procs: Option<u64>) -> ResourceBounds {
        ResourceBounds {
            cpu_seconds: None,
            cpu_max_millis: cpu_millis,
            memory_bytes: mem,
            processes: procs,
            wall_seconds: None,
        }
    }

    #[test]
    fn plan_is_none_without_a_cgroup_expressible_bound() {
        assert_eq!(plan(&bounds(None, None, None), 42), None);
        let mut only_time = bounds(None, None, None);
        only_time.cpu_seconds = Some(60);
        only_time.wall_seconds = Some(300);
        assert_eq!(
            plan(&only_time, 42),
            None,
            "cpu_seconds/wall are not cgroup-expressible"
        );
    }

    #[test]
    fn plan_maps_memory_to_max_swap_zero_and_oom_group() {
        let p = plan(&bounds(Some(268_435_456), None, None), 42).unwrap();
        assert_eq!(p.dir, "tebako-42");
        assert_eq!(
            p.files,
            vec![
                ("memory.max", "268435456".to_string()),
                ("memory.swap.max", "0".to_string()),
                ("memory.oom.group", "1".to_string()),
            ]
        );
    }

    #[test]
    fn plan_maps_cpu_max_to_cpu_max_quota_per_period() {
        let p = plan(&bounds(None, Some(1500), None), 7).unwrap();
        assert_eq!(p.files, vec![("cpu.max", "150000 100000".to_string())]);
        // 50% of a core = half the 100 ms period.
        assert_eq!(cpu_quota_us(500), 50_000);
        assert_eq!(cpu_quota_us(1000), 100_000);
    }

    #[test]
    fn plan_maps_processes_to_pids_max() {
        let p = plan(&bounds(None, None, Some(64)), 7).unwrap();
        assert_eq!(p.files, vec![("pids.max", "64".to_string())]);
    }

    #[test]
    fn controllers_needed_mirror_the_plan_files() {
        assert_eq!(
            controllers_needed(&bounds(Some(1), Some(1000), Some(4))),
            vec!["memory", "cpu", "pids"]
        );
        assert_eq!(
            controllers_needed(&bounds(None, None, Some(4))),
            vec!["pids"]
        );
        assert_eq!(
            controllers_needed(&bounds(None, None, None)),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn missing_controllers_names_what_the_delegation_lacks() {
        let avail = "cpuset cpu io memory pids\n";
        assert_eq!(
            missing_controllers(avail, &["memory", "pids"]),
            Vec::<&str>::new()
        );
        assert_eq!(
            missing_controllers(avail, &["memory", "cpu", "pids"]),
            Vec::<&str>::new()
        );
        let no_pids = "cpuset cpu io memory\n";
        assert_eq!(
            missing_controllers(no_pids, &["memory", "pids"]),
            vec!["pids"]
        );
        assert_eq!(subtree_control_line(&["memory", "pids"]), "+memory +pids");
    }

    #[test]
    fn parse_self_cgroup_requires_the_unified_line() {
        let v2 = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/run.scope\n";
        assert_eq!(
            parse_self_cgroup(v2).as_deref(),
            Some("/user.slice/user-1000.slice/user@1000.service/app.slice/run.scope")
        );
        assert_eq!(parse_self_cgroup("0::/\n").as_deref(), Some("/"));
        // A v1-only host has no `0::` line: named refusal at resolve.
        let v1 = "12:memory:/user.slice\n1:name=systemd:/init.scope\n";
        assert_eq!(parse_self_cgroup(v1), None);
    }

    #[test]
    fn resolve_root_derives_from_proc_self_cgroup_or_the_override() {
        let proc = "0::/user.slice/user-1000.slice/app.scope\n";
        assert_eq!(
            resolve_root(None, proc).unwrap(),
            PathBuf::from("/sys/fs/cgroup/user.slice/user-1000.slice/app.scope")
        );
        assert_eq!(
            resolve_root(None, "0::/\n").unwrap(),
            PathBuf::from("/sys/fs/cgroup")
        );
        assert_eq!(
            resolve_root(Some("/tmp/delegated"), proc).unwrap(),
            PathBuf::from("/tmp/delegated")
        );
        let e = resolve_root(None, "12:memory:/x\n").unwrap_err();
        assert!(e.contains("cgroup v2") && e.contains("0::"), "{e}");
    }

    #[test]
    fn check_delegated_root_refuses_a_non_cgroup_directory_by_name() {
        let tmp = std::env::temp_dir().join(format!("tebako-cgroup-refuse-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let e = check_delegated_root(&tmp, &["memory"]).unwrap_err();
        assert!(e.contains("not a readable cgroup v2 directory"), "{e}");
        assert!(e.contains("TEBAKO_CGROUP_ROOT"), "{e}");
        let _ = std::fs::remove_dir(&tmp);
    }

    #[test]
    fn check_delegated_root_refuses_missing_controllers_by_name() {
        let tmp = std::env::temp_dir().join(format!("tebako-cgroup-ctrl-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("cgroup.controllers"), "cpu io\n").unwrap();
        let e = check_delegated_root(&tmp, &["memory", "pids"]).unwrap_err();
        assert!(e.contains("missing [memory pids]"), "{e}");
        assert!(check_delegated_root(&tmp, &["cpu"]).is_ok());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn write_tree_writes_the_limits_at_the_expected_paths() {
        let tmp = std::env::temp_dir().join(format!("tebako-cgroup-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let p = plan(&bounds(Some(1_048_576), Some(500), Some(8)), 99).unwrap();
        let dir = write_tree(&tmp, &p).unwrap();
        assert_eq!(dir, tmp.join("tebako-99"));
        assert_eq!(
            std::fs::read_to_string(dir.join("memory.max")).unwrap(),
            "1048576"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("memory.swap.max")).unwrap(),
            "0"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("memory.oom.group")).unwrap(),
            "1"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("cpu.max")).unwrap(),
            "50000 100000"
        );
        assert_eq!(std::fs::read_to_string(dir.join("pids.max")).unwrap(), "8");
        // A second create of the same child is a named refusal (EEXIST).
        let e = write_tree(&tmp, &p).unwrap_err();
        assert!(e.contains("cannot create the child cgroup"), "{e}");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
