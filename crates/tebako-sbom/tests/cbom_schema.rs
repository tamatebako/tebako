//! The CBOM structural gate (spec 15 §8b): every emitted document
//! validates against `docs/spec/schemas/cbom.schema.json` (CycloneDX 1.6
//! crypto extension), and is byte-stable for unchanged inputs.

use tebako_sbom::cbom::Cbom;
use tebako_sbom::SerialMode;

const SCHEMA: &str = include_str!("../../../docs/spec/schemas/cbom.schema.json");

fn validate(text: &str) {
    let schema: serde_json::Value = serde_json::from_str(SCHEMA).expect("the schema parses");
    let validator = jsonschema::validator_for(&schema).expect("the schema compiles");
    let instance: serde_json::Value = serde_json::from_str(text).expect("the CBOM is JSON");
    let errors: Vec<String> = validator
        .iter_errors(&instance)
        .map(|e| format!("{}: {e}", e.instance_path))
        .collect();
    assert!(errors.is_empty(), "CBOM schema violations: {errors:#?}");
}

#[test]
fn the_cbom_validates_against_its_schema() {
    for profile in ["hybrid", "cnsa2"] {
        let cbom = Cbom::for_subject(
            "probe",
            "1.0.0",
            "pkg:generic/probe@1.0.0",
            Some(&"ab".repeat(32)),
            profile,
            SerialMode::ContentDerived,
            Some(1_700_000_000),
        );
        let text = cbom.emit().unwrap();
        validate(&text);
        assert!(text.contains("\"tebako:pqc-profile\""));
    }
}

#[test]
fn a_cbom_without_a_subject_hash_still_validates() {
    let cbom = Cbom::for_subject(
        "tebako-runtime-ruby",
        "0.19.0",
        "pkg:generic/tebako-runtime-ruby@0.19.0",
        None,
        "hybrid",
        SerialMode::ContentDerived,
        Some(0),
    );
    validate(&cbom.emit().unwrap());
}

#[test]
fn the_emission_is_byte_stable_and_serial_derives_from_content() {
    let one = Cbom::for_subject(
        "probe",
        "1.0.0",
        "pkg:generic/probe@1.0.0",
        Some(&"cd".repeat(32)),
        "hybrid",
        SerialMode::ContentDerived,
        Some(1_700_000_000),
    )
    .emit()
    .unwrap();
    let two = Cbom::for_subject(
        "probe",
        "1.0.0",
        "pkg:generic/probe@1.0.0",
        Some(&"cd".repeat(32)),
        "hybrid",
        SerialMode::ContentDerived,
        Some(1_700_000_000),
    )
    .emit()
    .unwrap();
    assert_eq!(one, two);
    let other = Cbom::for_subject(
        "probe",
        "2.0.0",
        "pkg:generic/probe@2.0.0",
        Some(&"cd".repeat(32)),
        "hybrid",
        SerialMode::ContentDerived,
        Some(1_700_000_000),
    )
    .emit()
    .unwrap();
    assert_ne!(one, other, "a different subject derives a different serial");
}

#[test]
fn the_cnsa2_profile_records_ml_dsa_87_and_quantum_safety() {
    let text = Cbom::for_subject(
        "probe",
        "1.0.0",
        "pkg:generic/probe@1.0.0",
        None,
        "cnsa2",
        SerialMode::ContentDerived,
        Some(1_700_000_000),
    )
    .emit()
    .unwrap();
    validate(&text);
    let doc = tebako_json::parse(&text).unwrap();
    let components = match doc.find("components") {
        Some(tebako_json::Value::Array(items)) => items.clone(),
        other => panic!("components is not an array: {other:?}"),
    };
    let find = |bom_ref: &str| {
        components
            .iter()
            .find(|c| c.find("bom-ref").and_then(|v| v.as_string()).as_deref() == Some(bom_ref))
            .unwrap_or_else(|| panic!("no component {bom_ref}"))
            .clone()
    };
    let mldsa87 = find("crypto:ml-dsa-87");
    let props = mldsa87.find("cryptoProperties").unwrap();
    let alg = props.find("algorithmProperties").unwrap();
    assert_eq!(
        alg.find("nistQuantumSecurityLevel").unwrap().as_u64(),
        Some(5)
    );
    assert_eq!(
        alg.find("primitive").unwrap().as_string().as_deref(),
        Some("signature")
    );
    let quantum = match mldsa87.find("properties") {
        Some(tebako_json::Value::Array(items)) => items
            .iter()
            .find(|p| {
                p.find("name").and_then(|v| v.as_string()).as_deref() == Some("tebako:quantum-safe")
            })
            .and_then(|p| p.find("value"))
            .and_then(|v| v.as_string()),
        _ => panic!("properties is not an array"),
    };
    assert_eq!(quantum.as_deref(), Some("yes"));
}
