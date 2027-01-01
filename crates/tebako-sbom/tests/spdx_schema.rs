//! The SPDX 3.0 SBOM conformance gate (spec 53 §3): every emitted
//! SPDX 3.0.1 JSON-LD document validates against
//! `docs/spec/schemas/spdx-3.0.schema.json`, is byte-stable for
//! unchanged inputs, and describes the same inventory as its CycloneDX
//! 1.6 twin (one inventory, two serializations).

use tebako_sbom::{Component, ComponentType, Dependency, DependencyGraph, Document, SerialMode};

const SCHEMA: &str = include_str!("../../../docs/spec/schemas/spdx-3.0.schema.json");

fn validate(text: &str) {
    let schema: serde_json::Value = serde_json::from_str(SCHEMA).expect("the schema parses");
    let validator = jsonschema::validator_for(&schema).expect("the schema compiles");
    let instance: serde_json::Value = serde_json::from_str(text).expect("the SBOM is JSON");
    let errors: Vec<String> = validator
        .iter_errors(&instance)
        .map(|e| format!("{}: {e}", e.instance_path))
        .collect();
    assert!(errors.is_empty(), "SPDX 3.0 schema violations: {errors:#?}");
}

fn document() -> Document {
    let mut subject = Component::new(
        ComponentType::Application,
        "probe-app",
        "1.2.3",
        "pkg:generic/probe-app@1.2.3",
    );
    subject.sha256 = Some("00".repeat(32));
    subject.properties = vec![("tebako:payload:kind".to_string(), "app".to_string())];
    let mut dep = Component::new(
        ComponentType::Library,
        "zlib",
        "1.3.1",
        "pkg:generic/zlib@1.3.1",
    );
    dep.sha256 = Some("11".repeat(32));
    dep.license_expression = Some("Zlib".to_string());
    let mut data = Component::new(
        ComponentType::Data,
        "fonts",
        "1.0.0",
        "pkg:generic/fonts@1.0.0",
    );
    data.sha256 = None;
    Document {
        metadata_component: subject,
        metadata_properties: vec![("tebako:closure:complete".to_string(), "true".to_string())],
        tool: ("tebako".to_string(), "2.8.113".to_string()),
        components: vec![dep, data],
        graph: DependencyGraph::Flat,
        annotations: Vec::new(),
        compositions: Vec::new(),
        serial_mode: SerialMode::ContentDerived,
        epoch_override: Some(1_767_225_600),
    }
}

#[test]
fn the_spdx_document_validates_against_the_spdx_3_0_schema() {
    let text = document().emit_spdx().unwrap();
    validate(&text);
    let doc = tebako_json::parse(&text).unwrap();
    assert_eq!(
        doc.find("@context").unwrap().as_string().unwrap(),
        "https://spdx.org/rdf/3.0.1/spdx-context.jsonld"
    );
    let graph = match doc.find("@graph").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        _ => panic!("@graph is not an array"),
    };
    let count = |ty: &str| {
        graph
            .iter()
            .filter(|item| item.find("type").and_then(|t| t.as_string()).as_deref() == Some(ty))
            .count()
    };
    assert_eq!(count("CreationInfo"), 1);
    assert_eq!(count("software_Sbom"), 1);
    assert_eq!(count("software_Package"), 3, "subject + two components");
    assert_eq!(count("simplelicensing_LicenseExpression"), 1);
    assert_eq!(count("Relationship"), 1);
}

#[test]
fn the_spdx_emission_is_byte_stable_and_an_explicit_graph_validates() {
    let a = document().emit_spdx().unwrap();
    let b = document().emit_spdx().unwrap();
    assert_eq!(
        a, b,
        "unchanged inputs reproduce the document byte for byte"
    );

    let mut explicit = document();
    explicit.graph = DependencyGraph::Explicit(vec![
        Dependency {
            refr: "pkg:generic/probe-app@1.2.3".to_string(),
            depends_on: vec![
                "pkg:generic/zlib@1.3.1".to_string(),
                "pkg:generic/fonts@1.0.0".to_string(),
            ],
        },
        Dependency {
            refr: "pkg:generic/zlib@1.3.1".to_string(),
            depends_on: Vec::new(),
        },
    ]);
    validate(&explicit.emit_spdx().unwrap());

    explicit.serial_mode = SerialMode::Random;
    validate(&explicit.emit_spdx().unwrap());
}

#[test]
fn the_spdx_and_cyclonedx_twins_describe_the_same_inventory() {
    let doc = document();
    let cdx = tebako_json::parse(&doc.emit().unwrap()).unwrap();
    let spdx = tebako_json::parse(&doc.emit_spdx().unwrap()).unwrap();
    // every CycloneDX component's purl + SHA-256 hash is a package in
    // the SPDX document with the same purl and hash
    let cdx_components = match cdx.find("components").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        _ => panic!("components is not an array"),
    };
    let graph = match spdx.find("@graph").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        _ => panic!("@graph is not an array"),
    };
    let packages: Vec<&tebako_json::Value> = graph
        .iter()
        .filter(|item| {
            item.find("type").and_then(|t| t.as_string()).as_deref() == Some("software_Package")
        })
        .collect();
    for component in &cdx_components {
        let purl = component.find("purl").unwrap().as_string().unwrap();
        let expected_hash = component
            .find("hashes")
            .and_then(|h| match h {
                tebako_json::Value::Array(items) => items.first().cloned(),
                _ => None,
            })
            .and_then(|h| h.find("content").and_then(|c| c.as_string()));
        let package = packages
            .iter()
            .find(|p| {
                p.find("software_packageUrl")
                    .and_then(|u| u.as_string())
                    .as_deref()
                    == Some(purl.as_str())
            })
            .unwrap_or_else(|| panic!("no SPDX package for {purl}"));
        assert_eq!(
            package.find("packageVersion").unwrap().as_string().unwrap(),
            component.find("version").unwrap().as_string().unwrap()
        );
        if let Some(expected) = expected_hash {
            let actual = package
                .find("verifiedUsing")
                .and_then(|v| match v {
                    tebako_json::Value::Array(items) => items.first().cloned(),
                    _ => None,
                })
                .and_then(|h| h.find("hashValue").and_then(|c| c.as_string()))
                .unwrap_or_default();
            assert_eq!(actual, expected, "hash disagree for {purl}");
        }
    }
}
