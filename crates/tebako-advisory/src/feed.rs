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

pub(crate) fn severity_from_score(score: f64) -> Severity {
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

/// One parsed feed document: affected-range advisories (OSV, GHSA, NVD,
/// CSAF 2.0) or a known-exploited catalogue (CISA KEV — an exploitation
/// signal keyed by CVE id, never an affected-range source).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedDocument {
    Advisories(Vec<NormalizedAdvisory>),
    Kev(KevCatalog),
}

/// Detect the feed document kind (OSV, GHSA, NVD, CSAF 2.0, CISA KEV)
/// and parse it. Unsupported or malformed shapes are named refusals.
pub fn parse_feed_document(
    input: &str,
    text: &str,
    pins: &PinsDocument,
) -> Result<FeedDocument, AdvisoryError> {
    let value = tebako_json::parse(text).map_err(|e| AdvisoryError::Json {
        what: format!("advisory feed {input}"),
        reason: e,
    })?;
    if is_csaf_document(&value) {
        return Ok(FeedDocument::Advisories(parse_csaf_document(
            input, &value, pins,
        )?));
    }
    if is_kev_catalog(&value) {
        return Ok(FeedDocument::Kev(parse_kev_catalog(input, &value)?));
    }
    parse_advisory_feed(input, &value, pins).map(FeedDocument::Advisories)
}

/// Detect the affected-range feed document kind and parse it into
/// normalized advisories matched to the pinned components. A CISA KEV
/// catalogue is refused by name here — it carries no affected version
/// ranges; `watch` (spec 53 §4.1) is the verb that matches it.
pub fn parse_feed(
    input: &str,
    text: &str,
    pins: &PinsDocument,
) -> Result<Vec<NormalizedAdvisory>, AdvisoryError> {
    match parse_feed_document(input, text, pins)? {
        FeedDocument::Advisories(advisories) => Ok(advisories),
        FeedDocument::Kev(_) => Err(feed_err(
            input,
            "a CISA KEV catalogue is a known-exploited signal keyed by CVE id, not an affected-version-range feed — pass it to `watch`, which matches the listed CVE ids against the feed advisories' ids",
        )),
    }
}

fn parse_advisory_feed(
    input: &str,
    value: &Json,
    pins: &PinsDocument,
) -> Result<Vec<NormalizedAdvisory>, AdvisoryError> {
    let mut out = Vec::new();
    match value {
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
                let vulns = field_array(input, value, "vulns", "OSV envelope")?
                    .ok_or_else(|| feed_err(input, "OSV envelope 'vulns' must be an array"))?;
                for vuln in vulns {
                    parse_osv_advisory(input, vuln, pins, &mut out)?;
                }
            } else if value.find("vulnerabilities").is_some() {
                let items = field_array(input, value, "vulnerabilities", "NVD envelope")?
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
                let items =
                    field_array(input, value, "advisories", "GHSA envelope")?.ok_or_else(|| {
                        feed_err(input, "GHSA envelope 'advisories' must be an array")
                    })?;
                for item in items {
                    parse_ghsa_advisory(input, item, pins, &mut out)?;
                }
            } else if value.find("ghsa_id").is_some() {
                parse_ghsa_advisory(input, value, pins, &mut out)?;
            } else if value.find("id").is_some() && value.find("affected").is_some() {
                parse_osv_advisory(input, value, pins, &mut out)?;
            } else {
                return Err(feed_err(
                    input,
                    "unrecognized advisory feed envelope (expected an OSV vulns envelope, a GHSA advisories envelope, an NVD vulnerabilities envelope, a CSAF 2.0 document or a CISA KEV catalogue)",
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

// ---------------------------------------------------------------------
// CSAF 2.0 documents (producer advisories and VEX profile documents)
// ---------------------------------------------------------------------

/// A CSAF 2.0 document carries `document.csaf_version`; that is the one
/// discriminator (the CSAF advisory and the CSAF VEX profile document
/// share it — the `category` says which one it is).
fn is_csaf_document(value: &Json) -> bool {
    value
        .find("document")
        .map(|document| document.find("csaf_version").is_some())
        .unwrap_or(false)
}

/// The package `(name, version)` a purl names. `pkg:generic/botan@3.13.0`
/// → (`botan`, `3.13.0`); a purl without a version or a non-`pkg:` id is
/// a named refusal — the advisory cannot be bounded to a version.
fn purl_package(
    input: &str,
    context: &str,
    product_id: &str,
) -> Result<(String, String), AdvisoryError> {
    let Some(rest) = product_id.strip_prefix("pkg:") else {
        return Err(feed_err(
            input,
            format!("{context}: product id '{product_id}' is not a purl (pkg:<type>/<name>@<version>) — cannot map it to a pinned component"),
        ));
    };
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let Some((path, version)) = rest.split_once('@') else {
        return Err(feed_err(
            input,
            format!("{context}: purl '{product_id}' carries no '@<version>' — cannot bound an affected version"),
        ));
    };
    if version.trim().is_empty() {
        return Err(feed_err(
            input,
            format!("{context}: purl '{product_id}' carries an empty version"),
        ));
    }
    let path = match path.split_once('/') {
        Some((_, package)) => package,
        None => {
            return Err(feed_err(
                input,
                format!("{context}: purl '{product_id}' names no package path"),
            ))
        }
    };
    let name = path.rsplit('/').next().unwrap_or(path);
    if name.trim().is_empty() {
        return Err(feed_err(
            input,
            format!("{context}: purl '{product_id}' names no package"),
        ));
    }
    Ok((name.to_string(), version.to_string()))
}

fn collect_csaf_products(
    input: &str,
    branches: &[Json],
    out: &mut Vec<(String, String)>,
) -> Result<(), AdvisoryError> {
    for branch in branches {
        if !matches!(branch, Json::Object(_)) {
            return Err(feed_err(
                input,
                "CSAF product_tree: branches entries must be objects",
            ));
        }
        if let Some(product) = branch.find("product") {
            let id = require_str(input, product, "product_id", "CSAF product_tree product")?;
            if let Some(helper) = product.find("product_identification_helper") {
                if let Some(purl) =
                    field_str(input, helper, "purl", "CSAF product_tree product helper")?
                {
                    if !out.iter().any(|(existing, _)| existing == id) {
                        out.push((id.to_string(), purl.to_string()));
                    }
                }
            }
        }
        if let Some(nested) = branch.find("branches") {
            match nested {
                Json::Array(inner) => collect_csaf_products(input, inner, out)?,
                _ => {
                    return Err(feed_err(
                        input,
                        "CSAF product_tree: a branch's nested 'branches' must be an array",
                    ))
                }
            }
        }
    }
    Ok(())
}

fn parse_csaf_severity(
    input: &str,
    context: &str,
    vulnerability: &Json,
) -> Result<Severity, AdvisoryError> {
    let mut best = Severity::Unknown;
    let Some(scores) = field_array(input, vulnerability, "scores", context)? else {
        return Ok(best);
    };
    for score in scores {
        let Some(v3) = score.find("cvss_v3") else {
            continue;
        };
        let severity = if let Some(text) = field_str(input, v3, "baseSeverity", context)? {
            Some(parse_severity_str(
                text,
                input,
                &format!("{context} scores.cvss_v3.baseSeverity"),
            )?)
        } else if let Some(value) = v3.find("baseScore") {
            let text = match value {
                Json::Number(n) => n.as_str(),
                Json::String(s) => s.as_str(),
                _ => {
                    return Err(feed_err(
                        input,
                        format!("{context}: scores.cvss_v3.baseScore must be numeric"),
                    ))
                }
            };
            let parsed = text.parse::<f64>().map_err(|_| {
                feed_err(
                    input,
                    format!("{context}: invalid scores.cvss_v3.baseScore '{text}'"),
                )
            })?;
            Some(severity_from_score(parsed))
        } else {
            None
        };
        if let Some(severity) = severity {
            best = best.max(severity);
        }
    }
    Ok(best)
}

fn csaf_summary(
    input: &str,
    context: &str,
    vulnerability: &Json,
) -> Result<Option<String>, AdvisoryError> {
    if let Some(notes) = field_array(input, vulnerability, "notes", context)? {
        let mut preferred = None;
        let mut first = None;
        for note in notes {
            let text = field_str(input, note, "text", context)?;
            let Some(text) = text.filter(|t| !t.trim().is_empty()) else {
                continue;
            };
            if first.is_none() {
                first = Some(text.to_string());
            }
            if matches!(
                field_str(input, note, "category", context)?,
                Some("description") | Some("summary")
            ) {
                preferred = Some(text.to_string());
                break;
            }
        }
        if preferred.is_some() {
            return Ok(preferred);
        }
        if first.is_some() {
            return Ok(first);
        }
    }
    Ok(field_str(input, vulnerability, "title", context)?
        .filter(|t| !t.trim().is_empty())
        .map(str::to_string))
}

fn csaf_references(
    input: &str,
    context: &str,
    vulnerability: &Json,
) -> Result<Vec<String>, AdvisoryError> {
    let mut out = Vec::new();
    if let Some(items) = field_array(input, vulnerability, "references", context)? {
        for item in items {
            let url = match item {
                Json::String(url) => Some(url.as_str()),
                Json::Object(_) => field_str(input, item, "url", context)?,
                _ => {
                    return Err(feed_err(
                        input,
                        format!("{context}: references entries must be strings or objects"),
                    ))
                }
            };
            if let Some(url) = url.filter(|u| !u.trim().is_empty()) {
                if !out.iter().any(|existing| existing == url) {
                    out.push(url.to_string());
                }
            }
        }
    }
    Ok(out)
}

/// Parse a CSAF 2.0 document into normalized advisories. Only
/// `product_status.known_affected` product ids create affected ranges
/// (an exact purl version each): `known_not_affected` and
/// `under_investigation` are another producer's determinations and never
/// mark a pin unaffected on this pin's behalf (fail closed); `fixed`
/// product ids supply the fixed versions of the component.
fn parse_csaf_document(
    input: &str,
    doc: &Json,
    pins: &PinsDocument,
) -> Result<Vec<NormalizedAdvisory>, AdvisoryError> {
    let document = doc
        .find("document")
        .ok_or_else(|| feed_err(input, "CSAF document carries no 'document' object"))?;
    let version = require_str(input, document, "csaf_version", "CSAF document")?;
    if version != "2.0" {
        return Err(feed_err(
            input,
            format!(
                "CSAF document declares csaf_version '{version}'; this monitor reads CSAF 2.0 only"
            ),
        ));
    }
    let mut out = Vec::new();
    let mut products: Vec<(String, String)> = Vec::new();
    if let Some(tree) = doc.find("product_tree") {
        if let Some(branches) = field_array(input, tree, "branches", "CSAF product_tree")? {
            collect_csaf_products(input, branches, &mut products)?;
        }
    }
    let Some(vulnerabilities) = field_array(input, doc, "vulnerabilities", "CSAF document")? else {
        return Ok(out);
    };
    let resolve_product = |context: &str,
                           product_id: &str|
     -> Result<(String, String), AdvisoryError> {
        let purl = if product_id.starts_with("pkg:") {
            product_id.to_string()
        } else {
            products
                .iter()
                .find(|(id, _)| id == product_id)
                .map(|(_, purl)| purl.clone())
                .ok_or_else(|| {
                    feed_err(
                        input,
                        format!("{context}: product id '{product_id}' has no product_tree entry carrying a purl"),
                    )
                })?
        };
        purl_package(input, context, &purl)
    };
    for (index, vulnerability) in vulnerabilities.iter().enumerate() {
        if !matches!(vulnerability, Json::Object(_)) {
            return Err(feed_err(
                input,
                format!("CSAF vulnerabilities[{index}] must be a JSON object"),
            ));
        }
        let context = format!("CSAF vulnerabilities[{index}]");
        let mut ids: Vec<String> = Vec::new();
        if let Some(cve) = field_str(input, vulnerability, "cve", &context)? {
            if !cve.trim().is_empty() {
                ids.push(cve.to_string());
            }
        }
        if let Some(items) = field_array(input, vulnerability, "ids", &context)? {
            for item in items {
                let text = require_str(input, item, "text", &format!("{context} ids"))?;
                if !text.trim().is_empty() && !ids.iter().any(|id| id == text) {
                    ids.push(text.to_string());
                }
            }
        }
        if ids.is_empty() {
            return Err(feed_err(
                input,
                format!("{context}: carries neither 'cve' nor 'ids[]' — the advisory has no id"),
            ));
        }
        let primary_id = ids
            .iter()
            .find(|id| id.starts_with("CVE-"))
            .cloned()
            .unwrap_or_else(|| ids[0].clone());
        let aliases: Vec<String> = ids
            .iter()
            .filter(|id| **id != primary_id)
            .cloned()
            .collect();
        let summary = csaf_summary(input, &context, vulnerability)?;
        let severity = parse_csaf_severity(input, &context, vulnerability)?;
        let references = csaf_references(input, &context, vulnerability)?;
        let product_status = vulnerability.find("product_status").ok_or_else(|| {
            feed_err(
                input,
                format!(
                    "{context}: carries no product_status object — cannot map affected products"
                ),
            )
        })?;
        let statuses = |key: &str| -> Result<Vec<String>, AdvisoryError> {
            let Some(items) = field_array(input, product_status, key, &context)? else {
                return Ok(Vec::new());
            };
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let id = as_str(item).ok_or_else(|| {
                    feed_err(
                        input,
                        format!("{context}: product_status.{key} entries must be strings"),
                    )
                })?;
                out.push(id.to_string());
            }
            Ok(out)
        };
        let mut fixed_by_component: Vec<(String, Vec<String>)> = Vec::new();
        for product_id in statuses("fixed")? {
            let (name, version) =
                resolve_product(&format!("{context} product_status.fixed"), &product_id)?;
            if let Some(component) = pins.component(&name) {
                match fixed_by_component
                    .iter_mut()
                    .find(|(component_name, _)| component_name == &component.name)
                {
                    Some((_, versions)) => {
                        if !versions.iter().any(|v| v == &version) {
                            versions.push(version);
                        }
                    }
                    None => fixed_by_component.push((component.name.clone(), vec![version])),
                }
            }
        }
        for product_id in statuses("known_affected")? {
            let (name, version) = resolve_product(
                &format!("{context} product_status.known_affected"),
                &product_id,
            )?;
            let Some(component) = pins.component(&name) else {
                continue;
            };
            let parsed = parse_version(
                &version,
                input,
                &format!("{context} known_affected purl version"),
            )?;
            out.push(NormalizedAdvisory {
                primary_id: primary_id.clone(),
                aliases: aliases.clone(),
                component: component.name.clone(),
                severity,
                summary: summary.clone(),
                references: references.clone(),
                intervals: vec![Interval {
                    start: Some(Bound::Inclusive(parsed.clone())),
                    end: Some(Bound::Inclusive(parsed)),
                }],
                fixed_versions: fixed_by_component
                    .iter()
                    .find(|(component_name, _)| component_name == &component.name)
                    .map(|(_, versions)| versions.clone())
                    .unwrap_or_default(),
            });
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------
// CISA KEV (known-exploited catalogue)
// ---------------------------------------------------------------------

/// One CISA KEV row: a CVE id known to be exploited in the wild.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KevEntry {
    /// The CVE id (`cveID`).
    pub cve_id: String,
    /// The vendor (`vendorProject`).
    pub vendor: String,
    /// The product (`product`).
    pub product: String,
    /// The date the entry was added (`dateAdded`), as the feed spells it.
    pub date_added: String,
    pub short_description: Option<String>,
    pub required_action: Option<String>,
}

/// The CISA KEV catalogue: an exploitation signal keyed by CVE id. It
/// carries no affected version ranges — never an affected-range source.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KevCatalog {
    pub title: Option<String>,
    pub entries: Vec<KevEntry>,
}

impl KevCatalog {
    /// The catalogue row for a CVE id, when the catalogue lists it.
    pub fn entry(&self, cve_id: &str) -> Option<&KevEntry> {
        self.entries.iter().find(|entry| entry.cve_id == cve_id)
    }
}

fn is_kev_catalog(value: &Json) -> bool {
    match value.find("vulnerabilities") {
        Some(Json::Array(items)) => items.iter().any(|item| item.find("cveID").is_some()),
        _ => false,
    }
}

/// Parse a CISA KEV JSON catalogue (fail closed on a malformed row).
pub fn parse_kev_catalog(input: &str, value: &Json) -> Result<KevCatalog, AdvisoryError> {
    let what = "CISA KEV catalogue";
    let title = field_str(input, value, "title", what)?.map(str::to_string);
    let items = field_array(input, value, "vulnerabilities", what)?.ok_or_else(|| {
        feed_err(
            input,
            "CISA KEV catalogue carries no 'vulnerabilities' array",
        )
    })?;
    let mut entries = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let context = format!("{what} vulnerabilities[{index}]");
        if !matches!(item, Json::Object(_)) {
            return Err(feed_err(input, format!("{context} must be a JSON object")));
        }
        let cve_id = require_str(input, item, "cveID", &context)?;
        if cve_id.trim().is_empty() {
            return Err(feed_err(
                input,
                format!("{context}: cveID must not be empty"),
            ));
        }
        let vendor = require_str(input, item, "vendorProject", &context)?;
        let product = require_str(input, item, "product", &context)?;
        let date_added = require_str(input, item, "dateAdded", &context)?;
        if date_added.trim().is_empty() {
            return Err(feed_err(
                input,
                format!("{context}: dateAdded must not be empty"),
            ));
        }
        entries.push(KevEntry {
            cve_id: cve_id.to_string(),
            vendor: vendor.to_string(),
            product: product.to_string(),
            date_added: date_added.to_string(),
            short_description: field_str(input, item, "shortDescription", &context)?
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string),
            required_action: field_str(input, item, "requiredAction", &context)?
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string),
        });
    }
    entries.sort_by(|a, b| a.cve_id.cmp(&b.cve_id));
    entries.dedup_by(|a, b| a.cve_id == b.cve_id);
    Ok(KevCatalog { title, entries })
}
