//! Version parsing and comparison for vendored-dependency pins and
//! advisory ranges. Numeric dotted versions with optional semver-style
//! prerelease tags (`0.19.0-rc.1`), plus the bound/interval shapes the
//! OSV, GHSA and NVD feeds express.

use std::cmp::Ordering;

use crate::error::{feed_err, AdvisoryError};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum PrePart {
    Numeric(u64),
    Alpha(String),
}

/// A parsed version. Equality and ordering are semantic (leading `v`,
/// build metadata ignored); [`Version::as_str`] preserves the spelling the
/// input carried.
#[derive(Debug, Clone)]
pub struct Version {
    raw: String,
    core: Vec<u64>,
    pre: Vec<PrePart>,
}

impl Version {
    pub fn parse(raw: &str, context: &str) -> Result<Version, AdvisoryError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(AdvisoryError::Version {
                value: raw.to_string(),
                context: context.to_string(),
            });
        }
        let mut body = trimmed;
        if let Some(rest) = body.strip_prefix('v').or_else(|| body.strip_prefix('V')) {
            if rest.starts_with(|c: char| c.is_ascii_digit()) {
                body = rest;
            }
        }
        let body = body.split_once('+').map(|(v, _)| v).unwrap_or(body);
        let (core_str, pre_str) = match body.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (body, None),
        };
        let bad = || AdvisoryError::Version {
            value: raw.to_string(),
            context: context.to_string(),
        };
        if core_str.is_empty() {
            return Err(bad());
        }
        let mut core = Vec::new();
        for part in core_str.split('.') {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad());
            }
            core.push(part.parse::<u64>().map_err(|_| bad())?);
        }
        let mut pre = Vec::new();
        if let Some(pre_str) = pre_str {
            if pre_str.is_empty() {
                return Err(bad());
            }
            for part in pre_str.split('.') {
                if part.is_empty() {
                    return Err(bad());
                }
                if part.bytes().all(|b| b.is_ascii_digit()) {
                    pre.push(PrePart::Numeric(part.parse::<u64>().map_err(|_| bad())?));
                } else if part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                    pre.push(PrePart::Alpha(part.to_string()));
                } else {
                    return Err(bad());
                }
            }
        }
        Ok(Version {
            raw: trimmed.to_string(),
            core,
            pre,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.raw
    }
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let len = self.core.len().max(other.core.len());
        for i in 0..len {
            let a = self.core.get(i).copied().unwrap_or(0);
            let b = other.core.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => {}
                ord => return ord,
            }
        }
        match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => self.pre.cmp(&other.pre),
        }
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.raw)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bound {
    Inclusive(Version),
    Exclusive(Version),
}

impl Bound {
    pub fn version(&self) -> &Version {
        match self {
            Bound::Inclusive(v) | Bound::Exclusive(v) => v,
        }
    }
}

/// A half-open or closed version interval. `None` on either side is
/// unbounded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interval {
    pub start: Option<Bound>,
    pub end: Option<Bound>,
}

impl Interval {
    pub fn contains(&self, v: &Version) -> bool {
        let start_ok = match &self.start {
            None => true,
            Some(Bound::Inclusive(s)) => v >= s,
            Some(Bound::Exclusive(s)) => v > s,
        };
        let end_ok = match &self.end {
            None => true,
            Some(Bound::Inclusive(e)) => v <= e,
            Some(Bound::Exclusive(e)) => v < e,
        };
        start_ok && end_ok
    }

    /// Upper bounds are fix boundaries: a pin beyond them is fixed-in-pin.
    pub fn upper_bound(&self) -> Option<&Version> {
        self.end.as_ref().map(Bound::version)
    }
}

fn stronger_start(current: Option<Bound>, candidate: Bound) -> Bound {
    match current {
        None => candidate,
        Some(existing) => match existing.version().cmp(candidate.version()) {
            Ordering::Less => candidate,
            Ordering::Greater => existing,
            Ordering::Equal => match (existing, candidate) {
                (Bound::Exclusive(v), _) | (_, Bound::Exclusive(v)) => Bound::Exclusive(v),
                (Bound::Inclusive(v), _) => Bound::Inclusive(v),
            },
        },
    }
}

fn stronger_end(current: Option<Bound>, candidate: Bound) -> Bound {
    match current {
        None => candidate,
        Some(existing) => match existing.version().cmp(candidate.version()) {
            Ordering::Greater => candidate,
            Ordering::Less => existing,
            Ordering::Equal => match (existing, candidate) {
                (Bound::Exclusive(v), _) | (_, Bound::Exclusive(v)) => Bound::Exclusive(v),
                (Bound::Inclusive(v), _) => Bound::Inclusive(v),
            },
        },
    }
}

/// Parse a GHSA vulnerability range (`< 3.14.1`, `>= 3.7.0, < 3.14.1`,
/// `= 3.13.0`, …) into an [`Interval`].
pub fn parse_ghsa_range(range: &str, context: &str) -> Result<Interval, AdvisoryError> {
    let mut start: Option<Bound> = None;
    let mut end: Option<Bound> = None;
    let mut saw_clause = false;
    for raw in range.split(',') {
        let clause = raw.trim();
        if clause.is_empty() {
            return Err(feed_err(
                context,
                format!("empty clause in version range '{range}'"),
            ));
        }
        let (op, rest) = if let Some(rest) = clause.strip_prefix(">=") {
            (">=", rest)
        } else if let Some(rest) = clause.strip_prefix("<=") {
            ("<=", rest)
        } else if let Some(rest) = clause.strip_prefix("==") {
            ("=", rest)
        } else if let Some(rest) = clause.strip_prefix('>') {
            (">", rest)
        } else if let Some(rest) = clause.strip_prefix('<') {
            ("<", rest)
        } else if let Some(rest) = clause.strip_prefix('=') {
            ("=", rest)
        } else {
            ("=", clause)
        };
        let version = Version::parse(rest.trim(), &format!("{context} range '{range}'"))?;
        saw_clause = true;
        match op {
            ">=" => start = Some(stronger_start(start, Bound::Inclusive(version))),
            ">" => start = Some(stronger_start(start, Bound::Exclusive(version))),
            "<=" => end = Some(stronger_end(end, Bound::Inclusive(version))),
            "<" => end = Some(stronger_end(end, Bound::Exclusive(version))),
            "=" => {
                start = Some(stronger_start(start, Bound::Inclusive(version.clone())));
                end = Some(stronger_end(end, Bound::Inclusive(version)));
            }
            _ => {
                return Err(feed_err(
                    context,
                    format!("unsupported range operator in '{range}'"),
                ))
            }
        }
    }
    if !saw_clause {
        return Err(feed_err(context, format!("empty version range '{range}'")));
    }
    if let (Some(s), Some(e)) = (&start, &end) {
        match s.version().cmp(e.version()) {
            Ordering::Greater => {
                return Err(feed_err(
                    context,
                    format!(
                        "contradictory version range '{range}': lower bound exceeds upper bound"
                    ),
                ));
            }
            Ordering::Equal => {
                if matches!(s, Bound::Exclusive(_)) || matches!(e, Bound::Exclusive(_)) {
                    return Err(feed_err(
                        context,
                        format!("contradictory version range '{range}': empty interval"),
                    ));
                }
            }
            Ordering::Less => {}
        }
    }
    Ok(Interval { start, end })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s, "test").unwrap()
    }

    #[test]
    fn semantic_version_order_handles_zero_padding_and_prereleases() {
        assert!(v("3.14.1") > v("3.14.0"));
        assert_eq!(v("3.14"), v("3.14.0"));
        assert_eq!(v("v0.19.0-rc.1"), v("0.19.0-rc.1"));
        assert!(v("0.19.0-rc.1") < v("0.19.0-rc.2"));
        assert!(v("0.19.0-rc.2") < v("0.19.0"));
        assert!(v("0.19.0-rc.1") > v("0.18.9"));
        assert!(v("1.0.0-alpha") < v("1.0.0-alpha.1"));
        assert!(v("1.0.0-alpha") < v("1.0.0-beta"));
        assert!(Version::parse("not-a-version", "test").is_err());
        assert!(Version::parse("3.14.1-", "test").is_err());
    }

    #[test]
    fn ghsa_ranges_parse_and_match() {
        let range = parse_ghsa_range(">= 3.7.0, < 3.14.1", "test").unwrap();
        assert!(!range.contains(&v("3.6.9")));
        assert!(range.contains(&v("3.7.0")));
        assert!(range.contains(&v("3.13.0")));
        assert!(!range.contains(&v("3.14.1")));
        assert!(!range.contains(&v("3.14.2")));
        assert_eq!(range.upper_bound().map(Version::as_str), Some("3.14.1"));

        let lt = parse_ghsa_range("< 0.18", "test").unwrap();
        assert!(lt.contains(&v("0.17")));
        assert!(!lt.contains(&v("0.18")));

        assert!(parse_ghsa_range("> 2.0, <= 1.0", "test").is_err());
        assert!(parse_ghsa_range(">= 1.0, < 1.0", "test").is_err());
        assert!(parse_ghsa_range("", "test").is_err());
    }
}
