//! The CycloneDX 1.6 SBOM conformance gate (spec 15 §8, spec 53 §3):
//! every emitted document validates against
//! `docs/spec/schemas/cyclonedx-1.6.schema.json` — the declaration of the
//! 1.6 shape the emitter writes (bomFormat, specVersion 1.6, a
//! content-derived serialNumber, the metadata subject, purl-identified
//! components with hashes/licenses/properties/externalReferences, the
//! dependency graph and annotations).

use tebako_sbom::{
    Annotation, Component, ComponentType, Dependency, DependencyGraph, Document, SerialMode,
};

const SCHEMA: &str = include_str!("../../../docs/spec/schemas/cyclonedx-1.6.schema.json");

fn validate(text: &str) {
    let schema: serde_json::Value = serde_json::from_str(SCHEMA).expect("the schema parses");
    let validator = jsonschema::validator_for(&schema).expect("the schema compiles");
    let instance: serde_json::Value = serde_json::from_str(text).expect("the SBOM is JSON");
    let errors: Vec<String> = validator
        .iter_errors(&instance)
        .map(|e| format!("{}: {e}", e.instance_path))
        .collect();
    assert!(
        errors.is_empty(),
        "CycloneDX 1.6 schema violations: {errors:#?}"
    );
}

fn subject() -> Component {
    let mut subject = Component::new(
        ComponentType::Application,
        "probe-app",
        "1.2.3",
        "pkg:generic/probe-app@1.2.3",
    );
    subject.sha256 = Some("00".repeat(32));
    subject.properties = vec![("tebako:payload:kind".to_string(), "app".to_string())];
    subject
}

fn component(name: &str, version: &str, purl: &str, hash: Option<String>) -> Component {
    let mut component = Component::new(ComponentType::Library, name, version, purl);
    component.sha256 = hash;
    component
}

#[test]
fn a_flat_document_validates_against_the_cyclonedx_1_6_schema() {
    let mut dep = component(
        "zlib",
        "1.3.1",
        "pkg:generic/zlib@1.3.1",
        Some("11".repeat(32)),
    );
    dep.license_expression = Some("Zlib".to_string());
    dep.properties = vec![("tebako:ecosystem".to_string(), "generic".to_string())];
    dep.external_references = vec![(
        "distribution".to_string(),
        "https://example.com/zlib-1.3.1.tgz".to_string(),
    )];
    let document = Document {
        metadata_component: subject(),
        metadata_properties: vec![("tebako:closure:complete".to_string(), "true".to_string())],
        tool: ("tebako".to_string(), "2.8.113".to_string()),
        components: vec![dep],
        graph: DependencyGraph::Flat,
        annotations: vec![Annotation {
            subjects: vec!["pkg:generic/probe-app@1.2.3".to_string()],
            text: "inventory complete (closure supplied)".to_string(),
        }],
        compositions: Vec::new(),
        serial_mode: SerialMode::ContentDerived,
        epoch_override: Some(1_767_225_600),
    };
    let text = document.emit().unwrap();
    validate(&text);
    let doc = tebako_json::parse(&text).unwrap();
    assert_eq!(
        doc.find("bomFormat").unwrap().as_string().unwrap(),
        "CycloneDX"
    );
    assert_eq!(doc.find("specVersion").unwrap().as_string().unwrap(), "1.6");
    assert_eq!(
        doc.find("metadata")
            .unwrap()
            .find("timestamp")
            .unwrap()
            .as_string()
            .unwrap(),
        "2026-01-01T00:00:00Z"
    );
}

#[test]
fn an_explicit_dependency_graph_and_a_degraded_document_validate() {
    // a component without a hash (the degraded inventory) and an
    // explicit graph referencing both the subject and the component
    let dep = component("minitest", "5.25.4", "pkg:gem/minitest@5.25.4", None);
    let document = Document {
        metadata_component: subject(),
        metadata_properties: Vec::new(),
        tool: ("tebako".to_string(), "2.8.113".to_string()),
        components: vec![dep],
        graph: DependencyGraph::Explicit(vec![
            Dependency {
                refr: "pkg:generic/probe-app@1.2.3".to_string(),
                depends_on: vec!["pkg:gem/minitest@5.25.4".to_string()],
            },
            Dependency {
                refr: "pkg:gem/minitest@5.25.4".to_string(),
                depends_on: Vec::new(),
            },
        ]),
        annotations: Vec::new(),
        compositions: Vec::new(),
        serial_mode: SerialMode::ContentDerived,
        epoch_override: Some(0),
    };
    validate(&document.emit().unwrap());
}

#[test]
fn colliding_purls_disambiguate_their_bom_ref_and_stay_1_6_valid() {
    let mut a = component(
        "probe",
        "1.0.0",
        "pkg:gem/probe@1.0.0",
        Some("aa".repeat(32)),
    );
    a.license_expression = Some("MIT".to_string());
    let mut b = component(
        "probe",
        "1.0.0",
        "pkg:gem/probe@1.0.0",
        Some("bb".repeat(32)),
    );
    b.ctype = ComponentType::Data;
    let document = Document {
        metadata_component: subject(),
        metadata_properties: Vec::new(),
        tool: ("tebako".to_string(), "2.8.113".to_string()),
        components: vec![a, b],
        graph: DependencyGraph::Flat,
        annotations: Vec::new(),
        compositions: Vec::new(),
        serial_mode: SerialMode::Random,
        epoch_override: Some(0),
    };
    validate(&document.emit().unwrap());
}

#[test]
fn a_composed_document_validates_against_the_cyclonedx_1_6_schema() {
    use tebako_sbom::compose::{compose_at, SourceBom, SourceRole, Subject};
    let source = |name: &str,
                  version: &str,
                  purl: &str,
                  sha: &str,
                  dep: Option<(&str, &str, &str)>| {
        let mut root = Component::new(ComponentType::Application, name, version, purl);
        root.sha256 = Some(sha.to_string());
        let mut components = Vec::new();
        if let Some((dn, dv, dp)) = dep {
            components.push(component(dn, dv, dp, Some("11".repeat(32))));
        }
        let document = Document {
            metadata_component: root,
            metadata_properties: vec![("tebako:closure:complete".to_string(), "true".to_string())],
            tool: ("tebako".to_string(), "2.8.114".to_string()),
            components,
            graph: DependencyGraph::Flat,
            annotations: Vec::new(),
            compositions: Vec::new(),
            serial_mode: SerialMode::ContentDerived,
            epoch_override: Some(1_767_225_600),
        };
        document.emit().unwrap()
    };
    let sources = vec![
        SourceBom {
            role: SourceRole::Payload,
            label: "payload".to_string(),
            text: source(
                "probe-app",
                "1.2.3",
                "pkg:generic/probe-app@1.2.3",
                &"aa".repeat(32),
                Some(("rack", "3.1.0", "pkg:gem/rack@3.1.0")),
            ),
            expected_subject_digest: None,
        },
        SourceBom {
            role: SourceRole::RuntimeImage,
            label: "runtime-image".to_string(),
            text: source(
                "tebako-runtime-ruby",
                "0.0.7",
                "pkg:generic/tebako-runtime-ruby@0.0.7",
                &"cc".repeat(32),
                Some(("json", "2.7.2", "pkg:gem/json@2.7.2")),
            ),
            expected_subject_digest: Some("cc".repeat(32)),
        },
        SourceBom {
            role: SourceRole::Stack,
            label: "bootstrap".to_string(),
            text: source(
                "tebako-bootstrap",
                "2.8.114",
                "pkg:generic/tebako-bootstrap@2.8.114",
                &"dd".repeat(32),
                None,
            ),
            expected_subject_digest: Some("dd".repeat(32)),
        },
    ];
    let subject = Subject::with_tree_hash(
        "probe-app",
        "1.2.3",
        "pkg:generic/probe-app@1.2.3",
        &"00".repeat(32),
    );
    let text = compose_at(&subject, &sources, Some(1_767_225_600))
        .unwrap()
        .emit()
        .unwrap();
    validate(&text);
}
