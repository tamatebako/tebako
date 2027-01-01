//! The compliance pipeline, end to end (spec 53 §4/§4.1/§5, tebako#1459):
//! one scheduled-run-equivalent pass over fixture feeds — `watch` ingests a
//! CSAF 2.0 advisory and the CISA KEV catalogue, matches the new CVE
//! against the declared pins and appends it to the advisory ledger;
//! `export` (through the compliance bundle) emits the CSAF 2.0 VEX profile
//! document + OpenVEX from the ledger and the inventory; the Article 14
//! timeline + CSAF + VEX ride the CRA pack; and the policy gate denies on
//! the affected component, the missing VEX coverage and the open timeline
//! when configured to — and allows when the declared bounds are satisfied.
//! `tebako sbom diff` names the added / removed / changed components with
//! their digests. Everything is offline, over temp files.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use tebako_advisory::{Ledger, PinsDocument, ADVISORY_ISSUE_LABEL};
use tebako_cli::compliance::{self, BundleRequest};
use tebako_cli::cra::{self, CraRequest};
use tebako_json::Value;
use tebako_verify::policy::PolicyRequirements;

static ENV_LOCK: Mutex<()> = Mutex::new(());

/// Pin SOURCE_DATE_EPOCH (2027-01-15T08:00:00Z) for the whole test — the
/// as-of stamp every artifact derives from.
fn pinned() -> MutexGuard<'static, ()> {
    let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("SOURCE_DATE_EPOCH", "1800000000");
    guard
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-cli-compliance-pipeline-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn manifest_yaml(name: &str, version: &str, kind: &str, requires: &str) -> String {
    format!(
        "identity:\n  schema_version: 1\n  kind: {kind}\n  name: {name}\n  version: {version}\n  producer: {{tool: tebako, tool_version: 2.8.85}}\n  created: \"2026-11-27T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  entrypoints:\n    - name: {name}\n      path: /bin/{name}\n      runtime_requirement: {{engine: ruby, constraint: \"~> 4.0.0\", implementation: mri, abi: \"arm64-darwin-24\"}}\n  platforms: universal\n  capabilities: {{exec: true, read: true}}\n{requires}",
        "0".repeat(64),
        "0".repeat(64)
    )
}

const REQUIRES_RUBY: &str =
    "requires:\n  - kind: language\n    engine: ruby\n    constraint: \"~> 4.0.0\"\n";

fn zip_image(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    let mut dirs = std::collections::BTreeSet::new();
    for (path, _) in files {
        for (i, c) in path.char_indices() {
            if c == '/' {
                dirs.insert(path[..=i].to_string());
            }
        }
    }
    for dir in dirs {
        writer.add_directory(dir, options).unwrap();
    }
    for (path, content) in files {
        writer.start_file(*path, options).unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn fixture_image(dir: &Path) -> PathBuf {
    let image = dir.join("probe-1.0.0.tfs");
    let manifest = manifest_yaml("probe", "1.0.0", "app", REQUIRES_RUBY);
    fs::write(
        &image,
        zip_image(&[
            ("__tpkg__/manifest.yaml", manifest.as_bytes()),
            ("bin/probe", b"#!/bin/sh\n"),
        ]),
    )
    .unwrap();
    image
}

fn closure_text() -> String {
    let mut rows = String::from("# the feedstock closure — <gem>-<version> <sha256>\n");
    for (gem, sha) in [
        ("rack-3.1.0", "11"),
        ("addressable-2.10.0", "22"),
        ("nokogiri-1.18.9-arm64-darwin", "33"),
    ] {
        rows.push_str(&format!("{gem} {}\n", &sha.repeat(33)[..64]));
    }
    rows
}

/// The declared dependency closure the watcher matches against: nokogiri
/// at the pinned 1.18.9.
fn pins_yaml() -> String {
    r#"schema_version: 1
components:
  - name: nokogiri
    aliases: [nokogiri]
    version: "1.18.9"
    origin: "feedstock closure fixture"
  - name: rack
    aliases: [rack]
    version: "3.1.0"
  - name: addressable
    aliases: [addressable]
    version: "2.10.0"
"#
    .to_string()
}

/// The CSAF 2.0 VEX profile document the feed carries: a new CVE against
/// nokogiri 1.18.9, fixed in 1.18.10.
fn csaf_feed() -> String {
    r#"{
  "document": {
    "category": "csaf_vex",
    "csaf_version": "2.0",
    "distribution": {"tlp": {"label": "WHITE"}},
    "publisher": {
      "category": "vendor",
      "name": "Nokogiri Maintainers",
      "namespace": "https://nokogiri.org"
    },
    "title": "Nokogiri security advisory (CSAF 2.0 VEX profile)",
    "tracking": {
      "current_release_date": "2026-12-30T00:00:00Z",
      "id": "NOKOGIRI-ADV-2026-1459",
      "initial_release_date": "2026-12-30T00:00:00Z",
      "revision_history": [
        {"date": "2026-12-30T00:00:00Z", "number": "1", "summary": "initial release"}
      ],
      "status": "final",
      "version": "1"
    }
  },
  "product_tree": {
    "branches": [
      {
        "category": "product_version",
        "name": "Nokogiri 1.18.9",
        "product": {
          "name": "Nokogiri 1.18.9",
          "product_id": "CSAFPID-nokogiri-1.18.9",
          "product_identification_helper": {"purl": "pkg:gem/nokogiri@1.18.9"}
        }
      },
      {
        "category": "product_version",
        "name": "Nokogiri 1.18.10",
        "product": {
          "name": "Nokogiri 1.18.10",
          "product_id": "CSAFPID-nokogiri-1.18.10",
          "product_identification_helper": {"purl": "pkg:gem/nokogiri@1.18.10"}
        }
      }
    ]
  },
  "vulnerabilities": [
    {
      "cve": "CVE-2027-14590",
      "title": "Nokogiri XML parser use-after-free",
      "notes": [
        {
          "category": "description",
          "text": "A crafted XML document reaches a use-after-free in the Nokogiri parser.",
          "title": "Description"
        }
      ],
      "scores": [
        {
          "products": ["CSAFPID-nokogiri-1.18.9"],
          "cvss_v3": {"baseScore": 9.8, "baseSeverity": "CRITICAL", "version": "3.1"}
        }
      ],
      "references": [
        {"category": "external", "summary": "advisory", "url": "https://nokogiri.org/tutorials/installing_nokogiri.html"}
      ],
      "product_status": {
        "known_affected": ["CSAFPID-nokogiri-1.18.9"],
        "fixed": ["CSAFPID-nokogiri-1.18.10"]
      },
      "remediations": [
        {
          "category": "vendor_fix",
          "details": "Upgrade to Nokogiri 1.18.10 or later",
          "product_ids": ["CSAFPID-nokogiri-1.18.9"]
        }
      ]
    }
  ]
}
"#
    .to_string()
}

/// The CISA KEV catalogue row: the same CVE is exploited in the wild.
fn kev_feed() -> String {
    r#"{
  "title": "CISA Catalog of Known Exploited Vulnerabilities",
  "catalogVersion": "2027.01a",
  "dateReleased": "2026-12-31T00:00:00Z",
  "count": 1,
  "vulnerabilities": [
    {
      "cveID": "CVE-2027-14590",
      "vendorProject": "Nokogiri Maintainers",
      "product": "Nokogiri",
      "dateAdded": "2026-12-30",
      "shortDescription": "Nokogiri XML parser use-after-free is exploited in the wild.",
      "requiredAction": "Apply updates per vendor instructions.",
      "dueDate": "2027-01-20",
      "knownRansomwareCampaignUse": "Unknown"
    }
  ]
}
"#
    .to_string()
}

fn product_yaml(version: &str) -> String {
    format!(
        r#"schema_version: 1
product:
  name: tebako
  version: "{version}"
  purl: "pkg:generic/tebako@{version}"
  intended_purpose: "packaging into one self-contained executable"
  class: default
manufacturer:
  name: "Ribose Inc."
  address: "Hong Kong"
  web: "https://www.ribose.com"
  security_contact: "security@ribose.com"
support:
  end_date: "2030-12-31"
  statement: "Security updates are provided free of charge."
conformity:
  assessment: self-assessment
  procedure: "internal control (Annex VIII Part I)"
release:
  tag: "v{version}"
"#
    )
}

/// The Article 14 incident record for the new CVE: awareness at
/// 2027-01-15T00:00:00Z, no delivery stamps yet — the as-of
/// (2027-01-15T08:00:00Z) is inside the 24h early-warning window, so all
/// three deadlines are `pending` (an open timeline, none missed).
fn incidents_yaml() -> String {
    r#"schema_version: 1
incidents:
  - id: INC-2027-001
    title: "actively exploited use-after-free in the Nokogiri XML parser"
    cve: CVE-2027-14590
    severity: critical
    affected_products:
      - product: tebako
        version: "2.8.113"
        purl: "pkg:generic/tebako@2.8.113"
    awareness_at: "2027-01-15T00:00:00Z"
    description: "a crafted XML document reaches a use-after-free in the Nokogiri parser"
    remediation: "upgrade Nokogiri to 1.18.10 and re-press tebako 2.8.114"
    reported_to: "CSIRT coordinator + ENISA"
"#
    .to_string()
}

fn read_json(path: &Path) -> Value {
    tebako_json::parse(&fs::read_to_string(path).unwrap()).unwrap()
}

fn array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    match v.find(key) {
        Some(Value::Array(items)) => items.as_slice(),
        other => panic!("expected {key} array, got {other:?}"),
    }
}

#[test]
fn a_scheduled_run_over_fixture_feeds_writes_csaf_vex_and_the_article14_timeline_and_gates() {
    let _guard = pinned();
    let dir = scratch("pipeline");

    // -- 1. the feed watcher: CSAF 2.0 + CISA KEV over the declared pins
    let pins = PinsDocument::from_yaml(&pins_yaml()).unwrap();
    let feed_texts = vec![
        ("feed:csaf".to_string(), csaf_feed()),
        ("feed:kev".to_string(), kev_feed()),
    ];
    let watched =
        tebako_advisory::watch(&pins, &Ledger::empty(), &feed_texts, ADVISORY_ISSUE_LABEL).unwrap();
    assert_eq!(watched.findings.len(), 1, "{:?}", watched.findings);
    let finding = &watched.findings[0];
    assert_eq!(finding.id, "CVE-2027-14590");
    assert_eq!(finding.component, "nokogiri");
    assert_eq!(finding.pin, "1.18.9");
    assert_eq!(finding.status.as_str(), "open");
    assert_eq!(finding.fixed_in.as_deref(), Some("1.18.10"));
    assert_eq!(finding.severity.as_str(), "critical");
    // the KEV catalogue flags the matched finding as known-exploited
    assert_eq!(watched.exploited.len(), 1);
    assert_eq!(watched.exploited[0].id, "CVE-2027-14590");
    assert_eq!(watched.exploited[0].date_added, "2026-12-30");
    let ledger_path = dir.join("advisory-ledger.yaml");
    fs::write(&ledger_path, watched.ledger.to_yaml().unwrap()).unwrap();

    // -- 2. the compliance bundle: the ledger + the closure inventory
    let image = fixture_image(&dir);
    let closure = dir.join("closure.txt");
    fs::write(&closure, closure_text()).unwrap();
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    tebako_signer::press_local_key(&home).unwrap();
    let key_file = home.join("keys/press-local.key");
    let bundle_dir = dir.join("compliance-bundle");
    let bundle = compliance::bundle(
        &BundleRequest {
            payload: Some(image.to_string_lossy().into_owned()),
            closure: Some(closure.clone()),
            advisories: Some(ledger_path.clone()),
            out: bundle_dir.clone(),
            ..Default::default()
        },
        &home,
    )
    .expect("compliance bundle");
    assert_eq!(bundle.vex_statements, 1);

    // the bundle carries BOTH serializations of the one ledger
    let csaf = read_json(&bundle_dir.join("csaf.json"));
    let document = csaf.find("document").unwrap();
    assert_eq!(
        document.find("csaf_version").unwrap().as_string().unwrap(),
        "2.0"
    );
    assert_eq!(
        document.find("category").unwrap().as_string().unwrap(),
        "csaf_vex"
    );
    let vulnerabilities = array(&csaf, "vulnerabilities");
    let record = vulnerabilities
        .iter()
        .find(|v| v.find("cve").and_then(Value::as_string).as_deref() == Some("CVE-2027-14590"))
        .unwrap_or_else(|| panic!("CVE-2027-14590 missing from the bundle csaf.json"));
    let status = record.find("product_status").unwrap();
    assert!(
        array(status, "known_affected")
            .iter()
            .any(|id| id.as_string().as_deref() == Some("pkg:gem/nokogiri@1.18.9")),
        "{status:?}"
    );
    let vex = read_json(&bundle_dir.join("vex.json"));
    assert_eq!(
        vex.find("@context").unwrap().as_string().unwrap(),
        "https://openvex.dev/ns/v0.2.0"
    );
    let statements = array(&vex, "statements");
    assert_eq!(statements.len(), 1, "{statements:?}");
    assert_eq!(
        statements[0]
            .find("status")
            .and_then(Value::as_string)
            .as_deref(),
        Some("affected")
    );
    assert_eq!(
        statements[0]
            .find("vulnerability")
            .and_then(|v| v.find("name"))
            .and_then(Value::as_string)
            .as_deref(),
        Some("CVE-2027-14590")
    );

    // -- 3. the CRA technical-documentation pack: the Article 14 timeline
    //       for the new CVE rides as timeline.yaml + csaf.json + vex.json
    let product = dir.join("product.yaml");
    fs::write(&product, product_yaml("2.8.113")).unwrap();
    let incidents = dir.join("incidents.yaml");
    fs::write(&incidents, incidents_yaml()).unwrap();
    let pack_dir = dir.join("cra-pack");
    let pack = cra::cra_pack(
        &CraRequest {
            product,
            bundle: bundle_dir.clone(),
            incidents: Some(incidents),
            key_file: Some(key_file),
            out: pack_dir.clone(),
            ..Default::default()
        },
        &home,
    )
    .expect("cra pack");
    assert_eq!(pack.incidents, 1);
    let timeline_text = fs::read_to_string(pack_dir.join("article-14/timeline.yaml")).unwrap();
    assert!(timeline_text.contains("INC-2027-001"), "{timeline_text}");
    assert!(timeline_text.contains("CVE-2027-14590"), "{timeline_text}");
    assert!(
        timeline_text.contains("schema_version: 1"),
        "{timeline_text}"
    );
    assert!(timeline_text.contains("early-warning"), "{timeline_text}");
    assert!(timeline_text.contains("status: pending"), "{timeline_text}");
    let article_csaf = read_json(&pack_dir.join("article-14/csaf.json"));
    assert!(
        article_csaf.find("vulnerabilities").is_some(),
        "the Article 14 CSAF document names the new CVE"
    );
    let article_vex = read_json(&pack_dir.join("article-14/vex.json"));
    let article_statements = array(&article_vex, "statements");
    assert_eq!(article_statements.len(), 1);
    assert_eq!(
        article_statements[0]
            .find("vulnerability")
            .and_then(|v| v.find("name"))
            .and_then(Value::as_string)
            .as_deref(),
        Some("CVE-2027-14590")
    );

    // -- 4. the policy gate: the affected component, the missing VEX
    //       coverage and the open timeline deny by name; the declared
    //       bounds allow
    let keyring = tebako_cli::rnp_verify::StoreKeyring(&home);
    let verifier = tebako_cli::rnp_verify::RnpVerifier;

    let bundle_only = tebako_verify::policy::evaluate(
        &pack_dir,
        &keyring,
        &verifier,
        &PolicyRequirements::default(),
    );
    assert_eq!(bundle_only.decision(), "allow", "{:?}", bundle_only.checks);

    let affected_gate = tebako_verify::policy::evaluate(
        &pack_dir,
        &keyring,
        &verifier,
        &PolicyRequirements {
            require_no_affected: true,
            ..PolicyRequirements::default()
        },
    );
    assert_eq!(affected_gate.decision(), "deny");
    assert_eq!(affected_gate.exit_code(), 83);
    assert!(
        affected_gate
            .deny_reasons
            .iter()
            .any(|r| r.starts_with("require_no_affected:") && r.contains("1 affected")),
        "{:?}",
        affected_gate.deny_reasons
    );

    let timeline_gate = tebako_verify::policy::evaluate(
        &pack_dir,
        &keyring,
        &verifier,
        &PolicyRequirements {
            require_timeline_closed: true,
            ..PolicyRequirements::default()
        },
    );
    assert_eq!(timeline_gate.decision(), "deny");
    assert_eq!(timeline_gate.exit_code(), 83);
    assert!(
        timeline_gate
            .deny_reasons
            .iter()
            .any(|r| r.starts_with("require_timeline_closed:")
                && r.contains("3 of 3 Article 14 deadline row(s) are not met")),
        "{:?}",
        timeline_gate.deny_reasons
    );
    let timeline_json = timeline_gate.to_json();
    let observations = timeline_json.find("observations").unwrap();
    let timeline_obs = observations.find("timeline").unwrap();
    assert_eq!(timeline_obs.find("incidents").unwrap().as_u64(), Some(1));
    assert_eq!(timeline_obs.find("deadlines").unwrap().as_u64(), Some(3));
    assert_eq!(timeline_obs.find("open").unwrap().as_u64(), Some(3));

    let bounded_gate = tebako_verify::policy::evaluate(
        &pack_dir,
        &keyring,
        &verifier,
        &PolicyRequirements {
            require_vex: true,
            max_timeline_open: Some(2),
            ..PolicyRequirements::default()
        },
    );
    assert_eq!(bounded_gate.decision(), "deny");
    assert!(
        bounded_gate
            .deny_reasons
            .iter()
            .any(|r| r.starts_with("max_timeline_open:") && r.contains("3 open")),
        "{:?}",
        bounded_gate.deny_reasons
    );

    let allow_gate = tebako_verify::policy::evaluate(
        &pack_dir,
        &keyring,
        &verifier,
        &PolicyRequirements {
            require_vex: true,
            max_timeline_open: Some(3),
            ..PolicyRequirements::default()
        },
    );
    assert_eq!(
        allow_gate.decision(),
        "allow",
        "{:?}",
        allow_gate.deny_reasons
    );
    assert_eq!(allow_gate.exit_code(), 0);
    let allow_json = allow_gate.to_json();
    let requirements = match allow_json
        .find("policy")
        .unwrap()
        .find("requirements")
        .unwrap()
    {
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_string)
            .collect::<Vec<String>>(),
        other => panic!("expected requirements array, got {other:?}"),
    };
    assert_eq!(
        requirements,
        vec!["require_vex".to_string(), "max_timeline_open:3".to_string()]
    );

    // a compliance bundle (not a CRA pack) carries no timeline: closed is
    // required, absence is not closure
    let no_timeline = tebako_verify::policy::evaluate(
        &bundle_dir,
        &keyring,
        &verifier,
        &PolicyRequirements {
            require_timeline_closed: true,
            ..PolicyRequirements::default()
        },
    );
    assert_eq!(no_timeline.decision(), "deny");
    assert!(
        no_timeline
            .deny_reasons
            .iter()
            .any(|r| r.starts_with("require_timeline_closed:")
                && r.contains("not a CRA technical-documentation pack")),
        "{:?}",
        no_timeline.deny_reasons
    );

    // the VEX coverage gate allows the bundle: its vex.json carries the
    // one statement the ledger derived
    let vex_gate = tebako_verify::policy::evaluate(
        &bundle_dir,
        &keyring,
        &verifier,
        &PolicyRequirements {
            require_vex: true,
            ..PolicyRequirements::default()
        },
    );
    assert_eq!(vex_gate.decision(), "allow", "{:?}", vex_gate.deny_reasons);
    let vex_checks: Vec<&str> = vex_gate
        .checks
        .iter()
        .map(|check| check.id.as_str())
        .collect();
    assert!(vex_checks.contains(&"require_vex"), "{vex_checks:?}");
    assert!(vex_gate.checks.iter().any(|check| check.id == "require_vex"
        && check.status == "pass"
        && check.detail.contains("1 statement(s)")));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sbom_diff_names_added_removed_and_changed_components_with_digests() {
    let dir = scratch("sbom-diff");
    let sha_a = "a".repeat(64);
    let sha_b = "b".repeat(64);
    let document = |components: &[(&str, &str, &str, &str)]| {
        let rows: Vec<String> = components
            .iter()
            .map(|(name, version, purl, sha)| {
                format!(
                    "    {{\"type\": \"library\", \"name\": \"{name}\", \"version\": \"{version}\", \"purl\": \"{purl}\", \"hashes\": [{{\"alg\": \"SHA-256\", \"content\": \"{sha}\"}}]}}"
                )
            })
            .collect();
        format!(
            "{{\n  \"bomFormat\": \"CycloneDX\",\n  \"specVersion\": \"1.6\",\n  \"version\": 1,\n  \"metadata\": {{\"component\": {{\"type\": \"application\", \"name\": \"probe\", \"version\": \"2.0.0\", \"purl\": \"pkg:generic/probe@2.0.0\"}}}},\n  \"components\": [\n{}\n  ]\n}}\n",
            rows.join(",\n")
        )
    };
    let old = dir.join("old.cdx.json");
    let new = dir.join("new.cdx.json");
    fs::write(
        &old,
        document(&[
            ("rack", "3.1.0", "pkg:gem/rack@3.1.0", &sha_a),
            ("nokogiri", "1.18.9", "pkg:gem/nokogiri@1.18.9", &sha_a),
        ]),
    )
    .unwrap();
    fs::write(
        &new,
        document(&[
            ("nokogiri", "1.18.9", "pkg:gem/nokogiri@1.18.9", &sha_b),
            ("nokogiri", "1.18.10", "pkg:gem/nokogiri@1.18.10", &sha_b),
        ]),
    )
    .unwrap();
    let run = |args: &[&str]| -> (i32, String, String) {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_tebako"))
            .args(args)
            .env_clear()
            .env("HOME", &dir)
            .env("TEBAKO_HOME", dir.join("home"))
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .output()
            .unwrap();
        (
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let (code, stdout, stderr) = run(&[
        "sbom",
        "diff",
        &old.to_string_lossy(),
        &new.to_string_lossy(),
    ]);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(
        stdout.contains(&format!("added pkg:gem/nokogiri@1.18.10 sha256={sha_b}")),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!("removed pkg:gem/rack@3.1.0 sha256={sha_a}")),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!(
            "changed pkg:gem/nokogiri@1.18.9 sha256 {sha_a} -> {sha_b}"
        )),
        "{stdout}"
    );
    assert!(
        stdout.contains("sbom diff: 1 added, 1 removed, 1 changed"),
        "{stdout}"
    );

    let (code, stdout, stderr) = run(&[
        "sbom",
        "diff",
        &old.to_string_lossy(),
        &new.to_string_lossy(),
        "--json",
    ]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let doc = tebako_json::parse(&stdout).unwrap();
    assert_eq!(
        doc.find("sbom_diff_schema").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(array(&doc, "added").len(), 1);
    assert_eq!(array(&doc, "removed").len(), 1);
    assert_eq!(array(&doc, "changed").len(), 1);
    assert_eq!(
        array(&doc, "changed")[0]
            .find("before")
            .and_then(Value::as_string)
            .as_deref(),
        Some(sha_a.as_str())
    );

    // identical documents: no differences, still exit 0 (differences are
    // data — the `tebako bundle diff` convention)
    let (code, stdout, _) = run(&[
        "sbom",
        "diff",
        &old.to_string_lossy(),
        &old.to_string_lossy(),
    ]);
    assert_eq!(code, 0);
    assert!(stdout.contains("no differences"), "{stdout}");

    // a malformed document is the named 65
    let bad = dir.join("bad.cdx.json");
    fs::write(&bad, "{ not json").unwrap();
    let (code, stdout, stderr) = run(&[
        "sbom",
        "diff",
        &bad.to_string_lossy(),
        &new.to_string_lossy(),
    ]);
    assert_eq!(code, 65, "stdout: {stdout}\nstderr: {stderr}");
    assert!(
        stdout.contains("not JSON") || stderr.contains("not JSON"),
        "stdout: {stdout}\nstderr: {stderr}"
    );

    let _ = fs::remove_dir_all(&dir);
}
