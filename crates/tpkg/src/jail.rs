//! The host-access jail model (spec 08 — jails): the single owner of the
//! authored policy shape shared by every surface.
//!
//! Two wire forms, one model:
//!
//! - **YAML** (manifests — the payload manifest's `capabilities.host`,
//!   spec 08 §4, and the package manifest's `jail:` block, spec 03 §6):
//!
//!   ```yaml
//!   default: open | deny          # open = today's behavior (cwd + writes pass through)
//!   mounts:
//!     - host: $HOME/sources
//!       mount: /work
//!       access: ro | rw
//!   network:                      # the outbound-peer grants (the network axis)
//!     - example.com               # any port
//!     - example.com:443           # one port
//!   resources:                    # the consumption bounds (spec 08 §2.2)
//!     cpu_seconds: 60             #   CPU ceiling, seconds
//!     memory: 256M                #   address-space ceiling, bytes (K/M/G suffix, 1024-based)
//!     processes: 64               #   process-count ceiling
//!     wall_seconds: 300           #   wall-clock ceiling, seconds (the driver's watchdog)
//!   hardened: kernel              # the kernel-hardened tier (spec 08 §2.3; requires default: deny)
//!   argument_files: auto-allowed  # the input file you hand the command is allowed even under deny
//!   ```
//!
//! - **env** (`TEBAKO_JAIL`, spec 08 §1 — the form the runtime driver and
//!   the preload shim consume): `open|deny` + `;host:mount:ro|rw` grants +
//!   `;net:host[:port]` outbound-peer grants +
//!   `;resources:k=v,k=v` consumption bounds +
//!   `;hardened[=true|false|kernel|off]` the kernel-hardened profile (§2.3) +
//!   `;@file` argument files, e.g. `deny;/home/u/src:/work:rw;@/home/u/in.csv;net:example.com:443;resources:wall_seconds=300;hardened`.
//!
//! This module is the AUTHORED model: it parses, validates, serializes and
//! composes policies; it never touches the filesystem for enforcement.
//! Binding (realpath canonicalization) and per-path gating live in the
//! engine (`tfs::policy`), which consumes the env form this module emits.
//! The grammar governs host filesystem CONTENT, so nothing here spells
//! the device-node exemption (spec 08 §1's deny-rule amendment,
//! tebako#1128 — the fixed device set always permitted read+write): it
//! is not authorable surface — no grammar, no opt-in — the engine's
//! verdict applies it to every policy this model emits.
//!
//! **Precedence (locked, spec 08 §2/§4):** the package's manifest REQUESTS
//! access (`capabilities.host` / the package `jail:` block); the user can
//! always TIGHTEN it (`tebako run --jail pkg`, `--mount src:/work:rw`,
//! `--no-host`) — user policy always wins, and it intersects, never
//! loosens: [`effective`] composes request ∩ tightening so the tighter
//! answer for every path survives (deny defaults win; each side's mount
//! grants are capped by the other side's allowance at the same prefix;
//! argument files union, `auto-allowed` honored when either side asks).
//!
//! Pure safe Rust; the only IO is reading a `--jail <file.yaml>` and
//! probing argv entries for the `auto-allowed` resolution.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::path::{Path, PathBuf};

/// A mount's grant bit (`access: ro | rw`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JailAccess {
    /// Read-only.
    Ro,
    /// Read-write.
    Rw,
}

impl JailAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            JailAccess::Ro => "ro",
            JailAccess::Rw => "rw",
        }
    }

    /// The tighter of two grants (ro caps rw).
    fn tighter(self, other: JailAccess) -> JailAccess {
        match (self, other) {
            (JailAccess::Ro, _) | (_, JailAccess::Ro) => JailAccess::Ro,
            _ => JailAccess::Rw,
        }
    }

    /// The looser of two grants (rw wins) — [`union`]'s merge: a child
    /// needing what EITHER side declares gets the wider grant.
    fn looser(self, other: JailAccess) -> JailAccess {
        match (self, other) {
            (JailAccess::Rw, _) | (_, JailAccess::Rw) => JailAccess::Rw,
            _ => JailAccess::Ro,
        }
    }
}

impl Serialize for JailAccess {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for JailAccess {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<JailAccess, D::Error> {
        let s = String::deserialize(d)?;
        match s.as_str() {
            "ro" => Ok(JailAccess::Ro),
            "rw" => Ok(JailAccess::Rw),
            other => Err(serde::de::Error::custom(format_args!(
                "jail mount access must be ro|rw, got {other:?}"
            ))),
        }
    }
}

/// The kernel-hardened jail profile (spec 08 §2.3, tebako#1349):
/// an ADDITIVE tier on top of the cooperative host policy. Absent means
/// today's preload/rlimit jail (the compatibility mode); selected, the
/// runtime driver arms the platform's kernel confinement before the
/// interpreter handoff (Linux: Landlock + seccomp-bpf + no_new_privs;
/// macOS Seatbelt / Windows AppContainer are named refusals until their
/// arms land — never a silent downgrade).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardenedProfile {
    /// `kernel` (the default profile; `hardened` / `hardened=true` are
    /// its shorthand spellings): Landlock + seccomp-bpf + no_new_privs.
    Kernel,
    /// `strict` (spec 08 §2.5, tebako#1464): the kernel profile PLUS the
    /// kernel bounds tier — cgroup v2 delegation carrying `memory.max`,
    /// `cpu.max` (the `cpu_max` bound) and `pids.max` — and the
    /// kill-process seccomp posture for the privileged/namespace syscall
    /// deny list (an attempt kills the process instead of returning
    /// EPERM). Requires the deny default like `kernel`.
    Strict,
}

impl HardenedProfile {
    /// The profile's canonical name (the env/YAML spelling).
    pub fn as_str(self) -> &'static str {
        match self {
            HardenedProfile::Kernel => "kernel",
            HardenedProfile::Strict => "strict",
        }
    }

    /// Ordering rank: a stricter profile dominates a looser one under
    /// composition (`intersect`/`union`) — a payload can never weaken a
    /// user's `strict` request down to `kernel`.
    pub fn rank(self) -> u8 {
        match self {
            HardenedProfile::Kernel => 1,
            HardenedProfile::Strict => 2,
        }
    }

    /// The stricter of two profiles (composition's domination rule).
    pub fn stricter(self, other: HardenedProfile) -> HardenedProfile {
        if self.rank() >= other.rank() {
            self
        } else {
            other
        }
    }

    /// Parse one hardened env token — `hardened` (bare shorthand) or
    /// `hardened=<value>`. `true`/`kernel` select the kernel profile;
    /// `false`/`off` explicitly select the cooperative compatibility
    /// mode (`Ok(None)`). Anything else is a named error.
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

/// The network-namespace isolation mode (spec 08 §2.5, tebako#1464):
/// the kernel-enforced egress arm. Absent = the host network namespace
/// (today's behavior). Selected, the runtime driver places the run in a
/// FRESH network namespace before the interpreter handoff:
///
/// - `none` — no usable interface at all (loopback down): even a static
///   binary that bypasses every interposition cannot reach a peer;
/// - `loopback` — loopback up, nothing else: local IPC over `127.0.0.1`
///   works (a local helper server, a proxy), no external egress.
///
/// The axis is a MECHANISM, orthogonal to the `airgap` policy (which
/// denies sockets in the payload's view): airgap says what the payload
/// may ask for, `netns` removes what the kernel will carry. Composing
/// `netns` with `net:` grants is a named error — an isolated namespace
/// has no route to any granted peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetnsIsolation {
    /// A fresh network namespace with no interface (loopback down).
    None,
    /// A fresh network namespace with loopback up and nothing else.
    Loopback,
}

impl NetnsIsolation {
    /// The canonical name (the YAML value and the env token's payload).
    pub fn as_str(self) -> &'static str {
        match self {
            NetnsIsolation::None => "none",
            NetnsIsolation::Loopback => "loopback",
        }
    }

    /// Parse the `netns=<value>` env token (`netns=none|loopback`).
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

    /// The tighter of two isolation modes (an isolated namespace cannot be
    /// loosened by the other side): `none` is tighter than `loopback`.
    fn tighter(self, other: NetnsIsolation) -> NetnsIsolation {
        match (self, other) {
            (NetnsIsolation::None, _) | (_, NetnsIsolation::None) => NetnsIsolation::None,
            _ => NetnsIsolation::Loopback,
        }
    }
}

impl Serialize for NetnsIsolation {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for NetnsIsolation {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<NetnsIsolation, D::Error> {
        let s = String::deserialize(d)?;
        match s.as_str() {
            "none" => Ok(NetnsIsolation::None),
            "loopback" => Ok(NetnsIsolation::Loopback),
            other => Err(serde::de::Error::custom(format_args!(
                "netns isolation must be none|loopback, got {other:?}"
            ))),
        }
    }
}

/// `hardened:` serde (spec 08 §2.3): accepts the boolean (`true` selects
/// the kernel profile, `false` the cooperative mode) and the profile name
/// (`kernel`; `off` reads as false). Serializes as the profile name.
mod hardened_mode {
    use serde::de::{self, Visitor};
    use serde::{Deserializer, Serializer};
    use std::fmt;

    use super::HardenedProfile;

    pub fn serialize<S: Serializer>(
        profile: &Option<HardenedProfile>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match profile {
            Some(p) => s.serialize_str(p.as_str()),
            None => s.serialize_none(),
        }
    }

    struct HardenedVisitor;

    impl<'de> Visitor<'de> for HardenedVisitor {
        type Value = Option<HardenedProfile>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("hardened profile true|false or profile name kernel|strict")
        }

        fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
            Ok(v.then_some(HardenedProfile::Kernel))
        }

        fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
            match v {
                "kernel" | "true" => Ok(Some(HardenedProfile::Kernel)),
                "strict" => Ok(Some(HardenedProfile::Strict)),
                "false" | "off" => Ok(None),
                other => Err(E::custom(format_args!(
                    "unknown hardened profile {other:?} (want true|false|kernel|strict)"
                ))),
            }
        }

        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }

        fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            d.deserialize_any(self)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<HardenedProfile>, D::Error> {
        d.deserialize_any(HardenedVisitor)
    }
}

/// `netns:` serde: the optional isolation mode as its canonical word.
mod netns_mode {
    use serde::{Deserialize, Deserializer, Serializer};

    use super::NetnsIsolation;

    pub fn serialize<S: Serializer>(
        mode: &Option<NetnsIsolation>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match mode {
            Some(m) => s.serialize_str(m.as_str()),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<NetnsIsolation>, D::Error> {
        let raw: Option<String> = Option::deserialize(d)?;
        match raw {
            None => Ok(None),
            Some(text) => match text.as_str() {
                "none" => Ok(Some(NetnsIsolation::None)),
                "loopback" => Ok(Some(NetnsIsolation::Loopback)),
                other => Err(serde::de::Error::custom(format_args!(
                    "netns isolation must be none|loopback, got {other:?}"
                ))),
            },
        }
    }
}

/// One host-mount grant (`{host, mount, access}`, docker `-v` semantics).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JailMount {
    /// Host directory the grant covers (prefix-matched on path-component
    /// boundaries; realpath-canonicalized at bind time by the engine).
    pub host: String,
    /// Virtual mount point the host dir is exposed at (must be absolute).
    pub mount: String,
    pub access: JailAccess,
}

/// One outbound-peer grant (spec 08 §1's `net:` directive — the network
/// axis): a DNS name or IPv4 literal, optionally pinned to one port. The
/// YAML spelling is the bare string (`"example.com"`, `"example.com:443"`);
/// the env spelling is the `net:` directive. The host is lowercased at
/// parse (DNS names are case-insensitive); an IPv6 literal is not
/// spellable in v1 (`:` is the port separator) — a v6 peer is grantable
/// by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetGrant {
    /// DNS name or IPv4 literal, lowercased.
    pub host: String,
    /// The one granted port; `None` = any port.
    pub port: Option<u16>,
}

impl NetGrant {
    /// Parse one YAML/env payload: `host` or `host:port`.
    pub fn parse(text: &str) -> Result<NetGrant, JailError> {
        let (host, port) = match text.rsplit_once(':') {
            Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
                let port: u16 = p.parse().ok().filter(|p| *p > 0).ok_or_else(|| {
                    JailError::Spec(format!("net grant port {p:?} is out of range"))
                })?;
                (h, Some(port))
            }
            Some((h, p)) if !h.contains(':') => {
                return Err(if p.is_empty() {
                    JailError::Spec(format!("empty port in net grant {text:?}"))
                } else {
                    JailError::Spec(format!("net grant port {p:?} is not a number"))
                });
            }
            Some(_) => {
                return Err(JailError::Spec(format!(
                    "net grant {text:?} carries too many separators (an IPv6 literal is not spellable — grant the name)"
                )));
            }
            None => (text, None),
        };
        if host.is_empty() {
            return Err(JailError::Spec(format!("empty host in net grant {text:?}")));
        }
        if host.bytes().any(|b| b == b';' || b == b':') {
            return Err(JailError::Spec(format!(
                "net grant host {host:?} carries a separator"
            )));
        }
        Ok(NetGrant {
            host: host.to_lowercase(),
            port,
        })
    }

    /// The env-grammar payload spelling (no `net:` prefix).
    pub fn to_spec(&self) -> String {
        match self.port {
            Some(p) => format!("{}:{p}", self.host),
            None => self.host.clone(),
        }
    }
}

impl Serialize for NetGrant {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_spec())
    }
}

impl<'de> Deserialize<'de> for NetGrant {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<NetGrant, D::Error> {
        let s = String::deserialize(d)?;
        NetGrant::parse(&s).map_err(serde::de::Error::custom)
    }
}

/// The resource axis (spec 08 §2.2 — bounded consumption): the five
/// consumption bounds a policy may declare, all optional. Absent entirely
/// = unbounded (today's behavior; bounding is opt-in like the jail).
///
/// - `cpu_seconds` — CPU-time ceiling (POSIX: `RLIMIT_CPU` → `SIGXCPU`).
/// - `cpu_max` — CPU-RATE ceiling, per-mille of one core (spec 08 §2.5's
///   cgroup tier: `cpu.max`); the authored spelling is a percentage of one
///   core (`cpu_max: 150%` = 1.5 cores). No rlimit counterpart — POSIX
///   userland has no rate primitive, so the bound is enforced by the
///   kernel tier only (a named refusal where the tier is unavailable).
/// - `memory_bytes` — address-space ceiling, always stored as bytes
///   (POSIX: `RLIMIT_AS`); the authored forms accept a 1024-based K/M/G
///   suffix.
/// - `processes` — process-count ceiling (POSIX: `RLIMIT_NPROC`, a
///   per-real-uid ceiling — spec 08 §2.2's honesty note).
/// - `wall_seconds` — wall-clock ceiling (the driver's watchdog).
///
/// The YAML block form is a mapping (`resources: {cpu_seconds: 60,
/// cpu_max: 150%, memory: 256M, processes: 64, wall_seconds: 300}`); the
/// env form is one directive of comma-separated assignments
/// (`resources:cpu_seconds=60,memory=256M`). The parse and the message set
/// mirror the engine's `tfs::policy::ResourceBounds` — one grammar, one
/// message set.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResourceBounds {
    /// CPU-time ceiling, seconds.
    pub cpu_seconds: Option<u64>,
    /// CPU-rate ceiling, per-mille of one core (1000 = one full core;
    /// 150% = 1500, 12.5% = 125).
    pub cpu_max_millis: Option<u64>,
    /// Address-space ceiling, bytes.
    pub memory_bytes: Option<u64>,
    /// Process-count ceiling.
    pub processes: Option<u64>,
    /// Wall-clock ceiling, seconds.
    pub wall_seconds: Option<u64>,
}

impl ResourceBounds {
    /// The zero value (unbounded).
    pub const EMPTY: ResourceBounds = ResourceBounds {
        cpu_seconds: None,
        cpu_max_millis: None,
        memory_bytes: None,
        processes: None,
        wall_seconds: None,
    };

    /// True when nothing is declared (unbounded — the axis is inert).
    pub fn is_empty(&self) -> bool {
        *self == ResourceBounds::EMPTY
    }

    /// Parse the env directive's payload (after the `resources:` prefix):
    /// comma-separated `key=value` assignments, any order, each key at
    /// most once. The message text mirrors `tfs::policy::ResourceBounds`
    /// token-for-token.
    pub fn parse(text: &str) -> Result<ResourceBounds, JailError> {
        if text.is_empty() {
            return Err(JailError::Spec("empty resources directive".to_string()));
        }
        let mut b = ResourceBounds::EMPTY;
        for pair in text.split(',') {
            let Some((key, value)) = pair.split_once('=') else {
                return Err(JailError::Spec(format!(
                    "resources assignment {pair:?} is not key=value"
                )));
            };
            let slot = match key {
                "cpu_seconds" => &mut b.cpu_seconds,
                "cpu_max" => &mut b.cpu_max_millis,
                "memory" => &mut b.memory_bytes,
                "processes" => &mut b.processes,
                "wall_seconds" => &mut b.wall_seconds,
                other => {
                    return Err(JailError::Spec(format!(
                        "unknown resources key {other:?} (want cpu_seconds|cpu_max|memory|processes|wall_seconds)"
                    )))
                }
            };
            if slot.is_some() {
                return Err(JailError::Spec(format!("duplicate resources key {key:?}")));
            }
            *slot = Some(match key {
                "memory" => parse_memory(value)?,
                "cpu_max" => parse_cpu_max(value)?,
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
            parts.push(format!("cpu_max={}", render_cpu_max(v)));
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

    /// The intersect composition (request ∩ user tightening, spec 08 §4):
    /// per key the TIGHTER bound wins; a key present on either side
    /// survives (neither side's silence loosens the other's bound).
    pub fn tighter(&self, other: &ResourceBounds) -> ResourceBounds {
        fn per_key(x: Option<u64>, y: Option<u64>) -> Option<u64> {
            match (x, y) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            }
        }
        ResourceBounds {
            cpu_seconds: per_key(self.cpu_seconds, other.cpu_seconds),
            cpu_max_millis: per_key(self.cpu_max_millis, other.cpu_max_millis),
            memory_bytes: per_key(self.memory_bytes, other.memory_bytes),
            processes: per_key(self.processes, other.processes),
            wall_seconds: per_key(self.wall_seconds, other.wall_seconds),
        }
    }

    /// The union composition (the spec 30 §4 spawn bridge, spec 08 §4):
    /// per key the LOOSER bound wins — the child must be able to do what
    /// EITHER side declared — still clamped downstream by the kernel's
    /// inherited hard limits and the inherited wall deadline.
    pub fn looser(&self, other: &ResourceBounds) -> ResourceBounds {
        fn per_key(x: Option<u64>, y: Option<u64>) -> Option<u64> {
            match (x, y) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            }
        }
        ResourceBounds {
            cpu_seconds: per_key(self.cpu_seconds, other.cpu_seconds),
            cpu_max_millis: per_key(self.cpu_max_millis, other.cpu_max_millis),
            memory_bytes: per_key(self.memory_bytes, other.memory_bytes),
            processes: per_key(self.processes, other.processes),
            wall_seconds: per_key(self.wall_seconds, other.wall_seconds),
        }
    }
}

/// The `cpu_max` value (spec 08 §2.5: the CPU-rate ceiling): a percentage
/// of one core — a decimal with at most ONE fractional digit (per-mille is
/// the resolution), the `%` REQUIRED (a bare number would be ambiguous
/// between percent and cores), 100% = one core. Stored per-mille of a
/// core (`150%` → 1500, `12.5%` → 125).
fn parse_cpu_max(text: &str) -> Result<u64, JailError> {
    let Some(body) = text.strip_suffix('%') else {
        return Err(JailError::Spec(format!(
            "resources key cpu_max value {text:?} must carry the percent sign (a percentage of one core, e.g. 150%)"
        )));
    };
    let (whole, frac) = match body.split_once('.') {
        Some((w, f)) => (w, f),
        None => (body, ""),
    };
    if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
        return Err(JailError::Spec(format!(
            "resources key cpu_max value {text:?} is not a percentage of one core"
        )));
    }
    if !frac.bytes().all(|b| b.is_ascii_digit()) {
        return Err(JailError::Spec(format!(
            "resources key cpu_max value {text:?} is not a percentage of one core"
        )));
    }
    if frac.len() > 1 {
        return Err(JailError::Spec(format!(
            "resources key cpu_max value {text:?} carries more than one fractional digit (per-mille is the resolution)"
        )));
    }
    let whole: u64 = whole.parse().map_err(|_| {
        JailError::Spec(format!(
            "resources key cpu_max value {text:?} is out of range"
        ))
    })?;
    // One percent is ten per-mille; the optional tenth of a percent is the
    // per-mille digit itself ("1.5%" → 15).
    let frac_digit: u64 = match frac.as_bytes().first() {
        Some(b) => (b - b'0') as u64,
        None => 0,
    };
    let total = whole
        .checked_mul(10)
        .and_then(|v| v.checked_add(frac_digit))
        .ok_or_else(|| {
            JailError::Spec(format!(
                "resources key cpu_max value {text:?} is out of range"
            ))
        })?;
    if total == 0 {
        return Err(JailError::Spec(
            "resources key cpu_max must be positive (got 0%)".to_string(),
        ));
    }
    Ok(total)
}

/// The canonical `cpu_max` spelling: per-mille back to a percentage of one
/// core (`1500` → `150%`, `125` → `12.5%`).
fn render_cpu_max(millis: u64) -> String {
    let whole = millis / 10;
    let frac = millis % 10;
    if frac == 0 {
        format!("{whole}%")
    } else {
        format!("{whole}.{frac}%")
    }
}

/// A positive decimal count for the non-memory keys (`0` is out of range;
/// a unit suffix is never spellable on them).
fn parse_resource_count(text: &str, key: &str) -> Result<u64, JailError> {
    if text.is_empty() {
        return Err(JailError::Spec(format!(
            "empty value for resources key {key}"
        )));
    }
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(JailError::Spec(format!(
            "resources key {key} value {text:?} is not a number"
        )));
    }
    let v: u64 = text.parse().map_err(|_| {
        JailError::Spec(format!(
            "resources key {key} value {text:?} is out of range"
        ))
    })?;
    if v == 0 {
        return Err(JailError::Spec(format!(
            "resources key {key} must be positive (got 0)"
        )));
    }
    Ok(v)
}

/// The memory value: decimal bytes with an optional 1024-based suffix —
/// `K`/`M`/`G`, case-insensitive, an optional trailing `B` (so `256M` and
/// `256MB` are the same bound). A bare integer is bytes.
fn parse_memory(text: &str) -> Result<u64, JailError> {
    if text.is_empty() {
        return Err(JailError::Spec(
            "empty value for resources key memory".to_string(),
        ));
    }
    let digits_end = text.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_end == 0 {
        return Err(JailError::Spec(format!(
            "resources key memory value {text:?} is not a byte count"
        )));
    }
    let (mantissa, suffix) = text.split_at(digits_end);
    let shift = match suffix.to_ascii_uppercase().as_str() {
        "" => 0u32,
        "K" | "KB" => 10,
        "M" | "MB" => 20,
        "G" | "GB" => 30,
        _ => {
            return Err(JailError::Spec(format!(
            "resources key memory value {text:?} carries an unknown unit (want K|M|G, 1024-based)"
        )))
        }
    };
    let m: u64 = mantissa.parse().map_err(|_| {
        JailError::Spec(format!(
            "resources key memory value {text:?} is out of range"
        ))
    })?;
    let v = m.checked_mul(1u64 << shift).ok_or_else(|| {
        JailError::Spec(format!(
            "resources key memory value {text:?} is out of range"
        ))
    })?;
    if v == 0 {
        return Err(JailError::Spec(
            "resources key memory must be positive (got 0)".to_string(),
        ));
    }
    Ok(v)
}

impl Serialize for ResourceBounds {
    /// The YAML block form: a mapping of the declared keys only; memory
    /// renders canonically as bytes.
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let n = [
            self.cpu_seconds,
            self.cpu_max_millis,
            self.memory_bytes,
            self.processes,
            self.wall_seconds,
        ]
        .iter()
        .flatten()
        .count();
        let mut map = s.serialize_map(Some(n))?;
        if let Some(v) = self.cpu_seconds {
            map.serialize_entry("cpu_seconds", &v)?;
        }
        if let Some(v) = self.cpu_max_millis {
            map.serialize_entry("cpu_max", &render_cpu_max(v))?;
        }
        if let Some(v) = self.memory_bytes {
            map.serialize_entry("memory", &v)?;
        }
        if let Some(v) = self.processes {
            map.serialize_entry("processes", &v)?;
        }
        if let Some(v) = self.wall_seconds {
            map.serialize_entry("wall_seconds", &v)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for ResourceBounds {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<ResourceBounds, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Memory {
            Int(u64),
            Text(String),
        }
        #[derive(Deserialize)]
        struct Repr {
            cpu_seconds: Option<u64>,
            cpu_max: Option<Memory>,
            memory: Option<Memory>,
            processes: Option<u64>,
            wall_seconds: Option<u64>,
        }
        let r = Repr::deserialize(d)?;
        let positive = |v: u64, key: &str| -> Result<u64, D::Error> {
            if v == 0 {
                return Err(serde::de::Error::custom(format_args!(
                    "resources key {key} must be positive (got 0)"
                )));
            }
            Ok(v)
        };
        let memory = match r.memory {
            Some(Memory::Int(v)) => Some(positive(v, "memory")?),
            Some(Memory::Text(t)) => Some(parse_memory(&t).map_err(serde::de::Error::custom)?),
            None => None,
        };
        let cpu_max = match r.cpu_max {
            Some(Memory::Int(v)) => {
                return Err(serde::de::Error::custom(format_args!(
                    "resources key cpu_max value {v} must carry the percent sign (a percentage of one core, e.g. 150%)"
                )))
            }
            Some(Memory::Text(t)) => Some(parse_cpu_max(&t).map_err(serde::de::Error::custom)?),
            None => None,
        };
        Ok(ResourceBounds {
            cpu_seconds: r
                .cpu_seconds
                .map(|v| positive(v, "cpu_seconds"))
                .transpose()?,
            cpu_max_millis: cpu_max,
            memory_bytes: memory,
            processes: r.processes.map(|v| positive(v, "processes")).transpose()?,
            wall_seconds: r
                .wall_seconds
                .map(|v| positive(v, "wall_seconds"))
                .transpose()?,
        })
    }
}

/// The `argument_files:` block: EITHER the scalar `auto-allowed` (dispatch
/// surfaces resolve the argv entries that name existing files into
/// read-only grants) OR an explicit list of granted paths. The model keeps
/// both flags separately because the composed policy (request ∩
/// tightening, [`intersect`]) may carry an `auto` request AND explicit
/// files; the YAML authored form is always one or the other.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArgumentFiles {
    /// `auto-allowed` — resolve argv files into read grants at dispatch.
    pub auto: bool,
    /// Explicit read-only grants (honored even under deny).
    pub files: Vec<String>,
}

impl ArgumentFiles {
    fn is_empty(&self) -> bool {
        !self.auto && self.files.is_empty()
    }
}

impl Serialize for ArgumentFiles {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.auto && self.files.is_empty() {
            s.serialize_str("auto-allowed")
        } else {
            // The authored list form. (The composed auto+files state is not
            // representable in the spec's YAML shape; composed policies
            // travel via the env form, which carries @files explicitly.)
            self.files.serialize(s)
        }
    }
}

impl<'de> Deserialize<'de> for ArgumentFiles {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<ArgumentFiles, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Auto(String),
            List(Vec<String>),
        }
        match Repr::deserialize(d)? {
            Repr::Auto(s) if s == "auto-allowed" => Ok(ArgumentFiles {
                auto: true,
                files: Vec::new(),
            }),
            Repr::Auto(s) => Err(serde::de::Error::custom(format_args!(
                "argument_files must be \"auto-allowed\" or a path list, got {s:?}"
            ))),
            Repr::List(files) => Ok(ArgumentFiles { auto: false, files }),
        }
    }
}

/// The air-gap mode's environment variable (tebako#1397): `TEBAKO_AIRGAP=1`
/// selects the enforced network-deny mode on every dispatch and loader
/// surface. The truthiness grammar matches `TEBAKO_OFFLINE` (1/true/yes/on
/// and 0/false/no/off, case-insensitive); any other value is a named error
/// — a security mode never guesses.
pub const AIRGAP_VAR: &str = "TEBAKO_AIRGAP";

/// Parse one `TEBAKO_AIRGAP` value. Empty/absent is `false`; malformed is
/// a named error string (the caller chooses its exit class).
pub fn parse_airgap_value(raw: &str) -> Result<bool, String> {
    let v = raw.trim().to_ascii_lowercase();
    if v.is_empty() {
        return Ok(false);
    }
    match v.as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        other => Err(format!(
            "{AIRGAP_VAR}={other:?} is not a boolean — set 1/0, true/false, yes/no or on/off"
        )),
    }
}

/// `TEBAKO_AIRGAP` from an env map (`None` = unset). A malformed value is
/// the named error string — never silently treated as off.
pub fn airgap_from_env(get: impl Fn(&str) -> Option<String>) -> Result<bool, String> {
    match get(AIRGAP_VAR) {
        Some(raw) => parse_airgap_value(&raw),
        None => Ok(false),
    }
}

/// The host-access jail of a payload or package (spec 08 §1/§4).
///
/// The default is `open` with no mounts and no argument files — today's
/// behavior, so a manifest without the block and a package pressed without
/// `--jail` behave byte-identically to before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostJail {
    /// `default: open | deny` (serde renders the bool as the locked words).
    #[serde(
        rename = "default",
        with = "default_mode",
        default = "default_open_true"
    )]
    pub default_open: bool,
    /// The kernel-hardened tier (spec 08 §2.3): `hardened: kernel|true`
    /// selects it; absent/false leaves the cooperative policy unchanged.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "hardened_mode"
    )]
    pub hardened: Option<HardenedProfile>,
    /// The enforced air-gap mode (tebako#1397): denies ALL network
    /// operations — no `net:` grant applies, no default opens it — and is
    /// exported as the `airgap` env token / `TEBAKO_AIRGAP=1`. Monotone:
    /// survives intersection and union; a policy cannot combine `airgap`
    /// with `net:` grants (named error, never a silent partial policy).
    #[serde(default, skip_serializing_if = "is_false")]
    pub airgap: bool,
    /// The network-namespace isolation (spec 08 §2.5, tebako#1464): the
    /// kernel-enforced egress arm. Absent = the host network namespace
    /// (today's behavior); `none` / `loopback` place the run in a fresh
    /// network namespace. Monotone under composition (the tighter mode
    /// survives); refuses `net:` grants by name.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "netns_mode")]
    pub netns: Option<NetnsIsolation>,
    /// The spec 23 §8 `record` policy (allow-all + audit) — the discovery
    /// instrument behind `tebako trace run`. **Env-grammar only**: a
    /// manifest cannot ask to be observed, so serde skips the field and
    /// the YAML block grammar stays byte-identical. Carries no grants
    /// (inert under allow-all — `parse_env_spec` rejects them).
    #[serde(skip)]
    pub record: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mounts: Vec<JailMount>,
    /// The network axis (spec 08 §2): outbound peers the payload was built
    /// to need. Bites only under the deny default (open allows every peer,
    /// exactly the fs axis); deny-by-default with explicit grants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network: Vec<NetGrant>,
    /// The resource axis (spec 08 §2.2): the consumption bounds. Absent =
    /// unbounded (today's behavior — bounding is opt-in like the jail).
    #[serde(default, skip_serializing_if = "ResourceBounds::is_empty")]
    pub resources: ResourceBounds,
    #[serde(default, skip_serializing_if = "ArgumentFiles::is_empty")]
    pub argument_files: ArgumentFiles,
}

fn default_open_true() -> bool {
    true
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// `default:` serde: `open` ↔ true, `deny` ↔ false.
mod default_mode {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(open: &bool, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(if *open { "open" } else { "deny" })
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
        let s = String::deserialize(d)?;
        match s.as_str() {
            "open" => Ok(true),
            "deny" => Ok(false),
            other => Err(serde::de::Error::custom(format_args!(
                "jail default must be open|deny, got {other:?}"
            ))),
        }
    }
}

/// Error of the jail surfaces.
///
/// Deliberately separate from [`crate::ManifestError`] and
/// [`crate::PackageManifestError`]: the jail model serves the bootstrap
/// and the dispatch surfaces too, which never see a manifest.
#[derive(Debug)]
pub enum JailError {
    /// YAML parse/serialize failure of the block form.
    Yaml(serde_norway::Error),
    /// Env/cli spec parse failure (the message quotes the offending spec).
    Spec(String),
    /// Semantic validation failure (`validate()`), or an unreadable
    /// `--jail <file.yaml>`.
    Invalid(String),
}

impl fmt::Display for JailError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JailError::Yaml(e) => write!(f, "jail yaml error: {e}"),
            JailError::Spec(m) => write!(f, "invalid jail spec: {m}"),
            JailError::Invalid(m) => write!(f, "invalid jail: {m}"),
        }
    }
}

impl std::error::Error for JailError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            JailError::Yaml(e) => Some(e),
            _ => None,
        }
    }
}

impl From<serde_norway::Error> for JailError {
    fn from(e: serde_norway::Error) -> JailError {
        JailError::Yaml(e)
    }
}

impl Default for HostJail {
    fn default() -> Self {
        Self::open()
    }
}

impl HostJail {
    /// The open jail (today's behavior; the model's zero value).
    pub const fn open() -> HostJail {
        HostJail {
            default_open: true,
            hardened: None,
            airgap: false,
            netns: None,
            record: false,
            mounts: Vec::new(),
            network: Vec::new(),
            resources: ResourceBounds::EMPTY,
            argument_files: ArgumentFiles {
                auto: false,
                files: Vec::new(),
            },
        }
    }

    /// `deny`: every host path outside the grants fails EACCES.
    pub const fn deny() -> HostJail {
        HostJail {
            default_open: false,
            hardened: None,
            airgap: false,
            netns: None,
            record: false,
            mounts: Vec::new(),
            network: Vec::new(),
            resources: ResourceBounds::EMPTY,
            argument_files: ArgumentFiles {
                auto: false,
                files: Vec::new(),
            },
        }
    }

    /// `deny:arg`: the file-scoped tight jail (spec 08 §1 profile 3) —
    /// deny everything, then let the dispatch surface allow the input
    /// files the command was handed.
    pub const fn deny_with_arg_files() -> HostJail {
        HostJail {
            default_open: false,
            hardened: None,
            airgap: false,
            netns: None,
            record: false,
            mounts: Vec::new(),
            network: Vec::new(),
            resources: ResourceBounds::EMPTY,
            argument_files: ArgumentFiles {
                auto: true,
                files: Vec::new(),
            },
        }
    }

    /// `record` (spec 23 §8): allow everything and journal each host
    /// access — the observation mode `tebako trace run` drives. No
    /// grants (inert under allow-all); the engine maps it to
    /// `PolicyDefault::Record` at bind.
    pub const fn record() -> HostJail {
        HostJail {
            default_open: true,
            hardened: None,
            airgap: false,
            netns: None,
            record: true,
            mounts: Vec::new(),
            network: Vec::new(),
            resources: ResourceBounds::EMPTY,
            argument_files: ArgumentFiles {
                auto: false,
                files: Vec::new(),
            },
        }
    }

    /// True when the policy is indistinguishable from no policy at all
    /// (open default, no grants — `auto-allowed` under an open default
    /// grants nothing the default does not already allow). Surfaces skip
    /// exporting such a policy, keeping the no-policy path byte-identical.
    /// `record` is NEVER trivially open: it must export so the engine
    /// journals. Resources (spec 08 §2.2) are never trivial either: a
    /// declared bound must reach the driver to be enforced.
    pub fn is_trivially_open(&self) -> bool {
        !self.record
            && !self.airgap
            && self.netns.is_none()
            && self.hardened.is_none()
            && self.default_open
            && self.mounts.is_empty()
            && self.network.is_empty()
            && self.resources.is_empty()
            && self.argument_files.files.is_empty()
    }

    /// Parse and validate the YAML block form.
    pub fn from_yaml(text: &str) -> Result<HostJail, JailError> {
        let jail: HostJail = serde_norway::from_str(text)?;
        jail.validate()?;
        Ok(jail.normalized())
    }

    /// Validate and serialize to the YAML block form.
    pub fn to_yaml(&self) -> Result<String, JailError> {
        self.validate()?;
        Ok(crate::yaml_compat::quote_yaml11_scalars(
            &serde_norway::to_string(self)?,
        ))
    }

    /// Semantic checks beyond the serde structure: non-empty hosts,
    /// absolute mount points, non-empty argument-file entries. Unknown
    /// keys are tolerated (the manifest convention).
    pub fn validate(&self) -> Result<(), JailError> {
        for m in &self.mounts {
            if m.host.is_empty() {
                return Err(JailError::Invalid(
                    "mounts[].host must not be empty".to_string(),
                ));
            }
            if !m.mount.starts_with('/') {
                return Err(JailError::Invalid(format!(
                    "mounts[].mount {:?} is not absolute",
                    m.mount
                )));
            }
        }
        if self.argument_files.files.iter().any(|f| f.is_empty()) {
            return Err(JailError::Invalid(
                "argument_files entries must not be empty".to_string(),
            ));
        }
        for g in &self.network {
            if g.host.is_empty() {
                return Err(JailError::Invalid(
                    "network[].host must not be empty".to_string(),
                ));
            }
        }
        if self.resources.cpu_max_millis.is_some() && self.hardened != Some(HardenedProfile::Strict)
        {
            return Err(JailError::Invalid(
                "resources cpu_max is the cgroup tier's CPU-rate bound — it needs the strict hardened profile (hardened: strict); refusing rather than declaring a bound that cannot hold"
                    .to_string(),
            ));
        }
        if self.hardened.is_some() && self.default_open {
            return Err(JailError::Invalid(
                "hardened profile requires the deny default (default: deny) — an open default has no allow-list to enforce"
                    .to_string(),
            ));
        }
        if self.airgap && !self.network.is_empty() {
            return Err(JailError::Invalid(
                "airgap denies ALL network operations — a policy cannot combine 'airgap' with network grants"
                    .to_string(),
            ));
        }
        if self.netns.is_some() && !self.network.is_empty() {
            return Err(JailError::Invalid(
                "netns isolation has no route to any peer — a policy cannot combine netns with network grants"
                    .to_string(),
            ));
        }
        Ok(())
    }

    /// Trailing-slash normalization of mount hosts ("/a/" ≡ "/a"; the root
    /// keeps its slash) so composition dedup/coalescing compares like with
    /// like. Enforcement canonicalizes at bind regardless — this only
    /// keeps the composed grant set tidy.
    fn normalized(mut self) -> HostJail {
        for m in &mut self.mounts {
            while m.host.len() > 1 && m.host.ends_with('/') {
                m.host.pop();
            }
        }
        self
    }

    /// Parse a `--jail` spec (press/run/shim surfaces): the profiles
    /// `open` | `deny` | `deny:arg`, a YAML file carrying the block form,
    /// or the `TEBAKO_JAIL` env grammar itself (spec 08 §1) — which
    /// includes the spec 23 §8 `record` token, so `--jail record` works
    /// on every surface that takes `--jail`.
    pub fn from_cli_spec(spec: &str) -> Result<HostJail, JailError> {
        match spec {
            "open" => return Ok(HostJail::open()),
            "deny" => return Ok(HostJail::deny()),
            "deny:arg" => return Ok(HostJail::deny_with_arg_files()),
            _ => {}
        }
        let path = Path::new(spec);
        if path.is_file() {
            let text = std::fs::read_to_string(path).map_err(|e| {
                JailError::Invalid(format!("cannot read the jail file {spec:?}: {e}"))
            })?;
            return HostJail::from_yaml(&text);
        }
        Self::parse_env_spec(spec)
    }

    /// The dispatch flags → the user's tightening, shared by `tebako run`
    /// and `tebako-shim` (spec 08 §2): `--jail` supplies the base policy
    /// (open when absent), `--no-host` tightens the default to deny, each
    /// `--mount` adds a grant. `Ok(None)` when no flag was given at all
    /// (the surface then dispatches the manifest's request alone — or
    /// nothing).
    pub fn from_dispatch_flags(
        jail: Option<&str>,
        mounts: &[String],
        no_host: bool,
        airgap: bool,
    ) -> Result<Option<HostJail>, JailError> {
        let mut user: Option<HostJail> = jail.map(HostJail::from_cli_spec).transpose()?;
        if no_host {
            let base = user.take().unwrap_or_else(HostJail::open);
            user = Some(intersect(&base, &HostJail::deny()));
        }
        if airgap {
            let mut base = user.take().unwrap_or_else(HostJail::open);
            base.airgap = true;
            base.network.clear();
            user = Some(base);
        }
        for m in mounts {
            let mount = parse_mount_directive(m)?;
            user.get_or_insert_with(HostJail::open).mounts.push(mount);
        }
        Ok(user)
    }

    /// Parse the `TEBAKO_JAIL` env form (spec 08 §1, extended by exactly
    /// one token per spec 23 §8's last bullet: `record`):
    ///
    /// ```text
    /// jail      = directive *( ";" directive )
    /// directive = "open" | "deny" | "record" # namespace default (default: open)
    ///           | host ":" mount ":" mode    # docker -v grant; mount absolute
    ///           | "@" path                   # argument file (read-only grant)
    ///           | "resources:" r=r *("," r=r)  # the §2.2 consumption bounds
    /// mode      = "ro" | "rw"
    /// r         = "cpu_seconds" / "memory" / "processes" / "wall_seconds"
    /// ```
    ///
    /// `record` (spec 23 §8) is allow-all + audit: it journals every host
    /// access so `tebako trace run` can draft a `needs:` block, so it takes
    /// no grants — a spec mixing `record` with mounts or argument files is
    /// a named error, not a silently inert combination. Resource bounds are
    /// not grants: they compose with `record` (the watchdog's kill lands in
    /// the same journal, spec 08 §2.2).
    ///
    /// Errors on: empty spec, conflicting or duplicated
    /// `open`/`deny`/`record`, unknown access modes, non-absolute mount
    /// points, empty hosts/mounts/argument files, a `record` default
    /// carrying grants, malformed `resources:` assignments (unknown or
    /// duplicated keys, empty/non-numeric/zero/overflowing values, a unit
    /// suffix on a non-memory key), and unrecognised directive shapes. The
    /// messages mirror the engine's `tfs::policy::JailSpec` parser — one
    /// grammar, one message set.
    pub fn parse_env_spec(spec: &str) -> Result<HostJail, JailError> {
        let err = |msg: String| JailError::Spec(format!("{msg} in {spec:?}"));
        if spec.trim().is_empty() {
            return Err(JailError::Spec("empty spec".to_string()));
        }
        let mut default_open: Option<bool> = None;
        let mut record = false;
        let mut mounts = Vec::new();
        let mut net_grants = Vec::new();
        let mut resources: Option<ResourceBounds> = None;
        let mut hardened: Option<Option<HardenedProfile>> = None;
        let mut airgap = false;
        let mut netns: Option<NetnsIsolation> = None;
        let mut files = Vec::new();
        for token in spec.split(';') {
            if token.is_empty() {
                return Err(err("empty directive (stray ';')".to_string()));
            }
            match token {
                "open" | "deny" | "record" => {
                    if default_open.is_some() || record {
                        return Err(err(format!(
                            "duplicate/conflicting default directive {token:?}"
                        )));
                    }
                    if token == "record" {
                        record = true;
                    } else {
                        default_open = Some(token == "open");
                    }
                }
                _ if token.starts_with('@') => {
                    let path = &token[1..];
                    if path.is_empty() {
                        return Err(err("empty argument file".to_string()));
                    }
                    files.push(path.to_string());
                }
                // The network axis: host[:port]. Checked before the mount
                // fallthrough — a `net:` token is never host:mount:ro|rw
                // (a relative host path literally starting "net:" is
                // pathological and loses the token).
                _ if token.starts_with("net:") => {
                    net_grants.push(NetGrant::parse(&token[4..]).map_err(|m| err(m.to_string()))?);
                }
                // The kernel-hardened tier (spec 08 §2.3): bare
                // `hardened` or `hardened=true|kernel` selects it;
                // `hardened=false|off` explicitly selects the
                // cooperative compatibility mode.
                _ if token == "hardened" || token.starts_with("hardened=") => {
                    if hardened.is_some() {
                        return Err(err("duplicate hardened directive".to_string()));
                    }
                    hardened = Some(HardenedProfile::parse_token(token).map_err(&err)?);
                }
                // The air-gap mode (tebako#1397): one order-free token; it
                // denies every network operation regardless of the default.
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
                // comma-separated assignments. Same fallthrough argument
                // as `net:` — a relative host path starting literally
                // "resources:" is pathological and loses the token.
                _ if token.starts_with("resources:") => {
                    if resources.is_some() {
                        return Err(err(
                            "duplicate resources directive — one directive carries all bounds"
                                .to_string(),
                        ));
                    }
                    resources = Some(ResourceBounds::parse(&token[10..]).map_err(|e| match e {
                        JailError::Spec(m) => err(m),
                        other => err(other.to_string()),
                    })?);
                }
                _ => {
                    mounts.push(parse_mount_directive(token).map_err(|m| err(m.to_string()))?);
                }
            }
        }
        if record && (!mounts.is_empty() || !net_grants.is_empty() || !files.is_empty()) {
            return Err(err(
                "record carries no grants: mounts, net grants, and argument files are inert under it — drop them"
                    .to_string(),
            ));
        }
        if airgap && !net_grants.is_empty() {
            return Err(err(
                "airgap denies ALL network operations — a policy cannot combine 'airgap' with net: grants".to_string(),
            ));
        }
        if netns.is_some() && !net_grants.is_empty() {
            return Err(err(
                "netns isolation has no route to any peer — a policy cannot combine netns with net: grants".to_string(),
            ));
        }
        let default_open = default_open.unwrap_or(true);
        let hardened = hardened.flatten();
        if hardened.is_some() {
            if record {
                return Err(err(
                    "hardened profile cannot compose with record — record is allow-all observation"
                        .to_string(),
                ));
            }
            if default_open {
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
        Ok(HostJail {
            default_open,
            hardened,
            airgap,
            netns,
            record,
            mounts,
            network: net_grants,
            resources: resources.unwrap_or(ResourceBounds::EMPTY),
            argument_files: ArgumentFiles { auto: false, files },
        }
        .normalized())
    }

    /// Serialize to the `TEBAKO_JAIL` env form. `resolved_arg_files` are
    /// the dispatch surface's resolution of `auto-allowed` (argv entries
    /// naming existing files — see [`resolve_argument_files`]); they are
    /// unioned with the explicit list, deduplicated, in first-seen order.
    /// A `record` jail renders as the bare `record` token: grants and
    /// argument files are inert under allow-all (parse rejects the mix,
    /// so rendering them would produce a spec that cannot round-trip).
    pub fn to_env_spec(&self, resolved_arg_files: &[PathBuf]) -> String {
        if self.record {
            return if self.airgap {
                "record;airgap".to_string()
            } else {
                "record".to_string()
            };
        }
        let mut out = String::from(if self.default_open { "open" } else { "deny" });
        if let Some(profile) = self.hardened {
            out.push_str(";hardened=");
            out.push_str(profile.as_str());
        }
        if self.airgap {
            out.push_str(";airgap");
        }
        if let Some(mode) = self.netns {
            out.push_str(";netns=");
            out.push_str(mode.as_str());
        }
        for m in &self.mounts {
            out.push(';');
            out.push_str(&m.host);
            out.push(':');
            out.push_str(&m.mount);
            out.push(':');
            out.push_str(m.access.as_str());
        }
        for g in &self.network {
            out.push_str(";net:");
            out.push_str(&g.to_spec());
        }
        if !self.resources.is_empty() {
            out.push_str(";resources:");
            out.push_str(&self.resources.to_spec());
        }
        let mut emitted = std::collections::BTreeSet::new();
        for f in &self.argument_files.files {
            if emitted.insert(f.clone()) {
                out.push(';');
                out.push('@');
                out.push_str(f);
            }
        }
        for f in resolved_arg_files {
            let s = f.to_string_lossy().into_owned();
            if emitted.insert(s.clone()) {
                out.push(';');
                out.push('@');
                out.push_str(&s);
            }
        }
        out
    }
}

/// Parse one `host:mount:ro|rw` grant (a single env-form directive; the
/// `--mount` flag of the dispatch surfaces takes exactly this shape).
/// Splits from the RIGHT so host paths containing ':' survive.
pub fn parse_mount_directive(token: &str) -> Result<JailMount, JailError> {
    let Some((head, access)) = token.rsplit_once(':') else {
        return Err(JailError::Spec(format!(
            "directive {token:?} is not open|deny, @file, or host:mount:ro|rw"
        )));
    };
    let access = match access {
        "ro" => JailAccess::Ro,
        "rw" => JailAccess::Rw,
        other => {
            return Err(JailError::Spec(format!(
                "unknown access mode {other:?} (want ro|rw)"
            )))
        }
    };
    let Some((host, mount)) = head.rsplit_once(':') else {
        return Err(JailError::Spec(format!(
            "grant {token:?} needs the host:mount:ro|rw shape"
        )));
    };
    if host.is_empty() {
        return Err(JailError::Spec(format!("empty host in grant {token:?}")));
    }
    if !mount.starts_with('/') {
        return Err(JailError::Spec(format!(
            "mount point {mount:?} is not absolute"
        )));
    }
    Ok(JailMount {
        host: host.to_string(),
        mount: mount.to_string(),
        access,
    })
}

/// Policy Q's allowance at `host`: the longest of Q's grants covering the
/// path (component-boundary prefix), else Q's default (`None` = denied).
fn allowance_at(q: &HostJail, host: &str) -> Option<JailAccess> {
    let host_path = Path::new(host);
    let best = q
        .mounts
        .iter()
        .filter(|m| host_path.starts_with(Path::new(&m.host)))
        .max_by_key(|m| m.host.len());
    match best {
        Some(m) => Some(m.access),
        None if q.default_open => Some(JailAccess::Rw),
        None => None,
    }
}

/// Tighten one grant against the other policy: dropped when that policy
/// denies the grant's prefix outright; clamped to ro when it allows reads
/// but not writes there.
fn tighten_mount(m: &JailMount, q: &HostJail) -> Option<JailMount> {
    let allowance = allowance_at(q, &m.host)?;
    Some(JailMount {
        host: m.host.clone(),
        mount: m.mount.clone(),
        access: m.access.tighter(allowance),
    })
}

/// Tighten one net grant against the other policy (the network axis's
/// mirror of [`tighten_mount`]): the surviving grants are what Q allows of
/// G — empty when Q denies the host outright, G unchanged when Q grants
/// the host at any port or exactly G's port, and G narrowed to each of Q's
/// ports when G is port-open and Q is port-specific.
fn tighten_net(g: &NetGrant, q: &HostJail) -> Vec<NetGrant> {
    if q.default_open {
        return vec![g.clone()];
    }
    let matching: Vec<&NetGrant> = q.network.iter().filter(|qg| qg.host == g.host).collect();
    if matching.iter().any(|qg| qg.port.is_none()) {
        return vec![g.clone()];
    }
    match g.port {
        Some(p) if matching.iter().any(|qg| qg.port == Some(p)) => vec![g.clone()],
        Some(_) => Vec::new(),
        None => matching
            .iter()
            .map(|qg| NetGrant {
                host: g.host.clone(),
                port: qg.port,
            })
            .collect(),
    }
}

/// Absorb narrower grants under a same-host port-open grant and drop exact
/// duplicates (both compositions' tidy step).
fn coalesce_net(grants: Vec<NetGrant>) -> Vec<NetGrant> {
    let mut out: Vec<NetGrant> = Vec::new();
    for g in grants {
        if g.port.is_some() && out.iter().any(|o| o.host == g.host && o.port.is_none()) {
            continue; // the port-open grant already covers it
        }
        if g.port.is_none() {
            out.retain(|o| o.host != g.host || o.port.is_none());
        }
        if !out.contains(&g) {
            out.push(g);
        }
    }
    out
}

/// The stricter of two optional hardened profiles (composition domination
/// — a payload can never weaken a user's `strict` request to `kernel`).
fn stricter_profile(
    a: Option<HardenedProfile>,
    b: Option<HardenedProfile>,
) -> Option<HardenedProfile> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.stricter(y)),
        (x, y) => x.or(y),
    }
}

/// Request ∩ tightening (spec 08 §2/§4 — the user TIGHTENS the package's
/// request, never loosens). The composition is exact for the mount model:
/// the default is deny when either side denies; each side's grants survive
/// only capped by the other side's allowance at the same prefix (so a
/// `--no-host` drops every request grant the user did not re-allow, and an
/// ro bind stays ro under every combination); identical host prefixes
/// coalesce to the tighter access; argument files union and `auto-allowed`
/// is honored when either side asks. Associative and idempotent, so a
/// surface and the bootstrap may compose in sequence with no drift.
///
/// `record` never survives the intersection (`record: false` in the
/// result): observation is not a policy a package's request can tighten
/// into, and a record TIGHTENING dominates wholesale in [`effective`]
/// instead — the request's grants are inert under allow-all.
pub fn intersect(request: &HostJail, tightening: &HostJail) -> HostJail {
    let mut mounts: Vec<JailMount> = Vec::new();
    for m in &tightening.mounts {
        if let Some(m) = tighten_mount(m, request) {
            mounts.push(m);
        }
    }
    for m in &request.mounts {
        if let Some(m) = tighten_mount(m, tightening) {
            mounts.push(m);
        }
    }
    let mut coalesced: Vec<JailMount> = Vec::new();
    for m in mounts {
        match coalesced.iter_mut().find(|c| c.host == m.host) {
            Some(c) => c.access = c.access.tighter(m.access),
            None => coalesced.push(m),
        }
    }
    let mut files = tightening.argument_files.files.clone();
    for f in &request.argument_files.files {
        if !files.contains(f) {
            files.push(f.clone());
        }
    }
    // The network axis intersects the same way: each side's grants survive
    // only as narrowed by the other side's allowance (a `--no-host` drops
    // every requested peer; a port pin caps a port-open grant).
    let mut net: Vec<NetGrant> = Vec::new();
    for g in &tightening.network {
        net.extend(tighten_net(g, request));
    }
    for g in &request.network {
        net.extend(tighten_net(g, tightening));
    }
    let airgap = request.airgap || tightening.airgap;
    let netns = match (request.netns, tightening.netns) {
        (Some(a), Some(b)) => Some(a.tighter(b)),
        (a, b) => a.or(b),
    };
    HostJail {
        default_open: request.default_open && tightening.default_open,
        hardened: stricter_profile(request.hardened, tightening.hardened),
        airgap,
        netns,
        record: false,
        mounts: coalesced,
        network: if airgap {
            Vec::new()
        } else {
            coalesce_net(net)
        },
        // The resource axis intersects per key (spec 08 §4): the tighter
        // bound wins; a key present on either side survives.
        resources: request.resources.tighter(&tightening.resources),
        argument_files: ArgumentFiles {
            auto: request.argument_files.auto || tightening.argument_files.auto,
            files,
        },
    }
}

/// The UNION of two declared needs sets (spec 30 §4 — the spawned
/// runtime's child must satisfy what the RUNTIME declares AND what the
/// PAYLOAD declares; neither set is a tightening of the other). The
/// mirror composition of [`intersect`]: the default is open when either
/// side needs open; every grant of both sides survives, coalescing to
/// the LOOSER access at an identical (host, mount) pair; argument files
/// union and `auto-allowed` is honored when either side asks. `record`
/// never survives (observation is env-only, never a declared need).
///
/// This is NOT a user-tightening path — the spawn bridge composes the
/// child jail fresh from the two manifests (the parent's own jail env
/// is replaced, never inherited; spec 30 §4).
pub fn union(runtime_needs: &HostJail, payload_needs: &HostJail) -> HostJail {
    // Grants key on the (host, mount) pair: the same host prefix exposed
    // at two virtual points keeps BOTH spellings — coalescing on the
    // host alone would drop one side's view.
    let mut mounts: Vec<JailMount> = Vec::new();
    for m in runtime_needs.mounts.iter().chain(&payload_needs.mounts) {
        match mounts
            .iter_mut()
            .find(|c| c.host == m.host && c.mount == m.mount)
        {
            Some(c) => c.access = c.access.looser(m.access),
            None => mounts.push(m.clone()),
        }
    }
    let mut files = runtime_needs.argument_files.files.clone();
    for f in &payload_needs.argument_files.files {
        if !files.contains(f) {
            files.push(f.clone());
        }
    }
    // The network axis unions: every peer EITHER side needs survives,
    // coalescing to the looser (port-open) grant at the same host.
    let net = coalesce_net(
        runtime_needs
            .network
            .iter()
            .chain(&payload_needs.network)
            .cloned()
            .collect(),
    );
    let airgap = runtime_needs.airgap || payload_needs.airgap;
    let netns = match (runtime_needs.netns, payload_needs.netns) {
        (Some(a), Some(b)) => Some(a.tighter(b)),
        (a, b) => a.or(b),
    };
    HostJail {
        default_open: runtime_needs.default_open || payload_needs.default_open,
        hardened: stricter_profile(runtime_needs.hardened, payload_needs.hardened),
        airgap,
        netns,
        record: false,
        mounts,
        network: if airgap { Vec::new() } else { net },
        // The resource axis unions per key (spec 08 §4): the looser bound
        // wins — the child must be able to do what EITHER side declared.
        resources: runtime_needs.resources.looser(&payload_needs.resources),
        argument_files: ArgumentFiles {
            auto: runtime_needs.argument_files.auto || payload_needs.argument_files.auto,
            files,
        },
    }
}

/// The locked composition of the two policy sources (spec 08 §2): the
/// package's manifest REQUEST and the user's tightening. Returns the
/// effective jail and the audit source label (`manifest` / `user` /
/// `manifest+user`) recorded as `TEBAKO_JAIL_SOURCE` and in the journal.
///
/// A `record` tightening dominates wholesale (spec 23 §8): the request's
/// grants are inert under allow-all, so the composition IS the record
/// policy, sourced `user` — never `manifest+user`, as nothing of the
/// request survives to compose.
pub fn effective(
    request: Option<&HostJail>,
    tightening: Option<&HostJail>,
) -> Option<(HostJail, &'static str)> {
    match (request, tightening) {
        (None, None) => None,
        (Some(r), None) => Some((r.clone(), "manifest")),
        (None, Some(t)) => Some((t.clone(), "user")),
        (Some(_), Some(t)) if t.record => Some((t.clone(), "user")),
        (Some(r), Some(t)) => Some((intersect(r, t), "manifest+user")),
    }
}

/// Resolve `auto-allowed` argument files against an argv: entries that
/// name an existing file or directory become absolute read-only grants
/// (relative names resolve against the process cwd; entries starting with
/// `-` are flags, never files). Non-existent entries are skipped. The
/// engine canonicalizes at bind, so lexical absolutes are fine here.
pub fn resolve_argument_files(args: &[String]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for a in args {
        if a.starts_with('-') {
            continue;
        }
        let p = PathBuf::from(a);
        let abs = if p.is_absolute() {
            p
        } else {
            match std::env::current_dir() {
                Ok(cwd) => cwd.join(p),
                Err(_) => continue,
            }
        };
        if abs.exists() && !out.contains(&abs) {
            out.push(abs);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mount(host: &str, mount: &str, access: JailAccess) -> JailMount {
        JailMount {
            host: host.to_string(),
            mount: mount.to_string(),
            access,
        }
    }

    // ---------------------------------------------------------------
    // YAML block form
    // ---------------------------------------------------------------

    #[test]
    fn yaml_block_round_trip() {
        let text = "default: deny\n\
                    mounts:\n\
                    \x20 - {host: /home/u/sources, mount: /work, access: rw}\n\
                    \x20 - {host: /data, mount: /data, access: ro}\n\
                    argument_files: auto-allowed\n";
        let jail = HostJail::from_yaml(text).unwrap();
        assert!(!jail.default_open);
        assert_eq!(jail.mounts.len(), 2);
        assert_eq!(jail.mounts[0].access, JailAccess::Rw);
        assert!(jail.argument_files.auto);
        let rendered = jail.to_yaml().unwrap();
        let back = HostJail::from_yaml(&rendered).unwrap();
        assert_eq!(back, jail);
    }

    #[test]
    fn yaml_argument_files_list_form() {
        let jail =
            HostJail::from_yaml("default: deny\nargument_files: [/in/a.csv, /in/b.csv]\n").unwrap();
        assert!(!jail.argument_files.auto);
        assert_eq!(
            jail.argument_files.files,
            vec!["/in/a.csv".to_string(), "/in/b.csv".to_string()]
        );
        let back = HostJail::from_yaml(&jail.to_yaml().unwrap()).unwrap();
        assert_eq!(back, jail);
    }

    #[test]
    fn yaml_minimal_block_defaults_to_open() {
        let jail = HostJail::from_yaml("{}\n").unwrap();
        assert_eq!(jail, HostJail::open());
        // …and an omitted default serializes explicitly (self-describing).
        assert!(jail.to_yaml().unwrap().contains("default: open"));
    }

    #[test]
    fn yaml_rejections() {
        for (text, frag) in [
            ("default: strict\n", "open|deny"),
            (
                "mounts: [{host: /h, mount: rel, access: ro}]\n",
                "not absolute",
            ),
            ("mounts: [{host: /h, mount: /m, access: xo}]\n", "ro|rw"),
            ("argument_files: sometimes\n", "auto-allowed"),
        ] {
            let e = HostJail::from_yaml(text).unwrap_err();
            assert!(
                e.to_string().contains(frag),
                "{text:?}: error {e} should mention {frag:?}"
            );
        }
        // Unknown keys tolerated (the manifest convention).
        let jail = HostJail::from_yaml("default: deny\nfuture: yes\n").unwrap();
        assert!(!jail.default_open);
    }

    // ---------------------------------------------------------------
    // env form (spec 08 §1 — one grammar with tfs::policy::JailSpec)
    // ---------------------------------------------------------------

    #[test]
    fn env_spec_parses_all_directive_kinds() {
        let j =
            HostJail::parse_env_spec("deny;/home/u/src:/work:rw;@/home/u/in.csv;/data:/data:ro")
                .unwrap();
        assert!(!j.default_open);
        assert_eq!(
            j.mounts,
            vec![
                mount("/home/u/src", "/work", JailAccess::Rw),
                mount("/data", "/data", JailAccess::Ro),
            ]
        );
        assert_eq!(j.argument_files.files, vec!["/home/u/in.csv".to_string()]);
    }

    #[test]
    fn env_spec_defaults_to_open_and_tolerates_colons_in_hosts() {
        let j = HostJail::parse_env_spec("/Volumes/a:b/work:/w:rw").unwrap();
        assert!(j.default_open);
        assert_eq!(j.mounts[0].host, "/Volumes/a:b/work");
    }

    #[test]
    fn env_spec_rejections_mirror_the_engine() {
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
            let e = HostJail::parse_env_spec(spec).unwrap_err();
            assert!(
                e.to_string().contains(frag),
                "spec {spec:?}: error {e} should mention {frag:?}"
            );
        }
        assert!(HostJail::parse_env_spec("frob")
            .unwrap_err()
            .to_string()
            .contains("\"frob\""));
    }

    #[test]
    fn env_spec_round_trip() {
        let j = HostJail::parse_env_spec("deny;/a:/work:rw;@/in.csv").unwrap();
        let env = j.to_env_spec(&[]);
        assert_eq!(env, "deny;/a:/work:rw;@/in.csv");
        let back = HostJail::parse_env_spec(&env).unwrap();
        assert_eq!(back, j);
        assert_eq!(HostJail::open().to_env_spec(&[]), "open");
    }

    #[test]
    fn to_env_spec_unions_resolved_argument_files() {
        let mut j = HostJail::deny_with_arg_files();
        j.argument_files.files = vec!["/explicit".to_string()];
        let env = j.to_env_spec(&[PathBuf::from("/resolved"), PathBuf::from("/explicit")]);
        assert_eq!(env, "deny;@/explicit;@/resolved");
    }

    // ---------------------------------------------------------------
    // --jail cli spec forms
    // ---------------------------------------------------------------

    #[test]
    fn cli_spec_profiles() {
        assert_eq!(HostJail::from_cli_spec("open").unwrap(), HostJail::open());
        assert_eq!(HostJail::from_cli_spec("deny").unwrap(), HostJail::deny());
        let j = HostJail::from_cli_spec("deny:arg").unwrap();
        assert!(!j.default_open);
        assert!(j.argument_files.auto);
    }

    #[test]
    fn cli_spec_yaml_file() {
        let dir = std::env::temp_dir().join(format!("tpkg-jail-cli-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("jail.yaml");
        std::fs::write(
            &file,
            "default: deny\nmounts: [{host: /h, mount: /m, access: ro}]\n",
        )
        .unwrap();
        let j = HostJail::from_cli_spec(file.to_str().unwrap()).unwrap();
        assert!(!j.default_open);
        assert_eq!(j.mounts, vec![mount("/h", "/m", JailAccess::Ro)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_spec_env_grammar_passthrough() {
        let j = HostJail::from_cli_spec("deny;/data:/data:ro").unwrap();
        assert_eq!(j.mounts, vec![mount("/data", "/data", JailAccess::Ro)]);
        assert!(HostJail::from_cli_spec("frob").is_err());
    }

    // ---------------------------------------------------------------
    // The record token (spec 23 §8; the policy spec 25 T1's
    // `tebako trace run` exports)
    // ---------------------------------------------------------------

    #[test]
    fn env_spec_parses_record_and_renders_it_back() {
        let j = HostJail::parse_env_spec("record").unwrap();
        assert_eq!(j, HostJail::record());
        assert!(j.record);
        assert!(j.default_open, "record is allow-all underneath");
        assert!(!j.is_trivially_open(), "record must export to journal");
        assert_eq!(j.to_env_spec(&[]), "record");
        // `--jail record` rides the same grammar on every cli surface.
        assert_eq!(
            HostJail::from_cli_spec("record").unwrap(),
            HostJail::record()
        );
    }

    #[test]
    fn env_spec_record_rejections_mirror_the_engine() {
        for (spec, frag) in [
            ("record;record", "duplicate/conflicting"),
            ("open;record", "duplicate/conflicting"),
            ("record;deny", "duplicate/conflicting"),
            ("record;/h:/w:ro", "record carries no grants"),
            ("record;@/f", "record carries no grants"),
        ] {
            let e = HostJail::parse_env_spec(spec).unwrap_err();
            assert!(
                e.to_string().contains(frag),
                "spec {spec:?}: error {e} should mention {frag:?}"
            );
        }
    }

    #[test]
    fn record_dominates_a_manifest_request_wholesale() {
        // spec 23 §8: the package's grants are inert under allow-all, so
        // the composition IS the record policy, sourced `user`.
        let mut request = HostJail::deny();
        request.mounts = vec![mount("/a", "/a", JailAccess::Ro)];
        let (eff, source) = effective(Some(&request), Some(&HostJail::record())).unwrap();
        assert_eq!(eff, HostJail::record());
        assert_eq!(source, "user");
        // Alone on the user side it flows unchanged; intersect never
        // manufactures it.
        let (eff, source) = effective(None, Some(&HostJail::record())).unwrap();
        assert_eq!(eff, HostJail::record());
        assert_eq!(source, "user");
        assert!(!intersect(&request, &HostJail::record()).record);
    }

    #[test]
    fn record_never_enters_the_yaml_block() {
        // Serde skips the field: the block grammar is byte-identical, and
        // a `record:` key in YAML is an unknown key — tolerated, inert
        // (the manifest convention), never honored.
        let yaml = HostJail::record().to_yaml().unwrap();
        assert!(!yaml.contains("record"), "{yaml}");
        let parsed = HostJail::from_yaml("default: open\nrecord: true\n").unwrap();
        assert!(!parsed.record, "a manifest cannot ask to record");
    }

    // ---------------------------------------------------------------
    // intersect / effective — the locked precedence (spec 08 §2/§4)
    // ---------------------------------------------------------------

    #[test]
    fn intersect_deny_wins_either_side() {
        let open = HostJail::open();
        let deny = HostJail::deny();
        assert!(!intersect(&open, &deny).default_open);
        assert!(!intersect(&deny, &open).default_open);
        assert!(intersect(&open, &open).default_open);
    }

    #[test]
    fn intersect_user_no_host_drops_request_grants() {
        // The manifest requests /a ro; the user says deny with no grants:
        // the effective policy allows NOTHING (the user's tightening caps
        // the request — never the reverse).
        let mut request = HostJail::deny();
        request.mounts = vec![mount("/a", "/a", JailAccess::Ro)];
        let eff = intersect(&request, &HostJail::deny());
        assert!(!eff.default_open);
        assert!(eff.mounts.is_empty(), "{eff:?}");
    }

    #[test]
    fn intersect_user_grant_capped_by_request_deny() {
        // The user adds /x rw under an open user default; the manifest
        // denies everything outside /a: /x must NOT survive (the manifest
        // request is a ceiling — wider latitude comes by trust policy,
        // never by a flag).
        let mut request = HostJail::deny();
        request.mounts = vec![mount("/a", "/a", JailAccess::Rw)];
        let mut user = HostJail::open();
        user.mounts = vec![mount("/x", "/x", JailAccess::Rw)];
        let eff = intersect(&request, &user);
        assert!(!eff.default_open);
        assert_eq!(eff.mounts, vec![mount("/a", "/a", JailAccess::Rw)]);
    }

    #[test]
    fn intersect_ro_is_sticky_across_combinations() {
        // ro bind in the request, rw at the same prefix in the tightening:
        // the tighter access wins (docker-style, never loosened).
        let mut request = HostJail::deny();
        request.mounts = vec![mount("/a", "/a", JailAccess::Ro)];
        let mut user = HostJail::deny();
        user.mounts = vec![mount("/a", "/a", JailAccess::Rw)];
        let eff = intersect(&request, &user);
        assert_eq!(eff.mounts, vec![mount("/a", "/a", JailAccess::Ro)]);
    }

    #[test]
    fn intersect_nested_prefixes_clamp_to_the_covering_allowance() {
        // request grants /a/b rw; the tightening grants /a ro: /a/b clamps
        // to ro, and the request's broader context is capped to /a/b.
        let mut request = HostJail::deny();
        request.mounts = vec![mount("/a/b", "/b", JailAccess::Rw)];
        let mut user = HostJail::deny();
        user.mounts = vec![mount("/a", "/a", JailAccess::Ro)];
        let eff = intersect(&request, &user);
        assert_eq!(eff.mounts, vec![mount("/a/b", "/b", JailAccess::Ro)]);
    }

    #[test]
    fn intersect_open_request_keeps_user_grants_verbatim() {
        // No manifest request (open): the user's policy is applied as-is.
        let mut user = HostJail::deny();
        user.mounts = vec![mount("/work", "/work", JailAccess::Rw)];
        let eff = intersect(&HostJail::open(), &user);
        assert_eq!(eff, user);
    }

    #[test]
    fn intersect_argument_files_union_and_auto_either_side() {
        let mut request = HostJail::deny_with_arg_files();
        request.argument_files.files = vec!["/a".to_string()];
        let mut user = HostJail::deny();
        user.argument_files.files = vec!["/b".to_string(), "/a".to_string()];
        let eff = intersect(&request, &user);
        assert!(eff.argument_files.auto);
        assert_eq!(
            eff.argument_files.files,
            vec!["/b".to_string(), "/a".to_string()]
        );
    }

    #[test]
    fn intersect_is_idempotent_and_recomposition_stable() {
        // A surface composes, then the bootstrap composes the result with
        // the manifest again: no drift (the double-compose property the
        // `tebako run` → bootstrap chain relies on).
        let mut request = HostJail::deny();
        request.mounts = vec![mount("/a", "/a", JailAccess::Rw)];
        request.argument_files.auto = true;
        let mut user = HostJail::deny();
        user.mounts = vec![
            mount("/a", "/a", JailAccess::Ro),
            mount("/b", "/b", JailAccess::Rw),
        ];
        let once = intersect(&request, &user);
        let twice = intersect(&request, &once);
        assert_eq!(once, twice);
        assert_eq!(intersect(&once, &once), once);
    }

    // ---------------------------------------------------------------
    // union — the spawned-runtime child's two needs sets (spec 30 §4)
    // ---------------------------------------------------------------

    #[test]
    fn union_open_wins_either_side() {
        let open = HostJail::open();
        let deny = HostJail::deny();
        // The child must satisfy what EITHER side needs: an open need
        // cannot be met under a deny default.
        assert!(union(&open, &deny).default_open);
        assert!(union(&deny, &open).default_open);
        assert!(!union(&deny, &deny).default_open);
    }

    #[test]
    fn union_keeps_both_sides_grants() {
        let mut runtime = HostJail::deny();
        runtime.mounts = vec![mount("/tmp", "/tmp", JailAccess::Rw)];
        let mut payload = HostJail::deny();
        payload.mounts = vec![mount(
            "/home/u/.fontist",
            "/home/u/.fontist",
            JailAccess::Rw,
        )];
        let u = union(&runtime, &payload);
        assert_eq!(
            u.mounts,
            vec![
                mount("/tmp", "/tmp", JailAccess::Rw),
                mount("/home/u/.fontist", "/home/u/.fontist", JailAccess::Rw),
            ]
        );
    }

    #[test]
    fn union_coalesces_a_shared_grant_to_the_looser_access() {
        // Both sides expose the same (host, mount): the child gets the
        // wider grant (rw wins — the mirror of intersect's sticky ro).
        let mut runtime = HostJail::deny();
        runtime.mounts = vec![mount("/a", "/a", JailAccess::Ro)];
        let mut payload = HostJail::deny();
        payload.mounts = vec![mount("/a", "/a", JailAccess::Rw)];
        assert_eq!(
            union(&runtime, &payload).mounts,
            vec![mount("/a", "/a", JailAccess::Rw)]
        );
        assert_eq!(
            union(&payload, &runtime).mounts,
            vec![mount("/a", "/a", JailAccess::Rw)]
        );
    }

    #[test]
    fn union_keeps_one_host_at_two_virtual_points_as_two_grants() {
        // The same host dir exposed at two points is two exposures —
        // coalescing on the host alone would silently drop one side's
        // view of it.
        let mut runtime = HostJail::deny();
        runtime.mounts = vec![mount("/h", "/runtime/view", JailAccess::Ro)];
        let mut payload = HostJail::deny();
        payload.mounts = vec![mount("/h", "/payload/view", JailAccess::Rw)];
        let u = union(&runtime, &payload);
        assert_eq!(
            u.mounts,
            vec![
                mount("/h", "/runtime/view", JailAccess::Ro),
                mount("/h", "/payload/view", JailAccess::Rw),
            ]
        );
    }

    #[test]
    fn union_argument_files_union_and_auto_either_side() {
        let mut runtime = HostJail::deny_with_arg_files();
        runtime.argument_files.files = vec!["/r".to_string()];
        let mut payload = HostJail::deny();
        payload.argument_files.files = vec!["/p".to_string(), "/r".to_string()];
        let u = union(&runtime, &payload);
        assert!(u.argument_files.auto);
        assert_eq!(
            u.argument_files.files,
            vec!["/r".to_string(), "/p".to_string()]
        );
    }

    #[test]
    fn union_never_produces_a_record_policy() {
        // record is env-only (serde-skipped), so no manifest can declare
        // it — pin the property anyway: the spawn bridge composes a
        // policy, never an observation.
        let record = HostJail::parse_env_spec("record").unwrap();
        assert!(!union(&record, &HostJail::deny()).record);
    }

    #[test]
    fn effective_labels_the_source() {
        let deny = HostJail::deny();
        assert!(effective(None, None).is_none());
        assert_eq!(effective(Some(&deny), None).unwrap().1, "manifest");
        assert_eq!(effective(None, Some(&deny)).unwrap().1, "user");
        assert_eq!(
            effective(Some(&deny), Some(&deny)).unwrap().1,
            "manifest+user"
        );
    }

    #[test]
    fn trivially_open_detection() {
        assert!(HostJail::open().is_trivially_open());
        assert!(!HostJail::deny_with_arg_files().is_trivially_open());
        let mut j = HostJail::open();
        j.mounts = vec![mount("/a", "/a", JailAccess::Ro)];
        assert!(!j.is_trivially_open());
        // auto-allowed under an open default grants nothing extra.
        j.mounts.clear();
        j.argument_files.auto = true;
        assert!(j.is_trivially_open());
    }

    #[test]
    fn resolve_argument_files_picks_existing_entries() {
        let dir = std::env::temp_dir().join(format!("tpkg-jail-args-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("input.csv");
        std::fs::write(&file, b"x").unwrap();
        let args = vec![
            file.to_string_lossy().into_owned(),
            "--verbose".to_string(),
            dir.join("missing").to_string_lossy().into_owned(),
            file.to_string_lossy().into_owned(), // duplicate
        ];
        let resolved = resolve_argument_files(&args);
        assert_eq!(resolved, vec![file]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn trailing_slashes_normalize() {
        let j = HostJail::parse_env_spec("deny;/a/:/w:ro").unwrap();
        assert_eq!(j.mounts[0].host, "/a");
        let j = HostJail::parse_env_spec("deny;/:/w:rw").unwrap();
        assert_eq!(j.mounts[0].host, "/");
    }

    // ---------------------------------------------------------------
    // The network axis (spec 08 §1/§2 — `net:` grants)
    // ---------------------------------------------------------------

    fn net(host: &str, port: Option<u16>) -> NetGrant {
        NetGrant {
            host: host.to_string(),
            port,
        }
    }

    #[test]
    fn net_grant_parses_and_renders() {
        assert_eq!(
            NetGrant::parse("Example.COM").unwrap(),
            net("example.com", None),
            "hosts lowercase at parse (DNS is case-insensitive)"
        );
        assert_eq!(
            NetGrant::parse("example.com:443").unwrap(),
            net("example.com", Some(443))
        );
        assert_eq!(net("example.com", None).to_spec(), "example.com");
        assert_eq!(net("example.com", Some(443)).to_spec(), "example.com:443");
        // Literal IPv4 is spellable.
        assert_eq!(
            NetGrant::parse("203.0.113.9:8443").unwrap(),
            net("203.0.113.9", Some(8443))
        );
    }

    #[test]
    fn net_grant_rejections_are_named() {
        for (text, frag) in [
            ("", "empty host"),
            (":443", "empty host"),
            ("example.com:", "empty port"),
            ("example.com:abc", "not a number"),
            ("example.com:0", "out of range"),
            ("example.com:65536", "out of range"),
            ("::1", "separator"),
        ] {
            let e = NetGrant::parse(text).unwrap_err();
            assert!(
                e.to_string().contains(frag),
                "{text:?}: error {e} should mention {frag:?}"
            );
        }
    }

    #[test]
    fn yaml_network_block_round_trips() {
        let text = "default: deny\n\
                    network:\n\
                    \x20 - example.com\n\
                    \x20 - example.com:443\n";
        let j = HostJail::from_yaml(text).unwrap();
        assert_eq!(
            j.network,
            vec![net("example.com", None), net("example.com", Some(443))]
        );
        let back = HostJail::from_yaml(&j.to_yaml().unwrap()).unwrap();
        assert_eq!(back, j);
        // A bad entry is a named validation error.
        let e = HostJail::from_yaml("network: [\"example.com:abc\"]\n").unwrap_err();
        assert!(e.to_string().contains("not a number"), "{e}");
    }

    #[test]
    fn env_spec_net_tokens_parse_and_round_trip() {
        let j = HostJail::parse_env_spec("deny;/a:/w:rw;net:example.com:443;net:cdn.example.net")
            .unwrap();
        assert_eq!(
            j.network,
            vec![net("example.com", Some(443)), net("cdn.example.net", None)]
        );
        let env = j.to_env_spec(&[]);
        assert_eq!(env, "deny;/a:/w:rw;net:example.com:443;net:cdn.example.net");
        assert_eq!(HostJail::parse_env_spec(&env).unwrap(), j);
        // Malformed net tokens are named errors.
        for (spec, frag) in [
            ("deny;net:", "empty host"),
            ("deny;net:example.com:", "empty port"),
            ("deny;net:example.com:99999", "out of range"),
            ("record;net:example.com", "record carries no grants"),
        ] {
            let e = HostJail::parse_env_spec(spec).unwrap_err();
            assert!(
                e.to_string().contains(frag),
                "spec {spec:?}: error {e} should mention {frag:?}"
            );
        }
    }

    #[test]
    fn network_grants_make_a_policy_non_trivial() {
        let mut j = HostJail::open();
        j.network = vec![net("example.com", None)];
        assert!(!j.is_trivially_open(), "a declared peer must export");
    }

    #[test]
    fn intersect_network_tightens_both_axes() {
        // Request: example.com any port + cdn:443; user: example.com:443 only.
        let mut request = HostJail::deny();
        request.network = vec![net("example.com", None), net("cdn.example.net", Some(443))];
        let mut user = HostJail::deny();
        user.network = vec![net("example.com", Some(443))];
        let eff = intersect(&request, &user);
        assert_eq!(
            eff.network,
            vec![net("example.com", Some(443))],
            "cdn.example.net survives nothing: the user never allowed it"
        );
    }

    #[test]
    fn intersect_network_port_open_narrows_to_the_other_sides_ports() {
        let mut request = HostJail::deny();
        request.network = vec![net("example.com", None)];
        let mut user = HostJail::deny();
        user.network = vec![net("example.com", Some(443)), net("example.com", Some(80))];
        let eff = intersect(&request, &user);
        assert_eq!(
            eff.network,
            vec![net("example.com", Some(443)), net("example.com", Some(80))]
        );
    }

    #[test]
    fn intersect_network_under_an_open_side_keeps_the_grants() {
        let mut request = HostJail::open();
        request.network = vec![net("example.com", None)];
        let mut user = HostJail::deny();
        user.network = vec![net("example.com", Some(443))];
        let eff = intersect(&request, &user);
        assert_eq!(eff.network, vec![net("example.com", Some(443))]);
    }

    #[test]
    fn union_network_keeps_both_sides_looser_wins() {
        let mut runtime = HostJail::deny();
        runtime.network = vec![net("example.com", Some(443))];
        let mut payload = HostJail::deny();
        payload.network = vec![net("example.com", None), net("other.net", Some(53))];
        let u = union(&runtime, &payload);
        assert_eq!(
            u.network,
            vec![net("example.com", None), net("other.net", Some(53))],
            "the port-open grant absorbs the pinned one"
        );
    }

    // ---------------------------------------------------------------
    // The resource axis (spec 08 §2.2 — bounded consumption)
    // ---------------------------------------------------------------

    fn bounds(
        cpu: Option<u64>,
        mem: Option<u64>,
        procs: Option<u64>,
        wall: Option<u64>,
    ) -> ResourceBounds {
        ResourceBounds {
            cpu_seconds: cpu,
            cpu_max_millis: None,
            memory_bytes: mem,
            processes: procs,
            wall_seconds: wall,
        }
    }

    #[test]
    fn resources_parse_all_keys_and_round_trip() {
        let b = ResourceBounds::parse("cpu_seconds=60,memory=256M,processes=64,wall_seconds=300")
            .unwrap();
        assert_eq!(
            b,
            bounds(Some(60), Some(256 * 1024 * 1024), Some(64), Some(300))
        );
        // Order-free, and a subset parses.
        let b2 = ResourceBounds::parse("wall_seconds=5,cpu_seconds=2").unwrap();
        assert_eq!(b2, bounds(Some(2), None, None, Some(5)));
        // to_spec renders the locked order with canonical byte counts and
        // round-trips by value.
        assert_eq!(
            b.to_spec(),
            "cpu_seconds=60,memory=268435456,processes=64,wall_seconds=300"
        );
        assert_eq!(ResourceBounds::parse(&b.to_spec()).unwrap(), b);
        assert_eq!(ResourceBounds::EMPTY.to_spec(), "");
        assert!(ResourceBounds::EMPTY.is_empty());
        assert!(!b.is_empty());
    }

    #[test]
    fn resources_memory_units() {
        for (text, want) in [
            ("memory=1024", 1024u64),
            ("memory=1K", 1024),
            ("memory=1k", 1024),
            ("memory=1KB", 1024),
            ("memory=1Kb", 1024),
            ("memory=256M", 256 * 1024 * 1024),
            ("memory=256MB", 256 * 1024 * 1024),
            ("memory=256mb", 256 * 1024 * 1024),
            ("memory=1G", 1024 * 1024 * 1024),
            ("memory=1GB", 1024 * 1024 * 1024),
            ("memory=8589934592G", 1u64 << 63),
        ] {
            let b = ResourceBounds::parse(text).unwrap();
            assert_eq!(b.memory_bytes, Some(want), "{text}");
        }
    }

    #[test]
    fn resources_rejections_are_named() {
        for (spec, frag) in [
            ("", "empty resources directive"),
            ("cpu_seconds", "is not key=value"),
            ("cpu_seconds=", "empty value"),
            ("cpu_seconds=abc", "is not a number"),
            ("cpu_seconds=0", "must be positive"),
            ("cpu_seconds=60s", "is not a number"),
            ("cpu_seconds=-1", "is not a number"),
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
                e.to_string().contains(frag),
                "spec {spec:?}: error {e} should mention {frag:?}"
            );
        }
    }

    #[test]
    fn resources_env_directive_parses_and_round_trips() {
        let j = HostJail::parse_env_spec(
            "deny;/a:/w:rw;resources:cpu_seconds=60,wall_seconds=300;net:example.com",
        )
        .unwrap();
        assert_eq!(
            j.resources,
            bounds(Some(60), None, None, Some(300)),
            "one directive carries the bounds beside the other grant forms"
        );
        let env = j.to_env_spec(&[]);
        assert_eq!(
            env,
            "deny;/a:/w:rw;net:example.com;resources:cpu_seconds=60,wall_seconds=300"
        );
        assert_eq!(HostJail::parse_env_spec(&env).unwrap(), j);
        // A second resources: token is a named error, never a merge.
        let e = HostJail::parse_env_spec("resources:cpu_seconds=1;resources:wall_seconds=2")
            .unwrap_err();
        assert!(
            e.to_string().contains("duplicate resources directive"),
            "{e}"
        );
        // Malformed payloads fail closed through the env form too.
        let e = HostJail::parse_env_spec("deny;resources:mem=1").unwrap_err();
        assert!(e.to_string().contains("unknown resources key"), "{e}");
    }

    #[test]
    fn resources_compose_with_record() {
        // Bounds are not grants: record carries them (the watchdog's kill
        // lands in the same journal, spec 08 §2.2).
        let j = HostJail::parse_env_spec("record;resources:wall_seconds=60").unwrap();
        assert!(j.record);
        assert_eq!(j.resources, bounds(None, None, None, Some(60)));
        // …but grants under record stay the named error.
        assert!(HostJail::parse_env_spec("record;/h:/w:ro").is_err());
    }

    #[test]
    fn resources_yaml_block_round_trips() {
        let text = "default: deny\n\
                    resources:\n\
                    \x20 cpu_seconds: 60\n\
                    \x20 memory: 256M\n\
                    \x20 processes: 64\n\
                    \x20 wall_seconds: 300\n";
        let j = HostJail::from_yaml(text).unwrap();
        assert_eq!(
            j.resources,
            bounds(Some(60), Some(256 * 1024 * 1024), Some(64), Some(300))
        );
        let back = HostJail::from_yaml(&j.to_yaml().unwrap()).unwrap();
        assert_eq!(back, j);
        // The YAML memory form takes bare bytes too, and unknown keys in
        // the block are tolerated (the manifest convention).
        let j = HostJail::from_yaml("resources: {memory: 1073741824, future: yes}\n").unwrap();
        assert_eq!(
            j.resources,
            bounds(None, Some(1024 * 1024 * 1024), None, None)
        );
        // Bad values are named errors.
        for (text, frag) in [
            ("resources: {cpu_seconds: 0}\n", "must be positive"),
            ("resources: {memory: \"10X\"}\n", "unknown unit"),
            ("resources: {wall_seconds: \"soon\"}\n", "invalid type"),
        ] {
            let e = HostJail::from_yaml(text).unwrap_err();
            assert!(
                e.to_string().contains(frag),
                "{text:?}: error {e} should mention {frag:?}"
            );
        }
    }

    #[test]
    fn resources_make_a_policy_non_trivial() {
        // A resources-only policy must export: unbounded-by-default means
        // a DECLARED bound that never reaches the driver is a silent drop.
        let mut j = HostJail::open();
        assert!(j.is_trivially_open());
        j.resources = bounds(None, None, None, Some(60));
        assert!(!j.is_trivially_open());
    }

    #[test]
    fn intersect_resources_tighter_wins_per_key() {
        let mut request = HostJail::deny();
        request.resources = bounds(Some(60), Some(1024), None, Some(300));
        let mut user = HostJail::deny();
        user.resources = bounds(Some(30), None, Some(10), Some(600));
        let eff = intersect(&request, &user);
        assert_eq!(
            eff.resources,
            bounds(Some(30), Some(1024), Some(10), Some(300)),
            "min per key; a key on either side survives"
        );
    }

    #[test]
    fn union_resources_looser_wins_per_key() {
        let mut runtime = HostJail::deny();
        runtime.resources = bounds(Some(60), Some(1024), None, None);
        let mut payload = HostJail::deny();
        payload.resources = bounds(Some(300), None, Some(64), None);
        let u = union(&runtime, &payload);
        assert_eq!(
            u.resources,
            bounds(Some(300), Some(1024), Some(64), None),
            "max per key — the child must be able to do what either side declared"
        );
    }

    #[test]
    fn hardened_profile_parses_and_round_trips() {
        for spec in [
            "deny;hardened",
            "deny;hardened=true",
            "deny;hardened=kernel",
        ] {
            let j = HostJail::parse_env_spec(spec).unwrap();
            assert_eq!(j.hardened, Some(HardenedProfile::Kernel), "{spec}");
            let env = j.to_env_spec(&[]);
            assert_eq!(env, "deny;hardened=kernel", "{spec}");
            assert_eq!(HostJail::parse_env_spec(&env).unwrap(), j);
        }
        // Explicit compatibility mode spells false/off and leaves the
        // cooperative policy unchanged.
        for spec in ["deny;hardened=false", "deny;hardened=off"] {
            let j = HostJail::parse_env_spec(spec).unwrap();
            assert_eq!(j.hardened, None, "{spec}");
            assert_eq!(j.to_env_spec(&[]), "deny", "{spec}");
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
            ("deny;hardened=paranoid", "unknown hardened profile"),
        ] {
            let e = HostJail::parse_env_spec(spec).unwrap_err();
            assert!(
                e.to_string().contains(frag),
                "spec {spec:?}: error {e} should mention {frag:?}"
            );
        }
    }

    #[test]
    fn hardened_yaml_block_round_trips_and_validates() {
        for (text, want) in [
            (
                "default: deny\nhardened: true\n",
                Some(HardenedProfile::Kernel),
            ),
            (
                "default: deny\nhardened: kernel\n",
                Some(HardenedProfile::Kernel),
            ),
            ("default: deny\nhardened: false\n", None),
            ("default: deny\nhardened: off\n", None),
        ] {
            let j = HostJail::from_yaml(text).unwrap();
            assert_eq!(j.hardened, want, "{text:?}");
            let back = HostJail::from_yaml(&j.to_yaml().unwrap()).unwrap();
            assert_eq!(back, j, "{text:?}");
        }
        let e = HostJail::from_yaml("default: deny\nhardened: paranoid\n").unwrap_err();
        assert!(e.to_string().contains("unknown hardened profile"), "{e}");
        // `strict` is a real profile (spec 08 §2.5) and round-trips.
        let strict = HostJail::from_yaml("default: deny\nhardened: strict\n").unwrap();
        assert_eq!(strict.hardened, Some(HardenedProfile::Strict));
        assert_eq!(
            HostJail::from_yaml(&strict.to_yaml().unwrap()).unwrap(),
            strict
        );
        let e = HostJail::from_yaml("default: open\nhardened: true\n").unwrap_err();
        assert!(e.to_string().contains("requires the deny default"), "{e}");
    }

    #[test]
    fn hardened_composes_monotonically_and_is_never_trivial() {
        let mut request = HostJail::deny();
        let tightening = HostJail::deny();
        let mut hardened = HostJail::deny();
        hardened.hardened = Some(HardenedProfile::Kernel);
        assert_eq!(
            intersect(&request, &hardened).hardened,
            Some(HardenedProfile::Kernel)
        );
        assert_eq!(
            intersect(&hardened, &tightening).hardened,
            Some(HardenedProfile::Kernel)
        );
        assert_eq!(
            union(&request, &hardened).hardened,
            Some(HardenedProfile::Kernel)
        );
        assert_eq!(intersect(&request, &tightening).hardened, None);
        request.hardened = Some(HardenedProfile::Kernel);
        assert!(!request.is_trivially_open());
    }
}

#[cfg(test)]
mod airgap_tests {
    use super::*;

    #[test]
    fn airgap_env_token_round_trips_and_rejects_conflicts() {
        let j = HostJail::parse_env_spec("deny;airgap").unwrap();
        assert!(j.airgap);
        assert_eq!(j.to_env_spec(&[]), "deny;airgap");
        assert_eq!(HostJail::parse_env_spec(&j.to_env_spec(&[])).unwrap(), j);

        let open = HostJail::parse_env_spec("open;airgap").unwrap();
        assert!(open.airgap && open.default_open);
        assert!(!open.is_trivially_open(), "airgap is never trivial");

        for bad in [
            "deny;net:example.com:443;airgap",
            "deny;airgap;airgap",
            "airgap;net:example.com",
        ] {
            let e = HostJail::parse_env_spec(bad).unwrap_err();
            assert!(e.to_string().contains("airgap"), "{bad}: {e}");
        }
    }

    #[test]
    fn airgap_is_monotone_and_caps_network_grants() {
        let mut request = HostJail::deny();
        request
            .network
            .push(NetGrant::parse("example.com:443").unwrap());
        let mut tightening = HostJail::open();
        tightening.airgap = true;

        let eff = intersect(&request, &tightening);
        assert!(eff.airgap, "a user airgap survives intersection");
        assert!(
            eff.network.is_empty(),
            "airgap caps every requested network grant"
        );

        let unioned = union(&request, &tightening);
        assert!(unioned.airgap, "airgap survives union");
        assert!(unioned.network.is_empty());
    }

    #[test]
    fn from_dispatch_flags_airgap_creates_a_policy_with_no_network() {
        assert_eq!(
            HostJail::from_dispatch_flags(None, &[], false, false).unwrap(),
            None
        );
        let j = HostJail::from_dispatch_flags(None, &[], false, true)
            .unwrap()
            .unwrap();
        assert!(j.airgap);
        assert_eq!(j.to_env_spec(&[]), "open;airgap");
        let j = HostJail::from_dispatch_flags(Some("deny;net:example.com"), &[], false, true)
            .unwrap()
            .unwrap();
        assert!(j.airgap && j.network.is_empty());
    }

    #[test]
    fn airgap_env_parser_never_guesses() {
        assert!(parse_airgap_value("1").unwrap());
        assert!(parse_airgap_value("TRUE").unwrap());
        assert!(!parse_airgap_value("0").unwrap());
        assert!(!parse_airgap_value("").unwrap());
        let e = parse_airgap_value("maybe").unwrap_err();
        assert!(e.contains("TEBAKO_AIRGAP"), "{e}");
    }
    // ---------------------------------------------------------------
    // The kernel bounds + egress tier (spec 08 §2.5, tebako#1464)
    // ---------------------------------------------------------------

    #[test]
    fn resources_cpu_max_parses_as_a_percentage_of_one_core_and_round_trips() {
        let b = ResourceBounds::parse("cpu_max=150%").unwrap();
        assert_eq!(b.cpu_max_millis, Some(1500));
        assert_eq!(b.to_spec(), "cpu_max=150%");
        assert_eq!(
            ResourceBounds::parse("cpu_max=12.5%")
                .unwrap()
                .cpu_max_millis,
            Some(125)
        );
        assert_eq!(
            ResourceBounds::parse("cpu_max=12.5%").unwrap().to_spec(),
            "cpu_max=12.5%"
        );
        assert_eq!(
            ResourceBounds::parse("cpu_max=0.1%")
                .unwrap()
                .cpu_max_millis,
            Some(1)
        );
        assert_eq!(
            ResourceBounds::parse("cpu_max=0.5%")
                .unwrap()
                .cpu_max_millis,
            Some(5)
        );
        assert_eq!(
            ResourceBounds::parse("cpu_max=2%").unwrap().cpu_max_millis,
            Some(20)
        );
        assert_eq!(
            ResourceBounds::parse("cpu_max=100%")
                .unwrap()
                .cpu_max_millis,
            Some(1000)
        );
        let full = ResourceBounds::parse(
            "cpu_seconds=60,cpu_max=150%,memory=256M,processes=64,wall_seconds=300",
        )
        .unwrap();
        assert_eq!(
            full.to_spec(),
            "cpu_seconds=60,cpu_max=150%,memory=268435456,processes=64,wall_seconds=300"
        );
        assert_eq!(ResourceBounds::parse(&full.to_spec()).unwrap(), full);
    }

    #[test]
    fn resources_cpu_max_rejections_are_named() {
        for (spec, frag) in [
            ("cpu_max=150", "must carry the percent sign"),
            ("cpu_max=%", "not a percentage of one core"),
            ("cpu_max=abc%", "not a percentage of one core"),
            ("cpu_max=1.2.3%", "not a percentage of one core"),
            ("cpu_max=1.234%", "more than one fractional digit"),
            ("cpu_max=0%", "must be positive"),
            ("cpu_max=0.0%", "must be positive"),
            ("cpu_max=-5%", "not a percentage of one core"),
            ("cpu_max=", "must carry the percent sign"),
        ] {
            let e = ResourceBounds::parse(spec).unwrap_err().to_string();
            assert!(e.contains(frag), "{spec}: {e}");
        }
        // The unknown-key message names the new key's grammar.
        let e = ResourceBounds::parse("cpu=1").unwrap_err().to_string();
        assert!(
            e.contains("cpu_seconds|cpu_max|memory|processes|wall_seconds"),
            "{e}"
        );
    }

    #[test]
    fn cpu_max_needs_the_strict_profile_and_strict_composes_by_domination() {
        // The env form: cpu_max without hardened=strict is a named refusal.
        let e = HostJail::parse_env_spec("deny;resources:cpu_max=150%;hardened=kernel")
            .unwrap_err()
            .to_string();
        assert!(e.contains("cpu_max") && e.contains("strict"), "{e}");
        let ok = HostJail::parse_env_spec("deny;resources:cpu_max=150%;hardened=strict").unwrap();
        assert_eq!(ok.hardened, Some(HardenedProfile::Strict));
        assert_eq!(
            ok.to_env_spec(&[]),
            "deny;hardened=strict;resources:cpu_max=150%"
        );
        // The YAML form validates the same rule.
        let bad = HostJail::from_yaml("default: deny\nresources:\n  cpu_max: 150%\n");
        assert!(bad.unwrap_err().to_string().contains("strict"));
        let yaml = HostJail::from_yaml(
            "default: deny\nhardened: strict\nresources:\n  cpu_max: 150%\n  memory: 64M\n",
        )
        .unwrap();
        assert_eq!(yaml.hardened, Some(HardenedProfile::Strict));
        assert_eq!(yaml.resources.cpu_max_millis, Some(1500));
        assert_eq!(yaml.resources.memory_bytes, Some(64 * 1024 * 1024));
        // A bare integer cpu_max in YAML wants the percent sign.
        let e =
            HostJail::from_yaml("default: deny\nhardened: strict\nresources:\n  cpu_max: 150\n")
                .unwrap_err()
                .to_string();
        assert!(e.contains("percent sign"), "{e}");
        // Composition: the stricter profile dominates in both directions.
        let mut kernel = HostJail::deny();
        kernel.hardened = Some(HardenedProfile::Kernel);
        let mut strict = HostJail::deny();
        strict.hardened = Some(HardenedProfile::Strict);
        assert_eq!(
            intersect(&strict, &kernel).hardened,
            Some(HardenedProfile::Strict)
        );
        assert_eq!(
            intersect(&kernel, &strict).hardened,
            Some(HardenedProfile::Strict)
        );
        assert_eq!(
            union(&kernel, &strict).hardened,
            Some(HardenedProfile::Strict)
        );
    }

    #[test]
    fn netns_parses_round_trips_and_refuses_net_grants() {
        let j = HostJail::parse_env_spec("deny;netns=none").unwrap();
        assert_eq!(j.netns, Some(NetnsIsolation::None));
        assert_eq!(j.to_env_spec(&[]), "deny;netns=none");
        let j = HostJail::parse_env_spec("deny;netns=loopback").unwrap();
        assert_eq!(j.netns, Some(NetnsIsolation::Loopback));
        assert!(!j.is_trivially_open());
        // airgap composes; net: grants refuse.
        let both = HostJail::parse_env_spec("deny;netns=none;airgap").unwrap();
        assert_eq!(both.netns, Some(NetnsIsolation::None));
        assert!(both.airgap);
        for bad in [
            "deny;netns=none;net:example.com:443",
            "deny;netns=none;netns=loopback",
            "deny;netns=",
            "deny;netns=host",
            "deny;netns",
        ] {
            let e = HostJail::parse_env_spec(bad).unwrap_err().to_string();
            assert!(e.contains("netns"), "{bad}: {e}");
        }
        // YAML spelling + validation.
        let y = HostJail::from_yaml("default: deny\nnetns: loopback\n").unwrap();
        assert_eq!(y.netns, Some(NetnsIsolation::Loopback));
        let e = HostJail::from_yaml("default: deny\nnetns: host\n")
            .unwrap_err()
            .to_string();
        assert!(e.contains("none|loopback"), "{e}");
        let e = HostJail::from_yaml("default: deny\nnetns: none\nnetwork:\n  - example.com\n")
            .unwrap_err()
            .to_string();
        assert!(e.contains("netns"), "{e}");
    }

    #[test]
    fn netns_composition_keeps_the_tighter_isolation() {
        let mut a = HostJail::deny();
        a.netns = Some(NetnsIsolation::Loopback);
        let mut b = HostJail::deny();
        b.netns = Some(NetnsIsolation::None);
        assert_eq!(intersect(&a, &b).netns, Some(NetnsIsolation::None));
        assert_eq!(intersect(&b, &a).netns, Some(NetnsIsolation::None));
        assert_eq!(union(&a, &b).netns, Some(NetnsIsolation::None));
        assert_eq!(
            union(&a, &HostJail::deny()).netns,
            Some(NetnsIsolation::Loopback)
        );
    }
}
