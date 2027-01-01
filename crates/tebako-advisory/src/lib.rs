#![forbid(unsafe_code)]

//! tebako-advisory — the vendored-crypto CVE feed monitor, the in-repo
//! seen-CVE ledger model and the shared advisory evidence shape used by
//! registry/index `advisories:` blocks (spec 04 §2, registry schema MINOR
//! 12; docs/vulnerability-process.md).
//!
//! The library is deliberately dependency-light (serde + serde_norway +
//! tebako-json + sha2) so the registry model can consume the advisory
//! types without growing the size-gated bootstrap. The one optional
//! capability is `http` (default ON; spec 53 §4.1): the `tebako-advisory
//! watch` feed acquisition fetches URL feeds in-process through
//! tebako-http; compiled out, a URL feed is the named `FeatureDisabled`
//! error. Tests drive fixtures and `file://` inputs only.

pub mod csaf;
pub mod error;
pub mod feed;
pub mod incident;
pub mod ledger;
pub mod model;
pub mod monitor;
pub mod openvex;
pub mod pins;
pub mod version;
pub mod vex;
pub mod watch;

pub use csaf::{
    csaf_advisory_document, products_from_cyclonedx, validate as validate_csaf, CsafProduct,
    CsafSummary, CsafVulnerability, CSAF_CATEGORY_ADVISORY, CSAF_CATEGORY_VEX, CSAF_FLAG_LABELS,
    CSAF_VERSION,
};
pub use error::{AdvisoryError, EX_IO, EX_MALFORMED, EX_UNAVAILABLE};
pub use feed::{
    parse_feed, parse_feed_document, parse_kev_catalog, FeedDocument, KevCatalog, KevEntry,
    NormalizedAdvisory,
};
pub use incident::{
    csaf_document, format_rfc3339, incident_timeline, parse_rfc3339, recheck_timeline,
    timeline_document, timeline_findings, timeline_yaml, vex_document_json, AffectedProduct,
    ClockEntry, DeadlineKind, DeadlineRow, IncidentDocument, IncidentRecord, IncidentTimeline,
    TimelineDocument, TimelineFinding, ARTICLE14_REGULATION, INCIDENT_SCHEMA_VERSION,
};
pub use ledger::{
    issue_actions, update_ledger, IssueAction, IssueDisposition, Ledger, ADVISORY_ISSUE_LABEL,
};
pub use model::{
    AdvisoriesFragment, AdvisoryBlock, AdvisoryEntry, AdvisoryStatus, Severity,
    ADVISORIES_SCHEMA_VERSION, LEDGER_SCHEMA_VERSION,
};
pub use monitor::{
    advisories_fragment_yaml, findings_json, findings_text, findings_yaml, issue_actions_json,
    merge_advisories, scan, scan_merged, ScanResult,
};
pub use openvex::{
    derive_vex_statements, vex_document, vex_document_text, vex_statement_key, vulnerability_json,
    vulnerability_url, Inventory,
};
pub use pins::{ComponentPin, PinsDocument, PINS_SCHEMA_VERSION};
pub use version::{parse_ghsa_range, Bound, Interval, Version};
pub use vex::{
    derive_justification, status_advisory_entries, vex_json, VexState, OPENVEX_CONTEXT,
    VEX_SCHEMA_VERSION,
};
pub use watch::{
    acquire_feed, watch, ExploitedFinding, WatchFeed, WatchResult,
};
