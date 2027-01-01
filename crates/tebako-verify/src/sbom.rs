//! The embedded composite SBOM validation (spec 15 §8c, tebako#1475).
//!
//! A pressed payload carries its composite SBOM inside the image at
//! `/__tpkg__/sbom.cdx.json`, referenced by `identity.sbom.ref` in the
//! embedded manifest. Verification is offline and document-level: the
//! caller hands in the manifest text, the SBOM text and the image's
//! recomputed tree hash (the mount-and-recompute step lives with the tfs
//! reader, `tebako-info`'s `check_tree_hash`), and this module checks:
//!
//! - the manifest parses and `identity.sbom.ref` is the embed location;
//! - the SBOM is a readable CycloneDX 1.6 composite whose subject
//!   (`metadata.component`) is the manifest's identity — name, version,
//!   and a sha256 that is the payload's tree hash (the spec 03 §7 fixed
//!   point: `/__tpkg__/` is outside the merkle root, so embedding the
//!   SBOM never moves the digest it describes);
//! - the subject's `tebako:sbom:subject-digest` names the same digest;
//! - every merged source recorded in `metadata.properties`
//!   (`tebako:sbom:source` = `<role>:<label>:sha256:<source digest>`) has
//!   at least one group root component carrying that source digest and a
//!   digest of its own, every component names a recorded source, and the
//!   subject has a dependency edge onto the group roots.
//!
//! Every failure is a named [`VerifyError`] (the evidence class, exit
//! 83, or the manifest class, exit 65) — a tampered or absent SBOM is
//! refused by name, never silently accepted.

use tebako_json::Value;
use tebako_sbom::compose::{
    parse_cyclonedx, ParsedBom, EMBED_PATH, GROUP_PROPERTY, ROOT_PROPERTY, SOURCE_PROPERTY,
};

use crate::error::{VerifyError, EX_EVIDENCE, EX_MANIFEST};

/// What the validation proved (the `--json` report's fields).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddedSbomReport {
    pub subject_name: String,
    pub subject_version: String,
    /// The subject's sha256 (the payload tree hash).
    pub subject_sha256: String,
    pub components: usize,
    /// The merged source documents recorded by digest.
    pub sources: usize,
    pub roots: usize,
    /// The composition aggregate the document declares (`complete` |
    /// `incomplete` | `incomplete_first_party_only` |
    /// `incomplete_third_party_only` | `unknown`), when it declares one.
    pub aggregate: Option<String>,
}

fn evidence(message: impl Into<String>) -> VerifyError {
    VerifyError::new(message.into(), EX_EVIDENCE)
}

fn malformed(message: impl Into<String>) -> VerifyError {
    VerifyError::new(message.into(), EX_MANIFEST)
}

/// Validate a composite SBOM document on its own: subject digest
/// declaration, the merged-source audit trail and the dependency edge.
pub fn validate_document(sbom_text: &str) -> Result<EmbeddedSbomReport, VerifyError> {
    let parsed =
        parse_cyclonedx(sbom_text, "embedded SBOM").map_err(|e| malformed(e.to_string()))?;
    let subject_sha = parsed
        .subject
        .sha256
        .clone()
        .ok_or_else(|| evidence("the SBOM subject carries no sha256 digest"))?;
    check_source_trail(&parsed, &subject_sha)?;
    Ok(EmbeddedSbomReport {
        subject_name: parsed.subject.name.clone(),
        subject_version: parsed.subject.version.clone(),
        subject_sha256: subject_sha,
        components: parsed.components.len(),
        sources: source_records(&parsed).len(),
        roots: parsed
            .components
            .iter()
            .filter(|c| property_of(c, ROOT_PROPERTY) == Some("true"))
            .count(),
        aggregate: parsed.aggregate.clone(),
    })
}

/// Validate the embedded composite against the payload manifest it is
/// declared in and the image's recomputed tree hash.
pub fn validate_embedded(
    manifest_yaml: &str,
    sbom_text: &str,
    image_tree_hash: &str,
) -> Result<EmbeddedSbomReport, VerifyError> {
    let manifest = tpkg::PayloadManifest::from_yaml(manifest_yaml)
        .map_err(|e| malformed(format!("the payload manifest does not parse: {e}")))?;
    let declared_ref = manifest
        .identity
        .sbom
        .as_ref()
        .map(|s| s.r#ref.as_str())
        .ok_or_else(|| {
            evidence(format!(
                "the payload manifest declares no identity.sbom.ref — an embedded SBOM must be referenced at {EMBED_PATH}"
            ))
        })?;
    if declared_ref != EMBED_PATH {
        return Err(evidence(format!(
            "identity.sbom.ref is '{declared_ref}', not the embed location {EMBED_PATH}"
        )));
    }
    // the manifest pins the embedded document's bytes (spec 03 §2.1): the
    // SBOM never names a digest of the manifest that carries it, so there
    // is no cycle — the manifest pins the SBOM, the SBOM describes the
    // payload's tree_hash
    let declared_sbom_sha = manifest
        .identity
        .sbom
        .as_ref()
        .and_then(|sbom| sbom.sha256.clone())
        .ok_or_else(|| {
            evidence(
                "the payload manifest declares no identity.sbom.sha256 — the embedded SBOM's bytes must be pinned by the manifest (the SBOM never states a digest of the artifact that contains it)",
            )
        })?;
    let actual_sbom_sha = crate::evidence::sha256_hex(sbom_text.as_bytes());
    if declared_sbom_sha != actual_sbom_sha {
        return Err(evidence(format!(
            "identity.sbom.sha256 is {declared_sbom_sha} but the embedded /__tpkg__/sbom.cdx.json bytes are sha256 {actual_sbom_sha} — the embedded SBOM is not the one the manifest pins"
        )));
    }
    let report = validate_document(sbom_text)?;
    let declared_tree = manifest
        .identity
        .digest
        .tree_hash
        .trim()
        .strip_prefix("sha256:")
        .unwrap_or(manifest.identity.digest.tree_hash.trim())
        .to_string();
    let normalized_image = image_tree_hash
        .trim()
        .strip_prefix("sha256:")
        .unwrap_or(image_tree_hash.trim());
    if declared_tree != normalized_image {
        return Err(evidence(format!(
            "the manifest declares tree_hash {declared_tree} but the image's merkle root is {normalized_image} — the payload does not describe itself"
        )));
    }
    if report.subject_sha256 != normalized_image {
        return Err(evidence(format!(
            "the embedded SBOM's subject sha256 is {} but the payload image's tree hash is {normalized_image} — the SBOM describes a different payload",
            report.subject_sha256
        )));
    }
    if report.subject_name != manifest.identity.name
        || report.subject_version != manifest.identity.version
    {
        return Err(evidence(format!(
            "the embedded SBOM's subject is {}@{} but the manifest's identity is {}@{}",
            report.subject_name,
            report.subject_version,
            manifest.identity.name,
            manifest.identity.version
        )));
    }
    Ok(report)
}

fn property_of<'a>(component: &'a tebako_sbom::Component, name: &str) -> Option<&'a str> {
    component
        .properties
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// The recorded source documents: `<role>:<label>:sha256:<digest>`.
fn source_records(parsed: &ParsedBom) -> Vec<String> {
    parsed
        .metadata_properties
        .iter()
        .filter(|(name, _)| name == SOURCE_PROPERTY)
        .map(|(_, value)| value.clone())
        .collect()
}

fn source_digest_of(record: &str) -> Option<(String, String)> {
    let mut parts = record.splitn(3, ':');
    let role = parts.next()?.to_string();
    let _label = parts.next()?;
    let digest = parts.next()?;
    let hex = digest.strip_prefix("sha256:")?;
    Some((role, hex.to_string()))
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The audit-trail checks: every recorded source has a group root with
/// that source digest (and the root carries a digest of its own), every
/// component names a recorded source, and the subject depends on the
/// group roots.
fn check_source_trail(parsed: &ParsedBom, subject_sha: &str) -> Result<(), VerifyError> {
    let records = source_records(parsed);
    if records.is_empty() {
        return Err(evidence(format!(
            "the SBOM is not a composite: metadata.properties carries no {SOURCE_PROPERTY} record — a composite SBOM records every merged source document by sha256"
        )));
    }
    let subject_digest_property = property_of(&parsed.subject, "tebako:sbom:subject-digest");
    match subject_digest_property {
        Some(value)
            if value == format!("tree_hash:sha256:{subject_sha}")
                || value == format!("file_sha256:sha256:{subject_sha}") => {}
        Some(value) => {
            return Err(evidence(format!(
                "the SBOM subject's tebako:sbom:subject-digest is '{value}' but the subject sha256 is {subject_sha}"
            )))
        }
        None => {
            return Err(evidence(
                "the SBOM subject carries no tebako:sbom:subject-digest property — a composite SBOM names what its subject digest is",
            ))
        }
    }
    // every record must be well-formed, and every component must name a
    // recorded source document
    let mut recorded: Vec<(String, String)> = Vec::new();
    let mut recorded_digests: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    for record in &records {
        let Some((role, hex)) = source_digest_of(record) else {
            return Err(evidence(format!(
                "the {SOURCE_PROPERTY} record '{record}' is not <role>:<label>:sha256:<hex>"
            )));
        };
        if !is_sha256_hex(&hex) {
            return Err(evidence(format!(
                "the {SOURCE_PROPERTY} record '{record}' carries no 64-hex sha256"
            )));
        }
        recorded_digests.insert(format!("sha256:{hex}"));
        recorded.push((role, hex));
    }
    for component in &parsed.components {
        match property_of(component, SOURCE_PROPERTY) {
            Some(source) if recorded_digests.contains(source) => {}
            Some(source) => {
                return Err(evidence(format!(
                    "component {} names source '{source}', which no {SOURCE_PROPERTY} record declares",
                    component.purl
                )))
            }
            None => {
                return Err(evidence(format!(
                    "component {} names no {SOURCE_PROPERTY} — every merged component must name the document it came from",
                    component.purl
                )))
            }
        }
    }
    // every recorded source must have a group root carrying its digest,
    // and the root a digest of its own
    for (record, (role, hex)) in records.iter().zip(&recorded) {
        let source_ref = format!("sha256:{hex}");
        let root = parsed.components.iter().find(|c| {
            property_of(c, ROOT_PROPERTY) == Some("true")
                && property_of(c, SOURCE_PROPERTY) == Some(source_ref.as_str())
                && property_of(c, GROUP_PROPERTY) == Some(role.as_str())
        });
        let Some(root) = root else {
            return Err(evidence(format!(
                "the {SOURCE_PROPERTY} record '{record}' has no group root component carrying its digest — the merged source's artifact digest is not in the document"
            )));
        };
        if root.sha256.as_deref().map(is_sha256_hex) != Some(true) {
            return Err(evidence(format!(
                "the group root for source '{record}' ({}) carries no sha256 digest of its own",
                root.name
            )));
        }
    }
    // the subject's dependency edge names the group roots
    let subject_ref = parsed.subject.purl.as_str();
    let edge = parsed
        .dependencies
        .iter()
        .find(|(refr, _)| refr == subject_ref);
    let Some((_, depends_on)) = edge else {
        return Err(evidence(format!(
            "the composite carries no dependency edge for the subject {subject_ref} — the package must depend on its payload image, runtime and build stack"
        )));
    };
    let root_refs: Vec<&str> = parsed
        .components
        .iter()
        .filter(|c| property_of(c, ROOT_PROPERTY) == Some("true"))
        .map(|c| c.purl.as_str())
        .collect();
    if !depends_on.iter().any(|d| {
        root_refs
            .iter()
            .any(|r| d == r || d == &format!("{r}#artifact-2"))
    }) {
        return Err(evidence(format!(
            "the subject's dependency edge {subject_ref} names none of the group roots ({})",
            root_refs.join(", ")
        )));
    }
    Ok(())
}

/// The sidecar report (spec 15 §8c): the artifact-bound document beside
/// the pressed artifact, validated against the artifact's digest and the
/// embedded document's bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarReport {
    pub subject_sha256: String,
    pub embedded_sha256: String,
    pub components: usize,
    pub aggregate: Option<String>,
}

/// Validate the artifact-bound sidecar (`<artifact>.cdx.json`): its
/// subject is the artifact's file sha256, it references the embedded
/// document by digest (`bom` → `embedded:/__tpkg__/sbom.cdx.json`), the
/// referenced digest is the embedded bytes' sha256, the subject identity
/// (name/version/purl) is the embedded document's, and the component set
/// is the same.
pub fn validate_sidecar(
    sidecar_text: &str,
    embedded_text: &str,
    artifact_sha256: &str,
) -> Result<SidecarReport, VerifyError> {
    let normalize = |value: &str| {
        value
            .trim()
            .strip_prefix("sha256:")
            .unwrap_or(value.trim())
            .to_string()
    };
    let artifact_sha = normalize(artifact_sha256);
    let sidecar =
        parse_cyclonedx(sidecar_text, "sidecar SBOM").map_err(|e| malformed(e.to_string()))?;
    let embedded =
        parse_cyclonedx(embedded_text, "embedded SBOM").map_err(|e| malformed(e.to_string()))?;
    let sidecar_sha = sidecar
        .subject
        .sha256
        .clone()
        .ok_or_else(|| evidence("the sidecar SBOM subject carries no sha256 digest"))?;
    if sidecar_sha != artifact_sha {
        return Err(evidence(format!(
            "the sidecar SBOM's subject sha256 is {sidecar_sha} but the artifact is {artifact_sha} — the sidecar does not describe this artifact"
        )));
    }
    // the subject digest property names the artifact bytes
    match property_of(&sidecar.subject, "tebako:sbom:subject-digest") {
        Some(value) if value == format!("file_sha256:sha256:{sidecar_sha}") => {}
        Some(value) => {
            return Err(evidence(format!(
                "the sidecar SBOM's tebako:sbom:subject-digest is '{value}' (expected file_sha256:sha256:{sidecar_sha})"
            )))
        }
        None => {
            return Err(evidence(
                "the sidecar SBOM subject carries no tebako:sbom:subject-digest property",
            ))
        }
    }
    // same identity as the embedded document
    if sidecar.subject.name != embedded.subject.name
        || sidecar.subject.version != embedded.subject.version
        || sidecar.subject.purl != embedded.subject.purl
    {
        return Err(evidence(format!(
            "the sidecar SBOM describes {}@{} ({}) but the embedded SBOM describes {}@{} ({})",
            sidecar.subject.name,
            sidecar.subject.version,
            sidecar.subject.purl,
            embedded.subject.name,
            embedded.subject.version,
            embedded.subject.purl
        )));
    }
    // the bom external reference names the embedded document by digest
    let expected_url = format!("embedded:{EMBED_PATH}");
    let reference = sidecar
        .subject
        .external_references
        .iter()
        .find(|(ty, url)| ty == "bom" && url == &expected_url)
        .ok_or_else(|| {
            evidence(format!(
                "the sidecar SBOM carries no bom external reference to {expected_url} — the artifact-bound sidecar must point at the embedded document"
            ))
        })?;
    let _ = reference;
    let referenced_sha = sidecar
        .subject
        .bom_reference_sha256
        .clone()
        .ok_or_else(|| {
            evidence(format!(
                "the sidecar SBOM's bom external reference ({expected_url}) carries no sha256 — the embedded document's digest must be pinned"
            ))
        })?;
    let embedded_sha = crate::evidence::sha256_hex(embedded_text.as_bytes());
    if referenced_sha != embedded_sha {
        return Err(evidence(format!(
            "the sidecar SBOM references embedded {expected_url} as sha256 {referenced_sha} but the embedded document's bytes are sha256 {embedded_sha} — the sidecar and the embedded SBOM disagree"
        )));
    }
    // the component set is the same (identity + digest pairs)
    let mut sidecar_components: Vec<(String, Option<String>)> = sidecar
        .components
        .iter()
        .map(|c| (c.purl.clone(), c.sha256.clone()))
        .collect();
    let mut embedded_components: Vec<(String, Option<String>)> = embedded
        .components
        .iter()
        .map(|c| (c.purl.clone(), c.sha256.clone()))
        .collect();
    sidecar_components.sort();
    embedded_components.sort();
    if sidecar_components != embedded_components {
        return Err(evidence(format!(
            "the sidecar SBOM carries {} component(s) and the embedded SBOM carries {} — the two documents do not describe the same inventory",
            sidecar_components.len(),
            embedded_components.len()
        )));
    }
    // the sidecar's own source trail and dependency graph hold
    check_source_trail(&sidecar, &sidecar_sha)?;
    Ok(SidecarReport {
        subject_sha256: sidecar_sha,
        embedded_sha256: embedded_sha,
        components: sidecar.components.len(),
        aggregate: sidecar.aggregate.clone(),
    })
}

/// The `verify_schema: 1` document fields for an embedded SBOM report
/// (rendered by `tebako-verify sbom --json`).
pub fn report_json(report: &EmbeddedSbomReport) -> Value {
    let s = |v: &str| Value::String(v.to_string());
    Value::Object(vec![
        (
            "subject".to_string(),
            Value::Object(vec![
                ("name".to_string(), s(&report.subject_name)),
                ("version".to_string(), s(&report.subject_version)),
                ("sha256".to_string(), s(&report.subject_sha256)),
            ]),
        ),
        (
            "components".to_string(),
            Value::Number(report.components.to_string()),
        ),
        (
            "sources".to_string(),
            Value::Number(report.sources.to_string()),
        ),
        (
            "group_roots".to_string(),
            Value::Number(report.roots.to_string()),
        ),
        ("embedded".to_string(), s(EMBED_PATH)),
        (
            "aggregate".to_string(),
            report
                .aggregate
                .as_ref()
                .map(|a| s(a))
                .unwrap_or(Value::Null),
        ),
    ])
}

/// The `verify_schema: 1` document fields for a sidecar report.
pub fn sidecar_report_json(report: &SidecarReport) -> Value {
    let s = |v: &str| Value::String(v.to_string());
    Value::Object(vec![
        ("subject_sha256".to_string(), s(&report.subject_sha256)),
        ("embedded_sha256".to_string(), s(&report.embedded_sha256)),
        (
            "components".to_string(),
            Value::Number(report.components.to_string()),
        ),
        (
            "aggregate".to_string(),
            report
                .aggregate
                .as_ref()
                .map(|a| s(a))
                .unwrap_or(Value::Null),
        ),
        (
            "embedded_url".to_string(),
            s(&format!("embedded:{EMBED_PATH}")),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use tebako_sbom::compose::{compose_at, SourceBom, SourceRole, Subject};
    use tebako_sbom::{Component, ComponentType, DependencyGraph, Document, SerialMode};

    const TREE_HASH: &str = "9999999999999999999999999999999999999999999999999999999999999999";

    fn root_component(
        ctype: ComponentType,
        name: &str,
        version: &str,
        purl: &str,
        sha: &str,
    ) -> Component {
        let mut c = Component::new(ctype, name, version, purl);
        c.sha256 = Some(sha.to_string());
        c
    }

    fn source(
        role: SourceRole,
        label: &str,
        subject: Component,
        components: Vec<Component>,
    ) -> SourceBom {
        let document = Document {
            metadata_component: subject,
            metadata_properties: vec![("tebako:closure:complete".to_string(), "true".to_string())],
            tool: ("tebako".to_string(), "2.8.114".to_string()),
            components,
            graph: DependencyGraph::Flat,
            annotations: Vec::new(),
            compositions: Vec::new(),
            serial_mode: SerialMode::ContentDerived,
            epoch_override: Some(1_700_000_000),
        };
        SourceBom {
            role,
            label: label.to_string(),
            text: document.emit().unwrap(),
            expected_subject_digest: None,
        }
    }

    fn composite_text() -> String {
        let sources = vec![
            source(
                SourceRole::Payload,
                "payload",
                root_component(
                    ComponentType::Application,
                    "probe",
                    "1.0.0",
                    "pkg:generic/probe@1.0.0",
                    &"aa".repeat(32),
                ),
                vec![root_component(
                    ComponentType::Library,
                    "rack",
                    "3.1.0",
                    "pkg:gem/rack@3.1.0",
                    &"11".repeat(32),
                )],
            ),
            source(
                SourceRole::RuntimeExe,
                "runtime-exe",
                root_component(
                    ComponentType::Application,
                    "tebako-runtime-2.8.114-ruby-4.0.9-macos-arm64",
                    "2.8.114",
                    "pkg:generic/tebako-runtime-ruby@2.8.114",
                    &"bb".repeat(32),
                ),
                vec![root_component(
                    ComponentType::Library,
                    "ureq",
                    "3.0.0",
                    "pkg:cargo/ureq@3.0.0",
                    &"33".repeat(32),
                )],
            ),
            source(
                SourceRole::Stack,
                "bootstrap",
                root_component(
                    ComponentType::Application,
                    "tebako-bootstrap",
                    "2.8.114",
                    "pkg:generic/tebako-bootstrap@2.8.114",
                    &"dd".repeat(32),
                ),
                Vec::new(),
            ),
        ];
        let subject =
            Subject::with_tree_hash("probe", "1.0.0", "pkg:generic/probe@1.0.0", TREE_HASH);
        compose_at(&subject, &sources, Some(1_700_000_000))
            .unwrap()
            .emit()
            .unwrap()
    }

    fn manifest_yaml(sbom_ref: Option<&str>) -> String {
        manifest_yaml_with_sha(
            sbom_ref,
            sbom_ref.map(|_| crate::evidence::sha256_hex(composite_text().as_bytes())),
        )
    }

    fn manifest_yaml_with_sha(sbom_ref: Option<&str>, sbom_sha: Option<String>) -> String {
        let sbom = sbom_ref
            .map(|r| {
                let sha = sbom_sha
                    .as_ref()
                    .map(|s| format!(", sha256: \"{s}\""))
                    .unwrap_or_default();
                format!("  sbom: {{ref: \"{r}\"{sha}}}\n")
            })
            .unwrap_or_default();
        format!(
            "identity:\n  schema_version: 1\n  kind: app\n  name: probe\n  version: \"1.0.0\"\n  \
             producer: {{tool: tebako-press, tool_version: \"2.8.114\"}}\n  \
             created: \"2026-01-01T00:00:00Z\"\n{sbom}  \
             digest:\n    tree_hash: \"sha256:{TREE_HASH}\"\n    blob_sha256: \"{TREE_HASH}\"\n  \
             signing: {{state: unsigned}}\n  encryption: {{state: none}}\n\
             provides:\n  entrypoints: [{{name: probe, path: /local/probe}}]\n  platforms: universal\n  \
             capabilities: {{exec: true, read: true}}\n"
        )
    }

    #[test]
    fn a_well_formed_composite_validates() {
        let text = composite_text();
        let report = validate_document(&text).unwrap();
        assert_eq!(report.subject_name, "probe");
        assert_eq!(report.subject_version, "1.0.0");
        assert_eq!(report.subject_sha256, TREE_HASH);
        assert_eq!(report.sources, 3);
        assert_eq!(report.roots, 3);
        // the embedded round trip: subject digest == image tree hash,
        // identity.sbom.ref resolves to the embed location
        let report = validate_embedded(&manifest_yaml(Some(EMBED_PATH)), &text, TREE_HASH).unwrap();
        assert_eq!(report.subject_sha256, TREE_HASH);
        assert_eq!(report.components, 5);
    }

    #[test]
    fn a_stale_manifest_sbom_sha256_is_refused_by_name() {
        let text = composite_text();
        let sha = crate::evidence::sha256_hex(text.as_bytes());
        let manifest = manifest_yaml(Some(EMBED_PATH));
        validate_embedded(&manifest, &text, TREE_HASH).unwrap();
        // stale pin: the manifest's sha is not the embedded bytes' digest
        let stale = manifest_yaml_with_sha(Some(EMBED_PATH), Some("12".repeat(32)));
        let err = validate_embedded(&stale, &text, TREE_HASH).unwrap_err();
        assert_eq!(err.code, EX_EVIDENCE);
        assert!(
            err.message.contains("identity.sbom.sha256") && err.message.contains(&sha),
            "{}",
            err.message
        );
        // an absent pin is refused too (the manifest must pin the bytes)
        let unpinned = manifest_yaml_with_sha(Some(EMBED_PATH), None);
        let err = validate_embedded(&unpinned, &text, TREE_HASH).unwrap_err();
        assert!(
            err.message.contains("no identity.sbom.sha256"),
            "{}",
            err.message
        );
    }

    #[test]
    fn the_sidecar_is_validated_against_the_artifact_and_the_embedded_document() {
        let embedded = composite_text();
        let artifact_sha = "ef".repeat(32);
        let embedded_sha = crate::evidence::sha256_hex(embedded.as_bytes());
        let parsed = parse_cyclonedx(&embedded, "embedded").unwrap();
        let document = parsed.into_document(("tebako".to_string(), "2.8.114".to_string()));
        let sidecar = tebako_sbom::compose::sidecar_of(
            &document,
            &artifact_sha,
            Some((EMBED_PATH, &embedded_sha)),
        )
        .emit()
        .unwrap();
        let report = validate_sidecar(&sidecar, &embedded, &artifact_sha).unwrap();
        assert_eq!(report.subject_sha256, artifact_sha);
        assert_eq!(report.embedded_sha256, embedded_sha);
        assert_eq!(report.components, 5);
        // a sidecar for a different artifact is refused by name
        let err = validate_sidecar(&sidecar, &embedded, &"cd".repeat(32)).unwrap_err();
        assert_eq!(err.code, EX_EVIDENCE);
        assert!(
            err.message.contains("does not describe this artifact"),
            "{}",
            err.message
        );
        // a sidecar referencing another embedded document is refused by name
        let err = validate_sidecar(
            &sidecar,
            &embedded.replace("probe", "probe "),
            &artifact_sha,
        )
        .unwrap_err();
        assert!(!err.message.is_empty());
        // a tampered embedded digest in the reference is refused by name
        let tampered = sidecar.replace(&embedded_sha, &"99".repeat(32));
        let err = validate_sidecar(&tampered, &embedded, &artifact_sha).unwrap_err();
        assert!(err.message.contains("disagree"), "{}", err.message);
        // a sidecar with no bom reference is refused by name
        let stripped = sidecar.replace("\"type\": \"bom\"", "\"type\": \"distribution\"");
        let err = validate_sidecar(&stripped, &embedded, &artifact_sha).unwrap_err();
        assert!(
            err.message.contains("no bom external reference"),
            "{}",
            err.message
        );
    }

    #[test]
    fn a_tampered_subject_digest_is_refused_by_name() {
        let text = composite_text();
        // the image is not the payload the SBOM describes
        let err = validate_embedded(&manifest_yaml(Some(EMBED_PATH)), &text, &"88".repeat(32))
            .unwrap_err();
        assert_eq!(err.code, EX_EVIDENCE);
        assert!(err.message.contains("merkle root"), "{}", err.message);
        // the manifest's tree hash is not the recomputed image digest
        let manifest = manifest_yaml(Some(EMBED_PATH));
        let err = validate_embedded(&manifest, &text, TREE_HASH).unwrap();
        assert_eq!(err.subject_sha256, TREE_HASH);
        let mut wrong = manifest.clone();
        wrong = wrong.replace(TREE_HASH, &"77".repeat(32));
        let err = validate_embedded(&wrong, &text, TREE_HASH).unwrap_err();
        assert!(err.message.contains("tree_hash"), "{}", err.message);
    }

    #[test]
    fn an_unreferenced_or_misplaced_sbom_is_refused_by_name() {
        let text = composite_text();
        let err = validate_embedded(&manifest_yaml(None), &text, TREE_HASH).unwrap_err();
        assert!(err.message.contains("identity.sbom.ref"), "{}", err.message);
        assert_eq!(err.code, EX_EVIDENCE);
        let err = validate_embedded(
            &manifest_yaml(Some("/__tpkg__/other.cdx.json")),
            &text,
            TREE_HASH,
        )
        .unwrap_err();
        assert!(err.message.contains("embed location"), "{}", err.message);
    }

    #[test]
    fn a_missing_source_root_or_edge_is_refused_by_name() {
        let text = composite_text();
        // a recorded source with no group root carrying its digest
        let ghost = "0".repeat(64);
        let injected = text.replace(
            "      {\n        \"name\": \"tebako:sbom:composition\",\n        \"value\": \"composite\"\n      },",
            &format!(
                "      {{\n        \"name\": \"tebako:sbom:source\",\n        \"value\": \"stack:ghost:sha256:{ghost}\"\n      }},\n      {{\n        \"name\": \"tebako:sbom:composition\",\n        \"value\": \"composite\"\n      }},"
            ),
        );
        assert_ne!(injected, text);
        let err = validate_document(&injected).unwrap_err();
        assert!(
            err.message.contains(&format!("stack:ghost:sha256:{ghost}"))
                && err.message.contains("no group root component"),
            "{}",
            err.message
        );
        // a component naming a source no record declares
        let parsed = parse_cyclonedx(&text, "test").unwrap();
        let bootstrap_hex = source_records(&parsed)
            .iter()
            .filter_map(|r| source_digest_of(r))
            .find(|(role, _)| role == "stack")
            .map(|(_, hex)| hex)
            .expect("the bootstrap source record is present");
        let unrecorded = text.replace(
            &format!("\"value\": \"sha256:{bootstrap_hex}\""),
            "\"value\": \"sha256:not-a-record\"",
        );
        assert_ne!(unrecorded, text);
        let err = validate_document(&unrecorded).unwrap_err();
        assert!(
            err.message
                .contains("no tebako:sbom:source record declares"),
            "{}",
            err.message
        );
        // the missing dependency edge for the subject
        let no_edge = text.replace(
            "\"ref\": \"pkg:generic/probe@1.0.0\"",
            "\"ref\": \"pkg:generic/probe@1.0.0-renamed\"",
        );
        assert_ne!(no_edge, text);
        let err = validate_document(&no_edge).unwrap_err();
        assert!(
            err.message.contains("no dependency edge for the subject"),
            "{}",
            err.message
        );
    }

    #[test]
    fn a_document_without_source_records_is_not_a_composite() {
        let plain = Document {
            metadata_component: root_component(
                ComponentType::Application,
                "probe",
                "1.0.0",
                "pkg:generic/probe@1.0.0",
                TREE_HASH,
            ),
            metadata_properties: vec![("tebako:closure:complete".to_string(), "true".to_string())],
            tool: ("tebako".to_string(), "2.8.114".to_string()),
            components: Vec::new(),
            graph: DependencyGraph::Flat,
            annotations: Vec::new(),
            compositions: Vec::new(),
            serial_mode: SerialMode::ContentDerived,
            epoch_override: Some(1_700_000_000),
        };
        let text = plain.emit().unwrap();
        let err = validate_document(&text).unwrap_err();
        assert!(err.message.contains("not a composite"), "{}", err.message);
    }
}
