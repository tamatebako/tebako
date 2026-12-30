//! The publish provenance statement (tebako#1165, arc
//! `04-trust-by-default` §2): every `tebako publish` emits one signed
//! attestation binding **recipe → source pins → artifacts → registry
//! row**, uploaded beside the release assets it covers.
//!
//! The shape is the industry one — an in-toto Statement v1 carrying a
//! SLSA Provenance v1 predicate — rendered in-process over tebako-json
//! (no attestation service, no shell-out, no new dependency: spec 14
//! §3 and the audience law; a consumer verifies the statement with the
//! same OpenPGP machinery every tebako install already carries). The
//! GitHub-side `attest-build-provenance` attestation the feedstock lane
//! also runs (spec 13) binds workflow → artifact; THIS statement is the
//! tebako-native half — it binds the registry row and the recipe/source
//! pins the workflow-level attestation cannot see.
//!
//! Emission is DEFAULT-ON (the arc's inverted posture: shipped artifacts
//! are provenance-bearing unless the operator says otherwise —
//! `--no-provenance`). An unsigned publish still emits the statement,
//! unsigned, loudly framed by the publish journal record
//! (`event=payload-published … signer=-`): provenance data is not a
//! signature, and an unsigned one is exactly as honest as the unsigned
//! release it describes.

use crate::error::TebakoError;

/// The SLSA Provenance predicate type, v1.
pub use tebako_verify::compliance::PROVENANCE_PREDICATE_TYPE as PREDICATE_TYPE;
/// The in-toto Statement envelope type (the one spelling every consumer
/// keys on).
pub use tebako_verify::compliance::PROVENANCE_STATEMENT_TYPE as STATEMENT_TYPE;
/// The tebako publish build type — the predicate's contract name. A
/// consumer that knows this URI knows exactly which externalParameters
/// the statement carries.
pub const BUILD_TYPE: &str = "https://tebako.org/attestations/publish/v1";

/// The asset name the statement uploads under (one statement per
/// publish, covering the whole upload set).
pub const PROVENANCE_ASSET: &str = "provenance.intoto.json";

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
}

impl ProvenanceInput {
    /// The subjects are the statement's whole point: an empty subject
    /// set is an authoring error, never an emitted statement.
    fn check(&self) -> Result<(), TebakoError> {
        if self.subjects.is_empty() {
            return Err(TebakoError::new(
                format!(
                    "provenance for {} {} has no subjects — a statement over nothing proves nothing",
                    self.name, self.version
                ),
                65,
            ));
        }
        Ok(())
    }
}

/// The statement as a JSON value. Key order is fixed (tebako-json
/// objects render in insertion order) so two renders of one input are
/// byte-identical — the signed bytes are the rendered bytes, and a
/// verifier re-renders nothing.
pub fn statement(input: &ProvenanceInput) -> Result<tebako_json::Value, TebakoError> {
    input.check()?;
    let subjects = tebako_json::Value::Array(
        input
            .subjects
            .iter()
            .map(|(name, sha)| {
                tebako_json::Value::Object(vec![
                    ("name".to_string(), tebako_json::Value::String(name.clone())),
                    (
                        "digest".to_string(),
                        tebako_json::Value::Object(vec![(
                            "sha256".to_string(),
                            tebako_json::Value::String(sha.clone()),
                        )]),
                    ),
                ])
            })
            .collect(),
    );
    let mut external = vec![
        (
            "name".to_string(),
            tebako_json::Value::String(input.name.clone()),
        ),
        (
            "version".to_string(),
            tebako_json::Value::String(input.version.clone()),
        ),
        (
            "release".to_string(),
            tebako_json::Value::String(input.release.clone()),
        ),
    ];
    match &input.registry {
        Some((path, sha)) => {
            external.push((
                "registry".to_string(),
                tebako_json::Value::String(path.clone()),
            ));
            external.push((
                "registry_sha256".to_string(),
                tebako_json::Value::String(sha.clone()),
            ));
        }
        None => external.push(("registry".to_string(), tebako_json::Value::Null)),
    }
    if let Some(source) = &input.source {
        external.push((
            "source".to_string(),
            tebako_json::Value::String(source.clone()),
        ));
    }
    if let Some(recipe) = &input.recipe {
        external.push((
            "recipe".to_string(),
            tebako_json::Value::String(recipe.clone()),
        ));
    }
    Ok(tebako_json::Value::Object(vec![
        (
            "_type".to_string(),
            tebako_json::Value::String(STATEMENT_TYPE.to_string()),
        ),
        ("subject".to_string(), subjects),
        (
            "predicateType".to_string(),
            tebako_json::Value::String(PREDICATE_TYPE.to_string()),
        ),
        (
            "predicate".to_string(),
            tebako_json::Value::Object(vec![
                (
                    "buildDefinition".to_string(),
                    tebako_json::Value::Object(vec![
                        (
                            "buildType".to_string(),
                            tebako_json::Value::String(BUILD_TYPE.to_string()),
                        ),
                        (
                            "externalParameters".to_string(),
                            tebako_json::Value::Object(external),
                        ),
                    ]),
                ),
                (
                    "runDetails".to_string(),
                    tebako_json::Value::Object(vec![(
                        "builder".to_string(),
                        tebako_json::Value::Object(vec![(
                            "id".to_string(),
                            tebako_json::Value::String(builder_id()),
                        )]),
                    )]),
                ),
            ]),
        ),
    ]))
}

/// The builder id: the verb and the CLI's own version — the provenance
/// consumer learns exactly which toolchain produced the release.
fn builder_id() -> String {
    format!("tebako-publish/{}", env!("CARGO_PKG_VERSION"))
}

/// The rendered statement bytes (the deterministic pretty form — the
/// same shape the spec-15 info documents use).
pub fn render(input: &ProvenanceInput) -> Result<String, TebakoError> {
    Ok(format!("{}\n", tebako_json::to_string(&statement(input)?)))
}

/// The publish journal's record of the release (spec 40 §2.3's census
/// grows one row): one line naming what shipped, where, the signer's
/// keyid, and the statement's digest — the ledger entry an auditor
/// follows from the journal to the attestation.
pub fn journal_line(
    name: &str,
    version: &str,
    release: &str,
    artifacts: usize,
    signer: Option<&str>,
    provenance_sha256: Option<&str>,
) -> String {
    format!(
        "event=payload-published name={name} version={version} release={release} artifacts={artifacts} signer={} provenance={}",
        signer.unwrap_or("-"),
        provenance_sha256.unwrap_or("-"),
    )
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
        }
    }

    #[test]
    fn the_statement_is_an_intoto_envelope_with_a_slsa_predicate() {
        let doc = statement(&input()).unwrap();
        assert_eq!(
            doc.find("_type").unwrap().as_string().unwrap(),
            STATEMENT_TYPE
        );
        assert_eq!(
            doc.find("predicateType").unwrap().as_string().unwrap(),
            PREDICATE_TYPE
        );
        let predicate = doc.find("predicate").unwrap();
        let build = predicate.find("buildDefinition").unwrap();
        assert_eq!(
            build.find("buildType").unwrap().as_string().unwrap(),
            BUILD_TYPE
        );
        let external = build.find("externalParameters").unwrap();
        assert_eq!(
            external.find("release").unwrap().as_string().unwrap(),
            "tfs:github:tebako-packages/metanorma:1.17.0"
        );
        assert_eq!(
            external
                .find("registry_sha256")
                .unwrap()
                .as_string()
                .unwrap(),
            "a".repeat(64)
        );
        assert_eq!(
            external.find("source").unwrap().as_string().unwrap(),
            "metanorma/metanorma-cli@0123abcd"
        );
        let builder = predicate
            .find("runDetails")
            .unwrap()
            .find("builder")
            .unwrap();
        assert!(
            builder
                .find("id")
                .unwrap()
                .as_string()
                .unwrap()
                .starts_with("tebako-publish/"),
            "{builder:?}"
        );
    }

    #[test]
    fn every_subject_carries_its_name_and_sha256() {
        let doc = statement(&input()).unwrap();
        let subjects = match doc.find("subject").unwrap() {
            tebako_json::Value::Array(items) => items,
            other => panic!("subject is not an array: {other:?}"),
        };
        assert_eq!(subjects.len(), 2);
        assert_eq!(
            subjects[0].find("name").unwrap().as_string().unwrap(),
            "metanorma-1.17.0.tfs"
        );
        assert_eq!(
            subjects[0]
                .find("digest")
                .unwrap()
                .find("sha256")
                .unwrap()
                .as_string()
                .unwrap(),
            "b".repeat(64)
        );
    }

    #[test]
    fn the_rendered_bytes_round_trip_and_are_deterministic() {
        let a = render(&input()).unwrap();
        let b = render(&input()).unwrap();
        assert_eq!(a, b, "the render is deterministic");
        let back = tebako_json::parse(&a).unwrap();
        assert_eq!(
            back.find("predicateType").unwrap().as_string().unwrap(),
            PREDICATE_TYPE
        );
        assert!(a.ends_with('\n'));
    }

    #[test]
    fn optional_pins_absent_leave_no_key() {
        let mut input = input();
        input.source = None;
        input.recipe = None;
        input.registry = None;
        let doc = statement(&input).unwrap();
        let external = doc
            .find("predicate")
            .unwrap()
            .find("buildDefinition")
            .unwrap()
            .find("externalParameters")
            .unwrap();
        assert!(external.find("source").is_none());
        assert!(external.find("recipe").is_none());
        assert_eq!(external.find("registry").unwrap().as_string(), None);
    }

    #[test]
    fn an_empty_subject_set_is_a_named_error() {
        let mut input = input();
        input.subjects.clear();
        let e = statement(&input).unwrap_err();
        assert!(e.message.contains("no subjects"), "{}", e.message);
    }

    #[test]
    fn the_journal_line_names_the_release_the_signer_and_the_statement() {
        let line = journal_line(
            "metanorma",
            "1.17.0",
            "tfs:github:tebako-packages/metanorma:1.17.0",
            3,
            Some("fd1a2a5b7af6cfb0"),
            Some(&"d".repeat(64)),
        );
        assert_eq!(
            line,
            format!(
                "event=payload-published name=metanorma version=1.17.0 release=tfs:github:tebako-packages/metanorma:1.17.0 artifacts=3 signer=fd1a2a5b7af6cfb0 provenance={}",
                "d".repeat(64)
            )
        );
        // The unsigned publish is loudly framed: signer and provenance
        // read '-', never a silent omission.
        let line = journal_line("demo", "0.1", "tfs:github:acme/demo:0.1", 1, None, None);
        assert!(line.contains("signer=-"), "{line}");
        assert!(line.contains("provenance=-"), "{line}");
        // ...and the record parses under the audit grammar (spec 40 §2.1).
        let record = crate::audit::parse_record(1, &format!("1761000000 {line}")).unwrap();
        assert_eq!(record.event, "payload-published");
        assert_eq!(record.fields.get("signer").map(String::as_str), Some("-"));
    }

    #[test]
    fn the_rendered_statement_signs_and_verifies() {
        // The full trust path in-process: a press-local key signs the
        // rendered bytes; the same home's keyring verifies them.
        let dir =
            std::env::temp_dir().join(format!("tebako-cli-provenance-sign-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let key = tebako_signer::press_local_key(&dir).expect("press key");
        // The machine verifies what it wrote: the key registers into the
        // store's trusted keyring (the seal path's own rule, spec 40 §4.2).
        tebako_signer::register_trusted(&dir, &key.public_key).expect("registers");
        let bytes = render(&input()).unwrap();
        let asc = tebako_signer::sign_detached(bytes.as_bytes(), &key.secret_key, &key.fingerprint)
            .expect("signs");
        let keyring = tebako_signer::verification_keyring(&dir).expect("keyring");
        let outcome = tebako_signer::verify_detached_full(&keyring, bytes.as_bytes(), &asc)
            .expect("verifies");
        assert!(
            matches!(outcome, tebako_signer::VerifyOutcome::Trusted(_)),
            "{outcome:?}"
        );
        // a flipped byte invalidates the statement's signature
        let tampered = bytes.replacen("metanorma", "metanormX", 1);
        let outcome = tebako_signer::verify_detached_full(&keyring, tampered.as_bytes(), &asc)
            .expect("verifies");
        assert!(
            matches!(outcome, tebako_signer::VerifyOutcome::Invalid(_)),
            "{outcome:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
