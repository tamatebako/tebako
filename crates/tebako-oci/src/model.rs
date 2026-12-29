//! The spec 38 §3 artifact model: the media types, the manifest shape,
//! the annotation map, and the tag derivation — the single owner of all
//! of them. Every served file is ONE OCI image-manifest artifact: the empty
//! config (`application/vnd.oci.empty.v1+json`, the canonical `{}` bytes)
//! and EXACTLY ONE layer — the file's raw bytes, so the layer digest IS
//! the artifact's sha256 (the `.sha256` sidecar's exact equivalence). A
//! manifest violating the shape (≠1 layer, a foreign `artifactType`, a
//! missing required annotation) is never read best-effort — the client
//! refuses it by name (`OciArtifactMalformed`).

use std::borrow::Cow;

use tebako_json::{parse as json_parse, Value as JsonValue};

/// The OCI image manifest media type (distribution-spec v1.1 form).
pub const MANIFEST_MT: &str = "application/vnd.oci.image.manifest.v1+json";
/// The empty config's media type.
pub const EMPTY_CONFIG_MT: &str = "application/vnd.oci.empty.v1+json";
/// The empty config's canonical digest (sha256 of the two bytes `{}` —
/// `44136fa3…caaff8a`; the digest the OCI image spec's own example
/// shows for the empty config is a known upstream erratum and does NOT
/// hash `{}` — real registries (zot) hash the blob themselves, so only
/// the true digest round-trips).
pub const EMPTY_CONFIG_DIGEST: &str =
    "sha256:44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a";

// The annotation keys (spec 38 §3 — annotations mirror resolution
// fields only; the in-image L1 manifest stays authoritative).
pub const ANNOTATION_TITLE: &str = "org.opencontainers.image.title";
pub const ANNOTATION_NAME: &str = "org.tebako.name";
pub const ANNOTATION_VERSION: &str = "org.tebako.version";
pub const ANNOTATION_KIND: &str = "org.tebako.kind";
pub const ANNOTATION_TRIPLET: &str = "org.tebako.triplet";
pub const ANNOTATION_ENTRYPOINTS: &str = "org.tebako.entrypoints";
pub const ANNOTATION_RUNTIME_REQUIREMENT: &str = "org.tebako.runtime-requirement";
pub const ANNOTATION_RUNTIME_SHARD: &str = "org.tebako.runtime.shard";
pub const ANNOTATION_SIGNATURE_KEYID: &str = "org.tebako.signature.keyid";
pub const ANNOTATION_SIGNATURE_SUBJECT: &str = "org.tebako.signature.subject";
pub const ANNOTATION_BLKSUM_SUBJECT: &str = "org.tebako.blksum.subject";
/// The digest of the subject manifest an SBOM attachment mirrors
/// (`sha256:<manifest digest>`) — additive mirror only, never a trust
/// anchor (spec 38 §3).
pub const ANNOTATION_SBOM_SUBJECT: &str = "org.tebako.sbom.subject";
/// The digest of the subject manifest a provenance attachment mirrors.
pub const ANNOTATION_PROVENANCE_SUBJECT: &str = "org.tebako.provenance.subject";
/// The digest of the subject manifest a VEX/advisory attachment mirrors.
pub const ANNOTATION_VEX_SUBJECT: &str = "org.tebako.vex.subject";
/// The OCI image index media type (the referrers API response).
pub const REFERRERS_INDEX_MT: &str = "application/vnd.oci.image.index.v1+json";

/// The artifact classes of spec 38 §3 (including the additive attachment
/// mirror classes) — one artifact per served
/// file, the class self-describing via `artifactType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactClass {
    /// A payload image (`.tfs`).
    Payload,
    /// A spec-36 runtime bundle.
    RuntimeBundle,
    /// A `tpkg-registry.yaml` index.
    RegistryIndex,
    /// A detached OpenPGP signature.
    Signature,
    /// A spec 39 §3 blksum sidecar (the lazy mount's block-group digest
    /// document), sibling-tagged by the image blob's digest.
    Blksum,
    /// An additive SBOM attachment (CycloneDX 1.6 JSON) mirroring a
    /// payload/runtime manifest digest (spec 38 §3/§13).
    Sbom,
    /// An additive provenance/attestation attachment (in-toto/SLSA
    /// statement JSON) mirroring a payload/runtime manifest digest.
    Provenance,
    /// An additive VEX/advisory attachment (OpenVEX JSON) mirroring a
    /// payload/runtime manifest digest.
    Vex,
}

impl ArtifactClass {
    /// The `artifactType` this class publishes under.
    pub fn artifact_type(self) -> &'static str {
        match self {
            ArtifactClass::Payload => "application/vnd.tebako.tfs.v1",
            ArtifactClass::RuntimeBundle => "application/vnd.tebako.runtime-bundle.v1",
            ArtifactClass::RegistryIndex => "application/vnd.tebako.registry.v1",
            ArtifactClass::Signature => "application/vnd.tebako.signature.v1",
            ArtifactClass::Blksum => "application/vnd.tebako.blksum.v1",
            ArtifactClass::Sbom => "application/vnd.cyclonedx+json",
            ArtifactClass::Provenance => "application/vnd.in-toto+json",
            ArtifactClass::Vex => "application/vnd.openvex+json",
        }
    }

    /// The layer media type of this class's single layer.
    pub fn layer_media_type(self) -> &'static str {
        match self {
            ArtifactClass::Payload => "application/vnd.tebako.tfs.v1+layer",
            ArtifactClass::RuntimeBundle => "application/vnd.tebako.runtime-bundle.v1+tar.gz",
            ArtifactClass::RegistryIndex => "application/vnd.tebako.registry.v1+yaml",
            ArtifactClass::Signature => "application/vnd.tebako.signature.v1+asc",
            ArtifactClass::Blksum => "application/vnd.tebako.blksum.v1+json",
            ArtifactClass::Sbom => "application/vnd.cyclonedx+json",
            ArtifactClass::Provenance => "application/vnd.in-toto+json",
            ArtifactClass::Vex => "application/vnd.openvex+json",
        }
    }

    /// The class an `artifactType` names, if it is one of the tebako classes.
    pub fn from_artifact_type(media_type: &str) -> Option<ArtifactClass> {
        [
            ArtifactClass::Payload,
            ArtifactClass::RuntimeBundle,
            ArtifactClass::RegistryIndex,
            ArtifactClass::Signature,
            ArtifactClass::Blksum,
            ArtifactClass::Sbom,
            ArtifactClass::Provenance,
            ArtifactClass::Vex,
        ]
        .into_iter()
        .find(|c| c.artifact_type() == media_type)
    }
}

/// What a manifest read expects (spec 38 §3's shape law): a specific
/// class where the caller knows it (a registry fetch refuses a payload
/// manifest served as the registry), or the union of the tebako
/// classes for the generic small-file fetch (the `.asc` rider).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeExpectation {
    /// Exactly this class.
    Class(ArtifactClass),
    /// Any of the spec 38 §3 tebako classes.
    AnyTebako,
}

/// An OCI descriptor (media type + `sha256:<hex>` digest + size).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Descriptor {
    pub media_type: String,
    /// The full `sha256:<64 hex>` digest string.
    pub digest: String,
    pub size: u64,
}

impl Descriptor {
    /// The 64-hex half of [`Descriptor::digest`].
    pub fn digest_hex(&self) -> Option<&str> {
        self.digest.strip_prefix("sha256:")
    }
}

/// The annotation map (the L3 mirror subset, spec 38 §3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Annotations {
    /// `org.opencontainers.image.title` — the served file name. The one
    /// REQUIRED annotation (every class carries it).
    pub title: Option<String>,
    pub name: Option<String>,
    pub version: Option<String>,
    pub kind: Option<String>,
    pub triplet: Option<String>,
    /// Comma-separated entrypoint names (payloads).
    pub entrypoints: Option<String>,
    /// The requirement object, JSON-encoded (payloads).
    pub runtime_requirement: Option<String>,
    /// The per-package shard JSON verbatim (runtime-bundle artifacts).
    pub runtime_shard: Option<String>,
    /// The signer's PRIMARY keyid (signature artifacts).
    pub signature_keyid: Option<String>,
    /// The digest of the signed blob (signature artifacts).
    pub signature_subject: Option<String>,
    /// The digest of the image blob the sidecar serves (blksum
    /// artifacts — the sibling the tag is keyed by).
    pub blksum_subject: Option<String>,
    pub sbom_subject: Option<String>,
    pub provenance_subject: Option<String>,
    pub vex_subject: Option<String>,
}

/// A parsed image manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub artifact_type: Option<String>,
    pub config: Descriptor,
    pub layers: Vec<Descriptor>,
    /// OCI v1.1 `subject` descriptor (attachment mirrors attach to the
    /// subject manifest's digest). Absent on pre-v1.1 / sibling-tag-only
    /// fallback manifests.
    pub subject: Option<Descriptor>,
    pub annotations: Annotations,
}

fn jstr<'a>(v: &'a JsonValue, key: &str) -> Option<&'a str> {
    match v.find(key) {
        Some(JsonValue::String(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn descriptor(v: &JsonValue, what: &str) -> Result<Descriptor, String> {
    let media_type = jstr(v, "mediaType")
        .ok_or_else(|| format!("{what} carries no mediaType"))?
        .to_string();
    let digest = jstr(v, "digest")
        .ok_or_else(|| format!("{what} carries no digest"))?
        .to_string();
    let size = v
        .find("size")
        .and_then(|s| s.as_u64())
        .ok_or_else(|| format!("{what} carries no size"))?;
    Ok(Descriptor {
        media_type,
        digest,
        size,
    })
}

impl Manifest {
    /// Parse a manifest body (structural JSON read — the §3 SHAPE law is
    /// [`Manifest::validate_shape`]).
    pub fn parse(bytes: &[u8]) -> Result<Manifest, String> {
        let text = std::str::from_utf8(bytes).map_err(|e| format!("{e} decoding the manifest"))?;
        let doc = json_parse(text).map_err(|e| format!("invalid manifest JSON: {e}"))?;
        let mt = jstr(&doc, "mediaType");
        if mt != Some(MANIFEST_MT) {
            return Err(format!(
                "mediaType is {}, not {MANIFEST_MT}",
                mt.unwrap_or("(absent)")
            ));
        }
        let config = descriptor(
            doc.find("config").ok_or("the manifest carries no config")?,
            "the config descriptor",
        )?;
        let layers = match doc.find("layers") {
            Some(JsonValue::Array(items)) => items
                .iter()
                .enumerate()
                .map(|(i, item)| descriptor(item, &format!("layer {i}")))
                .collect::<Result<Vec<_>, _>>()?,
            _ => return Err("the manifest carries no layers array".to_string()),
        };
        let subject = match doc.find("subject") {
            Some(value) => Some(descriptor(value, "the subject descriptor")?),
            None => None,
        };
        let mut annotations = Annotations::default();
        if let Some(JsonValue::Object(entries)) = doc.find("annotations") {
            for (key, value) in entries {
                let Some(value) = value.as_string() else {
                    continue;
                };
                match key.as_str() {
                    ANNOTATION_TITLE => annotations.title = Some(value),
                    ANNOTATION_NAME => annotations.name = Some(value),
                    ANNOTATION_VERSION => annotations.version = Some(value),
                    ANNOTATION_KIND => annotations.kind = Some(value),
                    ANNOTATION_TRIPLET => annotations.triplet = Some(value),
                    ANNOTATION_ENTRYPOINTS => annotations.entrypoints = Some(value),
                    ANNOTATION_RUNTIME_REQUIREMENT => annotations.runtime_requirement = Some(value),
                    ANNOTATION_RUNTIME_SHARD => annotations.runtime_shard = Some(value),
                    ANNOTATION_SIGNATURE_KEYID => annotations.signature_keyid = Some(value),
                    ANNOTATION_SIGNATURE_SUBJECT => annotations.signature_subject = Some(value),
                    ANNOTATION_BLKSUM_SUBJECT => annotations.blksum_subject = Some(value),
                    ANNOTATION_SBOM_SUBJECT => annotations.sbom_subject = Some(value),
                    ANNOTATION_PROVENANCE_SUBJECT => annotations.provenance_subject = Some(value),
                    ANNOTATION_VEX_SUBJECT => annotations.vex_subject = Some(value),
                    _ => {}
                }
            }
        }
        Ok(Manifest {
            artifact_type: jstr(&doc, "artifactType").map(str::to_string),
            config,
            layers,
            subject,
            annotations,
        })
    }

    /// The §3 shape law: the empty config, EXACTLY ONE layer, a known
    /// (or the expected) `artifactType`, the matching layer media type,
    /// and the required title annotation. Returns the layer descriptor —
    /// whose digest IS the artifact's sha256 (the trust anchor).
    pub fn validate_shape(&self, expect: ShapeExpectation) -> Result<&Descriptor, String> {
        if self.config.media_type != EMPTY_CONFIG_MT || self.config.digest != EMPTY_CONFIG_DIGEST {
            return Err(format!(
                "the config is not the canonical empty config ({EMPTY_CONFIG_MT} at {EMPTY_CONFIG_DIGEST})"
            ));
        }
        let [layer] = self.layers.as_slice() else {
            return Err(format!(
                "expected exactly one layer (the file's raw bytes), found {}",
                self.layers.len()
            ));
        };
        let artifact_type = self
            .artifact_type
            .as_deref()
            .ok_or("the manifest carries no artifactType")?;
        let class = ArtifactClass::from_artifact_type(artifact_type)
            .ok_or_else(|| format!("foreign artifactType '{artifact_type}'"))?;
        match expect {
            ShapeExpectation::Class(want) if want != class => {
                return Err(format!(
                    "expected a {} artifact ({}), the registry served {}",
                    want.artifact_type(),
                    match want {
                        ArtifactClass::Payload => "payload",
                        ArtifactClass::RuntimeBundle => "runtime-bundle",
                        ArtifactClass::RegistryIndex => "registry",
                        ArtifactClass::Signature => "signature",
                        ArtifactClass::Blksum => "blksum",
                        ArtifactClass::Sbom => "sbom",
                        ArtifactClass::Provenance => "provenance",
                        ArtifactClass::Vex => "vex",
                    },
                    artifact_type,
                ));
            }
            _ => {}
        }
        if layer.media_type != class.layer_media_type() {
            return Err(format!(
                "the layer media type is '{}', not {}",
                layer.media_type,
                class.layer_media_type()
            ));
        }
        match &self.annotations.title {
            Some(title) if !title.is_empty() => {}
            _ => {
                return Err(format!(
                    "the required {ANNOTATION_TITLE} annotation is missing (the served file name)"
                ))
            }
        }
        if let Some(kind) = AttachmentKind::from_class(class) {
            let key = kind.annotation_key();
            match kind.subject_of(&self.annotations) {
                Some(value) if !value.is_empty() => {
                    if let Some(subject) = &self.subject {
                        if !subject.digest.eq_ignore_ascii_case(value) {
                            return Err(format!(
                                "the subject descriptor digest '{}' disagrees with {key} '{value}'",
                                subject.digest
                            ));
                        }
                    }
                }
                _ => {
                    return Err(format!(
                        "the required {key} annotation is missing (the attachment subject digest)"
                    ))
                }
            }
        }
        Ok(layer)
    }

    /// The publish half of the §3 model (spec 38 §7): render the manifest
    /// bytes for one artifact — the empty config, EXACTLY ONE layer (the
    /// descriptor names the file's raw bytes; its digest IS the sha256),
    /// and the L3-mirror annotations. The render is DETERMINISTIC (fixed
    /// field order, canonical spacing): the same inputs produce the same
    /// bytes on every machine, so the manifest digest is the write-once
    /// comparison key of the publish flow. The title annotation is the
    /// shape law's one REQUIRED field — an absent or empty one is the
    /// same refusal the read side names.
    pub fn render(
        class: ArtifactClass,
        layer: &Descriptor,
        annotations: &Annotations,
    ) -> Result<Vec<u8>, String> {
        Self::render_with_subject(class, layer, annotations, None)
    }

    /// [`Manifest::render`] with the OCI v1.1 `subject` descriptor (the
    /// referrers API form). The subject is emitted between `layers` and
    /// `annotations`; byte-for-byte the old render when `None`.
    pub fn render_with_subject(
        class: ArtifactClass,
        layer: &Descriptor,
        annotations: &Annotations,
        subject: Option<&Descriptor>,
    ) -> Result<Vec<u8>, String> {
        let title = annotations
            .title
            .as_deref()
            .filter(|t| !t.is_empty())
            .ok_or_else(|| {
                format!(
                    "the required {ANNOTATION_TITLE} annotation is missing (the served file name)"
                )
            })?;
        let mut out = format!(
            "{{\"schemaVersion\":2,\"mediaType\":\"{MANIFEST_MT}\",\"artifactType\":\"{}\",\"config\":{{\"mediaType\":\"{EMPTY_CONFIG_MT}\",\"digest\":\"{EMPTY_CONFIG_DIGEST}\",\"size\":2}},\"layers\":[{{\"mediaType\":\"{}\",\"digest\":\"{}\",\"size\":{}}}]",
            class.artifact_type(),
            tebako_json::escape(&layer.media_type),
            tebako_json::escape(&layer.digest),
            layer.size,
        );
        if let Some(subject) = subject {
            out.push_str(&format!(
                ",\"subject\":{{\"mediaType\":\"{}\",\"digest\":\"{}\",\"size\":{}}}",
                tebako_json::escape(&subject.media_type),
                tebako_json::escape(&subject.digest),
                subject.size,
            ));
        }
        out.push_str(&format!(
            ",\"annotations\":{{\"{ANNOTATION_TITLE}\":\"{}\"",
            tebako_json::escape(title),
        ));
        for (key, value) in [
            (ANNOTATION_NAME, &annotations.name),
            (ANNOTATION_VERSION, &annotations.version),
            (ANNOTATION_KIND, &annotations.kind),
            (ANNOTATION_TRIPLET, &annotations.triplet),
            (ANNOTATION_ENTRYPOINTS, &annotations.entrypoints),
            (
                ANNOTATION_RUNTIME_REQUIREMENT,
                &annotations.runtime_requirement,
            ),
            (ANNOTATION_RUNTIME_SHARD, &annotations.runtime_shard),
            (ANNOTATION_SIGNATURE_KEYID, &annotations.signature_keyid),
            (ANNOTATION_SIGNATURE_SUBJECT, &annotations.signature_subject),
            (ANNOTATION_BLKSUM_SUBJECT, &annotations.blksum_subject),
            (ANNOTATION_SBOM_SUBJECT, &annotations.sbom_subject),
            (
                ANNOTATION_PROVENANCE_SUBJECT,
                &annotations.provenance_subject,
            ),
            (ANNOTATION_VEX_SUBJECT, &annotations.vex_subject),
        ] {
            if let Some(value) = value {
                out.push_str(&format!(",\"{key}\":\"{}\"", tebako_json::escape(value)));
            }
        }
        out.push_str("}}");
        Ok(out.into_bytes())
    }
}

/// The additive attachment classes (spec 38 §3/§13) — mirror artifacts
/// attached to a payload/runtime manifest digest. They never replace the
/// sibling signature verification path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentKind {
    Sbom,
    Provenance,
    Vex,
}

impl AttachmentKind {
    pub fn all() -> [AttachmentKind; 3] {
        [
            AttachmentKind::Sbom,
            AttachmentKind::Provenance,
            AttachmentKind::Vex,
        ]
    }

    pub fn class(self) -> ArtifactClass {
        match self {
            AttachmentKind::Sbom => ArtifactClass::Sbom,
            AttachmentKind::Provenance => ArtifactClass::Provenance,
            AttachmentKind::Vex => ArtifactClass::Vex,
        }
    }

    pub fn from_class(class: ArtifactClass) -> Option<AttachmentKind> {
        match class {
            ArtifactClass::Sbom => Some(AttachmentKind::Sbom),
            ArtifactClass::Provenance => Some(AttachmentKind::Provenance),
            ArtifactClass::Vex => Some(AttachmentKind::Vex),
            _ => None,
        }
    }

    /// The sibling-tag suffix under `sha256-<subject manifest hex>.<suffix>`.
    pub fn tag_suffix(self) -> &'static str {
        match self {
            AttachmentKind::Sbom => "sbom.cdx.json",
            AttachmentKind::Provenance => "provenance.intoto.json",
            AttachmentKind::Vex => "vex.json",
        }
    }

    /// The annotation key carrying the subject manifest digest.
    pub fn annotation_key(self) -> &'static str {
        match self {
            AttachmentKind::Sbom => ANNOTATION_SBOM_SUBJECT,
            AttachmentKind::Provenance => ANNOTATION_PROVENANCE_SUBJECT,
            AttachmentKind::Vex => ANNOTATION_VEX_SUBJECT,
        }
    }

    /// The subject digest annotation value for this kind, if present.
    pub fn subject_of(self, annotations: &Annotations) -> Option<&str> {
        match self {
            AttachmentKind::Sbom => annotations.sbom_subject.as_deref(),
            AttachmentKind::Provenance => annotations.provenance_subject.as_deref(),
            AttachmentKind::Vex => annotations.vex_subject.as_deref(),
        }
    }
}

/// The sibling digest-tag for one attachment mirror:
/// `sha256-<subject manifest hex>.<suffix>` — keyed by the SUBJECT
/// MANIFEST digest (never a payload tag), deterministic and independent
/// of whether the registry supports the Referrers API.
pub fn attachment_tag(subject_manifest_sha256: &str, kind: AttachmentKind) -> String {
    format!("sha256-{subject_manifest_sha256}.{}", kind.tag_suffix())
}

pub fn sbom_tag(subject_manifest_sha256: &str) -> String {
    attachment_tag(subject_manifest_sha256, AttachmentKind::Sbom)
}

pub fn provenance_tag(subject_manifest_sha256: &str) -> String {
    attachment_tag(subject_manifest_sha256, AttachmentKind::Provenance)
}

pub fn vex_tag(subject_manifest_sha256: &str) -> String {
    attachment_tag(subject_manifest_sha256, AttachmentKind::Vex)
}

/// One descriptor row from the OCI v1.1 Referrers API response index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferrerDescriptor {
    pub media_type: String,
    pub digest: String,
    pub size: u64,
    pub artifact_type: Option<String>,
    pub annotations: std::collections::BTreeMap<String, String>,
}

/// The OCI v1.1 Referrers API response (an image index).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferrersIndex {
    pub manifests: Vec<ReferrerDescriptor>,
}

impl ReferrersIndex {
    pub fn parse(bytes: &[u8]) -> Result<ReferrersIndex, String> {
        let text =
            std::str::from_utf8(bytes).map_err(|e| format!("{e} decoding referrers index"))?;
        let doc = json_parse(text).map_err(|e| format!("invalid referrers index JSON: {e}"))?;
        match jstr(&doc, "mediaType") {
            Some(mt) if mt != REFERRERS_INDEX_MT => {
                return Err(format!(
                    "referrers index mediaType is {mt}, not {REFERRERS_INDEX_MT}"
                ));
            }
            _ => {}
        }
        let manifests = match doc.find("manifests") {
            Some(JsonValue::Array(items)) => {
                let mut out = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    let d = descriptor(item, &format!("referrer {i}"))?;
                    let artifact_type = jstr(item, "artifactType").map(str::to_string);
                    let mut annotations = std::collections::BTreeMap::new();
                    if let Some(JsonValue::Object(entries)) = item.find("annotations") {
                        for (k, v) in entries {
                            if let Some(v) = v.as_string() {
                                annotations.insert(k.clone(), v.to_string());
                            }
                        }
                    }
                    out.push(ReferrerDescriptor {
                        media_type: d.media_type,
                        digest: d.digest,
                        size: d.size,
                        artifact_type,
                        annotations,
                    });
                }
                out
            }
            _ => return Err("the referrers index carries no manifests array".to_string()),
        };
        Ok(ReferrersIndex { manifests })
    }
}

// ---------------------------------------------------------------------
// Tag derivation (spec 38 §3 — the locked rules, this module their
// single code owner)
// ---------------------------------------------------------------------

/// The payload tag's version base (spec 38 §3's serial rule,
/// tebako#1114): a serial-carrying release tag — exactly
/// `<version>-<serial>`, the serial one or more ASCII digits, the
/// registry's serial-rebuild spelling (the row version stays bare, the
/// git tag carries the serial) — bases the payload tag on the TAG, so a
/// repair publish never collides with the already-published
/// bare-version tag. Any other release-tag shape keeps the bare
/// version — byte-for-byte the pre-amendment rule; a tag merely ending
/// in digits (`nightly-2026`, `v1.2.3-2`) is not a serial.
///
/// The multi-line arm (spec 38 §3's amendment, the 1.19.1-2
/// OciTagConflict): a multi-line payload's flavor line carries the
/// version `<base>-<flavor>` (e.g. `1.19.1-ruby3.3`) while the re-press
/// rides the RELEASE's shared serial tag `<base>-<serial>`
/// (`1.19.1-2`) — the serial belongs to the release, shared across
/// lines. The exact rule above can't match (the tag doesn't start with
/// the flavor version), and the bare fallback collides with the line's
/// already-published tag. The payload tag's base is then the
/// line-aware `<version>-<serial>` (`1.19.1-ruby3.3-2`), so the flavor
/// line's tags carry the serial exactly as the default line's do. The
/// match is precise: the tag is `<base>-<digits>` AND the version is
/// `<base>-<nonempty-flavor>`; a version equal to the base (no flavor)
/// or a tag whose serial carries a further suffix never matches.
pub fn payload_tag_base<'a>(version: &'a str, release_tag: &'a str) -> Cow<'a, str> {
    if let Some(serial) = release_tag
        .strip_prefix(version)
        .and_then(|rest| rest.strip_prefix('-'))
    {
        if !serial.is_empty() && serial.bytes().all(|b| b.is_ascii_digit()) {
            return Cow::Borrowed(release_tag);
        }
    }
    if let Some(dash) = release_tag.rfind('-') {
        let (base, serial) = release_tag.split_at(dash);
        let serial = &serial[1..];
        if !serial.is_empty()
            && serial.bytes().all(|b| b.is_ascii_digit())
            && version.len() > base.len()
            && version.starts_with(base)
            && version.as_bytes()[base.len()] == b'-'
        {
            return Cow::Owned(format!("{version}-{serial}"));
        }
    }
    Cow::Borrowed(version)
}

/// The payload tag: `<version>` for universal, `<version>-<triplet>`
/// per triplet.
pub fn payload_tag(version: &str, triplet: Option<&str>) -> String {
    match triplet {
        Some(t) => format!("{version}-{t}"),
        None => version.to_string(),
    }
}

/// The signature tag: `sha256-<64 hex of the SIGNED BLOB's digest>.asc`
/// — keyed by the signed bytes, derived deterministically from the
/// layer descriptor the fetcher already holds. No listing, no guessing.
pub fn signature_tag(signed_blob_sha256: &str) -> String {
    format!("sha256-{signed_blob_sha256}.asc")
}

/// The PQC arm's sidecar tag: `sha256-<64 hex>.pqc.asc` — the same
/// sibling digest-tag rule as the classical signature's, for the hybrid
/// form's `<artifact>.pqc.asc` (spec 09 §5b), derived from the signed
/// blob's digest.
pub fn pqc_signature_tag(signed_blob_sha256: &str) -> String {
    format!("sha256-{signed_blob_sha256}.pqc.asc")
}

/// The blksum sidecar tag: `sha256-<64 hex of the IMAGE blob's
/// digest>.blksum.json` — the same sibling digest-tag rule as the
/// signature's (spec 38 §3, spec 39 §8), derived from the image's
/// layer descriptor the fetcher already holds. The sidecar artifact's
/// own layer digest IS the blksum document's sha256 — the seed
/// descriptor's `blksum_sha256` pin binds it with no second file.
pub fn blksum_tag(image_blob_sha256: &str) -> String {
    format!("sha256-{image_blob_sha256}.blksum.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The canonical constant IS the sha256 of the two bytes `{}` —
    /// pinned against the hasher so a spec-example erratum can never
    /// ride in again (real registries hash the config blob themselves).
    #[test]
    fn the_empty_config_digest_hashes_the_canonical_bytes() {
        use sha2::Digest as _;
        assert_eq!(
            EMPTY_CONFIG_DIGEST,
            format!("sha256:{:x}", sha2::Sha256::digest(b"{}"))
        );
    }

    fn manifest_json(artifact_type: &str, layer_mt: &str, title: Option<&str>) -> String {
        let title = title
            .map(|t| format!(r#", "annotations": {{"{ANNOTATION_TITLE}": "{t}"}}"#))
            .unwrap_or_default();
        format!(
            r#"{{"schemaVersion": 2, "mediaType": "{MANIFEST_MT}",
  "artifactType": "{artifact_type}",
  "config": {{"mediaType": "{EMPTY_CONFIG_MT}", "digest": "{EMPTY_CONFIG_DIGEST}", "size": 2}},
  "layers": [{{"mediaType": "{layer_mt}", "digest": "sha256:{}" , "size": 7}}]{title}}}"#,
            "a".repeat(64)
        )
    }

    #[test]
    fn a_well_formed_manifest_parses_and_validates() {
        let m = Manifest::parse(
            manifest_json(
                ArtifactClass::Payload.artifact_type(),
                ArtifactClass::Payload.layer_media_type(),
                Some("tool-1.0.tfs"),
            )
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(m.layers.len(), 1);
        assert_eq!(m.annotations.title.as_deref(), Some("tool-1.0.tfs"));
        let layer = m
            .validate_shape(ShapeExpectation::Class(ArtifactClass::Payload))
            .unwrap();
        assert_eq!(layer.digest_hex(), Some("a".repeat(64).as_str()));
    }

    #[test]
    fn every_shape_violation_is_named() {
        let payload_mt = ArtifactClass::Payload.artifact_type();
        let layer_mt = ArtifactClass::Payload.layer_media_type();
        for (json, needle) in [
            // two layers
            (
                manifest_json(payload_mt, layer_mt, Some("x.tfs")).replacen(
                    "}]",
                    &format!(
                        "}}, {{\"mediaType\": \"{layer_mt}\", \"digest\": \"sha256:{}\", \"size\": 1}}]",
                        "b".repeat(64)
                    ),
                    1,
                ),
                "exactly one layer",
            ),
            // foreign artifactType
            (
                manifest_json("application/vnd.foreign.thing", layer_mt, Some("x.tfs")),
                "foreign artifactType",
            ),
            // the layer media type disagrees with the class
            (
                manifest_json(payload_mt, "application/octet-stream", Some("x.tfs")),
                "layer media type",
            ),
            // the required title annotation is absent
            (manifest_json(payload_mt, layer_mt, None), ANNOTATION_TITLE),
            // a non-canonical config
            (
                manifest_json(payload_mt, layer_mt, Some("x.tfs")).replace(
                    EMPTY_CONFIG_DIGEST,
                    &format!("sha256:{}", "c".repeat(64)),
                ),
                "empty config",
            ),
        ] {
            let m = Manifest::parse(json.as_bytes()).unwrap();
            let err = m
                .validate_shape(ShapeExpectation::AnyTebako)
                .unwrap_err();
            assert!(err.contains(needle), "expected '{needle}' in: {err}");
        }
        // the class expectation refuses a mismatched artifact
        let m = Manifest::parse(
            manifest_json(
                ArtifactClass::RegistryIndex.artifact_type(),
                ArtifactClass::RegistryIndex.layer_media_type(),
                Some("tpkg-registry.yaml"),
            )
            .as_bytes(),
        )
        .unwrap();
        m.validate_shape(ShapeExpectation::Class(ArtifactClass::RegistryIndex))
            .unwrap();
        let err = m
            .validate_shape(ShapeExpectation::Class(ArtifactClass::Payload))
            .unwrap_err();
        assert!(err.contains("(payload)"), "{err}");
    }

    #[test]
    fn the_annotation_map_reads_the_l3_mirror() {
        let json = format!(
            r#"{{"mediaType": "{MANIFEST_MT}", "artifactType": "{}",
  "config": {{"mediaType": "{EMPTY_CONFIG_MT}", "digest": "{EMPTY_CONFIG_DIGEST}", "size": 2}},
  "layers": [{{"mediaType": "{}", "digest": "sha256:{}", "size": 7}}],
  "annotations": {{
    "{ANNOTATION_TITLE}": "metanorma-1.2.3-linux-gnu-x86_64.tfs",
    "{ANNOTATION_NAME}": "metanorma",
    "{ANNOTATION_VERSION}": "1.2.3",
    "{ANNOTATION_KIND}": "app",
    "{ANNOTATION_TRIPLET}": "x86_64-linux-gnu",
    "{ANNOTATION_ENTRYPOINTS}": "metanorma,mn2pdf",
    "{ANNOTATION_RUNTIME_REQUIREMENT}": "{{\"engine\":\"ruby\",\"constraint\":\">= 3.3\"}}",
    "unrelated.annotation": "ignored"
  }}}}"#,
            ArtifactClass::Payload.artifact_type(),
            ArtifactClass::Payload.layer_media_type(),
            "a".repeat(64)
        );
        let m = Manifest::parse(json.as_bytes()).unwrap();
        let a = &m.annotations;
        assert_eq!(a.name.as_deref(), Some("metanorma"));
        assert_eq!(a.version.as_deref(), Some("1.2.3"));
        assert_eq!(a.kind.as_deref(), Some("app"));
        assert_eq!(a.triplet.as_deref(), Some("x86_64-linux-gnu"));
        assert_eq!(a.entrypoints.as_deref(), Some("metanorma,mn2pdf"));
        assert_eq!(
            a.runtime_requirement.as_deref(),
            Some("{\"engine\":\"ruby\",\"constraint\":\">= 3.3\"}")
        );
        assert!(a.runtime_shard.is_none());
        m.validate_shape(ShapeExpectation::Class(ArtifactClass::Payload))
            .unwrap();
    }

    #[test]
    fn the_render_round_trips_through_parse_and_the_shape_law() {
        let layer = Descriptor {
            media_type: ArtifactClass::Payload.layer_media_type().to_string(),
            digest: format!("sha256:{}", "d".repeat(64)),
            size: 42,
        };
        let annotations = Annotations {
            title: Some("metanorma-1.2.3-linux-gnu-x86_64.tfs".to_string()),
            name: Some("metanorma".to_string()),
            version: Some("1.2.3".to_string()),
            kind: Some("app".to_string()),
            triplet: Some("x86_64-linux-gnu".to_string()),
            entrypoints: Some("metanorma,mn2pdf".to_string()),
            runtime_requirement: Some(
                "{\"engine\":\"ruby\",\"constraint\":\">= 3.3\"}".to_string(),
            ),
            ..Annotations::default()
        };
        let bytes = Manifest::render(ArtifactClass::Payload, &layer, &annotations).unwrap();
        let parsed = Manifest::parse(&bytes).unwrap();
        assert_eq!(
            parsed.artifact_type.as_deref(),
            Some(ArtifactClass::Payload.artifact_type())
        );
        assert_eq!(parsed.config.media_type, EMPTY_CONFIG_MT);
        assert_eq!(parsed.config.digest, EMPTY_CONFIG_DIGEST);
        assert_eq!(parsed.layers, vec![layer.clone()]);
        assert_eq!(parsed.annotations, annotations);
        let validated = parsed
            .validate_shape(ShapeExpectation::Class(ArtifactClass::Payload))
            .unwrap();
        assert_eq!(validated, &layer);
        // determinism: the same inputs render the same bytes
        assert_eq!(
            Manifest::render(ArtifactClass::Payload, &layer, &annotations).unwrap(),
            bytes
        );
        // the title is the shape law's one required annotation
        let bare = Annotations {
            title: None,
            ..annotations.clone()
        };
        let err = Manifest::render(ArtifactClass::Payload, &layer, &bare).unwrap_err();
        assert!(err.contains(ANNOTATION_TITLE), "{err}");
    }

    #[test]
    fn the_render_carries_the_signature_annotations() {
        let layer = Descriptor {
            media_type: ArtifactClass::Signature.layer_media_type().to_string(),
            digest: format!("sha256:{}", "e".repeat(64)),
            size: 7,
        };
        let annotations = Annotations {
            title: Some("tool-1.0.tfs.asc".to_string()),
            signature_keyid: Some("0123456789abcdef".to_string()),
            signature_subject: Some(format!("sha256:{}", "d".repeat(64))),
            ..Annotations::default()
        };
        let bytes = Manifest::render(ArtifactClass::Signature, &layer, &annotations).unwrap();
        let parsed = Manifest::parse(&bytes).unwrap();
        parsed
            .validate_shape(ShapeExpectation::Class(ArtifactClass::Signature))
            .unwrap();
        assert_eq!(
            parsed.annotations.signature_keyid.as_deref(),
            Some("0123456789abcdef")
        );
        assert_eq!(
            parsed.annotations.signature_subject.as_deref(),
            Some(format!("sha256:{}", "d".repeat(64)).as_str())
        );
    }

    #[test]
    fn tag_derivation_is_the_locked_rule() {
        assert_eq!(payload_tag("1.2.3", None), "1.2.3");
        assert_eq!(
            payload_tag("1.2.3", Some("linux-gnu-x86_64")),
            "1.2.3-linux-gnu-x86_64"
        );
        assert_eq!(
            signature_tag(&"e".repeat(64)),
            format!("sha256-{}.asc", "e".repeat(64))
        );
        assert_eq!(
            blksum_tag(&"f".repeat(64)),
            format!("sha256-{}.blksum.json", "f".repeat(64))
        );
    }

    /// spec 38 §3's serial rule (tebako#1114): the payload tag's
    /// version base is the release TAG exactly when it is
    /// `<version>-<serial>` (digits); every other shape keeps the bare
    /// version — the pre-amendment rule byte-for-byte.
    #[test]
    fn payload_tag_base_is_the_serial_rule() {
        // the serial-carrying tag bases the derivation on the tag
        assert_eq!(
            payload_tag_base("1.18.7.pre.20261121", "1.18.7.pre.20261121-2"),
            "1.18.7.pre.20261121-2"
        );
        assert_eq!(payload_tag_base("1.2.3", "1.2.3-2"), "1.2.3-2");
        // leading zeros are digits — the feedstock's spelling rides verbatim
        assert_eq!(payload_tag_base("1.2.3", "1.2.3-02"), "1.2.3-02");
        // the composed derivation (universal + per-triplet)
        let base = payload_tag_base("1.18.7.pre.20261121", "1.18.7.pre.20261121-2");
        assert_eq!(payload_tag(&base, None), "1.18.7.pre.20261121-2");
        assert_eq!(
            payload_tag(&base, Some("aarch64-macos")),
            "1.18.7.pre.20261121-2-aarch64-macos"
        );

        // every other shape keeps the bare version
        for (version, tag) in [
            ("1.2.3", "1.2.3"),        // the bare tag: today's default
            ("1.2.3", "1.2.3-"),       // an empty serial is not a serial
            ("1.2.3", "1.2.3-2a"),     // a non-numeric serial
            ("1.2.3", "1.2.3-2-3"),    // a serial carries no further suffix
            ("1.2.3", "v1.2.3-2"),     // a v-prefix is not the serial shape
            ("1.2.3", "nightly-2026"), // a foreign tag, digits or not
            ("1.2", "1.2.3-2"),        // not this version's tag at all
        ] {
            assert_eq!(
                payload_tag_base(version, tag),
                version,
                "{version} / {tag}: the bare base"
            );
        }
    }

    /// The multi-line arm (spec 38 §3's amendment, the 1.19.1-2
    /// OciTagConflict): a flavor line's version is `<base>-<flavor>` and
    /// the re-press rides the release's shared serial tag
    /// `<base>-<serial>` — the payload tag's base is the line-aware
    /// `<version>-<serial>`, never the colliding bare flavor.
    #[test]
    fn payload_tag_base_carries_the_serial_into_a_flavor_line() {
        // The reported collision: version 1.19.1-ruby3.3 riding the shared
        // serial tag 1.19.1-2 must base on 1.19.1-ruby3.3-2, not the bare
        // flavor (which collided with the already-published -1 publish).
        assert_eq!(
            payload_tag_base("1.19.1-ruby3.3", "1.19.1-2"),
            "1.19.1-ruby3.3-2"
        );
        let base = payload_tag_base("1.19.1-ruby3.3", "1.19.1-2");
        assert_eq!(
            payload_tag(&base, Some("aarch64-macos")),
            "1.19.1-ruby3.3-2-aarch64-macos"
        );
        assert_eq!(payload_tag(&base, None), "1.19.1-ruby3.3-2");

        // The default line (no flavor suffix) keeps the exact rule.
        assert_eq!(payload_tag_base("1.19.1", "1.19.1-2"), "1.19.1-2");

        // Never a false positive:
        for (version, tag) in [
            ("1.19.1", "1.19.2-3"),          // the base differs — not this line's serial
            ("1.19.1", "nightly-2026"),      // foreign tag; version has no flavor either
            ("1.19.1-ruby3.3", "1.19.1"),    // the bare tag carries no serial
            ("1.19.1-ruby3.3", "1.19.1-2a"), // a non-numeric serial
            ("1.19.1-ruby3.3", "1.19.1-"),   // an empty serial
        ] {
            assert_eq!(
                payload_tag_base(version, tag),
                version,
                "{version} / {tag}: the bare base"
            );
        }
    }

    #[test]
    fn attachment_classes_render_with_subject_and_validate() {
        let subject_digest = format!("sha256:{}", "a".repeat(64));
        let subject = Descriptor {
            media_type: MANIFEST_MT.to_string(),
            digest: subject_digest.clone(),
            size: 512,
        };
        for kind in AttachmentKind::all() {
            let layer = Descriptor {
                media_type: kind.class().layer_media_type().to_string(),
                digest: format!("sha256:{}", "c".repeat(64)),
                size: 17,
            };
            let mut annotations = Annotations {
                title: Some(format!("app-1.0.tfs.{}", kind.tag_suffix())),
                name: Some("app".to_string()),
                version: Some("1.0".to_string()),
                kind: Some("app".to_string()),
                triplet: Some("universal".to_string()),
                ..Annotations::default()
            };
            match kind {
                AttachmentKind::Sbom => annotations.sbom_subject = Some(subject_digest.clone()),
                AttachmentKind::Provenance => {
                    annotations.provenance_subject = Some(subject_digest.clone())
                }
                AttachmentKind::Vex => annotations.vex_subject = Some(subject_digest.clone()),
            }
            let bytes =
                Manifest::render_with_subject(kind.class(), &layer, &annotations, Some(&subject))
                    .unwrap();
            let parsed = Manifest::parse(&bytes).unwrap();
            assert_eq!(parsed.subject, Some(subject.clone()));
            assert_eq!(parsed.annotations, annotations);
            parsed
                .validate_shape(ShapeExpectation::Class(kind.class()))
                .unwrap();
            assert_eq!(
                parsed.validate_shape(ShapeExpectation::AnyTebako).unwrap(),
                &layer
            );
            // the tag derivation is keyed by the subject manifest digest
            assert_eq!(
                attachment_tag(&"a".repeat(64), kind),
                format!("sha256-{}.{}", "a".repeat(64), kind.tag_suffix())
            );
            // a missing subject annotation is the named malformed class
            let mut bare = annotations.clone();
            match kind {
                AttachmentKind::Sbom => bare.sbom_subject = None,
                AttachmentKind::Provenance => bare.provenance_subject = None,
                AttachmentKind::Vex => bare.vex_subject = None,
            }
            let bytes = Manifest::render_with_subject(kind.class(), &layer, &bare, None).unwrap();
            let parsed = Manifest::parse(&bytes).unwrap();
            let err = parsed
                .validate_shape(ShapeExpectation::Class(kind.class()))
                .unwrap_err();
            assert!(err.contains(kind.annotation_key()), "{err}");
            // a subject descriptor disagreeing with the annotation is malformed
            let wrong = Descriptor {
                media_type: MANIFEST_MT.to_string(),
                digest: format!("sha256:{}", "b".repeat(64)),
                size: 512,
            };
            let bytes =
                Manifest::render_with_subject(kind.class(), &layer, &annotations, Some(&wrong))
                    .unwrap();
            let parsed = Manifest::parse(&bytes).unwrap();
            let err = parsed
                .validate_shape(ShapeExpectation::Class(kind.class()))
                .unwrap_err();
            assert!(err.contains("disagrees"), "{err}");
        }
    }

    #[test]
    fn the_referrers_index_parses_descriptors_and_annotations() {
        let body = format!(
            r#"{{"schemaVersion": 2, "mediaType": "{REFERRERS_INDEX_MT}",
  "manifests": [
    {{"mediaType": "{MANIFEST_MT}", "digest": "sha256:{}", "size": 99,
      "artifactType": "application/vnd.cyclonedx+json",
      "annotations": {{"org.opencontainers.image.title": "app.sbom.cdx.json", "{ANNOTATION_SBOM_SUBJECT}": "sha256:{}"}}}},
    {{"mediaType": "{MANIFEST_MT}", "digest": "sha256:{}", "size": 42,
      "artifactType": "application/vnd.in-toto+json"}}
  ]}}"#,
            "d".repeat(64),
            "e".repeat(64),
            "f".repeat(64)
        );
        let index = ReferrersIndex::parse(body.as_bytes()).unwrap();
        assert_eq!(index.manifests.len(), 2);
        assert_eq!(
            index.manifests[0].artifact_type.as_deref(),
            Some("application/vnd.cyclonedx+json")
        );
        assert_eq!(
            index.manifests[0]
                .annotations
                .get(ANNOTATION_SBOM_SUBJECT)
                .map(String::as_str),
            Some("sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee")
        );
        assert!(index.manifests[1].annotations.is_empty());
    }

    #[test]
    fn the_blksum_class_round_trips_the_shape_law_and_the_subject() {
        let layer = Descriptor {
            media_type: ArtifactClass::Blksum.layer_media_type().to_string(),
            digest: format!("sha256:{}", "b".repeat(64)),
            size: 123,
        };
        let annotations = Annotations {
            title: Some(format!("sha256-{}.blksum.json", "a".repeat(64))),
            blksum_subject: Some(format!("sha256:{}", "a".repeat(64))),
            ..Annotations::default()
        };
        let bytes = Manifest::render(ArtifactClass::Blksum, &layer, &annotations).unwrap();
        let parsed = Manifest::parse(&bytes).unwrap();
        assert_eq!(
            parsed.artifact_type.as_deref(),
            Some(ArtifactClass::Blksum.artifact_type())
        );
        let validated = parsed
            .validate_shape(ShapeExpectation::Class(ArtifactClass::Blksum))
            .unwrap();
        assert_eq!(validated, &layer);
        assert_eq!(
            parsed.annotations.blksum_subject.as_deref(),
            Some(format!("sha256:{}", "a".repeat(64)).as_str())
        );
        // AnyTebako recognizes the fifth class; a class mismatch names it.
        parsed.validate_shape(ShapeExpectation::AnyTebako).unwrap();
        let err = parsed
            .validate_shape(ShapeExpectation::Class(ArtifactClass::Payload))
            .unwrap_err();
        assert!(err.contains("(payload)"), "{err}");
    }
}
