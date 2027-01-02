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

/// The **layer** a component belongs to: `payload` | `runtime` | `stack`
/// (spec 15 §8c). The runtime exe and the runtime env image both map to
/// `runtime`; the bootstrap, the link-unit and the preload shims map to
/// `stack`.
pub const LAYER_PROPERTY: &str = "tebako:sbom:layer";

/// The composition kind recorded in `metadata.properties`
/// (`tebako:sbom:composition`): the pressed package's composite
/// (`composite`, spec 15 §8c) or the tebako stack's own aggregate
/// (`stack`, spec 15 §8c.6, tebako#1476).
pub const COMPOSITION_PROPERTY: &str = "tebako:sbom:composition";
/// The pressed package's composite composition spelling.
pub const COMPOSITION_PACKAGE: &str = "composite";
/// The tebako stack aggregate's composition spelling.
pub const COMPOSITION_STACK: &str = "stack";

/// The **owner** of a group root's layer (spec 15 §8c): `packager` for
/// the payload layer, the runtime factory/runtime name for the runtime
/// layer, `tebako` for the build stack. Consumers route a finding to the
/// party that authored it; a group root also carries the owner as its
/// CycloneDX `supplier.name`.
pub const OWNER_PROPERTY: &str = "tebako:sbom:owner";

/// The payload layer's owner string.
pub const OWNER_PACKAGER: &str = "packager";
/// The build stack's owner string.
pub const OWNER_TEBAKO: &str = "tebako";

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

    /// The layer the role belongs to (`tebako:sbom:layer`, spec 15 §8c):
    /// the runtime exe and env image are one `runtime` layer; everything
    /// the tebako release ships is `stack`.
    pub fn layer(self) -> &'static str {
        match self {
            Self::Payload => "payload",
            Self::RuntimeExe | Self::RuntimeImage => "runtime",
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
    /// The artifact-bound sidecar's pointer at the embedded SBOM document:
    /// `(url, sha256)` rendered as a `bom`-typed external reference with
    /// the embedded document's digest in `hashes` — `embedded:<path>`,
    /// `<sha256 of the embedded /__tpkg__/sbom.cdx.json bytes>`. `None` on
    /// the embedded document (an SBOM never names a digest of itself).
    pub embedded_bom: Option<(String, String)>,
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
            embedded_bom: None,
        }
    }

    /// A subject whose digest is a whole artifact's bytes (the sidecar's
    /// transport identity: the pressed artifact's file sha256).
    pub fn with_file_sha256(name: &str, version: &str, purl: &str, sha256: &str) -> Self {
        Subject {
            name: name.to_string(),
            version: version.to_string(),
            purl: purl.to_string(),
            digest: sha256.to_string(),
            digest_algorithm: "file_sha256".to_string(),
            properties: Vec::new(),
            embedded_bom: None,
        }
    }

    /// A subject whose digest is the stack's own content-derived identity
    /// ([`stack_digest`], spec 15 §8c.6, tebako#1476): the stack is a
    /// composition, not a single artifact's bytes, so its digest names
    /// the merged stack (`stack:sha256:<hex>` in
    /// `tebako:sbom:subject-digest`).
    pub fn with_stack_digest(name: &str, version: &str, purl: &str, digest: &str) -> Self {
        Subject {
            name: name.to_string(),
            version: version.to_string(),
            purl: purl.to_string(),
            digest: digest.to_string(),
            digest_algorithm: "stack".to_string(),
            properties: Vec::new(),
            embedded_bom: None,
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
    /// The first `compositions[].aggregate` the document declares
    /// (`complete` | `incomplete` | `incomplete_first_party_only` |
    /// `incomplete_third_party_only` | `unknown`), when present.
    pub aggregate: Option<String>,
    /// The `compositions[].assemblies` of the first composition entry.
    pub assemblies: Vec<String>,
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
            compositions: Vec::new(),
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
    if let Some(tebako_json::Value::Array(rows)) = value.find("hashes") {
        for row in rows {
            let alg = row.find("alg").and_then(|v| v.as_string());
            let content = row.find("content").and_then(|v| v.as_string());
            if alg.as_deref() == Some("SHA-256") {
                component.sha256 = content;
                break;
            }
        }
    }
    if let Some(tebako_json::Value::Array(rows)) = value.find("licenses") {
        for row in rows {
            if let Some(expression) = row.find("expression").and_then(|v| v.as_string()) {
                component.license_expression = Some(expression);
                break;
            }
        }
    }
    component.properties = property_pairs(value.find("properties"));
    if let Some(tebako_json::Value::Array(rows)) = value.find("externalReferences") {
        for row in rows {
            let ty = row.find("type").and_then(|v| v.as_string());
            let url = row.find("url").and_then(|v| v.as_string());
            if let (Some(ty), Some(url)) = (ty, url) {
                if ty == "bom" {
                    if let Some(tebako_json::Value::Array(hashes)) = row.find("hashes") {
                        for hash in hashes {
                            let alg = hash.find("alg").and_then(|v| v.as_string());
                            let content = hash.find("content").and_then(|v| v.as_string());
                            if alg.as_deref() == Some("SHA-256") {
                                component.bom_reference_sha256 = content.clone();
                            }
                        }
                    }
                }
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
    let mut aggregate = None;
    let mut assemblies = Vec::new();
    if let Some(tebako_json::Value::Array(rows)) = doc.find("compositions") {
        if let Some(first) = rows.first() {
            aggregate = first
                .find("aggregate")
                .and_then(|v| v.as_string())
                .or_else(|| {
                    metadata_properties
                        .iter()
                        .find(|(name, _)| name == "tebako:sbom:aggregate")
                        .map(|(_, value)| value.clone())
                });
            if let Some(tebako_json::Value::Array(list)) = first.find("assemblies") {
                for item in list {
                    if let Some(a) = item.as_string() {
                        assemblies.push(a);
                    }
                }
            }
        }
    }
    Ok(ParsedBom {
        subject,
        components,
        metadata_properties,
        dependencies,
        complete,
        aggregate,
        assemblies,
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
    merge_document(subject, sources, epoch_override, CompositionKind::Package)
}

/// Compose the **tebako stack** aggregate (spec 15 §8c.6, tebako#1476):
/// subject = tebako version × triplet, sources = the release's per-asset
/// SBOMs (bootstrap, link-unit/driver/tfs, preload shims, the CLI and
/// tools) and/or crate-inventory captures. The same merge grammar as
/// [`compose`]; every source is forced into the `stack` layer/group.
pub fn compose_stack(subject: &Subject, sources: &[SourceBom]) -> Result<Document, ComposeError> {
    compose_stack_at(subject, sources, None)
}

/// [`compose_stack`] with an explicit epoch pin (the emitter's
/// `epoch_override`: `None` reads `SOURCE_DATE_EPOCH` / the wall clock).
pub fn compose_stack_at(
    subject: &Subject,
    sources: &[SourceBom],
    epoch_override: Option<u64>,
) -> Result<Document, ComposeError> {
    merge_document(subject, sources, epoch_override, CompositionKind::Stack)
}

/// The stack identity digest (spec 15 §8c.6, tebako#1476): a lowercase
/// 64-hex sha256 over the stack's identity content — the tebako version,
/// the triplet and each source's `(role, label, sha256:<document
/// digest>)` line, sorted. Content-derived: the same source documents
/// always stamp the same stack digest, and any changed document moves it.
/// This is the stack document's subject digest
/// (`tebako:sbom:subject-digest = stack:sha256:<hex>`).
pub fn stack_digest(version: &str, triplet: &str, sources: &[SourceBom]) -> String {
    let mut lines: Vec<String> = sources
        .iter()
        .map(|s| {
            format!(
                "{}:{}:sha256:{}",
                SourceRole::Stack.as_str(),
                s.label,
                sha256_hex(s.text.as_bytes())
            )
        })
        .collect();
    lines.sort();
    let canonical = format!(
        "tebako-stack\nversion={version}\ntriplet={triplet}\n{}\n",
        lines.join("\n")
    );
    sha256_hex(canonical.as_bytes())
}

/// The two composition kinds the merge grammar serves: the pressed
/// package's composite (spec 15 §8c) and the tebako stack aggregate
/// (spec 15 §8c.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompositionKind {
    Package,
    Stack,
}

fn merge_document(
    subject: &Subject,
    sources: &[SourceBom],
    epoch_override: Option<u64>,
    kind: CompositionKind,
) -> Result<Document, ComposeError> {
    let role_of = |source: &SourceBom| -> SourceRole {
        match kind {
            // the stack document is the stack: every source rides in the
            // stack layer/group regardless of the caller's tag
            CompositionKind::Stack => SourceRole::Stack,
            CompositionKind::Package => source.role,
        }
    };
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
            role: role_of(source),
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

    // -- the owner of each layer (spec 15 §8c): the packager owns the
    //    payload, the runtime factory owns the runtime (named by the
    //    runtime documents themselves — the env image's subject name, else
    //    the exe's), tebako owns the build stack
    let runtime_owner = merged
        .iter()
        .find(|m| m.role == SourceRole::RuntimeImage)
        .or_else(|| merged.iter().find(|m| m.role == SourceRole::RuntimeExe))
        .map(|m| m.parsed.subject.name.clone())
        .unwrap_or_else(|| "tebako-runtime".to_string());
    let owner_of = |role: SourceRole| -> String {
        match role {
            SourceRole::Payload => OWNER_PACKAGER.to_string(),
            SourceRole::RuntimeExe | SourceRole::RuntimeImage => runtime_owner.clone(),
            SourceRole::Stack => OWNER_TEBAKO.to_string(),
        }
    };

    // -- the components: every source's subject (a group root) plus its
    //    components, all tagged with the source they came from, its layer
    //    and (on the root) the layer's owner
    let mut components: Vec<Component> = Vec::new();
    let mut used_purls: std::collections::BTreeSet<String> =
        std::iter::once(subject.purl.clone()).collect();
    for entry in &merged {
        let source_ref = format!("sha256:{}", entry.doc_sha256);
        let role = entry.role.as_str();
        let layer = entry.role.layer();
        let owner = owner_of(entry.role);
        // root
        let mut root = entry.parsed.subject.clone();
        if used_purls.contains(&root.purl) {
            root.purl = qualify_purl(&root.purl, role);
        }
        used_purls.insert(root.purl.clone());
        root.properties.retain(|(name, _)| {
            name != SOURCE_PROPERTY
                && name != GROUP_PROPERTY
                && name != ROOT_PROPERTY
                && name != LAYER_PROPERTY
                && name != OWNER_PROPERTY
        });
        root.properties
            .push((GROUP_PROPERTY.to_string(), role.to_string()));
        root.properties
            .push((LAYER_PROPERTY.to_string(), layer.to_string()));
        root.properties
            .push((OWNER_PROPERTY.to_string(), owner.clone()));
        root.properties
            .push((SOURCE_PROPERTY.to_string(), source_ref.clone()));
        root.properties
            .push((LABEL_PROPERTY.to_string(), entry.label.clone()));
        root.properties
            .push((ROOT_PROPERTY.to_string(), "true".to_string()));
        root.supplier = Some(owner);
        root.external_references.sort();
        root.external_references.dedup();
        components.push(root);
        // the source's own components
        for mut component in entry.parsed.components.clone() {
            component.properties.retain(|(name, _)| {
                name != SOURCE_PROPERTY
                    && name != GROUP_PROPERTY
                    && name != LABEL_PROPERTY
                    && name != LAYER_PROPERTY
                    && name != OWNER_PROPERTY
            });
            component
                .properties
                .push((GROUP_PROPERTY.to_string(), role.to_string()));
            component
                .properties
                .push((LAYER_PROPERTY.to_string(), layer.to_string()));
            component
                .properties
                .push((SOURCE_PROPERTY.to_string(), source_ref.clone()));
            component.external_references.sort();
            component.external_references.dedup();
            components.push(component);
        }
    }
    // The stack aggregate is one ingredient list for the whole stack: a
    // crate several assets share is ONE component, its repeated
    // `tebako:sbom:source` values naming every source that ships it (the
    // press composite's per-source attribution is unchanged — there each
    // source is a different layer's artifact).
    if kind == CompositionKind::Stack {
        let is_root = |c: &Component| property_of(c, ROOT_PROPERTY) == Some("true");
        let key = |c: &Component| -> (String, Option<String>, Option<String>, u8) {
            (
                c.purl.clone(),
                c.sha256.clone(),
                c.license_expression.clone(),
                c.ctype as u8,
            )
        };
        let mut folded: Vec<Component> = Vec::new();
        let mut by_key: std::collections::BTreeMap<
            (String, Option<String>, Option<String>, u8),
            usize,
        > = std::collections::BTreeMap::new();
        for component in components {
            if is_root(&component) {
                folded.push(component);
                continue;
            }
            match by_key.get(&key(&component)) {
                Some(&at) => {
                    let target = &mut folded[at];
                    for property in component.properties {
                        if !target.properties.contains(&property) {
                            target.properties.push(property);
                        }
                    }
                    target.properties.sort();
                    target
                        .external_references
                        .extend(component.external_references);
                    target.external_references.sort();
                    target.external_references.dedup();
                }
                None => {
                    by_key.insert(key(&component), folded.len());
                    folded.push(component);
                }
            }
        }
        components = folded;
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
    fn from_source(c: &Component, source: &str) -> bool {
        c.properties
            .iter()
            .any(|(key, value)| key == SOURCE_PROPERTY && value == source)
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
            let Some(source) = source.as_deref() else {
                edges.push(Dependency {
                    refr: refr.clone(),
                    depends_on: Vec::new(),
                });
                continue;
            };
            sorted
                .iter()
                .zip(&refs)
                .filter(|(c, _)| prop(c, ROOT_PROPERTY) != Some("true") && from_source(c, source))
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
        depends_on: root_refs.clone(),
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
    if let Some((url, sha256)) = &subject.embedded_bom {
        subject_component
            .external_references
            .push(("bom".to_string(), url.clone()));
        subject_component.bom_reference_sha256 = Some(sha256.clone());
    }

    // -- the completeness aggregate (spec 15 §8c, CycloneDX `compositions`):
    //    first party = the payload, third party = the runtime + build stack;
    //    the stack document has no payload side, so its aggregate is
    //    `complete` only when every stack source claimed completeness
    let source_states: Vec<(SourceRole, Option<bool>)> =
        merged.iter().map(|m| (m.role, m.parsed.complete)).collect();
    let aggregate = match kind {
        CompositionKind::Package => completeness_aggregate(&source_states),
        CompositionKind::Stack => stack_aggregate(&source_states),
    };
    let mut layer_counts: Vec<(&'static str, usize)> = Vec::new();
    for layer in ["payload", "runtime", "stack"] {
        let count = sorted
            .iter()
            .filter(|c| property_of(c, LAYER_PROPERTY) == Some(layer))
            .count();
        if count > 0 {
            layer_counts.push((layer, count));
        }
    }

    let mut metadata_properties: Vec<(String, String)> = vec![
        (
            COMPOSITION_PROPERTY.to_string(),
            match kind {
                CompositionKind::Package => COMPOSITION_PACKAGE,
                CompositionKind::Stack => COMPOSITION_STACK,
            }
            .to_string(),
        ),
        (
            "tebako:sbom:source-count".to_string(),
            merged.len().to_string(),
        ),
        (
            "tebako:sbom:aggregate".to_string(),
            aggregate.as_str().to_string(),
        ),
        (
            "tebako:closure:complete".to_string(),
            if aggregate == crate::Aggregate::Complete {
                "true".to_string()
            } else {
                "false".to_string()
            },
        ),
    ];
    for (layer, count) in &layer_counts {
        metadata_properties.push((
            format!("tebako:sbom:layer:{layer}:count"),
            count.to_string(),
        ));
    }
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

    // -- the completeness as a first-class CycloneDX field: one composition
    //    entry whose assemblies are the group roots
    let compositions = vec![crate::Composition {
        bom_ref: Some(format!("{}-composition", subject.purl)),
        aggregate,
        assemblies: root_refs.clone(),
    }];

    Ok(Document {
        metadata_component: subject_component,
        metadata_properties,
        tool: ("tebako".to_string(), env!("CARGO_PKG_VERSION").to_string()),
        components: sorted,
        graph: DependencyGraph::Explicit(edges),
        annotations,
        compositions,
        serial_mode: SerialMode::ContentDerived,
        epoch_override,
    })
}

/// The completeness aggregate over the merged sources (spec 15 §8c): the
/// payload is first party, the runtime and the build stack are third
/// party. A source that declared no completeness is `unknown`; otherwise
/// the aggregate names which side the document represents — CycloneDX
/// 1.6's `incomplete_first_party_only` means "only first-party
/// relationships are represented" (the third party is incomplete), and
/// `incomplete_third_party_only` the converse.
pub fn completeness_aggregate(sources: &[(SourceRole, Option<bool>)]) -> crate::Aggregate {
    use crate::Aggregate;
    if sources.iter().any(|(_, complete)| complete.is_none()) {
        return Aggregate::Unknown;
    }
    let payload_complete = sources
        .iter()
        .filter(|(role, _)| *role == SourceRole::Payload)
        .all(|(_, complete)| *complete == Some(true));
    let third_party_complete = sources
        .iter()
        .filter(|(role, _)| *role != SourceRole::Payload)
        .all(|(_, complete)| *complete == Some(true));
    match (payload_complete, third_party_complete) {
        (true, true) => Aggregate::Complete,
        (true, false) => Aggregate::IncompleteFirstPartyOnly,
        (false, true) => Aggregate::IncompleteThirdPartyOnly,
        (false, false) => Aggregate::Incomplete,
    }
}

/// The completeness aggregate of the stack document (spec 15 §8c.6): the
/// stack document describes the third-party build stack only, so
/// `complete` means every stack source claimed completeness; any
/// incomplete source is `incomplete`, and a source declaring neither is
/// `unknown`. Never a silent `complete`.
pub fn stack_aggregate(sources: &[(SourceRole, Option<bool>)]) -> crate::Aggregate {
    use crate::Aggregate;
    if sources.iter().any(|(_, complete)| complete.is_none()) {
        return Aggregate::Unknown;
    }
    if sources.iter().all(|(_, complete)| *complete == Some(true)) {
        Aggregate::Complete
    } else {
        Aggregate::Incomplete
    }
}

fn property_of<'a>(component: &'a Component, name: &str) -> Option<&'a str> {
    component
        .properties
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// Re-subject a composed (embedded) document as the **artifact-bound
/// sidecar** (spec 15 §8c): the same components, dependency graph,
/// completeness aggregate and annotations, with `metadata.component` =
/// the pressed artifact — its file sha256 (the transport identity that by
/// spec 03 §7 cannot live inside), the subject digest property
/// `file_sha256:sha256:<hex>` — and a `bom`-typed external reference to
/// the embedded document by digest (`embedded:<path>` + its sha256).
/// Every component is unchanged; the subject's `tebako:sbom:embedded`
/// property is dropped (a sidecar is not embedded) and
/// `tebako:sbom:subject-digest` names the artifact bytes.
pub fn sidecar_of(
    embedded: &Document,
    artifact_sha256: &str,
    embedded_ref: Option<(&str, &str)>,
) -> Document {
    let source_subject = &embedded.metadata_component;
    let mut subject = Component::new(
        ComponentType::Application,
        &source_subject.name,
        &source_subject.version,
        &source_subject.purl,
    );
    subject.sha256 = Some(artifact_sha256.to_string());
    subject.properties = source_subject
        .properties
        .iter()
        .filter(|(name, _)| {
            name != "tebako:sbom:embedded"
                && name != "tebako:sbom:subject-digest"
                && name != "tebako:sbom:placement"
        })
        .cloned()
        .collect();
    subject.properties.push((
        "tebako:sbom:subject-digest".to_string(),
        format!("file_sha256:sha256:{artifact_sha256}"),
    ));
    if let Some((path, embedded_sha256)) = embedded_ref {
        subject
            .external_references
            .push(("bom".to_string(), format!("embedded:{path}")));
        subject.bom_reference_sha256 = Some(embedded_sha256.to_string());
    } else {
        subject
            .properties
            .push(("tebako:sbom:embedded".to_string(), "absent".to_string()));
    }
    let mut metadata_properties = embedded
        .metadata_properties
        .iter()
        .filter(|(name, _)| name != "tebako:sbom:placement")
        .cloned()
        .collect::<Vec<_>>();
    metadata_properties.push(("tebako:sbom:placement".to_string(), "sidecar".to_string()));
    Document {
        metadata_component: subject,
        metadata_properties,
        tool: embedded.tool.clone(),
        components: embedded.components.clone(),
        graph: embedded.graph.clone(),
        annotations: embedded.annotations.clone(),
        compositions: embedded.compositions.clone(),
        serial_mode: embedded.serial_mode,
        epoch_override: embedded.epoch_override,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ComponentType, DependencyGraph, Document};

    fn doc(subject: Component, components: Vec<Component>, complete: bool) -> String {
        let d = Document {
            metadata_component: subject,
            metadata_properties: vec![(
                "tebako:closure:complete".to_string(),
                if complete { "true" } else { "false" }.to_string(),
            )],
            tool: ("tebako".to_string(), "9.9.9".to_string()),
            components,
            graph: DependencyGraph::Flat,
            annotations: Vec::new(),
            compositions: Vec::new(),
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
        assert_eq!(
            parsed.subject.sha256.as_deref(),
            Some("99".repeat(32).as_str())
        );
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
    fn layers_and_owners_tag_every_component() {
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
        // every component carries a layer
        let doc = tebako_json::parse(&json).unwrap();
        let components = match doc.find("components").unwrap() {
            tebako_json::Value::Array(rows) => rows.clone(),
            _ => unreachable!(),
        };
        assert_eq!(components.len(), 10);
        for c in &components {
            let layer = property_pairs(c.find("properties"))
                .into_iter()
                .find(|(k, _)| k == LAYER_PROPERTY)
                .map(|(_, v)| v);
            assert!(
                matches!(
                    layer.as_deref(),
                    Some("payload") | Some("runtime") | Some("stack")
                ),
                "{} has layer {layer:?}",
                c.find("purl").unwrap().as_string().unwrap()
            );
        }
        // group roots carry the owner and the CycloneDX supplier
        let roots: Vec<&tebako_json::Value> = components
            .iter()
            .filter(|c| {
                property_pairs(c.find("properties"))
                    .iter()
                    .any(|(k, v)| k == ROOT_PROPERTY && v == "true")
            })
            .collect();
        assert_eq!(roots.len(), 5);
        let owner_of = |purl_prefix: &str| -> (String, String, String) {
            let root = roots
                .iter()
                .find(|r| {
                    r.find("purl")
                        .unwrap()
                        .as_string()
                        .unwrap()
                        .starts_with(purl_prefix)
                })
                .unwrap();
            let props = property_pairs(root.find("properties"));
            let get = |name: &str| {
                props
                    .iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default()
            };
            (
                get(OWNER_PROPERTY),
                root.find("supplier")
                    .and_then(|s| s.find("name"))
                    .and_then(|v| v.as_string())
                    .unwrap_or_default(),
                get(LAYER_PROPERTY),
            )
        };
        assert_eq!(
            owner_of("pkg:generic/probe@1.0.0?tebako_group=payload"),
            (
                "packager".to_string(),
                "packager".to_string(),
                "payload".to_string()
            )
        );
        assert_eq!(
            owner_of("pkg:generic/tebako-runtime-ruby@0.0.7"),
            (
                "tebako-runtime-ruby".to_string(),
                "tebako-runtime-ruby".to_string(),
                "runtime".to_string()
            )
        );
        assert_eq!(
            owner_of("pkg:generic/tebako-runtime-ruby@2.8.114"),
            (
                "tebako-runtime-ruby".to_string(),
                "tebako-runtime-ruby".to_string(),
                "runtime".to_string()
            )
        );
        assert_eq!(
            owner_of("pkg:generic/tebako-bootstrap@2.8.114"),
            (
                "tebako".to_string(),
                "tebako".to_string(),
                "stack".to_string()
            )
        );
        // per-layer counts are recorded on the metadata (computed, not typed)
        // payload: root + rack + rake = 3; runtime: 2 roots + ureq + json = 4;
        // stack: 2 roots + tfs = 3
        let meta = property_pairs(doc.find("metadata").unwrap().find("properties"));
        let meta_get = |name: &str| meta.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
        assert_eq!(
            meta_get("tebako:sbom:layer:payload:count").as_deref(),
            Some("3")
        );
        assert_eq!(
            meta_get("tebako:sbom:layer:runtime:count").as_deref(),
            Some("4")
        );
        assert_eq!(
            meta_get("tebako:sbom:layer:stack:count").as_deref(),
            Some("3")
        );
        assert_eq!(
            meta_get("tebako:sbom:aggregate").as_deref(),
            Some("incomplete")
        );
    }

    #[test]
    fn the_completeness_aggregate_maps_each_side() {
        use crate::Aggregate;
        let all = |payload: Option<bool>, runtime: Option<bool>, stack: Option<bool>| {
            completeness_aggregate(&[
                (SourceRole::Payload, payload),
                (SourceRole::RuntimeExe, runtime),
                (SourceRole::RuntimeImage, runtime),
                (SourceRole::Stack, stack),
            ])
        };
        assert_eq!(all(Some(true), Some(true), Some(true)), Aggregate::Complete);
        assert_eq!(
            all(Some(true), Some(false), Some(true)),
            Aggregate::IncompleteFirstPartyOnly
        );
        assert_eq!(
            all(Some(false), Some(true), Some(true)),
            Aggregate::IncompleteThirdPartyOnly
        );
        assert_eq!(
            all(Some(false), Some(false), Some(false)),
            Aggregate::Incomplete
        );
        assert_eq!(all(None, Some(true), Some(true)), Aggregate::Unknown);
        // the emitted document carries the aggregate as a compositions entry
        // whose assemblies are the group roots
        let mut incomplete = payload_source();
        incomplete.text = doc(
            component(
                ComponentType::Application,
                "probe",
                "1.0.0",
                "pkg:generic/probe@1.0.0",
                &"aa".repeat(32),
            ),
            Vec::new(),
            true,
        );
        let document = compose_at(
            &subject(),
            &[incomplete, bootstrap_source()],
            Some(1_700_000_000),
        )
        .unwrap();
        assert_eq!(document.compositions.len(), 1);
        assert_eq!(document.compositions[0].aggregate, Aggregate::Complete);
        assert_eq!(document.compositions[0].assemblies.len(), 2);
        let json = document.emit().unwrap();
        assert!(json.contains("\"compositions\""));
        assert!(json.contains("\"aggregate\": \"complete\""));
        assert!(json.contains("\"assemblies\""));
    }

    #[test]
    fn the_sidecar_is_artifact_bound_and_references_the_embedded_document() {
        use crate::Aggregate;
        let embedded = compose_at(
            &subject(),
            &[payload_source(), runtime_exe_source(), bootstrap_source()],
            Some(1_700_000_000),
        )
        .unwrap();
        let embedded_text = embedded.emit().unwrap();
        let embedded_sha = sha256_hex(embedded_text.as_bytes());
        let artifact_sha = "ab".repeat(32);
        let sidecar = sidecar_of(&embedded, &artifact_sha, Some((EMBED_PATH, &embedded_sha)));
        assert_eq!(
            sidecar.metadata_component.sha256.as_deref(),
            Some(artifact_sha.as_str())
        );
        assert_eq!(
            sidecar.components.len(),
            embedded.components.len(),
            "the sidecar carries the same component set"
        );
        // the embedded document is not re-subjected
        assert_eq!(
            embedded.metadata_component.sha256.as_deref(),
            Some("99".repeat(32).as_str())
        );
        let json = sidecar.emit().unwrap();
        assert!(json.contains(&format!("file_sha256:sha256:{artifact_sha}")));
        assert!(json.contains("\"type\": \"bom\""));
        assert!(json.contains(&format!("\"url\": \"embedded:{EMBED_PATH}\"")));
        assert!(json.contains(&format!("\"content\": \"{embedded_sha}\"")));
        assert!(json.contains("\"name\": \"tebako:sbom:placement\""));
        assert!(json.contains("\"value\": \"sidecar\""));
        // the two documents have distinct serials (different identity content)
        let serial = |text: &str| {
            text.lines()
                .find(|l| l.contains("serialNumber"))
                .unwrap()
                .to_string()
        };
        assert_ne!(serial(&json), serial(&embedded_text));
        // the sidecar keeps the compositions aggregate (the fixture payload
        // is degraded, so only the third party is fully represented)
        assert_eq!(
            sidecar.compositions[0].aggregate,
            Aggregate::IncompleteThirdPartyOnly
        );
    }

    // ---- the stack aggregate (spec 15 §8c.6, tebako#1476) ----------------

    fn per_asset_source(
        tool: &str,
        platform: &str,
        version: &str,
        sha: &str,
        crates: Vec<Component>,
    ) -> SourceBom {
        let mut subject = component(
            ComponentType::Application,
            &format!("{tool}-{version}-{platform}"),
            version,
            &format!("pkg:generic/{tool}@{version}"),
            sha,
        );
        subject.properties = vec![
            ("tebako:tool".to_string(), tool.to_string()),
            ("tebako:platform".to_string(), platform.to_string()),
        ];
        SourceBom {
            role: SourceRole::Stack,
            label: tool.to_string(),
            text: doc(subject, crates, true),
            expected_subject_digest: None,
        }
    }

    fn stack_sources() -> Vec<SourceBom> {
        vec![
            per_asset_source(
                "tebako-bootstrap",
                "macos-arm64",
                "2.8.114",
                &"a1".repeat(32),
                Vec::new(),
            ),
            per_asset_source(
                "link-unit",
                "macos-arm64",
                "2.8.114",
                &"b2".repeat(32),
                vec![
                    component(
                        ComponentType::Library,
                        "tfs",
                        "2.0.0",
                        "pkg:cargo/tfs@2.0.0",
                        &"51".repeat(32),
                    ),
                    component(
                        ComponentType::Library,
                        "dwarfs-t-rs",
                        "0.1.0",
                        "pkg:cargo/dwarfs-t-rs@0.1.0",
                        &"52".repeat(32),
                    ),
                ],
            ),
            per_asset_source(
                "tebako",
                "macos-arm64",
                "2.8.114",
                &"c3".repeat(32),
                vec![component(
                    ComponentType::Library,
                    "ureq",
                    "3.0.0",
                    "pkg:cargo/ureq@3.0.0",
                    &"61".repeat(32),
                )],
            ),
        ]
    }

    fn stack_subject(sources: &[SourceBom]) -> Subject {
        let digest = stack_digest("2.8.114", "macos-arm64", sources);
        let mut subject = Subject::with_stack_digest(
            "tebako",
            "2.8.114",
            "pkg:generic/tebako@2.8.114?platform=macos-arm64",
            &digest,
        );
        subject
            .properties
            .push(("tebako:platform".to_string(), "macos-arm64".to_string()));
        subject
    }

    #[test]
    fn compose_stack_is_byte_identical_across_runs_and_source_order() {
        let sources = stack_sources();
        let subject = stack_subject(&sources);
        let first = compose_stack_at(&subject, &sources, Some(1_700_000_000))
            .unwrap()
            .emit()
            .unwrap();
        let second = compose_stack_at(&subject, &sources, Some(1_700_000_000))
            .unwrap()
            .emit()
            .unwrap();
        assert_eq!(first, second);
        let mut shuffled = sources.clone();
        shuffled.reverse();
        let third = compose_stack_at(&subject, &shuffled, Some(1_700_000_000))
            .unwrap()
            .emit()
            .unwrap();
        assert_eq!(first, third);
        // the stack digest is content-derived: same inputs, same digest;
        // a changed source document or a different triplet moves it
        assert_eq!(
            stack_digest("2.8.114", "macos-arm64", &sources),
            stack_digest("2.8.114", "macos-arm64", &shuffled)
        );
        assert_ne!(
            stack_digest("2.8.114", "macos-arm64", &sources),
            stack_digest("2.8.114", "linux-gnu-x86_64", &sources)
        );
        let mut changed = sources.clone();
        changed[0].text = per_asset_source(
            "tebako-bootstrap",
            "macos-arm64",
            "2.8.114",
            &"a1".repeat(32),
            vec![component(
                ComponentType::Library,
                "rnp-rs",
                "0.2.0",
                "pkg:cargo/rnp-rs@0.2.0",
                &"71".repeat(32),
            )],
        )
        .text;
        assert_ne!(
            stack_digest("2.8.114", "macos-arm64", &sources),
            stack_digest("2.8.114", "macos-arm64", &changed)
        );
    }

    #[test]
    fn the_stack_document_names_its_subject_and_groups() {
        let sources = stack_sources();
        let subject = stack_subject(&sources);
        let json = compose_stack_at(&subject, &sources, Some(1_700_000_000))
            .unwrap()
            .emit()
            .unwrap();
        let parsed = parse_cyclonedx(&json, "stack").unwrap();
        // subject = tebako version × triplet
        assert_eq!(parsed.subject.name, "tebako");
        assert_eq!(parsed.subject.version, "2.8.114");
        assert_eq!(
            parsed.subject.purl,
            "pkg:generic/tebako@2.8.114?platform=macos-arm64"
        );
        assert_eq!(
            parsed.subject.sha256.as_deref(),
            Some(subject.digest.as_str())
        );
        assert!(json.contains(&format!("\"value\": \"stack:sha256:{}\"", subject.digest)));
        // metadata: the stack composition marker, source trail, aggregate
        let prop = |name: &str| json.contains(&format!("\"name\": \"{name}\""));
        assert!(prop("tebako:sbom:composition"));
        assert!(json.contains("\"value\": \"stack\""));
        assert!(json.contains("\"value\": \"3\""));
        assert!(json.contains("\"value\": \"complete\""));
        for (label, text) in [
            ("tebako-bootstrap", sources[0].text.clone()),
            ("link-unit", sources[1].text.clone()),
            ("tebako", sources[2].text.clone()),
        ] {
            assert!(
                json.contains(&format!(
                    "\"value\": \"stack:{label}:sha256:{}\"",
                    sha256_hex(text.as_bytes())
                )),
                "{label}"
            );
        }
        // every component rides the stack layer/group; roots carry the owner
        let components = match tebako_json::parse(&json)
            .unwrap()
            .find("components")
            .unwrap()
        {
            tebako_json::Value::Array(rows) => rows.clone(),
            _ => unreachable!(),
        };
        // 3 group roots + 3 crates
        assert_eq!(components.len(), 6);
        for c in &components {
            let props = property_pairs(c.find("properties"));
            let get = |name: &str| {
                props
                    .iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default()
            };
            assert_eq!(get(GROUP_PROPERTY), "stack");
            assert_eq!(get(LAYER_PROPERTY), "stack");
            if get(ROOT_PROPERTY) == "true" {
                assert_eq!(get(OWNER_PROPERTY), "tebako");
                let supplier = c
                    .find("supplier")
                    .and_then(|s| s.find("name"))
                    .and_then(|v| v.as_string())
                    .unwrap_or_default();
                assert_eq!(supplier, "tebako");
            }
        }
        // the subject depends on every group root; a root depends on its
        // own source's crates
        let subject_edge = parsed
            .dependencies
            .iter()
            .find(|(refr, _)| refr == "pkg:generic/tebako@2.8.114?platform=macos-arm64")
            .expect("the subject's edge is parsed");
        assert_eq!(subject_edge.1.len(), 3);
        assert!(subject_edge
            .1
            .iter()
            .any(|d| d == "pkg:generic/tebako-bootstrap@2.8.114"));
        assert!(subject_edge
            .1
            .iter()
            .any(|d| d == "pkg:generic/link-unit@2.8.114"));
        let link_edge = parsed
            .dependencies
            .iter()
            .find(|(refr, _)| refr == "pkg:generic/link-unit@2.8.114")
            .expect("the link-unit root's edge is parsed");
        assert!(link_edge.1.contains(&"pkg:cargo/tfs@2.0.0".to_string()));
        assert!(link_edge
            .1
            .contains(&"pkg:cargo/dwarfs-t-rs@0.1.0".to_string()));
        // the composition entry's assemblies are the group roots
        assert_eq!(parsed.assemblies.len(), 3);
        assert_eq!(parsed.aggregate.as_deref(), Some("complete"));
    }

    #[test]
    fn shared_stack_crates_fold_into_one_component_with_every_source() {
        // the same crate in two stack assets is ONE ingredient: one
        // component, its `tebako:sbom:source` values naming every source
        // that ships it, and each of those roots depends on it
        let shared = component(
            ComponentType::Library,
            "dwarfs-t-rs",
            "0.1.0",
            "pkg:cargo/dwarfs-t-rs@0.1.0",
            &"52".repeat(32),
        );
        let sources = vec![
            per_asset_source(
                "link-unit",
                "macos-arm64",
                "2.8.114",
                &"b2".repeat(32),
                vec![shared.clone()],
            ),
            per_asset_source(
                "tfs",
                "macos-arm64",
                "2.8.114",
                &"d4".repeat(32),
                vec![shared],
            ),
        ];
        let subject = stack_subject(&sources);
        let json = compose_stack_at(&subject, &sources, Some(1_700_000_000))
            .unwrap()
            .emit()
            .unwrap();
        let parsed = parse_cyclonedx(&json, "stack").unwrap();
        let dwarfs: Vec<&Component> = parsed
            .components
            .iter()
            .filter(|c| c.purl == "pkg:cargo/dwarfs-t-rs@0.1.0")
            .collect();
        assert_eq!(dwarfs.len(), 1, "the shared crate folds to one component");
        let sources_of: Vec<&String> = dwarfs[0]
            .properties
            .iter()
            .filter(|(k, _)| k == SOURCE_PROPERTY)
            .map(|(_, v)| v)
            .collect();
        assert_eq!(sources_of.len(), 2, "{sources_of:?}");
        // no `#artifact-N` bom-ref disambiguation: the folded crate's
        // bom-ref is its purl
        assert!(json.contains("\"bom-ref\": \"pkg:cargo/dwarfs-t-rs@0.1.0\""));
        assert!(!json.contains("pkg:cargo/dwarfs-t-rs@0.1.0#artifact-"));
        // each contributing root depends on the shared crate
        for root in ["pkg:generic/link-unit@2.8.114", "pkg:generic/tfs@2.8.114"] {
            let edge = parsed
                .dependencies
                .iter()
                .find(|(refr, _)| refr == root)
                .unwrap_or_else(|| panic!("no edge for {root}"));
            assert!(
                edge.1.contains(&"pkg:cargo/dwarfs-t-rs@0.1.0".to_string()),
                "{root}: {:?}",
                edge.1
            );
        }
    }

    #[test]
    fn the_stack_aggregate_is_never_a_silent_complete() {
        use crate::Aggregate;
        let states = |flags: &[Option<bool>]| -> Aggregate {
            stack_aggregate(
                &flags
                    .iter()
                    .map(|f| (SourceRole::Stack, *f))
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(states(&[Some(true), Some(true)]), Aggregate::Complete);
        assert_eq!(states(&[Some(true), Some(false)]), Aggregate::Incomplete);
        assert_eq!(states(&[Some(false), Some(false)]), Aggregate::Incomplete);
        assert_eq!(states(&[Some(true), None]), Aggregate::Unknown);
        // the stack document with one incomplete source emits `incomplete`
        let mut sources = stack_sources();
        let mut incomplete = per_asset_source(
            "tebako",
            "macos-arm64",
            "2.8.114",
            &"c3".repeat(32),
            Vec::new(),
        );
        incomplete.text = doc(
            component(
                ComponentType::Application,
                "tebako-2.8.114-macos-arm64",
                "2.8.114",
                "pkg:generic/tebako@2.8.114",
                &"c3".repeat(32),
            ),
            Vec::new(),
            false,
        );
        sources[2] = incomplete;
        let subject = stack_subject(&sources);
        let document = compose_stack_at(&subject, &sources, Some(1_700_000_000)).unwrap();
        assert_eq!(document.compositions[0].aggregate, Aggregate::Incomplete);
        assert!(document
            .metadata_properties
            .iter()
            .any(|(k, v)| k == "tebako:closure:complete" && v == "false"));
        // a stack reference is refused like any other: an empty source set
        // is the named NoSources failure
        assert!(matches!(
            compose_stack_at(&subject, &[], Some(1_700_000_000)),
            Err(ComposeError::NoSources)
        ));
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
