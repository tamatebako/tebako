//! Hermetic monitor tests: fixture feeds, no network. The seed case is the
//! AutoSeeded_RNG advisory that motivated the Botan 3.13.0 → 3.14.1 bump —
//! the monitor maps the pin, opens the advisory, and closes it when the
//! pin moves past the fix.

use std::path::{Path, PathBuf};

use tebako_advisory::{
    advisories_fragment_yaml, findings_json, findings_text, findings_yaml, issue_actions_json,
    parse_feed, scan, AdvisoriesFragment, AdvisoryBlock, AdvisoryStatus, IssueDisposition, Ledger,
    PinsDocument, Severity, ADVISORY_ISSUE_LABEL,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn load(name: &str) -> String {
    std::fs::read_to_string(fixture(name)).unwrap_or_else(|e| panic!("read {name}: {e}"))
}

fn parse_all(pins: &PinsDocument) -> Vec<tebako_advisory::NormalizedAdvisory> {
    let mut advisories = Vec::new();
    for name in [
        "osv-autoseeded-rng.json",
        "nvd-scrypt.json",
        "ghsa-json-c.json",
    ] {
        advisories.extend(parse_feed(name, &load(name), pins).unwrap());
    }
    advisories
}

#[test]
fn autoseeded_rng_maps_the_pin_and_transitions_open_to_fixed_in_pin() {
    let pins_old = PinsDocument::from_yaml(&load("pins-botan-3.13.0.yaml")).unwrap();
    let pins_new = PinsDocument::from_yaml(&load("pins-botan-3.14.1.yaml")).unwrap();
    let empty = Ledger::empty();
    let advisories = parse_all(&pins_old);

    let first = scan(&pins_old, &empty, &advisories, ADVISORY_ISSUE_LABEL).unwrap();
    assert_eq!(first.findings.len(), 3, "{:#?}", first.findings);

    let auto = first
        .findings
        .iter()
        .find(|f| f.id == "CVE-2026-118765")
        .expect("AutoSeeded_RNG finding");
    assert_eq!(auto.component, "botan");
    assert_eq!(auto.pin, "3.13.0");
    assert_eq!(auto.severity, Severity::High);
    assert_eq!(auto.status, AdvisoryStatus::Open);
    assert_eq!(auto.fixed_in.as_deref(), Some("3.14.1"));
    assert!(auto.aliases.contains(&"OSV-2026-118765".to_string()));
    assert!(
        auto.remediation
            .contains("bump botan pin 3.13.0 to 3.14.1 or later"),
        "{}",
        auto.remediation
    );
    assert_eq!(
        auto.summary.as_deref(),
        Some("AutoSeeded_RNG can become reinitialized from predictable data after clearing state")
    );

    // The scrypt CVE is already past its fix at the 3.13.0 pin.
    let scrypt = first
        .findings
        .iter()
        .find(|f| f.id == "CVE-2026-104267")
        .expect("scrypt finding");
    assert_eq!(scrypt.component, "botan");
    assert_eq!(scrypt.status, AdvisoryStatus::FixedInPin);
    assert_eq!(scrypt.fixed_in.as_deref(), Some("3.13.0"));
    assert_eq!(scrypt.severity, Severity::High);

    // json-c is declared in the pin graph but not linked into shipped
    // librnp builds — an evidence-backed not-applicable determination.
    let jsonc = first
        .findings
        .iter()
        .find(|f| f.id == "CVE-2026-99999")
        .expect("json-c finding");
    assert_eq!(jsonc.component, "json-c");
    assert_eq!(jsonc.severity, Severity::Medium);
    assert_eq!(jsonc.status, AdvisoryStatus::NotApplicable);
    let evidence = jsonc.evidence.as_deref().unwrap_or_default();
    assert!(evidence.contains("nlohmann/json"), "{evidence}");
    assert!(
        jsonc.remediation.contains("not applicable"),
        "{}",
        jsonc.remediation
    );

    // One issue action per finding; the open advisory opens an issue.
    assert_eq!(first.issues.len(), first.findings.len());
    let auto_action = first
        .issues
        .iter()
        .find(|a| a.id == "CVE-2026-118765")
        .unwrap();
    assert_eq!(auto_action.disposition, IssueDisposition::Open);
    assert_eq!(auto_action.label, ADVISORY_ISSUE_LABEL);
    assert!(auto_action.title.contains("CVE-2026-118765"));
    assert!(auto_action.title.contains("botan 3.13.0"));
    assert!(auto_action.title.contains("fixed in 3.14.1"));
    assert!(auto_action.body.contains("3.13.0"));
    assert!(auto_action.body.contains("3.14.1"));
    assert!(auto_action.body.contains("high"));
    assert!(auto_action
        .body
        .contains("bump botan pin 3.13.0 to 3.14.1 or later"));
    assert!(auto_action.body.contains(&auto_action.marker));
    assert_eq!(
        auto_action.marker,
        "<!-- cve-advisory: botan:CVE-2026-118765 -->"
    );
    let jsonc_action = first
        .issues
        .iter()
        .find(|a| a.id == "CVE-2026-99999")
        .unwrap();
    assert_eq!(jsonc_action.disposition, IssueDisposition::None);

    // A second run on the same pin updates in place, never re-opens.
    let second = scan(&pins_old, &first.ledger, &advisories, ADVISORY_ISSUE_LABEL).unwrap();
    let update = second
        .issues
        .iter()
        .find(|a| a.id == "CVE-2026-118765")
        .unwrap();
    assert_eq!(update.disposition, IssueDisposition::Update);

    // Moving the pin past the fix closes the advisory and records the
    // fixed-in-pin transition in the ledger.
    let moved = scan(&pins_new, &first.ledger, &advisories, ADVISORY_ISSUE_LABEL).unwrap();
    let auto_fixed = moved
        .findings
        .iter()
        .find(|f| f.id == "CVE-2026-118765")
        .unwrap();
    assert_eq!(auto_fixed.pin, "3.14.1");
    assert_eq!(auto_fixed.status, AdvisoryStatus::FixedInPin);
    assert_eq!(auto_fixed.fixed_in.as_deref(), Some("3.14.1"));
    assert!(
        auto_fixed.remediation.contains("no action"),
        "{}",
        auto_fixed.remediation
    );
    let close = moved
        .issues
        .iter()
        .find(|a| a.id == "CVE-2026-118765")
        .unwrap();
    assert_eq!(close.disposition, IssueDisposition::Close);
    assert!(
        close.close_comment.contains("fixed-in-pin"),
        "{}",
        close.close_comment
    );
    let ledger_entry = moved
        .ledger
        .entries
        .iter()
        .find(|e| e.id == "CVE-2026-118765")
        .unwrap();
    assert_eq!(ledger_entry.pin, "3.14.1");
    assert_eq!(ledger_entry.status, AdvisoryStatus::FixedInPin);

    // A settled run has no further issue action.
    let settled = scan(&pins_new, &moved.ledger, &advisories, ADVISORY_ISSUE_LABEL).unwrap();
    let settled_auto = settled
        .issues
        .iter()
        .find(|a| a.id == "CVE-2026-118765")
        .unwrap();
    assert_eq!(settled_auto.disposition, IssueDisposition::None);
}

#[test]
fn evidence_backed_not_applicable_override_is_sticky_at_the_same_pin() {
    let pins = PinsDocument::from_yaml(&load("pins-botan-3.13.0.yaml")).unwrap();
    let advisories = parse_all(&pins);
    let mut ledger = Ledger::empty();
    ledger.entries.push(tebako_advisory::AdvisoryEntry {
        id: "CVE-2026-118765".to_string(),
        aliases: vec!["OSV-2026-118765".to_string()],
        component: "botan".to_string(),
        pin: "3.13.0".to_string(),
        severity: Severity::High,
        status: AdvisoryStatus::NotApplicable,
        fixed_in: None,
        remediation: "no action: not applicable".to_string(),
        evidence: Some("AutoSeeded_RNG::clear() is never called in shipped code paths".to_string()),
        summary: None,
        references: vec![],
    });
    ledger.validate().unwrap();
    let result = scan(&pins, &ledger, &advisories, ADVISORY_ISSUE_LABEL).unwrap();
    let auto = result
        .findings
        .iter()
        .find(|f| f.id == "CVE-2026-118765")
        .unwrap();
    assert_eq!(auto.status, AdvisoryStatus::NotApplicable);
    assert_eq!(
        auto.evidence.as_deref(),
        Some("AutoSeeded_RNG::clear() is never called in shipped code paths")
    );
    let action = result
        .issues
        .iter()
        .find(|a| a.id == "CVE-2026-118765")
        .unwrap();
    assert_eq!(action.disposition, IssueDisposition::None);

    // An evidence-less not-applicable entry is refused.
    let yaml = r#"
schema_version: 1
entries:
  - id: CVE-2026-118765
    component: botan
    pin: "3.13.0"
    severity: high
    status: not-applicable
    remediation: no action
"#;
    let err = Ledger::from_yaml(yaml).unwrap_err();
    assert!(err.to_string().contains("requires evidence"), "{err}");
}

#[test]
fn reject_fixtures_fail_closed_with_named_errors() {
    let pins = PinsDocument::from_yaml(&load("pins-botan-3.13.0.yaml")).unwrap();
    for (name, needle) in [
        ("reject-malformed.json", "cannot parse advisory feed"),
        ("reject-querybatch.json", "OSV query/querybatch"),
        ("reject-missing-range.json", "no version ranges"),
        ("reject-bad-severity.json", "unrecognized severity"),
    ] {
        let err = parse_feed(name, &load(name), &pins).unwrap_err();
        assert!(
            err.to_string().contains(needle),
            "{name}: expected '{needle}' in: {err}"
        );
        assert_eq!(err.exit_code(), 65, "{name}");
    }
}

#[test]
fn rendered_documents_and_registry_fragment_are_deterministic_and_valid() {
    let pins = PinsDocument::from_yaml(&load("pins-botan-3.13.0.yaml")).unwrap();
    let advisories = parse_all(&pins);
    let a = scan(&pins, &Ledger::empty(), &advisories, ADVISORY_ISSUE_LABEL).unwrap();
    let b = scan(&pins, &Ledger::empty(), &advisories, ADVISORY_ISSUE_LABEL).unwrap();
    assert_eq!(findings_json(&a.findings), findings_json(&b.findings));
    assert_eq!(
        findings_yaml(&a.findings).unwrap(),
        findings_yaml(&b.findings).unwrap()
    );
    assert_eq!(findings_text(&a.findings), findings_text(&b.findings));
    assert_eq!(issue_actions_json(&a.issues), issue_actions_json(&b.issues));
    assert_eq!(a.ledger.to_yaml().unwrap(), b.ledger.to_yaml().unwrap());

    let fragment_yaml = advisories_fragment_yaml(&a.findings).unwrap();
    assert!(fragment_yaml.contains("advisories:"), "{fragment_yaml}");
    assert!(
        fragment_yaml.contains("schema_version: 1"),
        "{fragment_yaml}"
    );
    assert!(fragment_yaml.contains("status: open"), "{fragment_yaml}");
    let fragment: AdvisoriesFragment = serde_norway::from_str(&fragment_yaml).unwrap();
    assert_eq!(fragment.advisories, AdvisoryBlock::new(a.findings.clone()));
    fragment.advisories.validate("fragment").unwrap();

    let findings_json_doc = tebako_json::parse(&findings_json(&a.findings)).unwrap();
    assert!(findings_json_doc.find("findings").is_some());
    let issues_doc = tebako_json::parse(&issue_actions_json(&a.issues)).unwrap();
    assert!(issues_doc.find("issues").is_some());
}
