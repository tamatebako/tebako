//! Golden-fixture tests for the D2 composition document (spec 23 §3/§13):
//! the spec's example parses through the crate AND validates against the
//! versioned JSON Schema `schema/tebako-compose-v1.schema.json` (the schema
//! and the serde model are kept MECE with each other by this cross-check —
//! same discipline as the payload and package manifests).

use tpkg::*;

fn schema_path() -> String {
    format!(
        "{}/../../schema/tebako-compose-v1.schema.json",
        env!("CARGO_MANIFEST_DIR")
    )
}

/// The spec 23 §3 example (the shared-runtime preset with one carried and
/// one shared slice, a universal platforms assertion, and the pointer
/// form's entry selector).
const SPEC_EXAMPLE: &str = "\
version: 1
preset: shared-runtime
runtime:
  name: ruby
  requirement: \"~> 3.3\"
  carry: false
  platforms: [macos-arm64, linux-gnu-x86_64]
slices:
  - name: metanorma
    requirement: \">= 2.1\"
    carry: true
  - ref: \"ourorg-templates@3\"
    carry: false
    platforms: universal
entrypoint: mnconvert
";

/// YAML value -> JSON value (for the jsonschema cross-check).
fn yaml_to_json(v: &serde_norway::Value) -> serde_json::Value {
    match v {
        serde_norway::Value::Null => serde_json::Value::Null,
        serde_norway::Value::Bool(b) => serde_json::Value::Bool(*b),
        serde_norway::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                serde_json::Value::from(i)
            } else if let Some(u) = n.as_u64() {
                serde_json::Value::from(u)
            } else {
                serde_json::Value::from(n.as_f64().unwrap())
            }
        }
        serde_norway::Value::String(s) => serde_json::Value::String(s.clone()),
        serde_norway::Value::Sequence(seq) => {
            serde_json::Value::Array(seq.iter().map(yaml_to_json).collect())
        }
        serde_norway::Value::Mapping(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                let serde_norway::Value::String(key) = k else {
                    panic!("non-string mapping key {k:?}");
                };
                out.insert(key.clone(), yaml_to_json(v));
            }
            serde_json::Value::Object(out)
        }
        serde_norway::Value::Tagged(tagged) => yaml_to_json(&tagged.value),
    }
}

#[test]
fn spec_example_validates_against_the_json_schema() {
    let schema: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(schema_path()).expect("read schema"))
            .expect("schema json");
    let validator = jsonschema::validator_for(&schema).expect("the schema itself compiles");
    let value: serde_norway::Value = serde_norway::from_str(SPEC_EXAMPLE).expect("yaml parses");
    validator
        .validate(&yaml_to_json(&value))
        .unwrap_or_else(|e| panic!("the SPEC_EXAMPLE composition against the JSON schema: {e}"));
}

#[test]
fn the_schema_refuses_the_phase_r_keys_too() {
    let schema: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(schema_path()).expect("read schema"))
            .expect("schema json");
    let validator = jsonschema::validator_for(&schema).expect("the schema itself compiles");
    for key in ["policy", "mounts", "needs"] {
        let doc = format!("version: 1\nruntime: {{ref: \"ruby@~> 3.3\"}}\n{key}: null\n");
        let value: serde_norway::Value = serde_norway::from_str(&doc).expect("yaml parses");
        assert!(
            validator.validate(&yaml_to_json(&value)).is_err(),
            "the schema must refuse the Phase-R key {key:?}"
        );
    }
}

#[test]
fn the_sign_key_is_schema_and_crate_aligned() {
    // spec 09 §9 / spec 23 §14: the `sign` compose key rides both the
    // versioned JSON Schema and the serde model (this cross-check keeps
    // them MECE) — boolean only, a keyid never rides the document.
    let schema: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(schema_path()).expect("read schema"))
            .expect("schema json");
    let validator = jsonschema::validator_for(&schema).expect("the schema itself compiles");
    let yaml = "version: 1\nruntime: {ref: \"ruby@~> 3.3\"}\nsign: true\n";
    let value: serde_norway::Value = serde_norway::from_str(yaml).expect("yaml parses");
    validator
        .validate(&yaml_to_json(&value))
        .unwrap_or_else(|e| panic!("sign: true against the JSON schema: {e}"));
    let (doc, warnings) = parse_compose(yaml).expect("the crate parses it");
    assert!(warnings.is_empty());
    assert_eq!(doc.sign, Some(true));
}

#[test]
fn schema_and_crate_agree_on_the_example() {
    let (doc, warnings) = parse_compose(SPEC_EXAMPLE).expect("the crate parses the example");
    assert!(warnings.is_empty());
    assert_eq!(doc.preset, ComposePreset::SharedRuntime);
    assert_eq!(
        doc.runtime.platforms,
        Some(Platforms::Triplets(vec![
            Platform::Aarch64Macos,
            Platform::X86_64LinuxGnu
        ]))
    );
    assert_eq!(doc.slices[1].platforms, Some(Platforms::Universal));
}
