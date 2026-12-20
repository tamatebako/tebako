//! Feed parsing: OSV (JSON), GitHub Security Advisories (REST/list form)
//! and NVD CVE API 2.0 JSON, normalized into one advisory shape matched
//! against the vendored pin aliases. Malformed or unsupported feed
//! documents fail closed with a named error.

use tebako_json::Value as Json;

use crate::error::{feed_err, AdvisoryError};
use crate::model::Severity;
use crate::pins::PinsDocument;
use crate::version::{parse_ghsa_range, Bound, Interval, Version};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedAdvisory {
    /// The feed's own primary id (OSV id, GHSA id, CVE id).
    pub primary_id: String,
    /// Other ids reported by the feed (excluding `primary_id`).
    pub aliases: Vec<String>,
    pub component: String,
    pub severity: Severity,
    pub summary: Option<String>,
    pub references: Vec<String>,
    pub intervals: Vec<Interval>,
    /// Explicit fix versions (OSV `fixed` events, GHSA
    /// `first_patched_version`); interval upper bounds also count.
    pub fixed_versions: Vec<String>,
}

impl NormalizedAdvisory {
    pub fn all_ids(&self) -> Vec<String> {
        let mut ids = vec![self.primary_id.clone()];
        ids.extend(self.aliases.iter().cloned());
        ids
    }
}

fn as_str(value: &Json) -> Option<&str> {
    match value {
        Json::String(s) => Some(s.as_str()),
        _ => None,
    }
}

fn field_str<'a>(
    input: &str,
    object: &'a Json,
    key: &str,
    context: &str,
) -> Result<Option<&'a str>, AdvisoryError> {
    match object.find(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(feed_err(
            input,
            format!("{context}: field '{key}' must be a string"),
        )),
    }
}

fn require_str<'a>(
    input: &str,
    object: &'a Json,
    key: &str,
    context: &str,
) -> Result<&'a str, AdvisoryError> {
    field_str(input, object, key, context)?.ok_or_else(|| {
        feed_err(
            input,
            format!("{context}: required field '{key}' is missing"),
        )
    })
}

fn field_array<'a>(
    input: &str,
    object: &'a Json,
    key: &str,
    context: &str,
) -> Result<Option<&'a [Json]>, AdvisoryError> {
    match object.find(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Array(items)) => Ok(Some(items.as_slice())),
        Some(_) => Err(feed_err(
            input,
            format!("{context}: field '{key}' must be an array"),
        )),
    }
}

fn parse_version(value: &str, input: &str, context: &str) -> Result<Version, AdvisoryError> {
    Version::parse(value, context).map_err(|e| match e {
        AdvisoryError::Version { value, context } => {
            feed_err(input, format!("invalid version '{value}' in {context}"))
        }
        other => other,
    })
}

pub fn parse_severity_str(
    value: &str,
    input: &str,
    context: &str,
) -> Result<Severity, AdvisoryError> {
    match value.trim().to_ascii_lowercase().as_str() {
        "critical" => Ok(Severity::Critical),
        "high" => Ok(Severity::High),
        "medium" | "moderate" => Ok(Severity::Medium),
        "low" => Ok(Severity::Low),
        "none" | "unknown" => Ok(Severity::Unknown),
        other => Err(feed_err(
            input,
            format!("{context}: unrecognized severity '{other}'"),
        )),
    }
}

fn severity_from_score(score: f64) -> Severity {
    if score >= 9.0 {
        Severity::Critical
    } else if score >= 7.0 {
        Severity::High
    } else if score >= 4.0 {
        Severity::Medium
    } else if score > 0.0 {
        Severity::Low
    } else {
        Severity::Unknown
    }
}

fn roundup(value: f64) -> f64 {
    (value * 10.0).ceil() / 10.0
}

fn cvss_v3_severity(vector: &str, input: &str, context: &str) -> Result<Severity, AdvisoryError> {
    let mut av = None;
    let mut ac = None;
    let mut pr = None;
    let mut ui = None;
    let mut scope = None;
    let mut c = None;
    let mut i = None;
    let mut a = None;
    for part in vector.split('/') {
        let Some((key, value)) = part.split_once(':') else {
            continue;
        };
        match key {
            "AV" => av = Some(value),
            "AC" => ac = Some(value),
            "PR" => pr = Some(value),
            "UI" => ui = Some(value),
            "S" => scope = Some(value),
            "C" => c = Some(value),
            "I" => i = Some(value),
            "A" => a = Some(value),
            _ => {}
        }
    }
    let need = |opt: Option<&str>, name: &str| -> Result<String, AdvisoryError> {
        opt.map(str::to_string).ok_or_else(|| {
            feed_err(
                input,
                format!("{context}: CVSS v3 vector is missing metric {name}"),
            )
        })
    };
    let av = match need(av, "AV")?.as_str() {
        "N" => 0.85,
        "A" => 0.62,
        "L" => 0.55,
        "P" => 0.2,
        other => {
            return Err(feed_err(
                input,
                format!("{context}: invalid CVSS v3 AV '{other}'"),
            ))
        }
    };
    let ac = match need(ac, "AC")?.as_str() {
        "L" => 0.77,
        "H" => 0.44,
        other => {
            return Err(feed_err(
                input,
                format!("{context}: invalid CVSS v3 AC '{other}'"),
            ))
        }
    };
    let ui = match need(ui, "UI")?.as_str() {
        "N" => 0.85,
        "R" => 0.62,
        other => {
            return Err(feed_err(
                input,
                format!("{context}: invalid CVSS v3 UI '{other}'"),
            ))
        }
    };
    let scope_changed = match need(scope, "S")?.as_str() {
        "U" => false,
        "C" => true,
        other => {
            return Err(feed_err(
                input,
                format!("{context}: invalid CVSS v3 S '{other}'"),
            ))
        }
    };
    let pr = match (need(pr, "PR")?.as_str(), scope_changed) {
        ("N", _) => 0.85,
        ("L", false) => 0.62,
        ("L", true) => 0.68,
        ("H", false) => 0.27,
        ("H", true) => 0.5,
        (other, _) => {
            return Err(feed_err(
                input,
                format!("{context}: invalid CVSS v3 PR '{other}'"),
            ))
        }
    };
    let impact_metric = |value: &str, name: &str| -> Result<f64, AdvisoryError> {
        match value {
            "H" => Ok(0.56),
            "L" => Ok(0.22),
            "N" => Ok(0.0),
            other => Err(feed_err(
                input,
                format!("{context}: invalid CVSS v3 {name} '{other}'"),
            )),
        }
    };
    let c = impact_metric(&need(c, "C")?, "C")?;
    let i = impact_metric(&need(i, "I")?, "I")?;
    let a = impact_metric(&need(a, "A")?, "A")?;
    let iss = 1.0 - (1.0 - c) * (1.0 - i) * (1.0 - a);
    let impact = if scope_changed {
        7.52 * (iss - 0.029) - 3.25 * (iss - 0.02).powi(15)
    } else {
        6.42 * iss
    };
    let exploitability = 8.22 * av * ac * pr * ui;
    let score = if impact <= 0.0 {
        0.0
    } else if scope_changed {
        roundup((1.08 * (impact + exploitability)).min(10.0))
    } else {
        roundup((impact + exploitability).min(10.0))
    };
    Ok(severity_from_score(score))
}

fn parse_references(
    input: &str,
    object: &Json,
    context: &str,
) -> Result<Vec<String>, AdvisoryError> {
    let mut out = Vec::new();
    if let Some(items) = field_array(input, object, "references", context)? {
        for item in items {
            match item {
                Json::String(url) => {
                    if !url.trim().is_empty() {
                        out.push(url.clone());
                    }
                }
                Json::Object(_) => {
                    if let Some(url) = field_str(input, item, "url", context)? {
                        if !url.trim().is_empty() {
                            out.push(url.to_string());
                        }
                    }
                }
                _ => {
                    return Err(feed_err(
                        input,
                        format!("{context}: references entries must be strings or objects"),
                    ))
                }
            }
        }
    }
    if let Some(url) = field_str(input, object, "html_url", context)? {
        if !url.trim().is_empty() {
            out.push(url.to_string());
        }
    }
    Ok(out)
}

/// Detect the feed document kind and parse it into normalized advisories
/// matched to the pinned components.
pub fn parse_feed(
    input: &str,
    text: &str,
    pins: &PinsDocument,
) -> Result<Vec<NormalizedAdvisory>, AdvisoryError> {
    let value = tebako_json::parse(text).map_err(|e| AdvisoryError::Json {
        what: format!("advisory feed {input}"),
        reason: e,
    })?;
    let mut out = Vec::new();
    match &value {
        Json::Array(items) => {
            if items.is_empty() {
                return Ok(out);
            }
            let first = &items[0];
            if !matches!(first, Json::Object(_)) {
                return Err(feed_err(
                    input,
                    "advisory array entries must be JSON objects",
                ));
            }
            if first.find("cve").is_some() {
                for item in items {
                    let cve = item
                        .find("cve")
                        .ok_or_else(|| feed_err(input, "NVD array entry has no cve object"))?;
                    parse_nvd_cve(input, cve, pins, &mut out)?;
                }
            } else if first.find("ghsa_id").is_some() {
                for item in items {
                    parse_ghsa_advisory(input, item, pins, &mut out)?;
                }
            } else if first.find("affected").is_some()
                || (first.find("id").is_some() && first.find("aliases").is_some())
            {
                for item in items {
                    parse_osv_advisory(input, item, pins, &mut out)?;
                }
            } else {
                return Err(feed_err(
                    input,
                    "unrecognized advisory array entry shape (expected OSV, GHSA or NVD items)",
                ));
            }
        }
        Json::Object(_) => {
            if value.find("results").is_some() {
                return Err(feed_err(
                    input,
                    "OSV query/querybatch response envelopes lack affected ranges; use full advisory documents (for example /v1/vulns/<id> or a full export)",
                ));
            }
            if value.find("vulns").is_some() {
                let vulns = field_array(input, &value, "vulns", "OSV envelope")?
                    .ok_or_else(|| feed_err(input, "OSV envelope 'vulns' must be an array"))?;
                for vuln in vulns {
                    parse_osv_advisory(input, vuln, pins, &mut out)?;
                }
            } else if value.find("vulnerabilities").is_some() {
                let items = field_array(input, &value, "vulnerabilities", "NVD envelope")?
                    .ok_or_else(|| {
                        feed_err(input, "NVD envelope 'vulnerabilities' must be an array")
                    })?;
                for item in items {
                    let cve = item.find("cve").ok_or_else(|| {
                        feed_err(
                            input,
                            "NVD vulnerabilities entries must carry a 'cve' object",
                        )
                    })?;
                    parse_nvd_cve(input, cve, pins, &mut out)?;
                }
            } else if value.find("advisories").is_some() {
                let items = field_array(input, &value, "advisories", "GHSA envelope")?.ok_or_else(
                    || feed_err(input, "GHSA envelope 'advisories' must be an array"),
                )?;
                for item in items {
                    parse_ghsa_advisory(input, item, pins, &mut out)?;
                }
            } else if value.find("ghsa_id").is_some() {
                parse_ghsa_advisory(input, &value, pins, &mut out)?;
            } else if value.find("id").is_some() && value.find("affected").is_some() {
                parse_osv_advisory(input, &value, pins, &mut out)?;
            } else {
                return Err(feed_err(
                    input,
                    "unrecognized advisory feed envelope (expected OSV vulns, GHSA advisories or NVD vulnerabilities)",
                ));
            }
        }
        _ => {
            return Err(feed_err(
                input,
                "advisory feed root must be a JSON object or array",
            ))
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------
// OSV
// ---------------------------------------------------------------------

fn parse_osv_severity(input: &str, id: &str, vuln: &Json) -> Result<Severity, AdvisoryError> {
    let context = format!("OSV advisory {id}");
    for key in ["database_specific", "ecosystem_specific"] {
        if let Some(specific) = vuln.find(key) {
            if matches!(specific, Json::Object(_)) {
                if let Some(value) = field_str(input, specific, "severity", &context)? {
                    return parse_severity_str(value, input, &format!("{context} {key}.severity"));
                }
            }
        }
    }
    let mut best = Severity::Unknown;
    if let Some(items) = field_array(input, vuln, "severity", &context)? {
        for item in items {
            if let Some(score) = field_str(input, item, "score", &context)? {
                if score.starts_with("CVSS:3.") {
                    let severity = cvss_v3_severity(score, input, &format!("{context} severity"))?;
                    best = best.max(severity);
                }
            }
        }
    }
    Ok(best)
}

fn parse_osv_events(
    input: &str,
    context: &str,
    events: &[Json],
) -> Result<(Vec<Interval>, Vec<String>), AdvisoryError> {
    let mut intervals = Vec::new();
    let mut fixed_versions = Vec::new();
    // Some(None) = open interval with no lower bound; Some(Some(v)) = open
    // interval introduced at v.
    let mut open: Option<Option<Version>> = None;
    for event in events {
        if !matches!(event, Json::Object(_)) {
            return Err(feed_err(
                input,
                format!("{context}: OSV range events must be objects"),
            ));
        }
        if let Some(introduced) = field_str(input, event, "introduced", context)? {
            let start = if introduced.trim() == "0" {
                None
            } else {
                Some(parse_version(introduced, input, context)?)
            };
            open = Some(start);
        } else if let Some(fixed) = field_str(input, event, "fixed", context)? {
            let version = parse_version(fixed, input, context)?;
            let start = open.take().flatten();
            intervals.push(Interval {
                start: start.map(Bound::Inclusive),
                end: Some(Bound::Exclusive(version)),
            });
            fixed_versions.push(fixed.to_string());
        } else if let Some(last) = field_str(input, event, "last_affected", context)? {
            let version = parse_version(last, input, context)?;
            let start = open.take().flatten();
            intervals.push(Interval {
                start: start.map(Bound::Inclusive),
                end: Some(Bound::Inclusive(version)),
            });
        } else if field_str(input, event, "limit", context)?.is_some() {
            // `limit` bounds the enumerated version list; the affected
            // range still ends at `fixed`/`last_affected` or stays open.
        } else {
            return Err(feed_err(
                input,
                format!("{context}: unrecognized OSV range event (expected introduced/fixed/last_affected/limit)"),
            ));
        }
    }
    if let Some(start) = open.take() {
        intervals.push(Interval {
            start: start.map(Bound::Inclusive),
            end: None,
        });
    }
    if intervals.is_empty() {
        return Err(feed_err(
            input,
            format!("{context}: OSV range produced no intervals"),
        ));
    }
    Ok((intervals, fixed_versions))
}

fn parse_osv_advisory(
    input: &str,
    vuln: &Json,
    pins: &PinsDocument,
    out: &mut Vec<NormalizedAdvisory>,
) -> Result<(), AdvisoryError> {
    if !matches!(vuln, Json::Object(_)) {
        return Err(feed_err(input, "OSV advisory entries must be JSON objects"));
    }
    let id = require_str(input, vuln, "id", "OSV advisory")?;
    if id.trim().is_empty() {
        return Err(feed_err(input, "OSV advisory has an empty id"));
    }
    let context = format!("OSV advisory {id}");
    let mut aliases = Vec::new();
    if let Some(items) = field_array(input, vuln, "aliases", &context)? {
        for item in items {
            let alias = as_str(item).ok_or_else(|| {
                feed_err(input, format!("{context}: aliases entries must be strings"))
            })?;
            if !alias.trim().is_empty() && alias != id {
                aliases.push(alias.to_string());
            }
        }
    }
    let summary = match field_str(input, vuln, "summary", &context)? {
        Some(summary) if !summary.trim().is_empty() => Some(summary.to_string()),
        _ => field_str(input, vuln, "details", &context)?
            .and_then(|details| details.lines().next())
            .filter(|line| !line.trim().is_empty())
            .map(str::to_string),
    };
    let severity = parse_osv_severity(input, id, vuln)?;
    let references = parse_references(input, vuln, &context)?;
    let affected = field_array(input, vuln, "affected", &context)?.ok_or_else(|| {
        feed_err(
            input,
            format!("{context}: required field 'affected' is missing"),
        )
    })?;
    for affected_entry in affected {
        if !matches!(affected_entry, Json::Object(_)) {
            return Err(feed_err(
                input,
                format!("{context}: affected entries must be objects"),
            ));
        }
        let package = affected_entry.find("package").ok_or_else(|| {
            feed_err(
                input,
                format!("{context}: affected entry has no package object"),
            )
        })?;
        let name = require_str(
            input,
            package,
            "name",
            &format!("{context} affected.package"),
        )?;
        let Some(component) = pins.component(name) else {
            continue;
        };
        let mut intervals = Vec::new();
        let mut fixed_versions = Vec::new();
        if let Some(ranges) = field_array(input, affected_entry, "ranges", &context)? {
            for range in ranges {
                if !matches!(range, Json::Object(_)) {
                    return Err(feed_err(
                        input,
                        format!("{context}: OSV ranges entries must be objects"),
                    ));
                }
                // Commit-addressed GIT ranges cannot map to a version pin;
                // version-addressed ECOSYSTEM/SEMVER ranges govern here.
                if field_str(input, range, "type", &context)? == Some("GIT") {
                    continue;
                }
                let events = field_array(input, range, "events", &context)?.ok_or_else(|| {
                    feed_err(input, format!("{context}: OSV range has no events array"))
                })?;
                let (ints, fixeds) = parse_osv_events(input, &context, events)?;
                intervals.extend(ints);
                fixed_versions.extend(fixeds);
            }
        }
        if intervals.is_empty() {
            if let Some(versions) = field_array(input, affected_entry, "versions", &context)? {
                for version in versions {
                    let raw = as_str(version).ok_or_else(|| {
                        feed_err(
                            input,
                            format!("{context}: affected.versions entries must be strings"),
                        )
                    })?;
                    let parsed =
                        parse_version(raw, input, &format!("{context} affected.versions"))?;
                    intervals.push(Interval {
                        start: Some(Bound::Inclusive(parsed.clone())),
                        end: Some(Bound::Inclusive(parsed)),
                    });
                }
            }
        }
        if intervals.is_empty() {
            return Err(feed_err(
                input,
                format!(
                    "{context}: no version ranges for matched component '{}'",
                    component.name
                ),
            ));
        }
        out.push(NormalizedAdvisory {
            primary_id: id.to_string(),
            aliases: aliases.clone(),
            component: component.name.clone(),
            severity,
            summary: summary.clone(),
            references: references.clone(),
            intervals,
            fixed_versions: fixed_versions.clone(),
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------
// GHSA (GitHub REST list / advisory object shape)
// ---------------------------------------------------------------------

fn parse_ghsa_version_value(
    input: &str,
    value: &Json,
    context: &str,
) -> Result<Option<String>, AdvisoryError> {
    match value {
        Json::Null => Ok(None),
        Json::String(s) if s.trim().is_empty() => Ok(None),
        Json::String(s) => {
            Version::parse(s, context).map_err(|e| match e {
                AdvisoryError::Version { value, context } => {
                    feed_err(input, format!("invalid version '{value}' in {context}"))
                }
                other => other,
            })?;
            Ok(Some(s.clone()))
        }
        Json::Object(_) => {
            if let Some(identifier) = field_str(input, value, "identifier", context)? {
                Version::parse(identifier, context).map_err(|e| match e {
                    AdvisoryError::Version { value, context } => {
                        feed_err(input, format!("invalid version '{value}' in {context}"))
                    }
                    other => other,
                })?;
                Ok(Some(identifier.to_string()))
            } else {
                Err(feed_err(
                    input,
                    format!("{context}: first_patched_version object has no identifier"),
                ))
            }
        }
        _ => Err(feed_err(
            input,
            format!("{context}: first_patched_version must be a string, object or null"),
        )),
    }
}

fn parse_ghsa_advisory(
    input: &str,
    advisory: &Json,
    pins: &PinsDocument,
    out: &mut Vec<NormalizedAdvisory>,
) -> Result<(), AdvisoryError> {
    if !matches!(advisory, Json::Object(_)) {
        return Err(feed_err(
            input,
            "GHSA advisory entries must be JSON objects",
        ));
    }
    let ghsa_id = require_str(input, advisory, "ghsa_id", "GHSA advisory")?;
    if ghsa_id.trim().is_empty() {
        return Err(feed_err(input, "GHSA advisory has an empty ghsa_id"));
    }
    let context = format!("GHSA advisory {ghsa_id}");
    let mut aliases = Vec::new();
    if let Some(cve_id) = field_str(input, advisory, "cve_id", &context)? {
        if !cve_id.trim().is_empty() && cve_id != ghsa_id {
            aliases.push(cve_id.to_string());
        }
    }
    if let Some(identifiers) = field_array(input, advisory, "identifiers", &context)? {
        for identifier in identifiers {
            let value = require_str(input, identifier, "value", &format!("{context} identifier"))?;
            if !value.trim().is_empty() && value != ghsa_id && !aliases.iter().any(|a| a == value) {
                aliases.push(value.to_string());
            }
        }
    }
    let severity_raw = field_str(input, advisory, "severity", &context)?.ok_or_else(|| {
        feed_err(
            input,
            format!("{context}: required field 'severity' is missing"),
        )
    })?;
    let severity = parse_severity_str(severity_raw, input, &format!("{context} severity"))?;
    let summary = field_str(input, advisory, "summary", &context)?
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    let references = parse_references(input, advisory, &context)?;
    let vulnerabilities =
        field_array(input, advisory, "vulnerabilities", &context)?.ok_or_else(|| {
            feed_err(
                input,
                format!("{context}: required field 'vulnerabilities' is missing"),
            )
        })?;
    for vulnerability in vulnerabilities {
        if !matches!(vulnerability, Json::Object(_)) {
            return Err(feed_err(
                input,
                format!("{context}: vulnerabilities entries must be objects"),
            ));
        }
        let package = vulnerability.find("package").ok_or_else(|| {
            feed_err(
                input,
                format!("{context}: vulnerability entry has no package object"),
            )
        })?;
        let name = require_str(
            input,
            package,
            "name",
            &format!("{context} vulnerabilities.package"),
        )?;
        let Some(component) = pins.component(name) else {
            continue;
        };
        let range = field_str(input, vulnerability, "vulnerable_version_range", &context)?
            .ok_or_else(|| {
                feed_err(
                    input,
                    format!(
                        "{context}: matched vulnerability for '{}' has no vulnerable_version_range",
                        component.name
                    ),
                )
            })?;
        if range.trim().is_empty() {
            return Err(feed_err(
                input,
                format!(
                    "{context}: matched vulnerability for '{}' has an empty vulnerable_version_range",
                    component.name
                ),
            ));
        }
        let interval =
            parse_ghsa_range(range, &format!("{input}: {context}")).map_err(|e| match e {
                AdvisoryError::Feed { reason, .. } => feed_err(input, reason),
                other => other,
            })?;
        let mut fixed_versions = Vec::new();
        if let Some(first_patched) = vulnerability.find("first_patched_version") {
            if let Some(version) = parse_ghsa_version_value(
                input,
                first_patched,
                &format!("{context} first_patched_version"),
            )? {
                fixed_versions.push(version);
            }
        }
        if let Some(patched) = field_array(input, vulnerability, "patched_versions", &context)? {
            for item in patched {
                let raw = as_str(item).ok_or_else(|| {
                    feed_err(
                        input,
                        format!("{context}: patched_versions entries must be strings"),
                    )
                })?;
                if !raw.trim().is_empty() {
                    parse_version(raw, input, &format!("{context} patched_versions"))?;
                    fixed_versions.push(raw.to_string());
                }
            }
        }
        out.push(NormalizedAdvisory {
            primary_id: ghsa_id.to_string(),
            aliases: aliases.clone(),
            component: component.name.clone(),
            severity,
            summary: summary.clone(),
            references: references.clone(),
            intervals: vec![interval],
            fixed_versions,
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------
// NVD CVE API 2.0
// ---------------------------------------------------------------------

fn parse_nvd_severity(input: &str, id: &str, cve: &Json) -> Result<Severity, AdvisoryError> {
    let context = format!("NVD {id}");
    let Some(metrics) = cve.find("metrics") else {
        return Ok(Severity::Unknown);
    };
    if !matches!(metrics, Json::Object(_)) {
        return Err(feed_err(
            input,
            format!("{context}: metrics must be an object"),
        ));
    }
    let mut best = Severity::Unknown;
    for key in [
        "cvssMetricV40",
        "cvssMetricV31",
        "cvssMetricV30",
        "cvssMetricV2",
    ] {
        let Some(items) = field_array(input, metrics, key, &context)? else {
            continue;
        };
        for item in items {
            let metric_context = format!("{context} metrics.{key}");
            let mut severity = None;
            if let Some(value) = field_str(input, item, "baseSeverity", &metric_context)? {
                severity = Some(parse_severity_str(
                    value,
                    input,
                    &format!("{metric_context}.baseSeverity"),
                )?);
            }
            if severity.is_none() {
                if let Some(cvss_data) = item.find("cvssData") {
                    if let Some(value) =
                        field_str(input, cvss_data, "baseSeverity", &metric_context)?
                    {
                        severity = Some(parse_severity_str(
                            value,
                            input,
                            &format!("{metric_context}.cvssData.baseSeverity"),
                        )?);
                    }
                }
            }
            if severity.is_none() {
                let score_value = item
                    .find("cvssData")
                    .and_then(|data| data.find("baseScore"))
                    .or_else(|| item.find("baseScore"));
                if let Some(score_value) = score_value {
                    let score_text = match score_value {
                        Json::Number(n) => n.as_str(),
                        Json::String(s) => s.as_str(),
                        _ => {
                            return Err(feed_err(
                                input,
                                format!("{metric_context}: baseScore must be numeric"),
                            ))
                        }
                    };
                    let score = score_text.parse::<f64>().map_err(|_| {
                        feed_err(
                            input,
                            format!("{metric_context}: invalid baseScore '{score_text}'"),
                        )
                    })?;
                    severity = Some(severity_from_score(score));
                }
            }
            if let Some(severity) = severity {
                best = best.max(severity);
            }
        }
    }
    Ok(best)
}

fn parse_cpe(
    input: &str,
    id: &str,
    criteria: &str,
) -> Result<(String, String, String), AdvisoryError> {
    let context = format!("NVD {id} cpeMatch");
    let parts: Vec<&str> = criteria.split(':').collect();
    if parts.len() < 6 || parts[0] != "cpe" || !parts[1].starts_with("2.") {
        return Err(feed_err(
            input,
            format!("{context}: unsupported CPE criteria '{criteria}'"),
        ));
    }
    if parts[4].is_empty() || parts[5].is_empty() {
        return Err(feed_err(
            input,
            format!("{context}: CPE criteria '{criteria}' has an empty product or version"),
        ));
    }
    Ok((
        parts[3].to_string(),
        parts[4].to_string(),
        parts[5].to_string(),
    ))
}

fn parse_nvd_interval(
    input: &str,
    id: &str,
    cpe_match: &Json,
    criteria_version: &str,
) -> Result<Interval, AdvisoryError> {
    let context = format!("NVD {id} cpeMatch");
    let start_inc = field_str(input, cpe_match, "versionStartIncluding", &context)?;
    let start_exc = field_str(input, cpe_match, "versionStartExcluding", &context)?;
    let end_inc = field_str(input, cpe_match, "versionEndIncluding", &context)?;
    let end_exc = field_str(input, cpe_match, "versionEndExcluding", &context)?;
    if start_inc.is_some() && start_exc.is_some() {
        return Err(feed_err(
            input,
            format!("{context}: both versionStartIncluding and versionStartExcluding are set"),
        ));
    }
    if end_inc.is_some() && end_exc.is_some() {
        return Err(feed_err(
            input,
            format!("{context}: both versionEndIncluding and versionEndExcluding are set"),
        ));
    }
    let has_bounds =
        start_inc.is_some() || start_exc.is_some() || end_inc.is_some() || end_exc.is_some();
    let wildcard = criteria_version == "*" || criteria_version == "-";
    if has_bounds && !wildcard {
        return Err(feed_err(
            input,
            format!(
                "{context}: CPE carries both exact version '{criteria_version}' and range bounds"
            ),
        ));
    }
    let start = if let Some(v) = start_inc {
        Some(Bound::Inclusive(parse_version(
            v,
            input,
            &format!("{context} versionStartIncluding"),
        )?))
    } else if let Some(v) = start_exc {
        Some(Bound::Exclusive(parse_version(
            v,
            input,
            &format!("{context} versionStartExcluding"),
        )?))
    } else {
        None
    };
    let end = if let Some(v) = end_inc {
        Some(Bound::Inclusive(parse_version(
            v,
            input,
            &format!("{context} versionEndIncluding"),
        )?))
    } else if let Some(v) = end_exc {
        Some(Bound::Exclusive(parse_version(
            v,
            input,
            &format!("{context} versionEndExcluding"),
        )?))
    } else {
        None
    };
    if !has_bounds && !wildcard {
        let version = parse_version(criteria_version, input, &format!("{context} CPE version"))?;
        return Ok(Interval {
            start: Some(Bound::Inclusive(version.clone())),
            end: Some(Bound::Inclusive(version)),
        });
    }
    Ok(Interval { start, end })
}

fn parse_nvd_cve(
    input: &str,
    cve: &Json,
    pins: &PinsDocument,
    out: &mut Vec<NormalizedAdvisory>,
) -> Result<(), AdvisoryError> {
    if !matches!(cve, Json::Object(_)) {
        return Err(feed_err(input, "NVD cve entries must be JSON objects"));
    }
    let id = require_str(input, cve, "id", "NVD cve")?;
    if id.trim().is_empty() {
        return Err(feed_err(input, "NVD cve entry has an empty id"));
    }
    let context = format!("NVD {id}");
    let summary = if let Some(descriptions) = field_array(input, cve, "descriptions", &context)? {
        let mut english = None;
        let mut first = None;
        for description in descriptions {
            let value = field_str(
                input,
                description,
                "value",
                &format!("{context} descriptions"),
            )?;
            let Some(value) = value else { continue };
            if first.is_none() {
                first = Some(value.to_string());
            }
            if field_str(
                input,
                description,
                "lang",
                &format!("{context} descriptions"),
            )? == Some("en")
            {
                english = Some(value.to_string());
                break;
            }
        }
        english.or(first)
    } else {
        None
    };
    let severity = parse_nvd_severity(input, id, cve)?;
    let references = parse_references(input, cve, &context)?;
    let Some(configurations) = field_array(input, cve, "configurations", &context)? else {
        return Ok(());
    };
    for configuration in configurations {
        let Some(nodes) = field_array(
            input,
            configuration,
            "nodes",
            &format!("{context} configuration"),
        )?
        else {
            continue;
        };
        for node in nodes {
            let Some(cpe_matches) =
                field_array(input, node, "cpeMatch", &format!("{context} node"))?
            else {
                continue;
            };
            for cpe_match in cpe_matches {
                let vulnerable = match cpe_match.find("vulnerable") {
                    None | Some(Json::Null) => true,
                    Some(Json::Bool(b)) => *b,
                    Some(_) => {
                        return Err(feed_err(
                            input,
                            format!("{context}: cpeMatch.vulnerable must be a boolean"),
                        ))
                    }
                };
                if !vulnerable {
                    continue;
                }
                let criteria = require_str(input, cpe_match, "criteria", &context)?;
                let (vendor, product, version) = parse_cpe(input, id, criteria)?;
                let component = pins
                    .component(&product)
                    .or_else(|| pins.component(&format!("{vendor}:{product}")));
                let Some(component) = component else {
                    continue;
                };
                let interval = parse_nvd_interval(input, id, cpe_match, &version)?;
                out.push(NormalizedAdvisory {
                    primary_id: id.to_string(),
                    aliases: Vec::new(),
                    component: component.name.clone(),
                    severity,
                    summary: summary.clone(),
                    references: references.clone(),
                    intervals: vec![interval],
                    fixed_versions: Vec::new(),
                });
            }
        }
    }
    Ok(())
}
