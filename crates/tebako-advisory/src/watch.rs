//! The compliance watch pipeline (spec 53 §4.1, tebako#1459): acquire the
//! declared feed documents, classify each one (OSV, GHSA, NVD, CSAF 2.0,
//! CISA KEV), match the advisories against the declared pins, append the
//! results to the seen-CVE ledger and report the known-exploited ids
//! (CISA KEV ∩ matched advisories).
//!
//! Acquisition is a local path, a `file://` URL, or — online, with the
//! `http` feature compiled in — an `http(s)://` URL fetched in-process
//! through the stack's one HTTPS client (`tebako-http`: ureq + rustls with
//! the bundled roots, spec 00 invariant 1). `--offline` refuses a URL by
//! name; a build without the feature refuses it as `FeatureDisabled` —
//! never a silent fallback to the local files.

use crate::error::{feed_err, io_err, AdvisoryError};
use crate::feed::{parse_feed_document, FeedDocument, KevCatalog, NormalizedAdvisory};
use crate::ledger::{issue_actions, update_ledger, IssueAction, Ledger};
use crate::model::AdvisoryEntry;
use crate::monitor::{evaluate, merge_advisories};
use crate::pins::PinsDocument;

/// One ingested feed document: the advisories it carried and, for a CISA
/// KEV catalogue, the known-exploited rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchFeed {
    pub input: String,
    pub advisories: Vec<NormalizedAdvisory>,
    pub kev: Option<KevCatalog>,
}

/// One matched advisory that a known-exploited catalogue lists: the CVE
/// id, the affected component/pin and the catalogue's `dateAdded`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExploitedFinding {
    pub id: String,
    pub component: String,
    pub pin: String,
    pub status: String,
    pub date_added: String,
}

/// The watch result: the same shape the scan produces plus the feeds
/// ingested and the known-exploited findings.
pub struct WatchResult {
    pub findings: Vec<AdvisoryEntry>,
    pub ledger: Ledger,
    pub issues: Vec<IssueAction>,
    pub exploited: Vec<ExploitedFinding>,
    pub feeds: Vec<WatchFeed>,
}

/// The local path of a path or `file://` input; `None` for an HTTP(S) URL.
pub fn local_input(input: &str) -> Result<Option<String>, AdvisoryError> {
    if input.starts_with("http://") || input.starts_with("https://") {
        return Ok(None);
    }
    match input.strip_prefix("file://") {
        Some(rest) => Ok(Some(percent_decode(input, rest)?)),
        None => Ok(Some(input.to_string())),
    }
}

fn percent_decode(input: &str, text: &str) -> Result<String, AdvisoryError> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(io_err(input, "truncated percent escape"));
            }
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3])
                .map_err(|_| io_err(input, "invalid percent escape"))?;
            let byte = u8::from_str_radix(hex, 16)
                .map_err(|_| io_err(input, format!("invalid percent escape '%{hex}'")))?;
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|e| io_err(input, format!("file:// path is not UTF-8: {e}")))
}

/// Acquire one feed document's text. `offline` refuses every URL by name.
pub fn acquire_feed(input: &str, offline: bool) -> Result<String, AdvisoryError> {
    match local_input(input)? {
        Some(path) => {
            std::fs::read_to_string(&path).map_err(|e| io_err(path, e.to_string()))
        }
        None => {
            if offline {
                return Err(feed_err(
                    input,
                    "network feeds are disabled in --offline mode — pass the fetched document as a local path or file:// URL",
                ));
            }
            fetch_url(input)
        }
    }
}

#[cfg(feature = "http")]
fn fetch_url(input: &str) -> Result<String, AdvisoryError> {
    let bytes = tebako_http::get(input)
        .map_err(|e| feed_err(input, format!("cannot fetch the feed in-process: {e}")))?;
    String::from_utf8(bytes)
        .map_err(|e| feed_err(input, format!("the fetched feed is not UTF-8: {e}")))
}

#[cfg(not(feature = "http"))]
fn fetch_url(input: &str) -> Result<String, AdvisoryError> {
    Err(AdvisoryError::FeatureDisabled {
        feature: "http".to_string(),
        what: format!("fetching the url feed {input}"),
    })
}

fn exploited_findings(findings: &[AdvisoryEntry], catalogs: &[&KevCatalog]) -> Vec<ExploitedFinding> {
    let mut out: Vec<ExploitedFinding> = Vec::new();
    for finding in findings {
        let mut ids: Vec<&str> = vec![finding.id.as_str()];
        ids.extend(finding.aliases.iter().map(String::as_str));
        for catalog in catalogs {
            for id in &ids {
                let Some(entry) = catalog.entry(id) else {
                    continue;
                };
                let duplicate = out.iter().any(|existing| {
                    existing.id == entry.cve_id
                        && existing.component == finding.component
                        && existing.pin == finding.pin
                });
                if !duplicate {
                    out.push(ExploitedFinding {
                        id: entry.cve_id.clone(),
                        component: finding.component.clone(),
                        pin: finding.pin.clone(),
                        status: finding.status.as_str().to_string(),
                        date_added: entry.date_added.clone(),
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| {
        a.id.cmp(&b.id)
            .then_with(|| a.component.cmp(&b.component))
            .then_with(|| a.pin.cmp(&b.pin))
    });
    out
}

/// Run the watch pipeline over already-acquired feed texts. Deterministic:
/// the same pins, ledger and feed bytes give the same findings, ledger,
/// issue plan and exploited set.
pub fn watch(
    pins: &PinsDocument,
    previous: &Ledger,
    feed_texts: &[(String, String)],
    issue_label: &str,
) -> Result<WatchResult, AdvisoryError> {
    pins.validate()?;
    previous.validate()?;
    let mut advisories: Vec<NormalizedAdvisory> = Vec::new();
    let mut feeds: Vec<WatchFeed> = Vec::new();
    let mut catalog: Vec<KevCatalog> = Vec::new();
    for (input, text) in feed_texts {
        match parse_feed_document(input, text, pins)? {
            FeedDocument::Advisories(list) => {
                advisories.extend(list.iter().cloned());
                feeds.push(WatchFeed {
                    input: input.clone(),
                    advisories: list,
                    kev: None,
                });
            }
            FeedDocument::Kev(kev) => {
                // Several KEV catalogues collapse into one known-exploited
                // set: the union by CVE id, first listing wins.
                match catalog.iter_mut().next() {
                    Some(existing) => {
                        for entry in &kev.entries {
                            if existing.entry(&entry.cve_id).is_none() {
                                existing.entries.push(entry.clone());
                            }
                        }
                        existing.entries.sort_by(|a, b| a.cve_id.cmp(&b.cve_id));
                    }
                    None => catalog.push(kev.clone()),
                }
                feeds.push(WatchFeed {
                    input: input.clone(),
                    advisories: Vec::new(),
                    kev: Some(kev),
                });
            }
        }
    }
    let merged = merge_advisories(&advisories)?;
    let findings = evaluate(pins, &merged, previous)?;
    for (i, finding) in findings.iter().enumerate() {
        finding.validate(&format!("finding {i}"))?;
    }
    let ledger = update_ledger(previous, &findings)?;
    let issues = issue_actions(previous, &findings, issue_label);
    let catalog_refs: Vec<&KevCatalog> = catalog.iter().collect();
    let exploited = exploited_findings(&findings, &catalog_refs);
    Ok(WatchResult {
        findings,
        ledger,
        issues,
        exploited,
        feeds,
    })
}
