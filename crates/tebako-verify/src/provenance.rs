//! in-toto Statement v1 + SLSA Provenance v1.1 — the tebako attestation
//! grammar (spec 53 §1): the one owner of the emitted statement shape and
//! of the offline verification of a statement.
//!
//! The publish statement (`tebako publish` → `provenance.intoto.json`),
//! the compliance bundle's synthesized provenance and the standalone
//! `tebako-verify provenance <file>` all read THIS module: an emitter and
//! a verifier that disagreed on a field name would defeat the point of
//! an attestation, so there is exactly one grammar here.
//!
//! Shape (in-toto Statement v1, SLSA Provenance v1.1 predicate):
//!
//! ```json
//! {
//!   "_type": "https://in-toto.io/Statement/v1",
//!   "subject": [{"name": "<asset>", "digest": {"sha256": "<hex>"}}],
//!   "predicateType": "https://slsa.dev/provenance/v1.1",
//!   "predicate": {
//!     "buildDefinition": {
//!       "buildType": "https://tebako.org/attestations/publish/v1",
//!       "externalParameters": { … },
//!       "resolvedDependencies": [ ResourceDescriptor … ]
//!     },
//!     "runDetails": {
//!       "builder": {"id": "https://tebako.org/builder/tebako-publish/v1",
//!                   "version": {"tebako": "<ver>"}},
//!       "metadata": {"invocationId": "<id>", "startedOn": "…", "finishedOn": "…"}
//!     }
//!   }
//! }
//! ```
//!
//! The verifier is strict (fail closed, named codes): a statement whose
//! `_type` is not the in-toto v1 spelling, whose `predicateType` is not
//! SLSA provenance v1.1 (or the legacy v1 line this tool emitted before
//! spec 53), whose subject carries no valid digest, or whose SLSA
//! required fields are absent is a named refusal (65). An artifact that
//! does not match a subject digest is a digest mismatch (70); an artifact
//! the statement does not cover at all is an evidence finding (83).

use std::path::{Path, PathBuf};

use tebako_json::Value;

use crate::error::{VerifyError, EX_EVIDENCE, EX_IO, EX_MANIFEST, EX_SHA};

/// The in-toto Statement v1 `_type` — the one spelling every consumer
/// keys on (in-toto attestation spec §Statement).
pub const STATEMENT_TYPE: &str = "https://in-toto.io/Statement/v1";
/// The SLSA Provenance v1.1 `predicateType` this tool emits.
pub const PREDICATE_TYPE: &str = "https://slsa.dev/provenance/v1.1";
/// The SLSA Provenance v1.0 `predicateType` — the line tebako emitted
/// before spec 53; still accepted on input (a released statement is
/// never invalidated by a later emitter), never emitted.
pub const PREDICATE_TYPE_V1: &str = "https://slsa.dev/provenance/v1";
/// The tebako publish build type — the predicate's contract name. A
/// consumer that knows this URI knows exactly which externalParameters
/// the statement carries.
pub const PUBLISH_BUILD_TYPE: &str = "https://tebako.org/attestations/publish/v1";
/// The builder id (SLSA `runDetails.builder.id`): the tebako publish
/// verb's contract URI.
pub const BUILDER_ID: &str = "https://tebako.org/builder/tebako-publish/v1";
/// The builder `version` key carrying the emitting toolchain's version.
pub const BUILDER_VERSION_KEY: &str = "tebako";

fn s(value: &str) -> Value {
    Value::String(value.to_string())
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

/// Everything a statement binds. The subjects are the released bytes
/// (payload images, standalones, blksum sidecars — the exact upload
/// set); the external parameters carry the resolution context (the
/// release ref, the registry row's anchor, and the publisher-declared
/// source/recipe pins).
#[derive(Debug, Clone, Default)]
pub struct ProvenanceInput {
    /// The payload's name (`--name`).
    pub name: String,
    /// The published version.
    pub version: String,
    /// The release ref the registry records (`tfs:github:<o>/<r>:<tag>`).
    pub release: String,
    /// The publisher-declared source pin (`--source <org/repo@ref>`).
    pub source: Option<String>,
    /// The publisher-declared recipe pin (`--recipe <ref>`).
    pub recipe: Option<String>,
    /// The registry file the row landed in, and its bytes' sha256 —
    /// the row anchor. `None` for a `--registry-out -` publish (the
    /// registry went to stdout; there is no file to anchor).
    pub registry: Option<(String, String)>,
    /// `(asset name, sha256)` per released byte string, upload order.
    pub subjects: Vec<(String, String)>,
    /// The build's finished timestamp (RFC 3339 UTC) — the metadata
    /// clock. `None` omits `runDetails.metadata`'s timestamps (the
    /// invocationId is always present and content-derived).
    pub timestamp: Option<String>,
}

impl ProvenanceInput {
    /// The subjects are the statement's whole point: an empty subject
    /// set is an authoring error, never an emitted statement.
    pub fn check(&self) -> Result<(), VerifyError> {
        if self.subjects.is_empty() {
            return Err(VerifyError::new(
                format!(
                    "provenance for {} {} has no subjects — a statement over nothing proves nothing",
                    self.name, self.version
                ),
                EX_MANIFEST,
            ));
        }
        Ok(())
    }

    /// The invocation id: a deterministic name-based identity over the
    /// statement's own inputs (name, version, release) — two renders of
    /// one publish carry one invocationId, so re-emitting a statement is
    /// byte-identical (the determinism law, spec 15 §8).
    pub fn invocation_id(&self) -> String {
        let mut seed = String::new();
        seed.push_str("tebako-invocation\n");
        seed.push_str(&self.name);
        seed.push('\n');
        seed.push_str(&self.version);
        seed.push('\n');
        seed.push_str(&self.release);
        seed.push('\n');
        let digest = crate::evidence::sha256_hex(seed.as_bytes());
        format!("tebako-{}", &digest[..32])
    }
}

fn subject_value(name: &str, sha256: &str) -> Value {
    obj(vec![
        ("name", s(name)),
        ("digest", obj(vec![("sha256", s(sha256))])),
    ])
}

/// The statement as a JSON value. Key order is fixed (tebako-json
/// objects render in insertion order) so two renders of one input are
/// byte-identical — the signed bytes are the rendered bytes, and a
/// verifier re-renders nothing.
pub fn statement(input: &ProvenanceInput) -> Result<Value, VerifyError> {
    input.check()?;
    let subjects = Value::Array(
        input
            .subjects
            .iter()
            .map(|(name, sha)| subject_value(name, sha))
            .collect(),
    );
    let mut external = vec![
        ("name".to_string(), s(&input.name)),
        ("version".to_string(), s(&input.version)),
        ("release".to_string(), s(&input.release)),
    ];
    match &input.registry {
        Some((path, sha)) => {
            external.push(("registry".to_string(), s(path)));
            external.push(("registry_sha256".to_string(), s(sha)));
        }
        None => external.push(("registry".to_string(), Value::Null)),
    }
    if let Some(source) = &input.source {
        external.push(("source".to_string(), s(source)));
    }
    if let Some(recipe) = &input.recipe {
        external.push(("recipe".to_string(), s(recipe)));
    }

    // -- SLSA v1.1 buildDefinition.resolvedDependencies: the pins the
    //    build resolved, as ResourceDescriptors. The registry row keeps
    //    its digest; the declared pins carry their reference as `name`.
    let mut resolved: Vec<Value> = Vec::new();
    if let Some(source) = &input.source {
        resolved.push(obj(vec![("name", s(source))]));
    }
    if let Some(recipe) = &input.recipe {
        resolved.push(obj(vec![("name", s(recipe))]));
    }
    if let Some((path, sha)) = &input.registry {
        resolved.push(obj(vec![
            ("name", s(path)),
            ("digest", obj(vec![("sha256", s(sha))])),
        ]));
    }

    let mut run_details = vec![(
        "builder".to_string(),
        obj(vec![
            ("id", s(BUILDER_ID)),
            (
                "version",
                obj(vec![(BUILDER_VERSION_KEY, s(env!("CARGO_PKG_VERSION")))]),
            ),
        ]),
    )];
    let mut metadata = vec![("invocationId".to_string(), s(&input.invocation_id()))];
    if let Some(timestamp) = &input.timestamp {
        // One stamp: the publish emits the finished statement at one
        // instant (the reproducible stamp when SOURCE_DATE_EPOCH is
        // pinned). A second clock read here would make the statement
        // non-reproducible for the sake of two fields.
        metadata.push(("startedOn".to_string(), s(timestamp)));
        metadata.push(("finishedOn".to_string(), s(timestamp)));
    }
    run_details.push(("metadata".to_string(), Value::Object(metadata)));

    Ok(obj(vec![
        ("_type", s(STATEMENT_TYPE)),
        ("subject", subjects),
        ("predicateType", s(PREDICATE_TYPE)),
        (
            "predicate",
            obj(vec![
                (
                    "buildDefinition",
                    obj(vec![
                        ("buildType", s(PUBLISH_BUILD_TYPE)),
                        ("externalParameters", Value::Object(external)),
                        ("resolvedDependencies", Value::Array(resolved)),
                    ]),
                ),
                ("runDetails", Value::Object(run_details)),
            ]),
        ),
    ]))
}

/// The rendered statement bytes (the deterministic pretty form, trailing
/// newline).
pub fn render(input: &ProvenanceInput) -> Result<String, VerifyError> {
    Ok(format!("{}\n", tebako_json::to_string(&statement(input)?)))
}

// ---------------------------------------------------------------------
// Verification
// ---------------------------------------------------------------------

/// The verified statement's identity: what a consumer reads off a
/// validated statement (and what `--json` reports).
#[derive(Debug, Clone)]
pub struct ProvenanceSummary {
    /// The statement `_type` (always [`STATEMENT_TYPE`] when verified).
    pub statement_type: String,
    /// The `predicateType` as carried (v1.1, or legacy v1).
    pub predicate_type: String,
    /// The SLSA `buildType` URI.
    pub build_type: String,
    /// The SLSA `runDetails.builder.id`.
    pub builder_id: String,
    /// The builder's declared version map (`key -> value`), if any.
    pub builder_version: Vec<(String, String)>,
    /// `(subject name, digests)` per subject, in statement order.
    pub subjects: Vec<(String, Vec<(String, String)>)>,
    /// The number of `buildDefinition.resolvedDependencies` entries.
    pub resolved_dependencies: usize,
    /// `runDetails.metadata.invocationId`, when present.
    pub invocation_id: Option<String>,
    /// `runDetails.metadata.finishedOn`, when present.
    pub finished_on: Option<String>,
}

impl ProvenanceSummary {
    /// Every subject sha256 digest, lowercase hex.
    pub fn subject_sha256(&self) -> Vec<&str> {
        self.subjects
            .iter()
            .filter_map(|(_, digests)| {
                digests
                    .iter()
                    .find(|(alg, _)| alg == "sha256")
                    .map(|(_, value)| value.as_str())
            })
            .collect()
    }
}

fn err(code: i32, message: impl Into<String>) -> VerifyError {
    VerifyError::new(message, code)
}

fn required_string(v: &Value, key: &str, code: i32, ctx: &str) -> Result<String, VerifyError> {
    let value = v
        .find(key)
        .and_then(Value::as_string)
        .ok_or_else(|| err(code, format!("{ctx}: missing string field '{key}'")))?;
    if value.trim().is_empty() {
        return Err(err(code, format!("{ctx}: field '{key}' is empty")));
    }
    Ok(value)
}

fn optional_string(
    v: &Value,
    key: &str,
    code: i32,
    ctx: &str,
) -> Result<Option<String>, VerifyError> {
    match v.find(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if !value.trim().is_empty() => Ok(Some(value.clone())),
        Some(_) => Err(err(
            code,
            format!("{ctx}: field '{key}' must be a non-empty string"),
        )),
    }
}

/// The in-toto digest algorithms a subject may carry, with the hex
/// length they require. A digest of an algorithm outside this table is a
/// named refusal: the verifier never accepts a digest it cannot check.
fn digest_hex_len(alg: &str) -> Option<usize> {
    match alg {
        "sha256" => Some(64),
        "sha384" => Some(96),
        "sha512" => Some(128),
        "sha3-256" => Some(64),
        "sha3-384" => Some(96),
        "sha3-512" => Some(128),
        _ => None,
    }
}

fn validate_digest_map(
    value: &Value,
    code: i32,
    ctx: &str,
) -> Result<Vec<(String, String)>, VerifyError> {
    let Value::Object(members) = value else {
        return Err(err(code, format!("{ctx}: 'digest' must be an object")));
    };
    if members.is_empty() {
        return Err(err(code, format!("{ctx}: 'digest' carries no algorithm")));
    }
    let mut out = Vec::new();
    for (alg, value) in members {
        let Some(expected) = digest_hex_len(alg) else {
            return Err(err(
                code,
                format!("{ctx}: digest algorithm '{alg}' is not one this verifier can check"),
            ));
        };
        let text = value.as_string().ok_or_else(|| {
            err(
                code,
                format!("{ctx}: digest '{alg}' must be a lowercase hex string"),
            )
        })?;
        if text.len() != expected
            || !text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(err(
                code,
                format!("{ctx}: digest '{alg}' is not {expected} lowercase hex characters"),
            ));
        }
        out.push((alg.clone(), text));
    }
    Ok(out)
}

/// An in-toto ResourceDescriptor: at least one of `name`, `uri`,
/// `digest`; every present field must be well-formed. Returns the
/// descriptor's label (uri or name) for reporting.
fn validate_resource_descriptor(
    value: &Value,
    code: i32,
    ctx: &str,
) -> Result<String, VerifyError> {
    if !matches!(value, Value::Object(_)) {
        return Err(err(
            code,
            format!("{ctx}: a ResourceDescriptor must be an object"),
        ));
    }
    let name = optional_string(value, "name", code, ctx)?;
    let uri = optional_string(value, "uri", code, ctx)?;
    let digest = match value.find("digest") {
        None | Some(Value::Null) => None,
        Some(digest) => Some(validate_digest_map(digest, code, ctx)?),
    };
    if name.is_none() && uri.is_none() && digest.is_none() {
        return Err(err(
            code,
            format!("{ctx}: a ResourceDescriptor carries none of name, uri or digest"),
        ));
    }
    if let Some(media_type) = value.find("mediaType") {
        if media_type.as_string().is_none() {
            return Err(err(code, format!("{ctx}: mediaType must be a string")));
        }
    }
    if let Some(annotations) = value.find("annotations") {
        if !matches!(annotations, Value::Object(_)) {
            return Err(err(code, format!("{ctx}: annotations must be an object")));
        }
    }
    Ok(uri.or(name).unwrap_or_default())
}

/// Validate a statement's shape: in-toto Statement v1 carrying a SLSA
/// Provenance v1.1 (or legacy v1) predicate. Strict, fail closed.
pub fn validate(doc: &Value, code: i32, ctx: &str) -> Result<ProvenanceSummary, VerifyError> {
    let statement_type = required_string(doc, "_type", code, ctx)?;
    if statement_type != STATEMENT_TYPE {
        return Err(err(
            code,
            format!("{ctx}: _type is '{statement_type}', expected '{STATEMENT_TYPE}'"),
        ));
    }
    let predicate_type = required_string(doc, "predicateType", code, ctx)?;
    if predicate_type != PREDICATE_TYPE && predicate_type != PREDICATE_TYPE_V1 {
        return Err(err(
            code,
            format!("{ctx}: predicateType is '{predicate_type}', expected '{PREDICATE_TYPE}'"),
        ));
    }

    // -- subject[]: the in-toto Statement v1 subject set. Every subject
    //    is a ResourceDescriptor with a digest map; an empty subject set
    //    is not a statement.
    let subjects_value = doc
        .find("subject")
        .ok_or_else(|| err(code, format!("{ctx}: missing subject[]")))?;
    let Value::Array(subject_items) = subjects_value else {
        return Err(err(code, format!("{ctx}: 'subject' must be an array")));
    };
    if subject_items.is_empty() {
        return Err(err(code, format!("{ctx}: subject[] is empty")));
    }
    let mut subjects: Vec<(String, Vec<(String, String)>)> =
        Vec::with_capacity(subject_items.len());
    for (i, item) in subject_items.iter().enumerate() {
        let ictx = format!("{ctx}: subject[{i}]");
        if !matches!(item, Value::Object(_)) {
            return Err(err(code, format!("{ictx}: a subject must be an object")));
        }
        let name = required_string(item, "name", code, &ictx)?;
        let digest = item
            .find("digest")
            .ok_or_else(|| err(code, format!("{ictx}: a subject carries no digest")))?;
        let digests = validate_digest_map(digest, code, &ictx)?;
        if let Some(uri) = optional_string(item, "uri", code, &ictx)? {
            if !uri.contains(':') {
                return Err(err(
                    code,
                    format!("{ictx}: uri '{uri}' is not an absolute URI"),
                ));
            }
        }
        subjects.push((name, digests));
    }

    // -- predicate: SLSA Provenance v1.1
    let predicate = doc
        .find("predicate")
        .ok_or_else(|| err(code, format!("{ctx}: missing predicate")))?;
    if !matches!(predicate, Value::Object(_)) {
        return Err(err(code, format!("{ctx}: 'predicate' must be an object")));
    }
    let build_definition = predicate
        .find("buildDefinition")
        .ok_or_else(|| err(code, format!("{ctx}: missing predicate.buildDefinition")))?;
    if !matches!(build_definition, Value::Object(_)) {
        return Err(err(
            code,
            format!("{ctx}: predicate.buildDefinition must be an object"),
        ));
    }
    let build_type = required_string(build_definition, "buildType", code, "buildDefinition")?;
    if !build_type.contains(':') {
        return Err(err(
            code,
            format!("buildDefinition.buildType '{build_type}' is not a type URI"),
        ));
    }
    let external = build_definition
        .find("externalParameters")
        .ok_or_else(|| {
            err(
                code,
                format!("{ctx}: missing predicate.buildDefinition.externalParameters (required by SLSA v1.1)"),
            )
        })?;
    if !matches!(external, Value::Object(_)) {
        return Err(err(
            code,
            format!("{ctx}: buildDefinition.externalParameters must be an object"),
        ));
    }
    match build_definition.find("internalParameters") {
        None | Some(Value::Null) => {}
        Some(Value::Object(_)) => {}
        Some(_) => {
            return Err(err(
                code,
                format!("{ctx}: buildDefinition.internalParameters must be an object"),
            ))
        }
    }
    let mut resolved_dependencies = 0usize;
    if let Some(resolved) = build_definition.find("resolvedDependencies") {
        let Value::Array(items) = resolved else {
            return Err(err(
                code,
                format!("{ctx}: buildDefinition.resolvedDependencies must be an array"),
            ));
        };
        for (i, item) in items.iter().enumerate() {
            validate_resource_descriptor(
                item,
                code,
                &format!("{ctx}: buildDefinition.resolvedDependencies[{i}]"),
            )?;
        }
        resolved_dependencies = items.len();
    }

    // -- runDetails: builder.id is required whenever runDetails is given
    let mut builder_id = String::new();
    let mut builder_version = Vec::new();
    let mut invocation_id = None;
    let mut finished_on = None;
    match predicate.find("runDetails") {
        None | Some(Value::Null) => {}
        Some(run_details) => {
            let builder = run_details.find("builder").ok_or_else(|| {
                err(
                    code,
                    format!("{ctx}: runDetails carries no builder (required by SLSA)"),
                )
            })?;
            if !matches!(builder, Value::Object(_)) {
                return Err(err(
                    code,
                    format!("{ctx}: runDetails.builder must be an object"),
                ));
            }
            builder_id = required_string(builder, "id", code, "runDetails.builder")?;
            match builder.find("version") {
                None | Some(Value::Null) => {}
                Some(Value::Object(members)) => {
                    for (key, value) in members {
                        let version = value.as_string().ok_or_else(|| {
                            err(
                                code,
                                format!("runDetails.builder.version.{key} must be a string"),
                            )
                        })?;
                        builder_version.push((key.clone(), version));
                    }
                }
                Some(_) => {
                    return Err(err(
                        code,
                        format!("{ctx}: runDetails.builder.version must be an object"),
                    ))
                }
            }
            match builder.find("builderDependencies") {
                None | Some(Value::Null) => {}
                Some(Value::Array(items)) => {
                    for (i, item) in items.iter().enumerate() {
                        validate_resource_descriptor(
                            item,
                            code,
                            &format!("{ctx}: runDetails.builder.builderDependencies[{i}]"),
                        )?;
                    }
                }
                Some(_) => {
                    return Err(err(
                        code,
                        format!("{ctx}: runDetails.builder.builderDependencies must be an array"),
                    ))
                }
            }
            match run_details.find("metadata") {
                None | Some(Value::Null) => {}
                Some(metadata) => {
                    if !matches!(metadata, Value::Object(_)) {
                        return Err(err(
                            code,
                            format!("{ctx}: runDetails.metadata must be an object"),
                        ));
                    }
                    invocation_id =
                        optional_string(metadata, "invocationId", code, "runDetails.metadata")?;
                    let started =
                        optional_string(metadata, "startedOn", code, "runDetails.metadata")?;
                    finished_on =
                        optional_string(metadata, "finishedOn", code, "runDetails.metadata")?;
                    for (label, stamp) in [("startedOn", &started), ("finishedOn", &finished_on)] {
                        if let Some(stamp) = stamp {
                            if tebako_advisory::parse_rfc3339(stamp).is_none() {
                                return Err(err(
                                    code,
                                    format!(
                                        "{ctx}: runDetails.metadata.{label} '{stamp}' is not an RFC 3339 timestamp"
                                    ),
                                ));
                            }
                        }
                    }
                }
            }
            match run_details.find("byproducts") {
                None | Some(Value::Null) => {}
                Some(Value::Array(items)) => {
                    for (i, item) in items.iter().enumerate() {
                        validate_resource_descriptor(
                            item,
                            code,
                            &format!("{ctx}: runDetails.byproducts[{i}]"),
                        )?;
                    }
                }
                Some(_) => {
                    return Err(err(
                        code,
                        format!("{ctx}: runDetails.byproducts must be an array"),
                    ))
                }
            }
        }
    }

    Ok(ProvenanceSummary {
        statement_type,
        predicate_type,
        build_type,
        builder_id,
        builder_version,
        subjects,
        resolved_dependencies,
        invocation_id,
        finished_on,
    })
}

/// One artifact checked against the statement's subjects.
#[derive(Debug, Clone)]
pub struct ArtifactCheck {
    /// The artifact path as the operator named it.
    pub path: String,
    /// Its sha256 (lowercase hex).
    pub sha256: String,
    /// The subject name it matched (the first subject carrying the
    /// digest, or the same-named subject).
    pub subject: String,
}

/// The verified statement: the shape summary + the artifacts checked.
#[derive(Debug, Clone)]
pub struct ProvenanceVerification {
    pub path: PathBuf,
    pub summary: ProvenanceSummary,
    pub artifacts: Vec<ArtifactCheck>,
}

impl ProvenanceVerification {
    pub fn to_json(&self) -> Value {
        let subjects: Vec<Value> = self
            .summary
            .subjects
            .iter()
            .map(|(name, digests)| {
                obj(vec![
                    ("name", s(name)),
                    (
                        "digests",
                        Value::Object(
                            digests
                                .iter()
                                .map(|(alg, value)| (alg.clone(), s(value)))
                                .collect(),
                        ),
                    ),
                ])
            })
            .collect();
        let artifacts: Vec<Value> = self
            .artifacts
            .iter()
            .map(|a| {
                obj(vec![
                    ("path", s(&a.path)),
                    ("sha256", s(&a.sha256)),
                    ("subject", s(&a.subject)),
                ])
            })
            .collect();
        obj(vec![
            ("statement_type", s(&self.summary.statement_type)),
            ("predicate_type", s(&self.summary.predicate_type)),
            ("build_type", s(&self.summary.build_type)),
            ("builder_id", s(&self.summary.builder_id)),
            (
                "builder_version",
                Value::Object(
                    self.summary
                        .builder_version
                        .iter()
                        .map(|(k, v)| (k.clone(), s(v)))
                        .collect(),
                ),
            ),
            ("subjects", Value::Array(subjects)),
            (
                "resolved_dependencies",
                Value::Number(self.summary.resolved_dependencies.to_string()),
            ),
            (
                "invocation_id",
                match &self.summary.invocation_id {
                    Some(id) => s(id),
                    None => Value::Null,
                },
            ),
            (
                "finished_on",
                match &self.summary.finished_on {
                    Some(stamp) => s(stamp),
                    None => Value::Null,
                },
            ),
            ("artifacts", Value::Array(artifacts)),
        ])
    }
}

/// Verify the statement at `path` and — when artifacts are supplied —
/// bind each one to a subject digest. Offline, no store, no network.
pub fn verify_file(
    path: &Path,
    artifacts: &[PathBuf],
) -> Result<ProvenanceVerification, VerifyError> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        err(
            EX_IO,
            format!(
                "cannot read the provenance statement {}: {e}",
                path.display()
            ),
        )
    })?;
    let doc = tebako_json::parse(&text).map_err(|e| {
        err(
            EX_MANIFEST,
            format!("provenance statement {}: {e}", path.display()),
        )
    })?;
    let ctx = format!("provenance statement {}", path.display());
    let summary = validate(&doc, EX_MANIFEST, &ctx)?;

    let mut checks = Vec::with_capacity(artifacts.len());
    for artifact in artifacts {
        let bytes = std::fs::read(artifact).map_err(|e| {
            err(
                EX_IO,
                format!("cannot read the artifact {}: {e}", artifact.display()),
            )
        })?;
        let sha256 = crate::evidence::sha256_hex(&bytes);
        let file_name = artifact
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        // A subject that names this artifact must agree with its bytes
        // exactly; an unnamed digest match still binds the artifact to
        // the statement.
        if let Some((_, digests)) = summary.subjects.iter().find(|(name, _)| name == &file_name) {
            if let Some((_, recorded)) = digests.iter().find(|(alg, _)| alg == "sha256") {
                if recorded != &sha256 {
                    return Err(err(
                        EX_SHA,
                        format!(
                            "artifact '{}' digest mismatch: the statement's subject '{}' records sha256 {recorded}, the file is {sha256}",
                            artifact.display(),
                            file_name
                        ),
                    ));
                }
            }
        }
        let Some((subject, _)) = summary.subjects.iter().find(|(_, digests)| {
            digests
                .iter()
                .any(|(alg, value)| alg == "sha256" && value == &sha256)
        }) else {
            return Err(err(
                EX_EVIDENCE,
                format!(
                    "artifact '{}' (sha256 {sha256}) is not a subject of the statement {}",
                    artifact.display(),
                    path.display()
                ),
            ));
        };
        checks.push(ArtifactCheck {
            path: artifact.display().to_string(),
            sha256,
            subject: subject.clone(),
        });
    }

    Ok(ProvenanceVerification {
        path: path.to_path_buf(),
        summary,
        artifacts: checks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> ProvenanceInput {
        ProvenanceInput {
            name: "metanorma".to_string(),
            version: "1.17.0".to_string(),
            release: "tfs:github:tebako-packages/metanorma:1.17.0".to_string(),
            source: Some("metanorma/metanorma-cli@0123abcd".to_string()),
            recipe: Some("tebako-packages/metanorma@deadbeef".to_string()),
            registry: Some(("tpkg-registry.yaml".to_string(), "a".repeat(64))),
            subjects: vec![
                ("metanorma-1.17.0.tfs".to_string(), "b".repeat(64)),
                (
                    "metanorma-1.17.0.tfs.blksum.json".to_string(),
                    "c".repeat(64),
                ),
            ],
            timestamp: Some("2027-01-01T00:00:00Z".to_string()),
        }
    }

    #[test]
    fn the_emitted_statement_is_v1_intoto_with_a_v1_1_slsa_predicate() {
        let doc = statement(&input()).unwrap();
        assert_eq!(
            doc.find("_type").unwrap().as_string().unwrap(),
            "https://in-toto.io/Statement/v1"
        );
        assert_eq!(
            doc.find("predicateType").unwrap().as_string().unwrap(),
            "https://slsa.dev/provenance/v1.1"
        );
        let predicate = doc.find("predicate").unwrap();
        let build = predicate.find("buildDefinition").unwrap();
        assert_eq!(
            build.find("buildType").unwrap().as_string().unwrap(),
            PUBLISH_BUILD_TYPE
        );
        let resolved = match build.find("resolvedDependencies").unwrap() {
            Value::Array(items) => items,
            other => panic!("resolvedDependencies is not an array: {other:?}"),
        };
        assert_eq!(resolved.len(), 3, "source + recipe + registry row");
        assert_eq!(
            resolved[0].find("name").unwrap().as_string().unwrap(),
            "metanorma/metanorma-cli@0123abcd"
        );
        assert_eq!(
            resolved[2]
                .find("digest")
                .unwrap()
                .find("sha256")
                .unwrap()
                .as_string()
                .unwrap(),
            "a".repeat(64)
        );
        let run = predicate.find("runDetails").unwrap();
        let builder = run.find("builder").unwrap();
        assert_eq!(builder.find("id").unwrap().as_string().unwrap(), BUILDER_ID);
        assert_eq!(
            builder
                .find("version")
                .unwrap()
                .find(BUILDER_VERSION_KEY)
                .unwrap()
                .as_string()
                .unwrap(),
            env!("CARGO_PKG_VERSION")
        );
        let metadata = run.find("metadata").unwrap();
        assert_eq!(
            metadata.find("finishedOn").unwrap().as_string().unwrap(),
            "2027-01-01T00:00:00Z"
        );
        assert!(metadata
            .find("invocationId")
            .unwrap()
            .as_string()
            .unwrap()
            .starts_with("tebako-"));
    }

    #[test]
    fn the_emitted_statement_validates_and_round_trips() {
        let text = render(&input()).unwrap();
        let doc = tebako_json::parse(&text).unwrap();
        let summary = validate(&doc, EX_MANIFEST, "test statement").unwrap();
        assert_eq!(summary.predicate_type, PREDICATE_TYPE);
        assert_eq!(summary.build_type, PUBLISH_BUILD_TYPE);
        assert_eq!(summary.builder_id, BUILDER_ID);
        assert_eq!(summary.subject_sha256().len(), 2);
        assert_eq!(summary.resolved_dependencies, 3);
        assert_eq!(
            summary.invocation_id.as_deref(),
            Some(input().invocation_id().as_str())
        );
        // deterministic: two renders are byte-identical
        assert_eq!(text, render(&input()).unwrap());
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn an_absent_timestamp_omits_the_metadata_clock_but_keeps_the_invocation() {
        let mut input = input();
        input.timestamp = None;
        let doc = statement(&input).unwrap();
        let metadata = doc
            .find("predicate")
            .unwrap()
            .find("runDetails")
            .unwrap()
            .find("metadata")
            .unwrap();
        assert!(metadata.find("startedOn").is_none());
        assert!(metadata.find("finishedOn").is_none());
        assert!(metadata.find("invocationId").is_some());
    }

    #[test]
    fn the_legacy_v1_predicate_still_validates() {
        let mut input = input();
        input.timestamp = None;
        let mut doc = statement(&input).unwrap();
        // rewrite the predicateType in place (the pre-spec-53 spelling)
        if let Value::Object(members) = &mut doc {
            for (key, value) in members.iter_mut() {
                if key == "predicateType" {
                    *value = Value::String(PREDICATE_TYPE_V1.to_string());
                }
            }
        }
        let summary = validate(&doc, EX_MANIFEST, "legacy statement").unwrap();
        assert_eq!(summary.predicate_type, PREDICATE_TYPE_V1);
    }

    #[test]
    fn a_wrong_statement_type_is_a_named_error() {
        let doc = tebako_json::parse(
            r#"{"_type":"https://in-toto.io/Statement/v0.1","subject":[],"predicateType":"https://slsa.dev/provenance/v1.1","predicate":{}}"#,
        )
        .unwrap();
        let e = validate(&doc, EX_MANIFEST, "t").unwrap_err();
        assert!(e.message.contains("_type"), "{}", e.message);
        assert_eq!(e.code, EX_MANIFEST);
    }

    #[test]
    fn a_wrong_predicate_type_is_a_named_error() {
        let doc = tebako_json::parse(
            r#"{"_type":"https://in-toto.io/Statement/v1","subject":[{"name":"a","digest":{"sha256":"0000000000000000000000000000000000000000000000000000000000000000"}}],"predicateType":"https://example.com/predicate/v1","predicate":{}}"#,
        )
        .unwrap();
        let e = validate(&doc, EX_MANIFEST, "t").unwrap_err();
        assert!(e.message.contains("predicateType"), "{}", e.message);
    }

    #[test]
    fn a_malformed_subject_digest_is_refused() {
        let doc = tebako_json::parse(
            r#"{"_type":"https://in-toto.io/Statement/v1","subject":[{"name":"a","digest":{"sha256":"XYZ"}}],"predicateType":"https://slsa.dev/provenance/v1.1","predicate":{"buildDefinition":{"buildType":"https://tebako.org/attestations/publish/v1","externalParameters":{}},"runDetails":{"builder":{"id":"https://tebako.org/builder/tebako-publish/v1"}}}}"#,
        )
        .unwrap();
        let e = validate(&doc, EX_MANIFEST, "t").unwrap_err();
        assert!(e.message.contains("sha256"), "{}", e.message);
    }

    #[test]
    fn an_unknown_digest_algorithm_is_refused() {
        let doc = tebako_json::parse(
            r#"{"_type":"https://in-toto.io/Statement/v1","subject":[{"name":"a","digest":{"md5":"00"}}],"predicateType":"https://slsa.dev/provenance/v1.1","predicate":{"buildDefinition":{"buildType":"https://tebako.org/attestations/publish/v1","externalParameters":{}},"runDetails":{"builder":{"id":"https://tebako.org/builder/tebako-publish/v1"}}}}"#,
        )
        .unwrap();
        let e = validate(&doc, EX_MANIFEST, "t").unwrap_err();
        assert!(e.message.contains("md5"), "{}", e.message);
    }

    #[test]
    fn missing_build_definition_fields_are_refused() {
        // no externalParameters (required by SLSA v1.1)
        let doc = tebako_json::parse(
            r#"{"_type":"https://in-toto.io/Statement/v1","subject":[{"name":"a","digest":{"sha256":"0000000000000000000000000000000000000000000000000000000000000000"}}],"predicateType":"https://slsa.dev/provenance/v1.1","predicate":{"buildDefinition":{"buildType":"https://tebako.org/attestations/publish/v1"},"runDetails":{"builder":{"id":"https://tebako.org/builder/tebako-publish/v1"}}}}"#,
        )
        .unwrap();
        let e = validate(&doc, EX_MANIFEST, "t").unwrap_err();
        assert!(e.message.contains("externalParameters"), "{}", e.message);
        // no runDetails.builder
        let doc = tebako_json::parse(
            r#"{"_type":"https://in-toto.io/Statement/v1","subject":[{"name":"a","digest":{"sha256":"0000000000000000000000000000000000000000000000000000000000000000"}}],"predicateType":"https://slsa.dev/provenance/v1.1","predicate":{"buildDefinition":{"buildType":"https://tebako.org/attestations/publish/v1","externalParameters":{}},"runDetails":{}}}"#,
        )
        .unwrap();
        let e = validate(&doc, EX_MANIFEST, "t").unwrap_err();
        assert!(e.message.contains("builder"), "{}", e.message);
    }

    #[test]
    fn an_empty_subject_set_is_refused() {
        let doc = tebako_json::parse(
            r#"{"_type":"https://in-toto.io/Statement/v1","subject":[],"predicateType":"https://slsa.dev/provenance/v1.1","predicate":{"buildDefinition":{"buildType":"https://tebako.org/attestations/publish/v1","externalParameters":{}},"runDetails":{"builder":{"id":"https://tebako.org/builder/tebako-publish/v1"}}}}"#,
        )
        .unwrap();
        let e = validate(&doc, EX_MANIFEST, "t").unwrap_err();
        assert!(e.message.contains("subject[]"), "{}", e.message);
    }

    #[test]
    fn verify_file_binds_an_artifact_and_refuses_a_stranger() {
        let dir =
            std::env::temp_dir().join(format!("tebako-verify-provenance-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let artifact = dir.join("app-1.0.0.tfs");
        std::fs::write(&artifact, b"artifact bytes").unwrap();
        let sha = crate::evidence::sha256_hex(b"artifact bytes");
        let mut input = input();
        input.subjects = vec![("app-1.0.0.tfs".to_string(), sha.clone())];
        let statement_path = dir.join("provenance.intoto.json");
        std::fs::write(&statement_path, render(&input).unwrap()).unwrap();

        let verified = verify_file(&statement_path, std::slice::from_ref(&artifact)).unwrap();
        assert_eq!(verified.artifacts.len(), 1);
        assert_eq!(verified.artifacts[0].sha256, sha);
        assert_eq!(verified.artifacts[0].subject, "app-1.0.0.tfs");

        // same-named artifact with different bytes → digest mismatch (70)
        let tampered = dir.join("tampered").join("app-1.0.0.tfs");
        std::fs::create_dir_all(tampered.parent().unwrap()).unwrap();
        std::fs::write(&tampered, b"other bytes").unwrap();
        let e = verify_file(&statement_path, &[tampered]).unwrap_err();
        assert_eq!(e.code, EX_SHA, "{}", e.message);
        assert!(e.message.contains("digest mismatch"), "{}", e.message);

        // a differently-named artifact not covered by the statement → 83
        let stranger = dir.join("other.bin");
        std::fs::write(&stranger, b"stranger").unwrap();
        let e = verify_file(&statement_path, &[stranger]).unwrap_err();
        assert_eq!(e.code, EX_EVIDENCE, "{}", e.message);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
