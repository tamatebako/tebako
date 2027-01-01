//! The composite SBOM composer (spec 15 §8c, tebako#1475): merge the
//! payload closure's SBOM, the chosen runtime pair's SBOMs (interpreter
//! exe + env image) and the tebako build stack's SBOMs (bootstrap,
//! link-unit, preload shims) into ONE deterministic CycloneDX 1.6
//! document describing the pressed package.
//!
//! The composer owns the merge grammar and nothing else: every source is
//! a CycloneDX 1.6 document already emitted through this crate's one
//! emitter ([`crate::Document::emit`]), the merge re-uses the emitter's
//! own bom-ref allocation ([`crate::component_refs`]) so the dependency
//! edges always name the refs the document will carry, and the merged
//! document is emitted through the same [`crate::Document::emit`] /
//! [`crate::Document::emit_spdx`] pair (one serializer, two
//! serializations — never a second one).
//!
//! What lands in the merged document:
//!
//! - `metadata.component` = the subject the caller describes (the
//!   pressed payload: name, version, purl, one sha256 digest, and the
//!   digest's meaning as `tebako:sbom:subject-digest` =
//!   `<algorithm>:sha256:<hex>` — `tree_hash` for the spec 03 §7
//!   fixed-point identity, the only digest that survives embedding the
//!   SBOM inside the image it describes).
//! - every source's `metadata.component` becomes a **group root**
//!   component (`tebako:sbom:root=true`, `tebako:sbom:group=<role>`,
//!   `tebako:sbom:source=sha256:<source digest>`), and every source's
//!   `components[]` ride with the same two properties — so a component
//!   always names the SBOM source it was merged from.
//! - `dependencies` (the explicit form): the subject depends on every
//!   group root (payload image, runtime exe, runtime env image,
//!   bootstrap, link-unit, …); each group root depends on its own
//!   source's components; every other component depends on nothing
//!   (intra-ecosystem edges are the lockfile's knowledge, spec 15 §8).
//! - `metadata.properties`: one `tebako:sbom:source` entry per merged
//!   source, `<role>:<label>:sha256:<source digest>` — the audit trail
//!   of exactly which documents were merged — plus
//!   `tebako:sbom:composition=composite`,
//!   `tebako:sbom:source-count=<n>` and `tebako:closure:complete`
//!   (`true` only when EVERY source claimed completeness).
//! - one `annotations[]` entry per merged source against the subject's
//!   bom-ref, naming the source document, its digest and what it
//!   described.
//!
//! Determinism: sources render ordered by (role, label, digest),
//! components sort by (purl, sha256, group) through the emitter's own
//! order, the serial is content-derived and the timestamp honours
//! `SOURCE_DATE_EPOCH` (the emitter's law). Two runs on the same bytes
//! are byte-identical.

use sha2::Digest as _;

use crate::{
    component_refs, Annotation, Component, ComponentType, Dependency, DependencyGraph, Document,
    SerialMode,
};

/// The in-image location of the embedded composite (spec 15 §8c) — the
/// value of `identity.sbom.ref` and the file `tebako sbom <image>` reads.
pub const EMBED_PATH: &str = "/__tpkg__/sbom.cdx.json";

/// The in-image spelling of the embedded composite without the leading
/// slash (the tfs backend path grammar).
pub const EMBED_BACKEND_PATH: &str = "__tpkg__/sbom.cdx.json";

/// The component/metadata property naming the SBOM source a component
/// was merged from (`sha256:<64 hex>` of the source document's bytes).
pub const SOURCE_PROPERTY: &str = "tebako:sbom:source";

/// The property naming the source group (`payload`, `runtime-exe`,
/// `runtime-image`, `stack`).
pub const GROUP_PROPERTY: &str = "tebako:sbom:group";

/// The property naming a source's display label (`runtime-exe`,
/// `bootstrap`, …).
pub const LABEL_PROPERTY: &str = "tebako:sbom:label";

/// The property marking a group root component (a source's own
/// `metadata.component`).
pub const ROOT_PROPERTY: &str = "tebako:sbom:root";

/// The named failure of the composition. Every refusal is named (spec
/// 00 invariant 9): a supplied SBOM whose subject digest is not the
/// described artifact's digest is refused by name, never merged.
#[derive(Debug)]
pub enum ComposeError {
    /// No source documents were supplied — there is nothing to compose.
    NoSources,
    /// A source document is not a CycloneDX 1.6 document this composer
    /// can read.
    MalformedSource { label: String, reason: String },
    /// The subject digest is not a lowercase 64-hex sha256.
    MalformedSubjectDigest { value: String },
    /// A source document declares no subject digest — a document that
    /// cannot be pinned cannot be merged.
    SourceDigestMissing { label: String },
    /// The source's subject digest is not the digest of the artifact
    /// the source claims to describe.
    SubjectDigestMismatch {
        label: String,
        subject: String,
        declared: Option<String>,
        expected: String,
    },
}

impl std::fmt::Display for ComposeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSources => write!(f, "no SBOM source documents to compose"),
            Self::MalformedSource { label, reason } => {
                write!(f, "SBOM source '{label}' is not a readable CycloneDX 1.6 document: {reason}")
            }
            Self::MalformedSubjectDigest { value } => write!(
                f,
                "subject digest '{value}' is not a lowercase 64-hex sha256"
            ),
            Self::SourceDigestMissing { label } => write!(
                f,
                "SBOM source '{label}' declares no subject sha256 — a document that cannot be pinned cannot be merged"
            ),
            Self::SubjectDigestMismatch {
                label,
                subject,
                declared,
                expected,
            } => write!(
                f,
                "SBOM source '{label}' describes '{subject}' with sha256 {} but the described artifact is sha256 {expected} — the supplied SBOM is not this artifact's",
                declared.as_deref().unwrap_or("(absent)")
            ),
        }
    }
}

impl std::error::Error for ComposeError {}

impl ComposeError {
    /// The spec 15 §8 exit class: 65 malformed grammar/digest, 70 for a
    /// supplied document whose digest contradicts its subject.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::SubjectDigestMismatch { .. } => 70,
            _ => 65,
        }
    }
}

/// Which part of the pressed chain a source SBOM describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SourceRole {
    /// The payload closure (the app's own SBOM).
    Payload,
    /// The runtime interpreter exe.
    RuntimeExe,
    /// The runtime env image.
    RuntimeImage,
    /// The tebako build stack (bootstrap, link-unit, preload shims).
    Stack,
}

impl SourceRole {
    /// The role's spelling in the document (`tebako:sbom:group`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Payload => "payload",
            Self::RuntimeExe => "runtime-exe",
            Self::RuntimeImage => "runtime-image",
            Self::Stack => "stack",
        }
    }
}

/// The subject the composite describes — the pressed payload:
/// name, version, purl, one sha256 digest and the digest's meaning.
#[derive(Debug, Clone)]
pub struct Subject {
    pub name: String,
    pub version: String,
    pub purl: String,
    /// Lowercase 64-hex sha256.
    pub digest: String,
    /// What the digest is: `tree_hash` (the spec 03 §7 fixed-point
    /// identity) or `file_sha256` (a whole artifact's bytes).
    pub digest_algorithm: String,
    /// Extra subject properties (recorded on `metadata.component`).
    pub properties: Vec<(String, String)>,
}

impl Subject {
    /// A subject whose digest is the payload tree hash (the press
    /// convention — the fixed point that embedding does not perturb).
    pub fn with_tree_hash(name: &str, version: &str, purl: &str, tree_hash: &str) -> Self {
        Subject {
            name: name.to_string(),
            version: version.to_string(),
            purl: purl.to_string(),
            digest: tree_hash.to_string(),
            digest_algorithm: "tree_hash".to_string(),
            properties: Vec::new(),
        }
    }
}

/// One source document to merge.
#[derive(Debug, Clone)]
pub struct SourceBom {
    pub role: SourceRole,
    /// The display label (`runtime-exe`, `bootstrap`, `link-unit`, …).
    pub label: String,
    /// The CycloneDX 1.6 document text.
    pub text: String,
    /// The artifact digest the document's subject MUST carry when the
    /// described artifact is at hand (the runtime exe, the env image,
    /// the bootstrap binary). `None` for a source with no local artifact
    /// to compare against — its subject digest is recorded as declared.
    pub expected_subject_digest: Option<String>,
}

/// The fields of one CycloneDX 1.6 document the composer reads
/// (subject, components, completeness declaration).
#[derive(Debug, Clone)]
pub struct ParsedBom {
    pub subject: Component,
    pub components: Vec<Component>,
    pub metadata_properties: Vec<(String, String)>,
    /// The document's `dependencies[]` edges (`ref` → `dependsOn`).
    pub dependencies: Vec<(String, Vec<String>)>,
    /// The document's `tebako:closure:complete` declaration, when present.
    pub complete: Option<bool>,
}

impl ParsedBom {
    /// Rebuild a [`Document`] from a parsed CycloneDX document (the SPDX
    /// re-render path: one emitter, two serializations). The emitting
    /// tool is taken from the source document's `metadata.tools`, else
    /// the caller's.
    pub fn into_document(&self, tool: (String, String)) -> Document {
        let graph = if self.dependencies.is_empty() {
            DependencyGraph::Flat
        } else {
            DependencyGraph::Explicit(
                self.dependencies
                    .iter()
                    .map(|(refr, depends_on)| Dependency {
                        refr: refr.clone(),
                        depends_on: depends_on.clone(),
                    })
                    .collect(),
            )
        };
        Document {
            metadata_component: self.subject.clone(),
            metadata_properties: self.metadata_properties.clone(),
            tool,
            components: self.components.clone(),
            graph,
            annotations: Vec::new(),
            serial_mode: SerialMode::ContentDerived,
            epoch_override: None,
        }
    }
}

fn component_type_from_str(value: &str) -> Option<ComponentType> {
    match value {
        "application" => Some(ComponentType::Application),
        "library" => Some(ComponentType::Library),
        "platform" => Some(ComponentType::Platform),
        "data" => Some(ComponentType::Data),
        "file" => Some(ComponentType::File),
        _ => None,
    }
}

fn property_pairs(value: Option<&tebako_json::Value>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(tebako_json::Value::Array(rows)) = value {
        for row in rows {
            let name = row.find("name").and_then(|v| v.as_string());
            let val = row.find("value").and_then(|v| v.as_string());
            if let (Some(name), Some(val)) = (name, val) {
                out.push((name, val));
            }
        }
    }
    out
}

fn parse_component(
    value: &tebako_json::Value,
    label: &str,
    context: &str,
) -> Result<Component, ComposeError> {
    let malformed = |reason: &str| ComposeError::MalformedSource {
        label: label.to_string(),
        reason: format!("{context}: {reason}"),
    };
    let name = value
        .find("name")
        .and_then(|v| v.as_string())
        .ok_or_else(|| malformed("component carries no name"))?;
    let version = value
        .find("version")
        .and_then(|v| v.as_string())
        .unwrap_or_default();
    let purl = value
        .find("purl")
        .and_then(|v| v.as_string())
        .ok_or_else(|| malformed("component carries no purl"))?;
    let ctype = value
        .find("type")
        .and_then(|v| v.as_string())
        .and_then(|t| component_type_from_str(&t))
        .ok_or_else(|| malformed("component carries no recognized type"))?;
    let mut component = Component::new(ctype, &name, &version, &purl);
    if let Some(hashes) = value.find("hashes") {
        if let tebako_json::Value::Array(rows) = hashes {
            for row in rows {
                let alg = row.find("alg").and_then(|v| v.as_string());
                let content = row.find("content").and_then(|v| v.as_string());
                if alg.as_deref() == Some("SHA-256") {
                    component.sha256 = content;
                    break;
                }
            }
        }
    }
    if let Some(licenses) = value.find("licenses") {
        if let tebako_json::Value::Array(rows) = licenses {
            for row in rows {
                if let Some(expression) = row.find("expression").and_then(|v| v.as_string()) {
                    component.license_expression = Some(expression);
                    break;
                }
            }
        }
    }
    component.properties = property_pairs(value.find("properties"));
    if let Some(tebako_json::Value::Array(rows)) = value.find("externalReferences") {
        for row in rows {
            let ty = row.find("type").and_then(|v| v.as_string());
            let url = row.find("url").and_then(|v| v.as_string());
            if let (Some(ty), Some(url)) = (ty, url) {
                component.external_references.push((ty, url));
            }
        }
    }
    Ok(component)
}

/// Read one CycloneDX 1.6 document into the fields the composer merges.
pub fn parse_cyclonedx(text: &str, label: &str) -> Result<ParsedBom, ComposeError> {
    let malformed = |reason: &str| ComposeError::MalformedSource {
        label: label.to_string(),
        reason: reason.to_string(),
    };
    let doc = tebako_json::parse(text).map_err(|e| malformed(&format!("not JSON: {e}")))?;
    let format = doc.find("bomFormat").and_then(|v| v.as_string());
    if format.as_deref() != Some("CycloneDX") {
        return Err(malformed("bomFormat is not CycloneDX"));
    }
    let spec = doc.find("specVersion").and_then(|v| v.as_string());
    if spec.as_deref() != Some(crate::SPEC_VERSION) {
        return Err(malformed(&format!(
            "specVersion is {} (expected {})",
            spec.as_deref().unwrap_or("(absent)"),
            crate::SPEC_VERSION
        )));
    }
    let metadata = doc
        .find("metadata")
        .ok_or_else(|| malformed("no metadata block"))?;
    let subject_json = metadata
        .find("component")
        .ok_or_else(|| malformed("no metadata.component"))?;
    let subject = parse_component(subject_json, label, "metadata.component")?;
    let metadata_properties = property_pairs(metadata.find("properties"));
    let mut components = Vec::new();
    if let Some(tebako_json::Value::Array(rows)) = doc.find("components") {
        for (index, row) in rows.iter().enumerate() {
            components.push(parse_component(
                row,
                label,
                &format!("components[{index}]"),
            )?);
        }
    }
    let mut dependencies = Vec::new();
    if let Some(tebako_json::Value::Array(rows)) = doc.find("dependencies") {
        for row in rows {
            let refr = row.find("ref").and_then(|v| v.as_string());
            let mut depends_on = Vec::new();
            if let Some(tebako_json::Value::Array(list)) = row.find("dependsOn") {
                for item in list {
                    if let Some(d) = item.as_string() {
                        depends_on.push(d);
                    }
                }
            }
            if let Some(refr) = refr {
                dependencies.push((refr, depends_on));
            }
        }
    }
    let complete = metadata_properties
        .iter()
        .find(|(name, _)| name == "tebako:closure:complete")
        .map(|(_, value)| value == "true");
    Ok(ParsedBom {
        subject,
        components,
        metadata_properties,
        dependencies,
        complete,
    })
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = sha2::Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Append a purl qualifier marking the component's slice role. Only
/// applied when the purl would otherwise collide with the subject's or
/// another root's ref (a payload image's own SBOM describes the same
/// name@version the subject does); a purl with qualifiers keeps them.
fn qualify_purl(purl: &str, role: &str) -> String {
    let separator = if purl.contains('?') { '&' } else { '?' };
    format!("{purl}{separator}tebako_group={role}")
}

/// Compose the merged document: subject + sources → one [`Document`].
///
/// Every source is validated before anything is merged: a source whose
/// subject carries a digest other than the described artifact's digest
/// (when `expected_subject_digest` names one) is the named refusal
/// [`ComposeError::SubjectDigestMismatch`] — never a silent merge.
pub fn compose(subject: &Subject, sources: &[SourceBom]) -> Result<Document, ComposeError> {
    compose_at(subject, sources, None)
}

/// [`compose`] with an explicit epoch pin (the emitter's `epoch_override`:
/// `None` reads `SOURCE_DATE_EPOCH` / the wall clock).
pub fn compose_at(
    subject: &Subject,
    sources: &[SourceBom],
    epoch_override: Option<u64>,
) -> Result<Document, ComposeError> {
    if sources.is_empty() {
        return Err(ComposeError::NoSources);
    }
    if !is_sha256_hex(&subject.digest) {
        return Err(ComposeError::MalformedSubjectDigest {
            value: subject.digest.clone(),
        });
    }

    // -- parse and validate every source before merging any
    struct Merged {
        role: SourceRole,
        label: String,
        doc_sha256: String,
        parsed: ParsedBom,
    }
    let mut merged: Vec<Merged> = Vec::with_capacity(sources.len());
    for source in sources {
        let parsed = parse_cyclonedx(&source.text, &source.label)?;
        let doc_sha256 = sha256_hex(source.text.as_bytes());
        if let Some(expected) = &source.expected_subject_digest {
            if !is_sha256_hex(expected) {
                return Err(ComposeError::MalformedSubjectDigest {
                    value: expected.clone(),
                });
            }
            let declared = parsed.subject.sha256.clone();
            match &declared {
                Some(declared) if declared == expected => {}
                _ => {
                    return Err(ComposeError::SubjectDigestMismatch {
                        label: source.label.clone(),
                        subject: format!("{}@{}", parsed.subject.name, parsed.subject.version),
                        declared,
                        expected: expected.clone(),
                    })
                }
            }
        } else if parsed.subject.sha256.is_none() {
            return Err(ComposeError::SourceDigestMissing {
                label: source.label.clone(),
            });
        }
        merged.push(Merged {
            role: source.role,
            label: source.label.clone(),
            doc_sha256,
            parsed,
        });
    }
    // deterministic source order: role, label, document digest
    merged.sort_by(|a, b| {
        a.role
            .as_str()
            .cmp(b.role.as_str())
            .then(a.label.cmp(&b.label))
            .then(a.doc_sha256.cmp(&b.doc_sha256))
    });

    // -- the components: every source's subject (a group root) plus its
    //    components, all tagged with the source they came from
    let mut components: Vec<Component> = Vec::new();
    let mut used_purls: std::collections::BTreeSet<String> =
        std::iter::once(subject.purl.clone()).collect();
    for entry in &merged {
        let source_ref = format!("sha256:{}", entry.doc_sha256);
        let role = entry.role.as_str();
        // root
        let mut root = entry.parsed.subject.clone();
        if used_purls.contains(&root.purl) {
            root.purl = qualify_purl(&root.purl, role);
        }
        used_purls.insert(root.purl.clone());
        root.properties.retain(|(name, _)| {
            name != SOURCE_PROPERTY && name != GROUP_PROPERTY && name != ROOT_PROPERTY
        });
        root.properties
            .push((GROUP_PROPERTY.to_string(), role.to_string()));
        root.properties
            .push((SOURCE_PROPERTY.to_string(), source_ref.clone()));
        root.properties
            .push((LABEL_PROPERTY.to_string(), entry.label.clone()));
        root.properties
            .push((ROOT_PROPERTY.to_string(), "true".to_string()));
        root.external_references.sort();
        root.external_references.dedup();
        components.push(root);
        // the source's own components
        for mut component in entry.parsed.components.clone() {
            if component.purl == subject.purl || component.purl == entry.parsed.subject.purl {
                if !used_purls.contains(&component.purl) {
                    used_purls.insert(component.purl.clone());
                }
            }
            component.properties.retain(|(name, _)| {
                name != SOURCE_PROPERTY && name != GROUP_PROPERTY && name != LABEL_PROPERTY
            });
            component
                .properties
                .push((GROUP_PROPERTY.to_string(), role.to_string()));
            component
                .properties
                .push((SOURCE_PROPERTY.to_string(), source_ref.clone()));
            component.external_references.sort();
            component.external_references.dedup();
            components.push(component);
        }
    }
    // exact duplicates (same identity, same evidence, same source) collapse
    components.sort_by(|a, b| {
        a.purl
            .cmp(&b.purl)
            .then(a.sha256.cmp(&b.sha256))
            .then(a.properties.cmp(&b.properties))
    });
    components
        .dedup_by(|a, b| a.purl == b.purl && a.sha256 == b.sha256 && a.properties == b.properties);

    // -- the refs the emitter will assign (one allocation, one law)
    let (sorted, refs) = component_refs(&components);

    // -- the dependency graph: subject → group roots; root → its source's
    //    components; everything else → nothing
    fn prop<'a>(c: &'a Component, name: &str) -> Option<&'a str> {
        c.properties
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
    let mut root_refs: Vec<String> = Vec::new();
    let mut edges: Vec<Dependency> = Vec::new();
    for (component, refr) in sorted.iter().zip(&refs) {
        if prop(component, ROOT_PROPERTY) == Some("true") {
            root_refs.push(refr.clone());
        }
    }
    for (component, refr) in sorted.iter().zip(&refs) {
        let source = prop(component, SOURCE_PROPERTY).map(|s| s.to_string());
        let is_root = prop(component, ROOT_PROPERTY) == Some("true");
        let depends_on: Vec<String> = if is_root {
            sorted
                .iter()
                .zip(&refs)
                .filter(|(c, _)| {
                    prop(c, ROOT_PROPERTY) != Some("true")
                        && prop(c, SOURCE_PROPERTY) == source.as_deref()
                })
                .map(|(_, r)| r.clone())
                .collect()
        } else {
            Vec::new()
        };
        edges.push(Dependency {
            refr: refr.clone(),
            depends_on,
        });
    }
    root_refs.sort();
    root_refs.dedup();
    edges.push(Dependency {
        refr: subject.purl.clone(),
        depends_on: root_refs,
    });

    // -- metadata: the subject, the merged sources recorded by digest
    let mut subject_component = Component::new(
        ComponentType::Application,
        &subject.name,
        &subject.version,
        &subject.purl,
    );
    subject_component.sha256 = Some(subject.digest.clone());
    subject_component.properties = subject.properties.clone();
    subject_component.properties.push((
        "tebako:sbom:subject-digest".to_string(),
        format!("{}:sha256:{}", subject.digest_algorithm, subject.digest),
    ));

    let mut metadata_properties: Vec<(String, String)> = vec![
        (
            "tebako:sbom:composition".to_string(),
            "composite".to_string(),
        ),
        (
            "tebako:sbom:source-count".to_string(),
            merged.len().to_string(),
        ),
        (
            "tebako:closure:complete".to_string(),
            if merged.iter().all(|m| m.parsed.complete == Some(true)) {
                "true".to_string()
            } else {
                "false".to_string()
            },
        ),
    ];
    let mut source_entries: Vec<(String, String)> = merged
        .iter()
        .map(|m| {
            (
                SOURCE_PROPERTY.to_string(),
                format!("{}:{}:sha256:{}", m.role.as_str(), m.label, m.doc_sha256),
            )
        })
        .collect();
    source_entries.sort_by(|a, b| a.1.cmp(&b.1));
    metadata_properties.extend(source_entries);

    // -- the annotations: one per merged source against the subject
    let annotations: Vec<Annotation> = merged
        .iter()
        .map(|m| Annotation {
            subjects: vec![subject.purl.clone()],
            text: format!(
                "Merged {} SBOM '{}' (sha256 {}): {} component(s) under group root {}@{} (sha256 {}).",
                m.role.as_str(),
                m.label,
                m.doc_sha256,
                m.parsed.components.len(),
                m.parsed.subject.name,
                m.parsed.subject.version,
                m.parsed.subject.sha256.as_deref().unwrap_or("(none)")
            ),
        })
        .collect();

    Ok(Document {
        metadata_component: subject_component,
        metadata_properties,
        tool: ("tebako".to_string(), env!("CARGO_PKG_VERSION").to_string()),
        components: sorted,
        graph: DependencyGraph::Explicit(edges),
        annotations,
        serial_mode: SerialMode::ContentDerived,
        epoch_override,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ComponentType, DependencyGraph, Document};

    fn doc(subject: Component, components: Vec<Component>, complete: bool) -> String {
        let mut d = Document {
            metadata_component: subject,
            metadata_properties: vec![(
                "tebako:closure:complete".to_string(),
                if complete { "true" } else { "false" }.to_string(),
            )],
            tool: ("tebako".to_string(), "9.9.9".to_string()),
            components,
            graph: DependencyGraph::Flat,
            annotations: Vec::new(),
            serial_mode: SerialMode::ContentDerived,
            epoch_override: Some(1_700_000_000),
        };
        d.emit().unwrap()
    }

    fn component(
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

    fn payload_source() -> SourceBom {
        let subject = component(
            ComponentType::Application,
            "probe",
            "1.0.0",
            "pkg:generic/probe@1.0.0",
            &"aa".repeat(32),
        );
        let deps = vec![
            component(
                ComponentType::Library,
                "rack",
                "3.1.0",
                "pkg:gem/rack@3.1.0",
                &"11".repeat(32),
            ),
            component(
                ComponentType::Library,
                "rake",
                "13.2.1",
                "pkg:gem/rake@13.2.1",
                &"22".repeat(32),
            ),
        ];
        SourceBom {
            role: SourceRole::Payload,
            label: "payload".to_string(),
            text: doc(subject, deps, false),
            expected_subject_digest: None,
        }
    }

    fn runtime_exe_source() -> SourceBom {
        let subject = component(
            ComponentType::Application,
            "tebako-runtime-2.8.114-ruby-4.0.9-macos-arm64",
            "2.8.114",
            "pkg:generic/tebako-runtime-ruby@2.8.114",
            &"bb".repeat(32),
        );
        let crates = vec![component(
            ComponentType::Library,
            "ureq",
            "3.0.0",
            "pkg:cargo/ureq@3.0.0",
            &"33".repeat(32),
        )];
        SourceBom {
            role: SourceRole::RuntimeExe,
            label: "runtime-exe".to_string(),
            text: doc(subject, crates, true),
            expected_subject_digest: Some("bb".repeat(32)),
        }
    }

    fn runtime_image_source() -> SourceBom {
        let subject = component(
            ComponentType::Platform,
            "tebako-runtime-ruby",
            "0.0.7",
            "pkg:generic/tebako-runtime-ruby@0.0.7",
            &"cc".repeat(32),
        );
        let gems = vec![component(
            ComponentType::Library,
            "json",
            "2.7.2",
            "pkg:gem/json@2.7.2",
            &"44".repeat(32),
        )];
        SourceBom {
            role: SourceRole::RuntimeImage,
            label: "runtime-image".to_string(),
            text: doc(subject, gems, false),
            expected_subject_digest: Some("cc".repeat(32)),
        }
    }

    fn bootstrap_source() -> SourceBom {
        let subject = component(
            ComponentType::Application,
            "tebako-bootstrap",
            "2.8.114",
            "pkg:generic/tebako-bootstrap@2.8.114",
            &"dd".repeat(32),
        );
        SourceBom {
            role: SourceRole::Stack,
            label: "bootstrap".to_string(),
            text: doc(subject, Vec::new(), true),
            expected_subject_digest: Some("dd".repeat(32)),
        }
    }

    fn link_unit_source() -> SourceBom {
        let subject = component(
            ComponentType::File,
            "link-unit-2.8.114-macos-arm64.tar.gz",
            "2.8.114",
            "pkg:generic/link-unit@2.8.114",
            &"ee".repeat(32),
        );
        let crates = vec![component(
            ComponentType::Library,
            "tfs",
            "2.0.0",
            "pkg:cargo/tfs@2.0.0",
            &"55".repeat(32),
        )];
        SourceBom {
            role: SourceRole::Stack,
            label: "link-unit".to_string(),
            text: doc(subject, crates, true),
            expected_subject_digest: Some("ee".repeat(32)),
        }
    }

    fn subject() -> Subject {
        let mut s = Subject::with_tree_hash(
            "probe",
            "1.0.0",
            "pkg:generic/probe@1.0.0",
            &"99".repeat(32),
        );
        s.properties = vec![("tebako:payload:kind".to_string(), "app".to_string())];
        s
    }

    #[test]
    fn compose_is_byte_identical_across_runs_and_source_order() {
        let sources = vec![
            payload_source(),
            runtime_exe_source(),
            runtime_image_source(),
            bootstrap_source(),
            link_unit_source(),
        ];
        let first = compose_at(&subject(), &sources, Some(1_700_000_000))
            .unwrap()
            .emit()
            .unwrap();
        let second = compose_at(&subject(), &sources, Some(1_700_000_000))
            .unwrap()
            .emit()
            .unwrap();
        assert_eq!(first, second);
        // the source order never leaks into the document
        let mut shuffled = sources.clone();
        shuffled.reverse();
        let third = compose_at(&subject(), &shuffled, Some(1_700_000_000))
            .unwrap()
            .emit()
            .unwrap();
        assert_eq!(first, third);
    }

    #[test]
    fn compose_records_sources_and_subject_digest() {
        let sources = vec![
            payload_source(),
            runtime_exe_source(),
            runtime_image_source(),
            bootstrap_source(),
            link_unit_source(),
        ];
        let json = compose_at(&subject(), &sources, Some(1_700_000_000))
            .unwrap()
            .emit()
            .unwrap();
        assert!(json.contains("\"name\": \"tebako:sbom:composition\""));
        assert!(json.contains("\"value\": \"composite\""));
        assert!(json.contains("\"name\": \"tebako:sbom:subject-digest\""));
        assert!(json.contains(&format!("tree_hash:sha256:{}", "99".repeat(32))));
        // one tebako:sbom:source entry per merged source, with the doc digest
        for (role, label, text) in [
            ("payload", "payload", payload_source().text),
            ("runtime-exe", "runtime-exe", runtime_exe_source().text),
            (
                "runtime-image",
                "runtime-image",
                runtime_image_source().text,
            ),
            ("stack", "bootstrap", bootstrap_source().text),
            ("stack", "link-unit", link_unit_source().text),
        ] {
            assert!(
                json.contains(&format!(
                    "\"value\": \"{role}:{label}:sha256:{}\"",
                    sha256_hex(text.as_bytes())
                )),
                "{role}:{label}"
            );
        }
        // the merged annotations name every source
        assert_eq!(json.matches("Merged stack SBOM").count(), 2);
        assert!(json.contains("Merged runtime-image SBOM 'runtime-image'"));
        // completeness is only claimed when every source claims it
        assert!(json.contains("\"value\": \"false\""));
    }

    #[test]
    fn dependency_edges_name_the_group_roots() {
        let sources = vec![
            payload_source(),
            runtime_exe_source(),
            runtime_image_source(),
            bootstrap_source(),
            link_unit_source(),
        ];
        let document = compose_at(&subject(), &sources, Some(1_700_000_000)).unwrap();
        let json = document.emit().unwrap();
        let deps = json.split("\"dependencies\"").nth(1).unwrap();
        // the subject depends on the payload image, runtime exe, runtime
        // env image, bootstrap and link-unit roots
        let root_edge = deps
            .split("\"ref\": \"pkg:generic/probe@1.0.0\"")
            .nth(1)
            .unwrap();
        let depends_on = root_edge.split("dependsOn").nth(1).unwrap();
        let depends_on = depends_on.split(']').next().unwrap();
        assert!(
            depends_on.contains("\"pkg:generic/probe@1.0.0?tebako_group=payload\""),
            "{depends_on}"
        );
        assert!(
            depends_on.contains("\"pkg:generic/tebako-runtime-ruby@2.8.114\""),
            "{depends_on}"
        );
        assert!(
            depends_on.contains("\"pkg:generic/tebako-runtime-ruby@0.0.7\""),
            "{depends_on}"
        );
        assert!(
            depends_on.contains("\"pkg:generic/tebako-bootstrap@2.8.114\""),
            "{depends_on}"
        );
        assert!(
            depends_on.contains("\"pkg:generic/link-unit@2.8.114\""),
            "{depends_on}"
        );
        // a group root depends on its own source's components
        let exe_edge = deps
            .split("\"ref\": \"pkg:generic/tebako-runtime-ruby@2.8.114\"")
            .nth(1)
            .unwrap();
        let exe_depends_on = exe_edge.split("dependsOn").nth(1).unwrap();
        let exe_depends_on = exe_depends_on.split(']').next().unwrap();
        assert!(
            exe_depends_on.contains("\"pkg:cargo/ureq@3.0.0\""),
            "{exe_depends_on}"
        );
    }

    #[test]
    fn subject_digest_mismatch_is_refused_by_name() {
        let mut wrong = runtime_exe_source();
        wrong.expected_subject_digest = Some("ff".repeat(32));
        let err =
            compose_at(&subject(), &[payload_source(), wrong], Some(1_700_000_000)).unwrap_err();
        assert!(matches!(err, ComposeError::SubjectDigestMismatch { .. }));
        assert_eq!(err.exit_code(), 70);
        let text = err.to_string();
        assert!(text.contains("runtime-exe"), "{text}");
        assert!(text.contains(&"bb".repeat(32)), "{text}");
        assert!(text.contains(&"ff".repeat(32)), "{text}");
        // a source with a missing subject digest is refused too
        let mut missing = link_unit_source();
        missing.text = doc(
            Component::new(ComponentType::File, "x", "1", "pkg:generic/x@1"),
            Vec::new(),
            true,
        );
        let err = compose_at(&subject(), &[missing], Some(1_700_000_000)).unwrap_err();
        assert!(matches!(err, ComposeError::SubjectDigestMismatch { .. }));
    }

    #[test]
    fn malformed_source_and_empty_composition_are_named() {
        let err = compose_at(&subject(), &[], Some(1_700_000_000)).unwrap_err();
        assert!(matches!(err, ComposeError::NoSources));
        assert_eq!(err.exit_code(), 65);
        let bad = SourceBom {
            role: SourceRole::Payload,
            label: "payload".to_string(),
            text: "{}".to_string(),
            expected_subject_digest: None,
        };
        let err = compose_at(&subject(), &[bad], Some(1_700_000_000)).unwrap_err();
        assert!(matches!(err, ComposeError::MalformedSource { .. }));
        assert!(err.to_string().contains("bomFormat is not CycloneDX"));
    }

    #[test]
    fn parse_round_trips_the_composed_document() {
        let sources = vec![
            payload_source(),
            runtime_exe_source(),
            runtime_image_source(),
            bootstrap_source(),
            link_unit_source(),
        ];
        let text = compose_at(&subject(), &sources, Some(1_700_000_000))
            .unwrap()
            .emit()
            .unwrap();
        let parsed = parse_cyclonedx(&text, "embedded").unwrap();
        assert_eq!(parsed.subject.name, "probe");
        assert_eq!(parsed.subject.sha256.as_deref(), Some("99".repeat(32).as_str()));
        assert_eq!(parsed.components.len(), 10);
        assert!(parsed
            .metadata_properties
            .iter()
            .any(|(k, v)| k == SOURCE_PROPERTY && v.starts_with("runtime-exe:")));
        // the dependency edges survive the parse: the subject's edge names
        // the runtime exe group root
        let subject_edge = parsed
            .dependencies
            .iter()
            .find(|(refr, _)| refr == "pkg:generic/probe@1.0.0")
            .expect("the subject's edge is parsed");
        assert!(subject_edge
            .1
            .iter()
            .any(|d| d == "pkg:generic/tebako-runtime-ruby@2.8.114"));
        // the parsed document re-emits through the one emitter (SPDX twin)
        let spdx = parsed
            .into_document(("tebako".to_string(), "2.8.114".to_string()))
            .emit_spdx()
            .unwrap();
        assert!(spdx.contains("software_Sbom"));
        assert!(spdx.contains("ureq"));
    }

    #[test]
    fn spdx_rendering_reuses_the_emitter() {
        let sources = vec![payload_source(), runtime_exe_source()];
        let document = compose_at(&subject(), &sources, Some(1_700_000_000)).unwrap();
        let spdx = document.emit_spdx().unwrap();
        assert!(spdx.contains("software_Sbom"));
        assert!(spdx.contains("software_Package"));
        assert!(spdx.contains("probe"));
        assert!(spdx.contains("ureq"));
    }
}
