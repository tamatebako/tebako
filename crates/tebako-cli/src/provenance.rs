//! The publish provenance statement (tebako#1165, arc
//! `04-trust-by-default` §2): every `tebako publish` emits one signed
//! attestation binding **recipe → source pins → artifacts → registry
//! row**, uploaded beside the release assets it covers.
//!
//! The shape is the industry one — an in-toto Statement v1 carrying a
//! SLSA Provenance v1.1 predicate (spec 53 §1; the one statement grammar
//! is `tebako_verify::provenance`) — rendered in-process over tebako-json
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

/// Everything a statement binds (`tebako_verify::provenance::ProvenanceInput`).
pub use tebako_verify::provenance::ProvenanceInput;
/// The builder id (`runDetails.builder.id`).
pub use tebako_verify::provenance::BUILDER_ID;
/// The SLSA Provenance v1.1 predicate type (the statement grammar's one
/// owner is `tebako_verify::provenance`, spec 53 §1).
pub use tebako_verify::provenance::PREDICATE_TYPE;
/// The tebako publish build type — the predicate's contract name. A
/// consumer that knows this URI knows exactly which externalParameters
/// the statement carries.
pub use tebako_verify::provenance::PUBLISH_BUILD_TYPE as BUILD_TYPE;
/// The in-toto Statement v1 envelope type (the one spelling every
/// consumer keys on).
pub use tebako_verify::provenance::STATEMENT_TYPE;

/// The asset name the statement uploads under (one statement per
/// publish, covering the whole upload set).
pub const PROVENANCE_ASSET: &str = "provenance.intoto.json";

fn to_cli(e: tebako_verify::VerifyError) -> TebakoError {
    TebakoError::new(e.message, e.code)
}

/// The statement as a JSON value (the one owner renders it: key order is
/// fixed, the deterministic pretty form is the signed byte string).
pub fn statement(input: &ProvenanceInput) -> Result<tebako_json::Value, TebakoError> {
    tebako_verify::provenance::statement(input).map_err(to_cli)
}

/// The rendered statement bytes (the deterministic pretty form, trailing
/// newline).
pub fn render(input: &ProvenanceInput) -> Result<String, TebakoError> {
    tebako_verify::provenance::render(input).map_err(to_cli)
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
            timestamp: Some("2027-01-01T00:00:00Z".to_string()),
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
        let run = predicate.find("runDetails").unwrap();
        let builder = run.find("builder").unwrap();
        assert_eq!(builder.find("id").unwrap().as_string().unwrap(), BUILDER_ID);
        assert!(
            builder
                .find("version")
                .unwrap()
                .find("tebako")
                .unwrap()
                .as_string()
                .unwrap()
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit()),
            "{builder:?}"
        );
        let metadata = run.find("metadata").unwrap();
        assert_eq!(
            metadata.find("finishedOn").unwrap().as_string().unwrap(),
            "2027-01-01T00:00:00Z"
        );
        // SLSA v1.1 resolvedDependencies carry the declared source and
        // recipe pins plus the registry row (with its digest)
        let resolved = build.find("resolvedDependencies").unwrap();
        let resolved = match resolved {
            tebako_json::Value::Array(items) => items,
            other => panic!("resolvedDependencies is not an array: {other:?}"),
        };
        assert_eq!(resolved.len(), 3);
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
