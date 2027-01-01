//! The network-namespace egress tier (spec 08 §2.5, tebako#1464).
//!
//! The `netns:` axis (`none` | `loopback`) is the kernel-enforced egress
//! arm: the runtime driver moves the run into a FRESH network namespace
//! before the interpreter handoff, so the configuration the payload
//! inherits has no interface but, at most, loopback:
//!
//! - `netns: none` — nothing is brought up: the namespace has no usable
//!   interface (a `connect` fails `ENETUNREACH` — even a static binary
//!   that bypasses every interposition);
//! - `netns: loopback` — `lo` is brought up: local IPC over `127.0.0.1`
//!   works (a local helper server, a proxy), no external egress exists.
//!
//! The axis is a MECHANISM, orthogonal to the `airgap` policy (which
//! denies sockets in the payload's view, cooperatively and — under
//! `hardened` — through seccomp). Both may compose: airgap says what the
//! payload may ask for, `netns` removes what the kernel will carry.
//!
//! Linux arm (the only arm): `unshare(CLONE_NEWNET)` when the process
//! already holds CAP_SYS_ADMIN (root, a container), else
//! `unshare(CLONE_NEWUSER | CLONE_NEWNET)` followed by the uid/gid maps
//! (`0 <euid> 1`, setgroups denied) — the unprivileged model every
//! current distribution allows. The new user namespace maps the SAME
//! uid, so host file access is unchanged; its only additional capability
//! is CAP_NET_ADMIN inside the fresh namespace, which is what brings `lo`
//! up. Every step that the kernel refuses is a named error (exit 73):
//! the run is never silently placed back on the host network.
//!
//! macOS and Windows have no network-namespace machinery: a `netns:`
//! declaration there is a named refusal (exit 73) — the honest answer
//! (the `allowlist` mechanism of the issue's sketch is the existing
//! `network:` grant axis, whose kernel arm is the Landlock port rules of
//! §2.3).
//!
//! The inheritance rule: the arming boot exports `TEBAKO_NETNS=<mode>`.
//! A descendant driver boot honors the inherited mode and arms only a
//! TIGHTER one (`none` is tighter than `loopback`) — an isolated
//! namespace is never loosened by a descendant (a fresh `loopback`
//! namespace under a `none` parent would re-grant loopback).

#![cfg_attr(target_os = "linux", allow(unsafe_code))]
// The portable plan/refusal helpers are exercised by the tests on every
// host; the Linux arm calls them at boot. A non-Linux build keeps them
// compiled for the tests, so silence the dead-code lint there.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use tfs::policy::NetnsIsolation;

/// The inheritance marker exported once the boot armed the tier
/// (`none` | `loopback`).
pub(crate) const MARKER_VAR: &str = "TEBAKO_NETNS";

/// The uid/gid map line for the new user namespace: `0 <id> 1`.
pub(crate) fn id_map_line(id: u32) -> String {
    format!("0 {id} 1\n")
}

/// The isolation the run must be in, given the inherited marker and the
/// declared mode: the tighter of the two, and whether it must be armed
/// (armed only when the declaration is tighter than what is inherited —
/// a descendant never re-enters a fresh namespace it already sits in).
pub(crate) fn plan(
    declared: Option<NetnsIsolation>,
    inherited: Option<&str>,
) -> Option<NetnsIsolation> {
    let inherited = match inherited {
        Some("none") => Some(NetnsIsolation::None),
        Some("loopback") => Some(NetnsIsolation::Loopback),
        _ => None,
    };
    let wanted = match (declared, inherited) {
        (Some(a), Some(b)) => Some(tighter(a, b)),
        (a, b) => a.or(b),
    }?;
    // Arm only when the wanted mode is stricter than (or nothing is
    // inherited from) the current namespace.
    match inherited {
        Some(h) if h == wanted || wanted == NetnsIsolation::Loopback => None,
        _ => Some(wanted),
    }
}

fn tighter(a: NetnsIsolation, b: NetnsIsolation) -> NetnsIsolation {
    match (a, b) {
        (NetnsIsolation::None, _) | (_, NetnsIsolation::None) => NetnsIsolation::None,
        _ => NetnsIsolation::Loopback,
    }
}

/// Arm the network-namespace tier for a boot. `None` = nothing to do
/// (no declaration, or the inherited namespace is already at least as
/// isolated). Named errors ride the jail family (exit 73).
pub(crate) fn apply(
    declared: Option<NetnsIsolation>,
    env: &dyn crate::driver::Env,
) -> Result<(), String> {
    let inherited = env.var(MARKER_VAR);
    let Some(mode) = plan(declared, inherited.as_deref()) else {
        // Keep the marker flowing to descendants when one is inherited.
        if let Some(marker) = inherited {
            env.set_var(MARKER_VAR, &marker);
        }
        return Ok(());
    };
    imp::arm(mode)?;
    env.set_var(MARKER_VAR, mode.as_str());
    Ok(())
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use std::ffi::CString;

    const CLONE_NEWNET: libc::c_int = libc::CLONE_NEWNET as libc::c_int;
    const CLONE_NEWUSER: libc::c_int = libc::CLONE_NEWUSER as libc::c_int;

    const SIOCGIFFLAGS: libc::c_ulong = 0x8913;
    const SIOCSIFFLAGS: libc::c_ulong = 0x8914;
    const IFF_UP: libc::c_short = 0x1;

    pub(super) fn arm(mode: NetnsIsolation) -> Result<(), String> {
        // Root (or a container's own namespace) needs no user namespace.
        let direct = unsafe { libc::unshare(CLONE_NEWNET) };
        if direct != 0 {
            let e = std::io::Error::last_os_error();
            if e.raw_os_error() != Some(libc::EPERM) {
                return Err(format!(
                    "netns: unshare(CLONE_NEWNET) failed: {e} — refusing to run on the host network under a netns declaration (spec 08 §2.5)"
                ));
            }
            // The unprivileged model: a user namespace owning the fresh
            // network namespace, with the SAME uid mapped (host file
            // access unchanged).
            let r = unsafe { libc::unshare(CLONE_NEWUSER | CLONE_NEWNET) };
            if r != 0 {
                let e = std::io::Error::last_os_error();
                return Err(format!(
                    "netns: unshare(CLONE_NEWUSER|CLONE_NEWNET) failed: {e} — the network-namespace tier needs either CAP_SYS_ADMIN or unprivileged user namespaces (the boot may already be multithreaded, which CLONE_NEWUSER refuses); refusing to run on the host network (spec 08 §2.5)"
                ));
            }
            let uid = unsafe { libc::getuid() };
            let gid = unsafe { libc::getgid() };
            write_proc("setgroups", "deny\n")?;
            write_proc("uid_map", &id_map_line(uid))?;
            write_proc("gid_map", &id_map_line(gid))?;
        }
        if mode == NetnsIsolation::Loopback {
            bring_loopback_up()?;
        }
        Ok(())
    }

    fn write_proc(name: &str, content: &str) -> Result<(), String> {
        let path = format!("/proc/self/{name}");
        std::fs::write(&path, content).map_err(|e| {
            format!(
                "netns: cannot write {path} = {content:?}: {e} — the user-namespace map of the fresh network namespace could not be installed; refusing (spec 08 §2.5)"
            )
        })
    }

    /// Bring `lo` up inside the fresh namespace (the namespace's only
    /// possible interface): an AF_INET datagram socket + `SIOCSIFFLAGS`.
    fn bring_loopback_up() -> Result<(), String> {
        #[repr(C)]
        struct IfReq {
            name: [u8; 16],
            flags: libc::c_short,
            pad: [u8; 22],
        }
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0) };
        if fd < 0 {
            let e = std::io::Error::last_os_error();
            return Err(format!(
                "netns: cannot open the control socket to bring loopback up: {e} — refusing rather than leaving `netns: loopback` with no interface (spec 08 §2.5)"
            ));
        }
        let mut req = IfReq {
            name: [0u8; 16],
            flags: 0,
            pad: [0u8; 22],
        };
        req.name[..2].copy_from_slice(b"lo");
        let get = unsafe { libc::ioctl(fd, SIOCGIFFLAGS as _, &mut req) };
        if get != 0 {
            let e = std::io::Error::last_os_error();
            let _ = unsafe { libc::close(fd) };
            return Err(format!(
                "netns: ioctl(SIOCGIFFLAGS, lo) failed: {e} — cannot bring loopback up (spec 08 §2.5)"
            ));
        }
        req.flags |= IFF_UP;
        let set = unsafe { libc::ioctl(fd, SIOCSIFFLAGS as _, &req) };
        let e = std::io::Error::last_os_error();
        let _ = unsafe { libc::close(fd) };
        if set != 0 {
            return Err(format!(
                "netns: ioctl(SIOCSIFFLAGS, lo up) failed: {e} — cannot bring loopback up (spec 08 §2.5)"
            ));
        }
        let _ = CString::new("lo");
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::*;

    pub(super) fn arm(mode: NetnsIsolation) -> Result<(), String> {
        Err(format!(
            "netns: isolation '{}' is unavailable on this platform: network namespaces are Linux-only (spec 08 §2.5); refusing rather than running on the host network under a netns declaration",
            mode.as_str()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_declared_and_nothing_inherited_arms_nothing() {
        assert_eq!(plan(None, None), None);
    }

    #[test]
    fn a_declaration_without_an_inherited_marker_arms() {
        assert_eq!(
            plan(Some(NetnsIsolation::None), None),
            Some(NetnsIsolation::None)
        );
        assert_eq!(
            plan(Some(NetnsIsolation::Loopback), None),
            Some(NetnsIsolation::Loopback)
        );
    }

    #[test]
    fn an_inherited_namespace_is_never_loosened() {
        // A `none` parent under a loopback declaration stays `none`.
        assert_eq!(plan(Some(NetnsIsolation::Loopback), Some("none")), None);
        assert_eq!(plan(Some(NetnsIsolation::None), Some("none")), None);
        assert_eq!(plan(None, Some("none")), None);
        // A `loopback` parent tightens to `none` when the child asks.
        assert_eq!(
            plan(Some(NetnsIsolation::None), Some("loopback")),
            Some(NetnsIsolation::None)
        );
        assert_eq!(plan(Some(NetnsIsolation::Loopback), Some("loopback")), None);
        assert_eq!(plan(None, Some("loopback")), None);
    }

    #[test]
    fn the_id_map_maps_the_same_uid_to_zero_inside_the_namespace() {
        assert_eq!(id_map_line(501), "0 501 1\n");
        assert_eq!(id_map_line(0), "0 0 1\n");
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn arming_on_a_platform_without_network_namespaces_is_a_named_refusal() {
        let e = imp::arm(NetnsIsolation::None).unwrap_err();
        assert!(e.contains("netns: isolation 'none' is unavailable"), "{e}");
        assert!(e.contains("Linux-only"), "{e}");
    }
}
