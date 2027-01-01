//! The agent egress policy (spec 51 §4.1): a deny-by-default network
//! allowlist — `host`, `host:port` or an IPv4 CIDR — on the agent identity
//! policy, and the match a payload's declared network grant is checked
//! against at admission (spec 46 §4.7).
//!
//! The allowlist is a CEILING over the payload manifest's declared
//! `capabilities.host.network` grants, never a grant of its own (spec 08
//! §4; the tighten-only law): a declared grant outside the allowlist is
//! refused by name (`reason=egress`, `EX_TEBAKO_JAIL`) before a process is
//! planned, and a grant inside it stays the payload's own — the composed
//! `TEBAKO_JAIL net:` axis is the manifest request unchanged. An absent
//! allowlist denies every declared grant (a payload that requests no
//! network is unaffected).
//!
//! The entry grammar is the jail's own `NetGrant` (`host[:port]`), plus
//! the CIDR host form (`10.0.0.0/8[:port]`) so a network range can be
//! granted without enumerating hosts; an entry without a port grants any
//! port, while a grant requesting any port (`net:example.com`) is only
//! covered by an entry that also names no port (a ceiling is never
//! widened by a narrower entry).
//!
//! Where the denial takes effect: the gateway plans no process for a
//! grant the identity may not use (the named refusal + journal record).
//! The surviving grant is enforced against the payload's sockets by the
//! jail's network axis (spec 08 §2) and its kernel-hardened tier — the
//! gateway itself makes no outbound connection of its own for a call
//! (cache-only, spec 46 §9).

use tpkg::jail::NetGrant;

/// The journal `reason=` class of an egress refusal (spec 51 §5).
pub const REASON: &str = "egress";

#[derive(Debug, Clone, PartialEq, Eq)]
enum HostMatch {
    /// A DNS name or IPv4 literal, equal to the grant's host.
    Name(String),
    /// An IPv4 CIDR: an IPv4 literal grant inside `base/prefix`.
    Cidr { base: u32, prefix: u8 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EgressEntry {
    host: HostMatch,
    /// `None` = any port.
    port: Option<u16>,
}

impl EgressEntry {
    fn parse(raw: &str) -> Result<EgressEntry, String> {
        let grant =
            NetGrant::parse(raw).map_err(|e| format!("network allowlist entry {raw:?}: {e}"))?;
        let host = match grant.host.split_once('/') {
            Some((base, prefix)) => {
                let base: std::net::Ipv4Addr = base.parse().map_err(|_| {
                    format!(
                        "network allowlist entry {raw:?}: a CIDR host must be an IPv4 network (a.b.c.d/<0-32>)"
                    )
                })?;
                let prefix: u8 = prefix.parse().map_err(|_| {
                    format!("network allowlist entry {raw:?}: the CIDR prefix is not a number")
                })?;
                if prefix > 32 {
                    return Err(format!(
                        "network allowlist entry {raw:?}: the CIDR prefix {prefix} is out of range (0-32)"
                    ));
                }
                HostMatch::Cidr {
                    base: u32::from(base),
                    prefix,
                }
            }
            None => HostMatch::Name(grant.host),
        };
        Ok(EgressEntry {
            host,
            port: grant.port,
        })
    }

    fn to_spec(&self) -> String {
        let host = match &self.host {
            HostMatch::Name(name) => name.clone(),
            HostMatch::Cidr { base, prefix } => {
                format!("{}/{}", std::net::Ipv4Addr::from(*base), prefix)
            }
        };
        match self.port {
            Some(port) => format!("{host}:{port}"),
            None => host,
        }
    }

    /// Whether this entry covers `grant` on both axes.
    fn covers(&self, grant: &NetGrant) -> bool {
        let port_ok = match (self.port, grant.port) {
            (None, _) => true,
            (Some(entry), Some(grant)) => entry == grant,
            // The grant requests every port; a port-specific entry never
            // covers it.
            (Some(_), None) => false,
        };
        if !port_ok {
            return false;
        }
        match &self.host {
            HostMatch::Name(name) => *name == grant.host,
            HostMatch::Cidr { base, prefix } => {
                let Ok(ip) = grant.host.parse::<std::net::Ipv4Addr>() else {
                    return false;
                };
                let mask = if *prefix == 0 {
                    0
                } else {
                    u32::MAX << (32 - u32::from(*prefix))
                };
                (u32::from(ip) & mask) == (*base & mask)
            }
        }
    }
}

/// An agent identity's egress allowlist (spec 51 §2 `agent.network.allow`).
/// Empty = deny every declared network grant.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EgressAllowlist {
    entries: Vec<EgressEntry>,
}

impl EgressAllowlist {
    /// Parse the allowlist entries through the one holder grammar
    /// (`NetGrant`, plus the CIDR host form). A malformed entry fails
    /// closed: the policy document is refused, never partially applied.
    pub fn parse(entries: &[String]) -> Result<EgressAllowlist, String> {
        let mut out = Vec::new();
        for raw in entries {
            out.push(EgressEntry::parse(raw)?);
        }
        Ok(EgressAllowlist { entries: out })
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether the identity may use this payload-declared network grant.
    pub fn allows(&self, grant: &NetGrant) -> bool {
        self.entries.iter().any(|e| e.covers(grant))
    }

    /// The allowlist in the `NetGrant` spelling, comma-joined (the
    /// diagnostic / `agent list` form).
    pub fn to_spec(&self) -> String {
        self.entries
            .iter()
            .map(EgressEntry::to_spec)
            .collect::<Vec<_>>()
            .join(",")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(entries: &[&str]) -> EgressAllowlist {
        EgressAllowlist::parse(&entries.iter().map(|e| e.to_string()).collect::<Vec<_>>()).unwrap()
    }

    fn grant(text: &str) -> NetGrant {
        NetGrant::parse(text).unwrap()
    }

    #[test]
    fn host_and_port_must_both_be_covered() {
        let allow = list(&["api.example.com:443", "cdn.example.com"]);
        assert!(allow.allows(&grant("api.example.com:443")));
        assert!(!allow.allows(&grant("api.example.com:8443")));
        assert!(!allow.allows(&grant("api.example.com")));
        assert!(allow.allows(&grant("cdn.example.com:443")));
        assert!(allow.allows(&grant("cdn.example.com")));
        assert!(!allow.allows(&grant("evil.example.com:443")));
    }

    #[test]
    fn cidr_entries_cover_ipv4_grants_only() {
        let allow = list(&["10.0.0.0/8:443"]);
        assert!(allow.allows(&grant("10.20.30.40:443")));
        assert!(!allow.allows(&grant("10.20.30.40:80")));
        assert!(!allow.allows(&grant("11.0.0.1:443")));
        assert!(!allow.allows(&grant("api.example.com:443")));
        let wide = list(&["192.168.1.0/24"]);
        assert!(wide.allows(&grant("192.168.1.7:8080")));
        assert!(!wide.allows(&grant("192.168.2.7:8080")));
    }

    #[test]
    fn the_empty_allowlist_denies_every_grant() {
        let allow = EgressAllowlist::default();
        assert!(allow.is_empty());
        assert!(!allow.allows(&grant("api.example.com:443")));
        assert!(!allow.allows(&grant("10.0.0.1")));
    }

    #[test]
    fn malformed_entries_fail_closed() {
        assert!(EgressAllowlist::parse(&["10.0.0.0/33".to_string()]).is_err());
        assert!(EgressAllowlist::parse(&["not-a-cidr/8".to_string()]).is_err());
        assert!(EgressAllowlist::parse(&["api.example.com:99999".to_string()]).is_err());
        assert!(EgressAllowlist::parse(&["api.example.com:notaport".to_string()]).is_err());
    }

    #[test]
    fn spec_round_trips() {
        let allow = list(&["api.example.com:443", "10.0.0.0/8"]);
        assert_eq!(allow.to_spec(), "api.example.com:443,10.0.0.0/8");
        assert_eq!(list(&[]).to_spec(), "");
    }
}
