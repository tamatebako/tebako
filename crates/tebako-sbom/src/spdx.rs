//! The SPDX 3.0 JSON-LD SBOM — the second emission format beside the
//! CycloneDX 1.6 document (spec 53 §3), rendered from the SAME
//! [`crate::Document`] the CycloneDX emitter reads: one inventory, two
//! standard serializations, never a second inventory.
//!
//! The document is an SPDX 3.0.1 JSON-LD graph (`@context`
//! `https://spdx.org/rdf/3.0.1/spdx-context.jsonld`): one
//! `software_Sbom` element listing the root package and the element
//! set, the `software_Package` elements (subject + components) carrying
//! their `software_packageUrl` (purl) and `verifiedUsing` hashes,
//! `simplelicensing_LicenseExpression` elements for the declared
//! licenses, `Relationship` elements (`dependsOn`) for the dependency
//! graph, and the shared `CreationInfo` element.
//!
//! Determinism follows the SBOM law (spec 15 §8): components sort by
//! purl (then digest), every `spdxId` derives from the element's identity
//! content, and `created` reads `SOURCE_DATE_EPOCH` when pinned (the
//! wall clock otherwise). Two runs on unchanged inputs are
//! byte-identical.
//!
//! The structure is pinned by `docs/spec/schemas/spdx-3.0.schema.json`
//! (the structural gate the tests validate the emitted document
//! against).

use sha2::Digest as _;

use crate::{
    resolve_epoch, rfc3339_utc, Component, ComponentType, Document, SbomError, SerialMode,
};

/// The SPDX specification version this emitter writes.
pub const SPDX_VERSION: &str = "3.0.1";
/// The SPDX 3.0.1 JSON-LD context IRI.
pub const SPDX_CONTEXT: &str = "https://spdx.org/rdf/3.0.1/spdx-context.jsonld";
/// The agent IRI every element's `createdBy` names.
pub const AGENT_IRI: &str = "https://tebako.org/spdx/agent/tebako";
/// The tool IRI prefix every element's `createdUsing` names.
pub const TOOL_IRI_PREFIX: &str = "https://tebako.org/spdx/tool/";

fn jstr(value: &str) -> tebako_json::Value {
    tebako_json::Value::String(value.to_string())
}

fn jobj(pairs: Vec<(&str, tebako_json::Value)>) -> tebako_json::Value {
    tebako_json::Value::Object(
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn jarr(items: Vec<tebako_json::Value>) -> tebako_json::Value {
    tebako_json::Value::Array(items)
}

/// A deterministic, URI-safe id segment from an identity string: the
/// first 16 hex characters of its sha256 (never the raw purl, whose
/// punctuation is not URI-safe in every position; the purl itself rides
/// `software_packageUrl` on the element).
fn id_segment(identity: &str) -> String {
    let digest = sha2::Sha256::digest(identity.as_bytes());
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

fn package_id(purl: &str, disambiguator: Option<usize>) -> String {
    match disambiguator {
        Some(n) if n > 1 => format!("urn:tebako:spdx:package:{}-{n}", id_segment(purl)),
        _ => format!("urn:tebako:spdx:package:{}", id_segment(purl)),
    }
}

fn license_id(expression: &str) -> String {
    format!("urn:tebako:spdx:license:{}", id_segment(expression))
}

/// The SPDX `software_PrimaryPurpose` for a tebako component kind.
fn primary_purpose(ctype: ComponentType) -> &'static str {
    match ctype {
        ComponentType::Application => "application",
        ComponentType::Library => "library",
        ComponentType::Platform => "operatingSystem",
        ComponentType::Data => "data",
        ComponentType::File => "file",
    }
}

fn package_element(
    component: &Component,
    spdx_id: &str,
    creation_info: &str,
    license: Option<&str>,
) -> tebako_json::Value {
    let mut fields = vec![
        ("type", jstr("software_Package")),
        ("spdxId", jstr(spdx_id)),
        ("creationInfo", jstr(creation_info)),
        ("name", jstr(&component.name)),
        ("packageVersion", jstr(&component.version)),
        ("software_packageUrl", jstr(&component.purl)),
        ("primaryPurpose", jstr(primary_purpose(component.ctype))),
    ];
    if let Some(sha) = &component.sha256 {
        fields.push((
            "verifiedUsing",
            jarr(vec![jobj(vec![
                ("type", jstr("Hash")),
                ("algorithm", jstr("sha256")),
                ("hashValue", jstr(sha)),
            ])]),
        ));
    }
    if let Some(expression) = license {
        let reference = jstr(&license_id(expression));
        fields.push(("hasDeclaredLicense", reference.clone()));
        fields.push(("hasConcludedLicense", reference));
    }
    jobj(fields)
}

impl Document {
    /// Render the SPDX 3.0 JSON-LD SBOM for this document (the
    /// deterministic pretty JSON text, ending with a newline).
    pub fn emit_spdx(&self) -> Result<String, SbomError> {
        let timestamp = rfc3339_utc(resolve_epoch(self.epoch_override)?);

        // -- the same ordering the CycloneDX emitter uses: components by
        //    purl, then digest; refs disambiguated on collision
        let mut components = self.components.clone();
        components.sort_by(|a, b| a.purl.cmp(&b.purl).then(a.sha256.cmp(&b.sha256)));
        let mut seen: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
        let mut package_ids: Vec<String> = Vec::with_capacity(components.len());
        for component in &components {
            let count = seen.entry(component.purl.clone()).or_insert(0);
            *count += 1;
            package_ids.push(package_id(&component.purl, Some(*count)));
        }
        let subject_id = package_id(&self.metadata_component.purl, Some(1));

        // -- the document identity derives from the content (the serial
        //    law): the subject purl, the metadata properties and every
        //    component's purl + digest
        let mut seed = String::new();
        seed.push_str(&self.metadata_component.purl);
        seed.push('\n');
        for (key, value) in &self.metadata_properties {
            seed.push_str(key);
            seed.push('=');
            seed.push_str(value);
            seed.push('\n');
        }
        for (component, id) in components.iter().zip(&package_ids) {
            seed.push_str(id);
            seed.push(' ');
            seed.push_str(component.sha256.as_deref().unwrap_or("-"));
            seed.push('\n');
        }
        let doc_segment = id_segment(&seed);
        let serial = match self.serial_mode {
            SerialMode::ContentDerived => doc_segment.clone(),
            SerialMode::Random => format!("{doc_segment}-{}", random_suffix(&timestamp)),
        };
        let sbom_id = format!("urn:tebako:spdx:sbom:{serial}");
        let creation_info = "_:creationinfo";

        let mut graph: Vec<tebako_json::Value> = Vec::new();
        graph.push(jobj(vec![
            ("type", jstr("CreationInfo")),
            ("@id", jstr(creation_info)),
            ("specVersion", jstr(SPDX_VERSION)),
            ("created", jstr(&timestamp)),
            ("createdBy", jarr(vec![jstr(AGENT_IRI)])),
            (
                "createdUsing",
                jarr(vec![jstr(&format!("{TOOL_IRI_PREFIX}{}", self.tool.0))]),
            ),
        ]));

        // -- the license expressions: one element per distinct expression
        let mut license_expressions: Vec<String> = Vec::new();
        for component in std::iter::once(&self.metadata_component).chain(components.iter()) {
            if let Some(expression) = &component.license_expression {
                if !license_expressions.contains(expression) {
                    license_expressions.push(expression.clone());
                }
            }
        }
        license_expressions.sort();

        // -- element list: the root package, the components, the licenses
        let mut elements: Vec<tebako_json::Value> = Vec::new();
        for (component, spdx_id) in std::iter::once((&self.metadata_component, &subject_id))
            .chain(components.iter().zip(&package_ids))
        {
            elements.push(package_element(
                component,
                spdx_id,
                creation_info,
                component.license_expression.as_deref(),
            ));
        }
        for expression in &license_expressions {
            elements.push(jobj(vec![
                ("type", jstr("simplelicensing_LicenseExpression")),
                ("spdxId", jstr(&license_id(expression))),
                ("creationInfo", jstr(creation_info)),
                ("simplelicensing_licenseExpression", jstr(expression)),
            ]));
        }

        let mut element_ids: Vec<tebako_json::Value> = vec![jstr(&subject_id)];
        element_ids.extend(package_ids.iter().map(|id| jstr(id)));
        element_ids.extend(license_expressions.iter().map(|e| jstr(&license_id(e))));

        graph.push(jobj(vec![
            ("type", jstr("software_Sbom")),
            ("spdxId", jstr(&sbom_id)),
            ("creationInfo", jstr(creation_info)),
            (
                "name",
                jstr(&format!(
                    "{} {} SBOM",
                    self.metadata_component.name, self.metadata_component.version
                )),
            ),
            ("rootElement", jarr(vec![jstr(&subject_id)])),
            ("element", jarr(element_ids)),
        ]));
        graph.extend(elements);

        // -- the dependency graph: Relationship elements, sorted so input
        //    order never leaks into the document
        let mut edges: Vec<(String, Vec<String>)> = match &self.graph {
            crate::DependencyGraph::Flat => {
                std::iter::once((subject_id.clone(), package_ids.clone()))
                    .chain(package_ids.iter().map(|id| (id.clone(), Vec::new())))
                    .collect()
            }
            crate::DependencyGraph::Explicit(given) => {
                // the explicit graph keys by CycloneDX bom-ref (= purl);
                // map each ref to its element id
                let resolve = |reference: &str| -> Option<String> {
                    if reference == self.metadata_component.purl {
                        return Some(subject_id.clone());
                    }
                    let count = seen.get(reference).copied().unwrap_or(0);
                    if count == 0 {
                        return None;
                    }
                    let mut candidates: Vec<&String> = Vec::new();
                    let mut per_purl = 0usize;
                    for (component, id) in components.iter().zip(&package_ids) {
                        if component.purl == reference {
                            per_purl += 1;
                            candidates.push(id);
                        }
                    }
                    if per_purl == 1 {
                        candidates.first().map(|id| (*id).clone())
                    } else {
                        None
                    }
                };
                let mut edges = Vec::new();
                for dependency in given {
                    let Some(from) = resolve(&dependency.refr) else {
                        continue;
                    };
                    let to: Vec<String> = dependency
                        .depends_on
                        .iter()
                        .filter_map(|reference| resolve(reference))
                        .collect();
                    edges.push((from, to));
                }
                edges
            }
        };
        edges.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, to) in &mut edges {
            to.sort();
            to.dedup();
        }
        for (index, (from, to)) in edges.iter().enumerate() {
            if to.is_empty() {
                continue;
            }
            graph.push(jobj(vec![
                ("type", jstr("Relationship")),
                (
                    "spdxId",
                    jstr(&format!("urn:tebako:spdx:relationship:{index}")),
                ),
                ("creationInfo", jstr(creation_info)),
                ("from", jstr(from)),
                ("to", jarr(to.iter().map(|id| jstr(id)).collect())),
                ("relationshipType", jstr("dependsOn")),
            ]));
        }

        let document = jobj(vec![
            ("@context", jstr(SPDX_CONTEXT)),
            ("@graph", jarr(graph)),
        ]);
        Ok(format!("{}\n", tebako_json::to_string(&document)))
    }
}

/// A random-looking suffix derived from the clock + the process (the
/// `SerialMode::Random` opt-out; a document identifier, never a token).
fn random_suffix(seed: &str) -> String {
    use std::hash::{BuildHasher, Hasher};
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write(seed.as_bytes());
    let mixed = hasher.finish();
    let mut buf = Vec::with_capacity(24);
    buf.extend_from_slice(&nanos.to_le_bytes());
    buf.extend_from_slice(&mixed.to_le_bytes());
    let digest = sha2::Sha256::digest(&buf);
    digest[..4].iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Annotation, ComponentType, Dependency, DependencyGraph, SerialMode};

    fn document() -> Document {
        let mut subject = Component::new(
            ComponentType::Application,
            "probe-app",
            "1.2.3",
            "pkg:generic/probe-app@1.2.3",
        );
        subject.sha256 = Some("00".repeat(32));
        let mut dep = Component::new(
            ComponentType::Library,
            "zlib",
            "1.3.1",
            "pkg:generic/zlib@1.3.1",
        );
        dep.sha256 = Some("11".repeat(32));
        dep.license_expression = Some("Zlib".to_string());
        Document {
            metadata_component: subject,
            metadata_properties: vec![("tebako:payload:kind".to_string(), "app".to_string())],
            tool: ("tebako".to_string(), "2.0.0".to_string()),
            components: vec![dep],
            graph: DependencyGraph::Flat,
            annotations: vec![Annotation {
                subjects: vec!["pkg:generic/probe-app@1.2.3".to_string()],
                text: "degraded inventory".to_string(),
            }],
            compositions: Vec::new(),
            serial_mode: SerialMode::ContentDerived,
            epoch_override: Some(1_767_225_600),
        }
    }

    fn graph(doc: &tebako_json::Value) -> &Vec<tebako_json::Value> {
        match doc.find("@graph").unwrap() {
            tebako_json::Value::Array(items) => items,
            _ => panic!("@graph is not an array"),
        }
    }

    #[test]
    fn the_spdx_document_is_a_3_0_graph_with_one_sbom_and_the_packages() {
        let text = document().emit_spdx().unwrap();
        assert!(text.ends_with('\n'));
        let doc = tebako_json::parse(&text).unwrap();
        assert_eq!(
            doc.find("@context").unwrap().as_string().unwrap(),
            SPDX_CONTEXT
        );
        let items = graph(&doc);
        let types: Vec<String> = items
            .iter()
            .map(|item| item.find("type").unwrap().as_string().unwrap())
            .collect();
        assert_eq!(types[0], "CreationInfo");
        assert_eq!(types.iter().filter(|t| *t == "software_Sbom").count(), 1);
        assert_eq!(types.iter().filter(|t| *t == "software_Package").count(), 2);
        assert_eq!(
            types
                .iter()
                .filter(|t| *t == "simplelicensing_LicenseExpression")
                .count(),
            1
        );
        assert_eq!(types.iter().filter(|t| *t == "Relationship").count(), 1);
        // the SBOM's rootElement names the subject package, and every
        // element id is defined in the graph
        let sbom = items
            .iter()
            .find(|item| item.find("type").unwrap().as_string().unwrap() == "software_Sbom")
            .unwrap();
        let mut defined: Vec<String> = Vec::new();
        for item in items {
            if let Some(id) = item
                .find("spdxId")
                .or_else(|| item.find("@id"))
                .and_then(tebako_json::Value::as_string)
            {
                defined.push(id);
            }
        }
        let roots = match sbom.find("rootElement").unwrap() {
            tebako_json::Value::Array(items) => items.clone(),
            _ => panic!("rootElement is not an array"),
        };
        assert_eq!(roots.len(), 1);
        let root_id = roots[0].as_string().unwrap();
        assert!(defined.contains(&root_id));
        // the creation info carries the pinned epoch
        assert_eq!(
            items[0].find("created").unwrap().as_string().unwrap(),
            "2026-01-01T00:00:00Z"
        );
        // each package carries its purl and hash
        let packages: Vec<&tebako_json::Value> = items
            .iter()
            .filter(|item| item.find("type").unwrap().as_string().unwrap() == "software_Package")
            .collect();
        assert!(packages.iter().any(|p| p
            .find("software_packageUrl")
            .unwrap()
            .as_string()
            .unwrap()
            == "pkg:generic/zlib@1.3.1"));
        let zlib = packages
            .iter()
            .find(|p| {
                p.find("software_packageUrl").unwrap().as_string().unwrap()
                    == "pkg:generic/zlib@1.3.1"
            })
            .unwrap();
        let hashes = match zlib.find("verifiedUsing").unwrap() {
            tebako_json::Value::Array(items) => items,
            _ => panic!("verifiedUsing is not an array"),
        };
        assert_eq!(
            hashes[0].find("hashValue").unwrap().as_string().unwrap(),
            "11".repeat(32)
        );
    }

    #[test]
    fn the_spdx_emission_is_deterministic() {
        let a = document().emit_spdx().unwrap();
        let b = document().emit_spdx().unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn an_explicit_graph_emits_sorted_relationship_elements() {
        let mut doc = document();
        doc.graph = DependencyGraph::Explicit(vec![
            Dependency {
                refr: "pkg:generic/probe-app@1.2.3".to_string(),
                depends_on: vec!["pkg:generic/zlib@1.3.1".to_string()],
            },
            Dependency {
                refr: "pkg:generic/zlib@1.3.1".to_string(),
                depends_on: Vec::new(),
            },
        ]);
        let text = doc.emit_spdx().unwrap();
        let parsed = tebako_json::parse(&text).unwrap();
        let relationships: Vec<&tebako_json::Value> = graph(&parsed)
            .iter()
            .filter(|item| item.find("type").unwrap().as_string().unwrap() == "Relationship")
            .collect();
        assert_eq!(relationships.len(), 1);
        assert_eq!(
            relationships[0]
                .find("relationshipType")
                .unwrap()
                .as_string()
                .unwrap(),
            "dependsOn"
        );
    }
}
