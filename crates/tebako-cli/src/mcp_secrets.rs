//! Secret delivery by inherited file descriptor (spec 51 §4.2): the
//! `TEBAKO_SECRET_FDS` contract.
//!
//! A secret never travels through an environment variable, an argv token
//! or the journal. The gateway's launcher hands the gateway one open file
//! descriptor per secret and names them:
//!
//! ```text
//! TEBAKO_SECRET_FDS=API_TOKEN=3,GITHUB_TOKEN=5
//! ```
//!
//! — a comma-separated list of `<name>=<fd>` pairs, `<name>` the secret's
//! name and `<fd>` a descriptor of the gateway process that holds the
//! secret's bytes. The gateway never reads the value: it knows only names
//! and descriptor numbers. On a call it hands the payload process exactly
//! the descriptors of the agent policy's granted secret names (`agent.
//! secrets`, spec 51 §2), and rewrites the child's `TEBAKO_SECRET_FDS` to
//! the granted pairs alone; every other secret descriptor is marked
//! close-on-exec so it cannot leak into the payload, and every granted
//! one is made inheritable (the launcher may have handed it to the
//! gateway close-on-exec).
//!
//! The payload reads its secret from the descriptor it is told about —
//! `cat <&3`, `IO.for_fd(3).read`, … — and the value is in no
//! environment, no argument and no journal record.

/// The environment contract: in the gateway's environment the pairs the
/// launcher handed it; in a payload's environment the granted pairs only.
pub const SECRET_FDS_ENV: &str = "TEBAKO_SECRET_FDS";

/// The journal `reason=` class of a secret-delivery refusal (spec 51 §5).
pub const REASON: &str = "secrets";

/// The secret name grammar: one env-like token (letters, digits,
/// underscore; not starting with a digit).
pub fn valid_secret_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// One `<name>=<fd>` pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretFd {
    pub name: String,
    pub fd: i32,
}

/// The gateway's parsed `TEBAKO_SECRET_FDS` contract.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SecretFds {
    entries: Vec<SecretFd>,
}

impl SecretFds {
    /// Parse the contract text. Every failure is a named message (the
    /// caller fails closed when the identity's policy declares secrets).
    pub fn parse(text: &str) -> Result<SecretFds, String> {
        let mut entries: Vec<SecretFd> = Vec::new();
        for raw in text.split(',') {
            let token = raw.trim();
            if token.is_empty() {
                continue;
            }
            let Some((name, fd)) = token.split_once('=') else {
                return Err(format!(
                    "{SECRET_FDS_ENV} entry {token:?} is not <name>=<fd>"
                ));
            };
            if !valid_secret_name(name) {
                return Err(format!(
                    "{SECRET_FDS_ENV} entry names {name:?} — a secret name is [A-Za-z_][A-Za-z0-9_]*"
                ));
            }
            let fd: i32 = fd.parse().map_err(|_| {
                format!("{SECRET_FDS_ENV} entry {name:?}: descriptor {fd:?} is not a number")
            })?;
            if fd < 3 {
                return Err(format!(
                    "{SECRET_FDS_ENV} entry {name:?}: descriptor {fd} is reserved (stdin/stdout/stderr); secrets ride descriptors 3 and above"
                ));
            }
            if entries.iter().any(|e| e.name == name) {
                return Err(format!("{SECRET_FDS_ENV} names the secret {name:?} twice"));
            }
            if entries.iter().any(|e| e.fd == fd) {
                return Err(format!(
                    "{SECRET_FDS_ENV} gives descriptor {fd} to two secrets"
                ));
            }
            entries.push(SecretFd {
                name: name.to_string(),
                fd,
            });
        }
        Ok(SecretFds { entries })
    }

    /// Parse the gateway's environment contract (`None` = no pairs).
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Result<SecretFds, String> {
        match get(SECRET_FDS_ENV) {
            Some(text) => SecretFds::parse(&text),
            None => Ok(SecretFds::default()),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The pairs an identity may receive: the policy's `secrets:`
    /// allowlist intersected with the contract, in contract order.
    pub fn granted(&self, allowed: &[String]) -> Vec<SecretFd> {
        self.entries
            .iter()
            .filter(|e| allowed.iter().any(|name| name == &e.name))
            .cloned()
            .collect()
    }

    /// The gateway's own secret descriptors, in contract order.
    pub fn descriptors(&self) -> Vec<i32> {
        self.entries.iter().map(|e| e.fd).collect()
    }
}

/// The child's `TEBAKO_SECRET_FDS` value: the granted pairs only, or
/// `None` when nothing is granted (the variable is not set at all).
pub fn child_spec(granted: &[SecretFd]) -> Option<String> {
    if granted.is_empty() {
        return None;
    }
    Some(
        granted
            .iter()
            .map(|s| format!("{}={}", s.name, s.fd))
            .collect::<Vec<_>>()
            .join(","),
    )
}

/// The descriptor inheritance of one spawn: the granted descriptors are
/// made inheritable (a launcher may have handed them to the gateway
/// close-on-exec) and every other secret descriptor the gateway holds is
/// marked close-on-exec, so a payload can never read a secret its
/// identity was not granted.
#[cfg(unix)]
pub fn configure_inherited_fds(
    cmd: &mut std::process::Command,
    granted: &[SecretFd],
    gateway_descriptors: &[i32],
) {
    use std::os::unix::process::CommandExt as _;
    // Ours is the one quarantine for this FFI: `pre_exec` runs between
    // fork and exec, where only async-signal-safe calls are allowed —
    // `fcntl(F_SETFD)` on descriptor numbers is exactly that, and the
    // closure allocates nothing.
    let grant_fds: Vec<i32> = granted.iter().map(|s| s.fd).collect();
    let withhold: Vec<i32> = gateway_descriptors
        .iter()
        .copied()
        .filter(|fd| !grant_fds.contains(fd))
        .collect();
    unsafe {
        cmd.pre_exec(move || {
            for fd in &withhold {
                libc::fcntl(*fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            for fd in &grant_fds {
                libc::fcntl(*fd, libc::F_SETFD, 0);
            }
            Ok(())
        });
    }
}

/// Windows has no inherited-descriptor contract: the caller refuses a
/// call whose identity is granted secrets by name.
#[cfg(not(unix))]
pub fn configure_inherited_fds(
    _cmd: &mut std::process::Command,
    _granted: &[SecretFd],
    _gateway_descriptors: &[i32],
) {
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_contract_parses_pairs_in_order_and_refuses_malformed_tokens() {
        let fds = SecretFds::parse("API_TOKEN=3, GITHUB_TOKEN=5").unwrap();
        assert_eq!(fds.descriptors(), vec![3, 5]);
        assert_eq!(
            fds.granted(&["GITHUB_TOKEN".to_string()]),
            vec![SecretFd {
                name: "GITHUB_TOKEN".to_string(),
                fd: 5
            }]
        );
        assert!(SecretFds::parse("API_TOKEN").is_err());
        assert!(SecretFds::parse("9TOKEN=3").is_err());
        assert!(SecretFds::parse("API_TOKEN=2").is_err());
        assert!(SecretFds::parse("API_TOKEN=3,API_TOKEN=4").is_err());
        assert!(SecretFds::parse("API_TOKEN=3,OTHER=3").is_err());
        assert!(SecretFds::parse("").unwrap().is_empty());
    }

    #[test]
    fn the_child_is_told_only_the_granted_pairs() {
        let fds = SecretFds::parse("API_TOKEN=3,GITHUB_TOKEN=5").unwrap();
        let granted = fds.granted(&["API_TOKEN".to_string()]);
        assert_eq!(child_spec(&granted).as_deref(), Some("API_TOKEN=3"));
        assert_eq!(child_spec(&[]), None);
    }

    #[test]
    fn secret_names_are_one_env_like_token() {
        assert!(valid_secret_name("API_TOKEN"));
        assert!(valid_secret_name("_x1"));
        assert!(!valid_secret_name("1TOKEN"));
        assert!(!valid_secret_name("API-TOKEN"));
        assert!(!valid_secret_name("API TOKEN"));
        assert!(!valid_secret_name(""));
    }
}
