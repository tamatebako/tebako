//! Article 14 incident-reporting records (spec 45 §13): the CRA
//! reporting clock for actively exploited vulnerabilities and severe
//! incidents — early warning within 24 hours, vulnerability notification
//! within 72 hours, final report within 14 days of the awareness
//! timestamp — with the deterministic timeline record, the CSAF 2.0
//! document and the OpenVEX document derived from the same records.
//!
//! One owner: the incident document grammar and the deadline arithmetic
//! live here; `tebako advisory timeline` (tebako-cli) and the CRA
//! technical-documentation pack (`tebako compliance cra`) render through
//! this module, never through a second copy of the clock.

use serde::{Deserialize, Serialize};

use crate::error::{invalid, yaml_err, AdvisoryError};
use crate::model::Severity;
use crate::vex::OPENVEX_CONTEXT;

/// The schema MAJOR of an incident document.
pub const INCIDENT_SCHEMA_VERSION: u32 = 1;

/// The regulation the clock comes from.
pub const ARTICLE14_REGULATION: &str =
    "Regulation (EU) 2024/2847 (Cyber Resilience Act), Article 14";

/// One affected product of an incident.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AffectedProduct {
    pub product: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purl: Option<String>,
}

/// One incident record: the manufacturer's awareness timestamp and the
/// three delivered-at timestamps of the Article 14 clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncidentRecord {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cve: Option<String>,
    #[serde(default)]
    pub severity: Severity,
    pub affected_products: Vec<AffectedProduct>,
    /// RFC 3339 UTC — when the manufacturer became aware of the actively
    /// exploited vulnerability or the severe incident.
    pub awareness_at: String,
    /// RFC 3339 UTC — when the 24 h early warning was delivered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub early_warning_at: Option<String>,
    /// RFC 3339 UTC — when the 72 h notification was delivered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification_at: Option<String>,
    /// RFC 3339 UTC — when the 14 d final report was delivered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_report_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
    /// The CSIRT / ENISA channel the reports were sent to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_to: Option<String>,
}

/// The authored incident document (`incidents.yaml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncidentDocument {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    #[serde(default)]
    pub incidents: Vec<IncidentRecord>,
}

impl IncidentDocument {
    /// An empty document: no incidents declared.
    pub fn empty() -> IncidentDocument {
        IncidentDocument {
            schema_version: Some(INCIDENT_SCHEMA_VERSION),
            incidents: Vec::new(),
        }
    }

    pub fn from_yaml(text: &str) -> Result<IncidentDocument, AdvisoryError> {
        let doc: IncidentDocument = serde_norway::from_str(text)
            .map_err(|e| yaml_err("Article 14 incident document", e.to_string()))?;
        doc.validate()?;
        Ok(doc)
    }

    pub fn to_yaml(&self) -> Result<String, AdvisoryError> {
        serde_norway::to_string(self)
            .map_err(|e| yaml_err("Article 14 incident document", e.to_string()))
    }

    pub fn validate(&self) -> Result<(), AdvisoryError> {
        let what = "Article 14 incident document";
        match self.schema_version {
            None => {
                return Err(AdvisoryError::SchemaVersion {
                    what: what.to_string(),
                    declared: None,
                    spoken: INCIDENT_SCHEMA_VERSION,
                })
            }
            Some(v) if v != INCIDENT_SCHEMA_VERSION => {
                return Err(AdvisoryError::SchemaVersion {
                    what: what.to_string(),
                    declared: Some(v),
                    spoken: INCIDENT_SCHEMA_VERSION,
                })
            }
            Some(_) => {}
        }
        let mut ids: Vec<&str> = Vec::with_capacity(self.incidents.len());
        for (i, incident) in self.incidents.iter().enumerate() {
            incident.validate(&format!("{what} incidents[{i}]"))?;
            if ids.contains(&incident.id.as_str()) {
                return Err(invalid(
                    what,
                    format!("duplicate incident id '{}'", incident.id),
                ));
            }
            ids.push(&incident.id);
        }
        Ok(())
    }
}

impl IncidentRecord {
    pub fn validate(&self, context: &str) -> Result<(), AdvisoryError> {
        let check = |field: &str, value: &str| -> Result<(), AdvisoryError> {
            if value.trim().is_empty() {
                return Err(invalid(context, format!("{field} must not be empty")));
            }
            Ok(())
        };
        check("id", &self.id)?;
        if self.id.chars().any(char::is_whitespace) {
            return Err(invalid(
                context,
                format!("id '{}' must not contain whitespace", self.id),
            ));
        }
        check("title", &self.title)?;
        if let Some(cve) = &self.cve {
            check("cve", cve)?;
            if cve.chars().any(char::is_whitespace) {
                return Err(invalid(
                    context,
                    format!("cve '{cve}' must not contain whitespace"),
                ));
            }
        }
        if self.affected_products.is_empty() {
            return Err(invalid(
                context,
                "affected_products must name at least one product",
            ));
        }
        for (i, product) in self.affected_products.iter().enumerate() {
            check(&format!("affected_products[{i}].product"), &product.product)?;
            check(&format!("affected_products[{i}].version"), &product.version)?;
            if let Some(purl) = &product.purl {
                check(&format!("affected_products[{i}].purl"), purl)?;
            }
        }
        let awareness = parse_rfc3339(&self.awareness_at).ok_or_else(|| {
            invalid(
                context,
                format!(
                    "awareness_at '{}' is not an RFC 3339 UTC timestamp (YYYY-MM-DDTHH:MM:SSZ)",
                    self.awareness_at
                ),
            )
        })?;
        for (field, value) in [
            ("early_warning_at", &self.early_warning_at),
            ("notification_at", &self.notification_at),
            ("final_report_at", &self.final_report_at),
        ] {
            if let Some(text) = value {
                let secs = parse_rfc3339(text).ok_or_else(|| {
                    invalid(
                        context,
                        format!(
                            "{field} '{text}' is not an RFC 3339 UTC timestamp (YYYY-MM-DDTHH:MM:SSZ)"
                        ),
                    )
                })?;
                if secs < awareness {
                    return Err(invalid(
                        context,
                        format!(
                            "{field} '{text}' is earlier than awareness_at '{}'",
                            self.awareness_at
                        ),
                    ));
                }
            }
        }
        for (field, value) in [
            ("description", &self.description),
            ("remediation", &self.remediation),
            ("reported_to", &self.reported_to),
        ] {
            if let Some(text) = value {
                check(field, text)?;
            }
        }
        Ok(())
    }

    fn delivered_at(&self, kind: DeadlineKind) -> Option<&str> {
        match kind {
            DeadlineKind::EarlyWarning => self.early_warning_at.as_deref(),
            DeadlineKind::Notification => self.notification_at.as_deref(),
            DeadlineKind::FinalReport => self.final_report_at.as_deref(),
        }
    }
}

/// The three deadlines of the Article 14 clock, counted from awareness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadlineKind {
    EarlyWarning,
    Notification,
    FinalReport,
}

impl DeadlineKind {
    pub const ALL: [DeadlineKind; 3] = [
        DeadlineKind::EarlyWarning,
        DeadlineKind::Notification,
        DeadlineKind::FinalReport,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            DeadlineKind::EarlyWarning => "early-warning",
            DeadlineKind::Notification => "notification",
            DeadlineKind::FinalReport => "final-report",
        }
    }

    /// The deadline in seconds after awareness.
    pub fn delay_secs(self) -> u64 {
        match self {
            DeadlineKind::EarlyWarning => 24 * 3600,
            DeadlineKind::Notification => 72 * 3600,
            DeadlineKind::FinalReport => 14 * 86_400,
        }
    }

    /// The human spelling of the clock window.
    pub fn window(self) -> &'static str {
        match self {
            DeadlineKind::EarlyWarning => "24h",
            DeadlineKind::Notification => "72h",
            DeadlineKind::FinalReport => "14d",
        }
    }

    /// The named failure a missed or late deadline produces.
    pub fn finding(self) -> &'static str {
        match self {
            DeadlineKind::EarlyWarning => "article14-early-warning-missed",
            DeadlineKind::Notification => "article14-notification-missed",
            DeadlineKind::FinalReport => "article14-final-report-missed",
        }
    }
}

/// One deadline row of the rendered timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeadlineRow {
    pub kind: String,
    pub within: String,
    pub deadline: String,
    #[serde(default)]
    pub delivered_at: Option<String>,
    /// `met` | `late` | `pending` | `missed`
    pub status: String,
}

/// One incident's timeline as rendered (and verified).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncidentTimeline {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cve: Option<String>,
    pub severity: String,
    pub awareness_at: String,
    pub affected_products: Vec<AffectedProduct>,
    pub deadlines: Vec<DeadlineRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_to: Option<String>,
}

/// One row of the Article 14 clock declaration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockEntry {
    pub kind: String,
    pub within: String,
    pub seconds: u64,
}

/// The rendered Article 14 timeline record (`article-14/timeline.yaml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineDocument {
    pub schema_version: u32,
    pub regulation: String,
    /// The as-of timestamp the statuses were evaluated at.
    pub generated_at: String,
    /// `declared` (an incident document was supplied) or `none`.
    pub source: String,
    pub clock: Vec<ClockEntry>,
    pub incidents: Vec<IncidentTimeline>,
}

/// A missed or late Article 14 deadline — the named failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineFinding {
    pub code: &'static str,
    pub incident: String,
    pub kind: &'static str,
    pub deadline: String,
    pub detail: String,
}

impl std::fmt::Display for TimelineFinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: incident {} {} deadline {} — {}",
            self.code, self.incident, self.kind, self.deadline, self.detail
        )
    }
}

pub fn clock_entries() -> Vec<ClockEntry> {
    DeadlineKind::ALL
        .iter()
        .map(|kind| ClockEntry {
            kind: kind.as_str().to_string(),
            within: kind.window().to_string(),
            seconds: kind.delay_secs(),
        })
        .collect()
}

fn deadline_at(awareness: &str, kind: DeadlineKind) -> Result<(u64, String), AdvisoryError> {
    let base = parse_rfc3339(awareness).ok_or_else(|| {
        invalid(
            "Article 14 incident timeline",
            format!("awareness_at '{awareness}' is not an RFC 3339 UTC timestamp"),
        )
    })?;
    let at = base.saturating_add(kind.delay_secs());
    Ok((at, format_rfc3339(at)))
}

/// The timeline of one incident with each deadline's status evaluated at
/// `as_of`:
///
/// - `met` — delivered at or before the deadline;
/// - `late` — delivered, but after the deadline;
/// - `pending` — not delivered, and the deadline is still ahead;
/// - `missed` — not delivered, and the deadline has passed.
pub fn incident_timeline(
    incident: &IncidentRecord,
    as_of_unix: u64,
) -> Result<IncidentTimeline, AdvisoryError> {
    let mut deadlines = Vec::with_capacity(DeadlineKind::ALL.len());
    for kind in DeadlineKind::ALL {
        let (deadline_unix, deadline) = deadline_at(&incident.awareness_at, kind)?;
        let delivered_at = incident.delivered_at(kind).map(str::to_string);
        let status = match &delivered_at {
            Some(text) => {
                let delivered = parse_rfc3339(text).ok_or_else(|| {
                    invalid(
                        "Article 14 incident timeline",
                        format!(
                            "{} '{text}' is not an RFC 3339 UTC timestamp",
                            kind.as_str()
                        ),
                    )
                })?;
                if delivered <= deadline_unix {
                    "met"
                } else {
                    "late"
                }
            }
            None => {
                if as_of_unix > deadline_unix {
                    "missed"
                } else {
                    "pending"
                }
            }
        };
        deadlines.push(DeadlineRow {
            kind: kind.as_str().to_string(),
            within: kind.window().to_string(),
            deadline,
            delivered_at,
            status: status.to_string(),
        });
    }
    Ok(IncidentTimeline {
        id: incident.id.clone(),
        title: incident.title.clone(),
        cve: incident.cve.clone(),
        severity: incident.severity.as_str().to_string(),
        awareness_at: incident.awareness_at.clone(),
        affected_products: incident.affected_products.clone(),
        deadlines,
        description: incident.description.clone(),
        remediation: incident.remediation.clone(),
        reported_to: incident.reported_to.clone(),
    })
}

/// The full timeline record evaluated at `as_of`.
pub fn timeline_document(
    doc: &IncidentDocument,
    as_of: &str,
    source: &str,
) -> Result<TimelineDocument, AdvisoryError> {
    let as_of_unix = parse_rfc3339(as_of).ok_or_else(|| {
        invalid(
            "Article 14 incident timeline",
            format!("as-of timestamp '{as_of}' is not an RFC 3339 UTC timestamp"),
        )
    })?;
    let mut incidents: Vec<IncidentTimeline> = doc
        .incidents
        .iter()
        .map(|incident| incident_timeline(incident, as_of_unix))
        .collect::<Result<_, _>>()?;
    incidents.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(TimelineDocument {
        schema_version: INCIDENT_SCHEMA_VERSION,
        regulation: ARTICLE14_REGULATION.to_string(),
        generated_at: as_of.to_string(),
        source: source.to_string(),
        clock: clock_entries(),
        incidents,
    })
}

/// Render the timeline record as YAML.
pub fn timeline_yaml(
    doc: &IncidentDocument,
    as_of: &str,
    source: &str,
) -> Result<String, AdvisoryError> {
    let timeline = timeline_document(doc, as_of, source)?;
    serde_norway::to_string(&timeline)
        .map_err(|e| yaml_err("Article 14 incident timeline", e.to_string()))
}

/// The named failures of a rendered timeline: one `article14-*-missed`
/// finding per missed or late deadline.
pub fn timeline_findings(timeline: &TimelineDocument) -> Vec<TimelineFinding> {
    let mut findings = Vec::new();
    for incident in &timeline.incidents {
        for row in &incident.deadlines {
            let kind = DeadlineKind::ALL
                .iter()
                .copied()
                .find(|kind| kind.as_str() == row.kind);
            let Some(kind) = kind else { continue };
            match row.status.as_str() {
                "missed" => findings.push(TimelineFinding {
                    code: kind.finding(),
                    incident: incident.id.clone(),
                    kind: kind.as_str(),
                    deadline: row.deadline.clone(),
                    detail: format!(
                        "not delivered by the {} deadline; the CRA Article 14 reporting clock was missed (as of {})",
                        kind.window(),
                        timeline.generated_at
                    ),
                }),
                "late" => findings.push(TimelineFinding {
                    code: kind.finding(),
                    incident: incident.id.clone(),
                    kind: kind.as_str(),
                    deadline: row.deadline.clone(),
                    detail: format!(
                        "delivered at {} — after the {} deadline (late delivery)",
                        row.delivered_at.as_deref().unwrap_or("unknown"),
                        kind.window()
                    ),
                }),
                _ => {}
            }
        }
    }
    findings
}

/// Re-derive every deadline and status of a rendered timeline record
/// from its own timestamps and refuse any disagreement — the offline
/// verifier's clock check (no wall clock is consulted).
pub fn recheck_timeline(timeline: &TimelineDocument) -> Result<(), AdvisoryError> {
    let what = "Article 14 incident timeline";
    if timeline.schema_version != INCIDENT_SCHEMA_VERSION {
        return Err(invalid(
            what,
            format!(
                "schema_version is {}; this tool speaks {INCIDENT_SCHEMA_VERSION}",
                timeline.schema_version
            ),
        ));
    }
    if timeline.clock != clock_entries() {
        return Err(invalid(
            what,
            "the declared clock does not match the Article 14 24h/72h/14d clock",
        ));
    }
    let as_of = parse_rfc3339(&timeline.generated_at).ok_or_else(|| {
        invalid(
            what,
            format!(
                "generated_at '{}' is not an RFC 3339 UTC timestamp",
                timeline.generated_at
            ),
        )
    })?;
    for incident in &timeline.incidents {
        if parse_rfc3339(&incident.awareness_at).is_none() {
            return Err(invalid(
                what,
                format!(
                    "incident {}: awareness_at '{}' is not an RFC 3339 UTC timestamp",
                    incident.id, incident.awareness_at
                ),
            ));
        }
        let delivered = |kind: DeadlineKind| -> Result<Option<String>, AdvisoryError> {
            let Some(row) = incident
                .deadlines
                .iter()
                .find(|row| row.kind == kind.as_str())
            else {
                return Err(invalid(
                    what,
                    format!(
                        "incident {}: missing the '{}' deadline row",
                        incident.id,
                        kind.as_str()
                    ),
                ));
            };
            Ok(row.delivered_at.clone())
        };
        let record = IncidentRecord {
            id: incident.id.clone(),
            title: incident.title.clone(),
            cve: incident.cve.clone(),
            severity: serde_norway::from_str::<Severity>(&incident.severity).map_err(|_| {
                invalid(
                    what,
                    format!(
                        "incident {}: severity '{}' is not a known severity",
                        incident.id, incident.severity
                    ),
                )
            })?,
            affected_products: incident.affected_products.clone(),
            awareness_at: incident.awareness_at.clone(),
            early_warning_at: delivered(DeadlineKind::EarlyWarning)?,
            notification_at: delivered(DeadlineKind::Notification)?,
            final_report_at: delivered(DeadlineKind::FinalReport)?,
            description: None,
            remediation: None,
            reported_to: None,
        };
        record.validate(&format!("{what} incident {}", incident.id))?;
        let expected = incident_timeline(&record, as_of)
            .map_err(|e| invalid(what, format!("incident {}: {e}", incident.id)))?;
        if incident.deadlines.len() != expected.deadlines.len() {
            return Err(invalid(
                what,
                format!(
                    "incident {}: {} deadline row(s); the Article 14 clock has {}",
                    incident.id,
                    incident.deadlines.len(),
                    expected.deadlines.len()
                ),
            ));
        }
        for expected_row in &expected.deadlines {
            let Some(row) = incident
                .deadlines
                .iter()
                .find(|row| row.kind == expected_row.kind)
            else {
                return Err(invalid(
                    what,
                    format!(
                        "incident {}: missing the '{}' deadline row",
                        incident.id, expected_row.kind
                    ),
                ));
            };
            if row.deadline != expected_row.deadline {
                return Err(invalid(
                    what,
                    format!(
                        "incident {}: {} deadline is recorded as {} but awareness_at {} + {} is {}",
                        incident.id,
                        row.kind,
                        row.deadline,
                        incident.awareness_at,
                        row.within,
                        expected_row.deadline
                    ),
                ));
            }
            if row.delivered_at != expected_row.delivered_at {
                return Err(invalid(
                    what,
                    format!(
                        "incident {}: {} delivered_at is recorded as {:?} but the incident record says {:?}",
                        incident.id, row.kind, row.delivered_at, expected_row.delivered_at
                    ),
                ));
            }
            if row.status != expected_row.status {
                return Err(invalid(
                    what,
                    format!(
                        "incident {}: {} status is recorded as '{}' but the record's own timestamps at {} give '{}'",
                        incident.id, row.kind, row.status, timeline.generated_at, expected_row.status
                    ),
                ));
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------
// CSAF 2.0 + OpenVEX renderings of the same incident records
// ---------------------------------------------------------------------

fn jstr(value: &str) -> tebako_json::Value {
    tebako_json::Value::String(value.to_string())
}

fn jobj(pairs: Vec<(&str, tebako_json::Value)>) -> tebako_json::Value {
    tebako_json::Value::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn jarr(items: Vec<tebako_json::Value>) -> tebako_json::Value {
    tebako_json::Value::Array(items)
}

/// The stable product id used in the CSAF product tree and VEX products:
/// the purl when the record names one, else `pkg:generic/<product>@<version>`.
pub fn product_id(product: &AffectedProduct) -> String {
    product
        .purl
        .clone()
        .unwrap_or_else(|| format!("pkg:generic/{}@{}", product.product, product.version))
}

fn vulnerability_url(cve: &str) -> Option<String> {
    if cve.starts_with("CVE-") {
        Some(format!("https://nvd.nist.gov/vuln/detail/{cve}"))
    } else {
        None
    }
}

/// Render the CSAF 2.0 security advisory document for the incidents.
/// Deterministic: a pure function of the incidents and the as-of stamp.
pub fn csaf_document(
    doc: &IncidentDocument,
    as_of: &str,
    title: &str,
    publisher: &str,
    namespace: &str,
) -> Result<String, AdvisoryError> {
    parse_rfc3339(as_of).ok_or_else(|| {
        invalid(
            "CSAF document",
            format!("as-of timestamp '{as_of}' is not an RFC 3339 UTC timestamp"),
        )
    })?;
    let mut incidents: Vec<&IncidentRecord> = doc.incidents.iter().collect();
    incidents.sort_by(|a, b| a.id.cmp(&b.id));

    // the product tree: one branch per distinct affected product id
    let mut products: Vec<(String, String, String)> = Vec::new();
    for incident in &incidents {
        for product in &incident.affected_products {
            let id = product_id(product);
            if !products.iter().any(|(existing, _, _)| existing == &id) {
                products.push((id, product.product.clone(), product.version.clone()));
            }
        }
    }
    let branches: Vec<tebako_json::Value> = products
        .iter()
        .map(|(id, product, version)| {
            let mut fields = vec![
                ("name", jstr(&format!("{product} {version}"))),
                ("product_id", jstr(id)),
            ];
            if id.starts_with("pkg:") {
                fields.push((
                    "product_identification_helper",
                    jobj(vec![("purl", jstr(id))]),
                ));
            }
            jobj(vec![
                ("category", jstr("product_name")),
                ("name", jstr(&format!("{product} {version}"))),
                ("product", jobj(fields)),
            ])
        })
        .collect();

    let mut vulnerabilities = Vec::new();
    for incident in &incidents {
        let mut fields: Vec<(&str, tebako_json::Value)> = Vec::new();
        if let Some(cve) = &incident.cve {
            fields.push(("cve", jstr(cve)));
        }
        fields.push(("title", jstr(&incident.title)));
        let description = incident
            .description
            .clone()
            .unwrap_or_else(|| incident.title.clone());
        fields.push((
            "notes",
            jarr(vec![jobj(vec![
                ("category", jstr("description")),
                ("text", jstr(&description)),
                ("title", jstr("Description")),
            ])]),
        ));
        let ids: Vec<tebako_json::Value> = incident
            .affected_products
            .iter()
            .map(|product| jstr(&product_id(product)))
            .collect();
        fields.push((
            "product_status",
            jobj(vec![("known_affected", jarr(ids.clone()))]),
        ));
        if let Some(remediation) = &incident.remediation {
            fields.push((
                "remediations",
                jarr(vec![jobj(vec![
                    ("category", jstr("vendor_fix")),
                    ("details", jstr(remediation)),
                    ("product_ids", jarr(ids)),
                ])]),
            ));
        }
        fields.push((
            "threats",
            jarr(vec![jobj(vec![
                ("category", jstr("impact")),
                ("details", jstr(&format!("severity: {}", incident.severity))),
            ])]),
        ));
        vulnerabilities.push(jobj(fields));
    }

    let doc_id = format!(
        "{}-article14-{}",
        publisher
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .trim_matches('-')
            .to_ascii_lowercase(),
        as_of
            .chars()
            .filter(|c| c.is_ascii_digit())
            .take(8)
            .collect::<String>()
    );
    let mut document_fields = vec![
        ("category", jstr("csaf_security_advisory")),
        ("csaf_version", jstr("2.0")),
        ("title", jstr(title)),
        (
            "publisher",
            jobj(vec![
                ("category", jstr("vendor")),
                ("name", jstr(publisher)),
                ("namespace", jstr(namespace)),
            ]),
        ),
        (
            "tracking",
            jobj(vec![
                ("current_release_date", jstr(as_of)),
                ("id", jstr(&doc_id)),
                ("initial_release_date", jstr(as_of)),
                (
                    "revision_history",
                    jarr(vec![jobj(vec![
                        ("date", jstr(as_of)),
                        ("number", jstr("1")),
                        ("summary", jstr("Article 14 incident record as issued")),
                    ])]),
                ),
                ("status", jstr("final")),
                ("version", jstr("1")),
            ]),
        ),
        (
            "distribution",
            jobj(vec![("tlp", jobj(vec![("label", jstr("WHITE"))]))]),
        ),
        (
            "notes",
            jarr(vec![jobj(vec![
                ("category", jstr("description")),
                ("text", jstr(ARTICLE14_REGULATION)),
                ("title", jstr("Regulation")),
            ])]),
        ),
    ];
    if incidents.is_empty() {
        document_fields.push((
            "notes",
            jarr(vec![jobj(vec![
                ("category", jstr("general")),
                ("text", jstr("no Article 14 reportable incidents declared")),
                ("title", jstr("Incidents")),
            ])]),
        ));
    }
    let mut top: Vec<(&str, tebako_json::Value)> = vec![
        ("document", jobj(document_fields)),
        ("product_tree", jobj(vec![("branches", jarr(branches))])),
    ];
    if !vulnerabilities.is_empty() {
        top.push(("vulnerabilities", jarr(vulnerabilities)));
    }
    let mut out = tebako_json::to_string(&jobj(top));
    out.push('\n');
    Ok(out)
}

/// Render the OpenVEX 0.2.0 document for the incidents that carry a CVE:
/// one `affected` statement per (CVE, affected product) with the record's
/// remediation as the action statement.
pub fn vex_document_json(doc: &IncidentDocument, as_of: &str) -> Result<String, AdvisoryError> {
    parse_rfc3339(as_of).ok_or_else(|| {
        invalid(
            "OpenVEX document",
            format!("as-of timestamp '{as_of}' is not an RFC 3339 UTC timestamp"),
        )
    })?;
    let mut incidents: Vec<&IncidentRecord> = doc
        .incidents
        .iter()
        .filter(|incident| incident.cve.is_some())
        .collect();
    incidents.sort_by(|a, b| {
        a.cve
            .as_deref()
            .unwrap_or("")
            .cmp(b.cve.as_deref().unwrap_or(""))
            .then(a.id.cmp(&b.id))
    });
    let mut statements: Vec<(String, String, tebako_json::Value)> = Vec::new();
    for incident in &incidents {
        let cve = incident.cve.clone().unwrap_or_default();
        let mut vuln_fields = vec![("name", jstr(&cve))];
        if let Some(url) = vulnerability_url(&cve) {
            vuln_fields.push(("@id", jstr(&url)));
        }
        let action = incident.remediation.clone().unwrap_or_else(|| {
            format!(
                "monitor the advisory for {} and apply the security update when published",
                incident.id
            )
        });
        for product in &incident.affected_products {
            let id = product_id(product);
            statements.push((
                cve.clone(),
                id.clone(),
                jobj(vec![
                    ("vulnerability", jobj(vuln_fields.clone())),
                    ("products", jarr(vec![jobj(vec![("@id", jstr(&id))])])),
                    ("status", jstr("affected")),
                    ("action_statement", jstr(&action)),
                ]),
            ));
        }
    }
    statements.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    let statements: Vec<tebako_json::Value> =
        statements.into_iter().map(|(_, _, value)| value).collect();
    let stamp: String = as_of.chars().filter(|c| c.is_ascii_digit()).collect();
    let vex = jobj(vec![
        ("@context", jstr(OPENVEX_CONTEXT)),
        (
            "@id",
            jstr(&format!(
                "https://tebako.org/advisory/article14/vex/{stamp}"
            )),
        ),
        ("author", jstr("tebako advisory timeline")),
        ("timestamp", jstr(as_of)),
        ("version", tebako_json::Value::Number("1".to_string())),
        ("tooling", jstr("tebako-advisory")),
        ("statements", jarr(statements)),
    ]);
    let mut out = tebako_json::to_string(&vex);
    out.push('\n');
    Ok(out)
}

// ---------------------------------------------------------------------
// RFC 3339 UTC arithmetic (no external clock dependency)
// ---------------------------------------------------------------------

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Parse an RFC 3339 timestamp (`YYYY-MM-DDTHH:MM:SS` + `Z` or `±HH:MM`)
/// into Unix seconds. Returns `None` for anything else.
pub fn parse_rfc3339(text: &str) -> Option<u64> {
    let bytes = text.trim().as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<i64> {
        let slice = std::str::from_utf8(&bytes[range.clone()]).ok()?;
        if !slice.bytes().all(|b| b.is_ascii_digit()) || slice.is_empty() {
            return None;
        }
        slice.parse().ok()
    };
    if bytes[4] != b'-' || bytes[7] != b'-' || !(bytes[10] == b'T' || bytes[10] == b't') {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let year = digits(0..4)?;
    let month = digits(5..7)?;
    let day = digits(8..10)?;
    let hour = digits(11..13)?;
    let minute = digits(14..16)?;
    let second = digits(17..19)?;
    if !(1..=12).contains(&month) || day < 1 || day > days_in_month(year, month) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let rest = &text.trim()[19..];
    let offset: i64 = if rest == "Z" || rest == "z" {
        0
    } else if rest.len() == 6 && (rest.starts_with('+') || rest.starts_with('-')) {
        let sign = if rest.starts_with('-') { -1 } else { 1 };
        let oh: i64 = rest[1..3].parse().ok()?;
        let om: i64 = rest[4..6].parse().ok()?;
        if rest.as_bytes()[3] != b':' || oh > 23 || om > 59 {
            return None;
        }
        sign * (oh * 3600 + om * 60)
    } else {
        return None;
    };
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + hour * 3600 + minute * 60 + (second.min(59));
    let secs = secs - offset;
    if secs < 0 {
        None
    } else {
        Some(secs as u64)
    }
}

/// Format Unix seconds as RFC 3339 UTC (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn format_rfc3339(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn incident(id: &str, awareness: &str) -> IncidentRecord {
        IncidentRecord {
            id: id.to_string(),
            title: "actively exploited vulnerability in the parser".to_string(),
            cve: Some("CVE-2026-1234".to_string()),
            severity: Severity::Critical,
            affected_products: vec![AffectedProduct {
                product: "tebako".to_string(),
                version: "2.8.111".to_string(),
                purl: Some("pkg:generic/tebako@2.8.111".to_string()),
            }],
            awareness_at: awareness.to_string(),
            early_warning_at: None,
            notification_at: None,
            final_report_at: None,
            description: Some("a crafted archive reaches the parser".to_string()),
            remediation: Some("upgrade to 2.8.112".to_string()),
            reported_to: Some("CSIRT coordinator + ENISA".to_string()),
        }
    }

    fn doc(incidents: Vec<IncidentRecord>) -> IncidentDocument {
        let doc = IncidentDocument {
            schema_version: Some(INCIDENT_SCHEMA_VERSION),
            incidents,
        };
        doc.validate().unwrap();
        doc
    }

    #[test]
    fn timestamps_round_trip_and_offsets_normalize_to_utc() {
        let secs = parse_rfc3339("2026-09-11T00:00:00Z").unwrap();
        assert_eq!(format_rfc3339(secs), "2026-09-11T00:00:00Z");
        assert_eq!(parse_rfc3339("2026-09-11T02:00:00+02:00").unwrap(), secs);
        assert_eq!(
            format_rfc3339(parse_rfc3339("2026-09-11T00:00:00Z").unwrap() + 24 * 3600),
            "2026-09-12T00:00:00Z"
        );
        assert!(parse_rfc3339("2026-02-30T00:00:00Z").is_none());
        assert!(parse_rfc3339("2026-09-11 00:00:00").is_none());
    }

    #[test]
    fn the_clock_marks_met_pending_missed_and_late_by_name() {
        // awareness 2026-09-11T00:00:00Z: 24h → 09-12T00:00, 72h → 09-14T00:00, 14d → 09-25T00:00
        let record = incident("INC-1", "2026-09-11T00:00:00Z");
        let t =
            |as_of: &str| timeline_document(&doc(vec![record.clone()]), as_of, "declared").unwrap();

        // all pending while still inside the first window
        let early = t("2026-09-11T12:00:00Z");
        let rows = &early.incidents[0].deadlines;
        assert_eq!(rows[0].status, "pending");
        assert_eq!(rows[1].status, "pending");
        assert_eq!(rows[2].status, "pending");
        assert!(timeline_findings(&early).is_empty());

        // the 24h window lapsed undelivered → named finding
        let missed = t("2026-09-12T00:00:01Z");
        assert_eq!(missed.incidents[0].deadlines[0].status, "missed");
        let findings = timeline_findings(&missed);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].code, "article14-early-warning-missed");
        assert!(findings[0].to_string().contains("INC-1"), "{findings:?}");

        // delivered on time → met; delivered after → late with its own finding
        let mut on_time = record.clone();
        on_time.early_warning_at = Some("2026-09-11T20:00:00Z".to_string());
        on_time.notification_at = Some("2026-09-15T00:00:00Z".to_string());
        let evaluated =
            timeline_document(&doc(vec![on_time]), "2026-09-26T00:00:00Z", "declared").unwrap();
        let rows = &evaluated.incidents[0].deadlines;
        assert_eq!(rows[0].status, "met");
        assert_eq!(rows[1].status, "late");
        assert_eq!(rows[2].status, "missed");
        let codes: Vec<&str> = timeline_findings(&evaluated)
            .iter()
            .map(|f| f.code)
            .collect();
        assert_eq!(
            codes,
            vec![
                "article14-notification-missed",
                "article14-final-report-missed"
            ]
        );
    }

    #[test]
    fn invalid_documents_fail_closed_by_name() {
        let mut record = incident("INC-1", "2026-09-11T00:00:00Z");
        record.awareness_at = "yesterday".to_string();
        let error = doc_parts(vec![record]).unwrap_err();
        assert!(error.to_string().contains("awareness_at"), "{error}");

        let mut record = incident("INC-1", "2026-09-11T00:00:00Z");
        record.early_warning_at = Some("2026-09-10T00:00:00Z".to_string());
        let error = doc_parts(vec![record]).unwrap_err();
        assert!(
            error.to_string().contains("earlier than awareness_at"),
            "{error}"
        );

        let mut record = incident("INC-1", "2026-09-11T00:00:00Z");
        record.affected_products.clear();
        let error = doc_parts(vec![record]).unwrap_err();
        assert!(error.to_string().contains("affected_products"), "{error}");

        let mut record = incident("INC-1", "2026-09-11T00:00:00Z");
        record.id = "INC 1".to_string();
        let error = doc_parts(vec![record]).unwrap_err();
        assert!(error.to_string().contains("whitespace"), "{error}");

        let error = IncidentDocument::from_yaml("incidents: []\n").unwrap_err();
        assert!(error.to_string().contains("schema_version"), "{error}");

        let dup = doc_parts(vec![
            incident("INC-1", "2026-09-11T00:00:00Z"),
            incident("INC-1", "2026-09-11T00:00:00Z"),
        ])
        .unwrap_err();
        assert!(dup.to_string().contains("duplicate incident id"), "{dup}");
    }

    fn doc_parts(incidents: Vec<IncidentRecord>) -> Result<IncidentDocument, AdvisoryError> {
        let doc = IncidentDocument {
            schema_version: Some(INCIDENT_SCHEMA_VERSION),
            incidents,
        };
        doc.validate()?;
        Ok(doc)
    }

    #[test]
    fn csaf_and_vex_documents_derive_from_the_records() {
        let records = doc(vec![incident("INC-1", "2026-09-11T00:00:00Z")]);
        let csaf = csaf_document(
            &records,
            "2026-09-12T00:00:00Z",
            "Article 14 incident record",
            "Ribose Inc.",
            "https://www.ribose.com",
        )
        .unwrap();
        let parsed = tebako_json::parse(&csaf).unwrap();
        let document = parsed.find("document").unwrap();
        assert_eq!(
            document.find("csaf_version").unwrap().as_string().unwrap(),
            "2.0"
        );
        assert_eq!(
            document.find("category").unwrap().as_string().unwrap(),
            "csaf_security_advisory"
        );
        let vulns = parsed.find("vulnerabilities").unwrap();
        match vulns {
            tebako_json::Value::Array(items) => {
                assert_eq!(items.len(), 1);
                assert_eq!(
                    items[0].find("cve").unwrap().as_string().unwrap(),
                    "CVE-2026-1234"
                );
            }
            _ => panic!("vulnerabilities is not an array"),
        }
        let vex = vex_document_json(&records, "2026-09-12T00:00:00Z").unwrap();
        let vex_doc = tebako_json::parse(&vex).unwrap();
        assert_eq!(
            vex_doc.find("@context").unwrap().as_string().unwrap(),
            OPENVEX_CONTEXT
        );
        match vex_doc.find("statements").unwrap() {
            tebako_json::Value::Array(items) => {
                assert_eq!(items.len(), 1);
                assert_eq!(
                    items[0].find("status").unwrap().as_string().unwrap(),
                    "affected"
                );
            }
            _ => panic!("statements is not an array"),
        }
        // an empty document is still a valid CSAF/VEX pair
        let empty = IncidentDocument::empty();
        let csaf = csaf_document(&empty, "2026-09-12T00:00:00Z", "t", "p", "n").unwrap();
        assert!(tebako_json::parse(&csaf)
            .unwrap()
            .find("vulnerabilities")
            .is_none());
        let vex = vex_document_json(&empty, "2026-09-12T00:00:00Z").unwrap();
        assert!(vex.contains("\"statements\": []"), "{vex}");
    }

    #[test]
    fn the_timeline_yaml_round_trips() {
        let doc = doc(vec![incident("INC-1", "2026-09-11T00:00:00Z")]);
        let yaml = timeline_yaml(&doc, "2026-09-12T00:00:00Z", "declared").unwrap();
        let back: TimelineDocument = serde_norway::from_str(&yaml).unwrap();
        assert_eq!(back.incidents.len(), 1);
        assert_eq!(back.incidents[0].deadlines.len(), 3);
        assert_eq!(back.clock.len(), 3);
        assert!(yaml.contains("early-warning"), "{yaml}");
    }
}
