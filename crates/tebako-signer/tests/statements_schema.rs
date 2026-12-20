//! Schema-card accept/reject tests for the root-successor and root-revocation
//! statement grammars (`docs/spec/schemas/successor-statement.yaml`,
//! `docs/spec/schemas/revocation-statement.yaml`; spec 09 §2/§8).

use tebako_signer::{
    keyid_bytes_from_fingerprint, parse_revocation_statement, parse_successor_statement,
    register_trusted, sign_detached, sign_successor_statement, trusted_keyring_bytes,
    verify_detached, verify_successor_statement, RevocationReason, VerifyOutcome, MAX_CHAIN_HOPS,
    REVOCATION_FORMAT, STATEMENT_FORMAT,
};

const SUCCESSOR_CARD: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/spec/schemas/successor-statement.yaml"
));
const REVOCATION_CARD: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/spec/schemas/revocation-statement.yaml"
));

fn yaml(text: &str) -> serde_norway::Value {
    serde_norway::from_str(text).expect("schema card parses")
}

fn at<'a>(v: &'a serde_norway::Value, path: &[&str]) -> &'a serde_norway::Value {
    let mut cur = v;
    for key in path {
        cur = cur
            .get(*key)
            .unwrap_or_else(|| panic!("missing {key} in {path:?}"));
    }
    cur
}

fn text_at<'a>(v: &'a serde_norway::Value, path: &[&str]) -> &'a str {
    at(v, path)
        .as_str()
        .unwrap_or_else(|| panic!("{path:?} is not a string"))
}

fn strings_at(v: &serde_norway::Value, path: &[&str]) -> Vec<String> {
    at(v, path)
        .as_sequence()
        .unwrap_or_else(|| panic!("{path:?} is not a sequence"))
        .iter()
        .map(|v| v.as_str().expect("sequence item string").to_string())
        .collect()
}

fn ints_at(v: &serde_norway::Value, path: &[&str]) -> Vec<u64> {
    at(v, path)
        .as_sequence()
        .unwrap_or_else(|| panic!("{path:?} is not a sequence"))
        .iter()
        .map(|v| v.as_u64().expect("sequence item integer"))
        .collect()
}

fn field_at<'a>(
    v: &'a serde_norway::Value,
    path: &[&str],
    index: usize,
) -> &'a serde_norway::Value {
    at(v, path)
        .get(index)
        .unwrap_or_else(|| panic!("missing index {index} in {path:?}"))
}

fn make_key(userid: &str) -> (Vec<u8>, Vec<u8>, String) {
    let ctx = rnp::Context::new().unwrap();
    let key = rnp::KeyBuilder::new(rnp::Algorithm::Eddsa)
        .hash(rnp::Hash::Sha256)
        .userid(userid)
        .add_usage(rnp::KeyUsage::Sign)
        .build(&ctx)
        .unwrap();
    let secret = key
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS)
        .unwrap();
    let public = key
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS)
        .unwrap();
    let fp = key.fingerprint().unwrap();
    (secret, public, fp)
}

fn home(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-statements-schema-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn successor_body(fmt: &str, predecessor: &str, successor: &str, created: &str) -> String {
    format!(
        "format: {fmt}\npredecessor: {predecessor}\nsuccessor: {successor}\ncreated: {created}\n"
    )
}

fn revocation_body(fmt: &str, fingerprint: &str, created: &str, reason: &str) -> String {
    format!("format: {fmt}\nfingerprint: {fingerprint}\ncreated: {created}\nreason: {reason}\n")
}

fn frame(begin: &str, body: &str, sig_marker: &str, sig: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(begin.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(body.as_bytes());
    out.extend_from_slice(sig_marker.as_bytes());
    out.push(b'\n');
    out.extend_from_slice(sig);
    out
}

fn armored_detached(body: &str, secret: &[u8], signer_fp: &str) -> Vec<u8> {
    let sig = sign_detached(body.as_bytes(), secret, signer_fp).unwrap();
    rnp::armor_bytes(&sig, rnp::ops::ArmorType::Signature).unwrap()
}

fn successor_card() -> serde_norway::Value {
    let card = yaml(SUCCESSOR_CARD);
    assert_eq!(text_at(&card, &["schema"]), "successor-statement");
    assert_eq!(at(&card, &["schema_version"]).as_u64(), Some(1));
    assert_eq!(text_at(&card, &["status"]), "normative");
    for key in [
        "major_minor",
        "unknown_fields",
        "unknown_major",
        "missing_schema_version",
        "type_changes",
        "deprecation_window",
        "critical_flag",
        "lists_stay_lists",
    ] {
        assert!(
            at(&card, &["evolution"]).get(key).is_some(),
            "evolution key {key:?}"
        );
    }
    card
}

fn revocation_card() -> serde_norway::Value {
    let card = yaml(REVOCATION_CARD);
    assert_eq!(text_at(&card, &["schema"]), "revocation-statement");
    assert_eq!(at(&card, &["schema_version"]).as_u64(), Some(1));
    assert_eq!(text_at(&card, &["status"]), "normative");
    for key in [
        "major_minor",
        "unknown_fields",
        "unknown_major",
        "missing_schema_version",
        "type_changes",
        "deprecation_window",
        "critical_flag",
        "lists_stay_lists",
    ] {
        assert!(
            at(&card, &["evolution"]).get(key).is_some(),
            "evolution key {key:?}"
        );
    }
    card
}

#[test]
fn successor_schema_card_matches_the_decoder() {
    let card = successor_card();
    let g = &card["grammar"];
    assert_eq!(
        text_at(g, &["document", "marker_statement_begin"]),
        "-----BEGIN TEBAKO SUCCESSOR STATEMENT-----"
    );
    assert_eq!(
        text_at(g, &["document", "marker_signature_begin"]),
        "-----BEGIN PGP SIGNATURE-----"
    );
    assert_eq!(
        strings_at(g, &["document", "body_fields_order"]),
        vec!["format", "predecessor", "successor", "created"]
    );
    assert_eq!(
        field_at(g, &["document", "fields"], 0)
            .get("const")
            .and_then(|v| v.as_str()),
        Some(STATEMENT_FORMAT)
    );
    assert_eq!(
        field_at(g, &["document", "fields"], 0)
            .get("key")
            .and_then(|v| v.as_str()),
        Some("format")
    );
    assert_eq!(
        field_at(g, &["document", "fields"], 1)
            .get("key")
            .and_then(|v| v.as_str()),
        Some("predecessor")
    );
    assert_eq!(
        field_at(g, &["document", "fields"], 2)
            .get("key")
            .and_then(|v| v.as_str()),
        Some("successor")
    );
    assert_eq!(
        field_at(g, &["document", "fields"], 3)
            .get("key")
            .and_then(|v| v.as_str()),
        Some("created")
    );
    assert_eq!(
        ints_at(g, &["document", "fingerprint", "lengths"]),
        vec![40, 64]
    );
    assert_eq!(
        text_at(g, &["document", "signature", "signer"]),
        "predecessor key's primary"
    );
    assert_eq!(
        at(g, &["chain", "max_hops"]).as_u64(),
        Some(MAX_CHAIN_HOPS as u64)
    );
    assert_eq!(
        text_at(g, &["chain", "max_hops_constant"]),
        "MAX_CHAIN_HOPS"
    );

    assert_eq!(
        text_at(
            g,
            &["document", "canonical_body_template"]
        ),
        "format: TEBAKO-ROOT-SUCCESSOR-V1\npredecessor: <predecessor>\nsuccessor: <successor>\ncreated: <created>\n"
    );
}

#[test]
fn successor_valid_statements_are_accepted() {
    let card = successor_card();
    let begin = text_at(&card, &["grammar", "document", "marker_statement_begin"]);
    let sig_marker = text_at(&card, &["grammar", "document", "marker_signature_begin"]);
    let fmt = field_at(&card, &["grammar", "document", "fields"], 0)
        .get("const")
        .and_then(|v| v.as_str())
        .expect("format const");

    let (root_secret, root_public, root_fp) = make_key("schema-successor-root");
    let (_s_secret, _s_public, s_fp) = make_key("schema-successor-target");
    let home = home("successor-accept");
    register_trusted(&home, &root_public).unwrap();
    let keyring = trusted_keyring_bytes(&home).unwrap();

    // 40-hex successor
    let stmt = sign_successor_statement(&root_secret, &root_fp, &s_fp).unwrap();
    let text = String::from_utf8(stmt.clone()).unwrap();
    assert!(text.starts_with(begin));
    assert!(text.contains(sig_marker));
    assert!(text.contains(&format!("format: {fmt}\n")));
    assert!(text.contains(&format!("predecessor: {root_fp}\n")));
    assert!(text.contains(&format!("successor: {s_fp}\n")));
    let (parsed, body, signature) = parse_successor_statement(&stmt).unwrap();
    assert_eq!(parsed.predecessor_fingerprint, root_fp);
    assert_eq!(parsed.successor_fingerprint, s_fp);
    assert!(parsed.created_unix > 0);
    assert!(!signature.is_empty());
    assert_eq!(
        String::from_utf8(body).unwrap(),
        successor_body(
            STATEMENT_FORMAT,
            &root_fp,
            &s_fp,
            &parsed.created_unix.to_string()
        )
    );
    let (_, outcome) = verify_successor_statement(&keyring, &stmt).unwrap();
    assert!(matches!(outcome, VerifyOutcome::Trusted(_)));

    // 64-hex successor fingerprint (v6 grammar) is accepted
    let v6_fp = "A".repeat(64);
    let stmt64 = sign_successor_statement(&root_secret, &root_fp, &v6_fp).unwrap();
    let (parsed64, _body, _sig) = parse_successor_statement(&stmt64).unwrap();
    assert_eq!(parsed64.successor_fingerprint, v6_fp);

    // lowercase input fingerprints are accepted and normalized to uppercase
    let lower_body = successor_body(
        STATEMENT_FORMAT,
        &root_fp.to_lowercase(),
        &s_fp.to_lowercase(),
        "1",
    );
    let sig = armored_detached(&lower_body, &root_secret, &root_fp);
    let lower = frame(begin, &lower_body, sig_marker, &sig);
    let (parsed_lower, _body, _sig) = parse_successor_statement(&lower).unwrap();
    assert_eq!(parsed_lower.predecessor_fingerprint, root_fp);
    assert_eq!(parsed_lower.successor_fingerprint, s_fp);
    assert_eq!(parsed_lower.created_unix, 1);
}

#[test]
fn successor_invalid_statements_are_rejected() {
    let card = successor_card();
    let begin = text_at(&card, &["grammar", "document", "marker_statement_begin"]);
    let sig_marker = text_at(&card, &["grammar", "document", "marker_signature_begin"]);

    let (root_secret, _root_public, root_fp) = make_key("schema-successor-root-bad");
    let (_s_secret, _s_public, s_fp) = make_key("schema-successor-target-bad");
    let good_body = successor_body(STATEMENT_FORMAT, &root_fp, &s_fp, "1");
    let good_sig = armored_detached(&good_body, &root_secret, &root_fp);
    let valid = frame(begin, &good_body, sig_marker, &good_sig);
    assert!(parse_successor_statement(&valid).is_ok());

    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("missing statement marker", good_body.clone().into_bytes()),
        (
            "missing signature marker",
            format!("{begin}\n{good_body}").into_bytes(),
        ),
        (
            "signature marker before body",
            format!("{begin}\n{sig_marker}\n").into_bytes(),
        ),
        (
            "wrong format",
            frame(
                begin,
                &successor_body("TEBAKO-ROOT-SUCCESSOR-V2", &root_fp, &s_fp, "1"),
                sig_marker,
                &armored_detached(
                    &successor_body("TEBAKO-ROOT-SUCCESSOR-V2", &root_fp, &s_fp, "1"),
                    &root_secret,
                    &root_fp,
                ),
            ),
        ),
        (
            "short predecessor fingerprint",
            frame(
                begin,
                &successor_body(STATEMENT_FORMAT, "ABCD", &s_fp, "1"),
                sig_marker,
                &armored_detached(
                    &successor_body(STATEMENT_FORMAT, "ABCD", &s_fp, "1"),
                    &root_secret,
                    &root_fp,
                ),
            ),
        ),
        (
            "non-hex successor fingerprint",
            frame(
                begin,
                &successor_body(STATEMENT_FORMAT, &root_fp, &"Z".repeat(40), "1"),
                sig_marker,
                &armored_detached(
                    &successor_body(STATEMENT_FORMAT, &root_fp, &"Z".repeat(40), "1"),
                    &root_secret,
                    &root_fp,
                ),
            ),
        ),
        (
            "signature does not dearmor",
            frame(begin, &good_body, sig_marker, b"not a signature\n"),
        ),
        ("non-UTF8 document", vec![0xFF, 0xFE, 0xFD]),
    ];
    for (name, document) in cases {
        assert!(
            parse_successor_statement(&document).is_err(),
            "{name} must be rejected"
        );
    }
}

#[test]
fn revocation_schema_card_matches_the_decoder() {
    let card = revocation_card();
    let g = &card["grammar"];
    assert_eq!(
        text_at(g, &["document", "marker_statement_begin"]),
        "-----BEGIN TEBAKO REVOCATION STATEMENT-----"
    );
    assert_eq!(
        text_at(g, &["document", "marker_signature_begin"]),
        "-----BEGIN PGP SIGNATURE-----"
    );
    assert_eq!(
        strings_at(g, &["document", "body_fields_order"]),
        vec!["format", "fingerprint", "created", "reason"]
    );
    assert_eq!(
        field_at(g, &["document", "fields"], 0)
            .get("const")
            .and_then(|v| v.as_str()),
        Some(REVOCATION_FORMAT)
    );
    assert_eq!(
        field_at(g, &["document", "fields"], 3)
            .get("values")
            .and_then(|v| v.as_sequence())
            .map(|items| {
                items
                    .iter()
                    .map(|v| v.as_str().unwrap().to_string())
                    .collect::<Vec<_>>()
            }),
        Some(vec![
            "compromise".to_string(),
            "retired".to_string(),
            "superseded".to_string()
        ])
    );
    assert_eq!(
        text_at(g, &["document", "file_naming", "pattern"]),
        "<fingerprint>.revoke.asc"
    );
    assert_eq!(
        [
            RevocationReason::Compromise,
            RevocationReason::Retired,
            RevocationReason::Superseded
        ]
        .map(|r| r.as_str())
        .to_vec(),
        vec!["compromise", "retired", "superseded"]
    );
}

#[test]
fn revocation_valid_statements_are_accepted() {
    let card = revocation_card();
    let begin = text_at(&card, &["grammar", "document", "marker_statement_begin"]);
    let sig_marker = text_at(&card, &["grammar", "document", "marker_signature_begin"]);
    let (root_secret, root_public, root_fp) = make_key("schema-revocation-root");
    let home = home("revocation-accept");
    register_trusted(&home, &root_public).unwrap();
    let keyring = trusted_keyring_bytes(&home).unwrap();

    for reason in ["compromise", "retired", "superseded"] {
        let body = revocation_body(REVOCATION_FORMAT, &root_fp, "1700000000", reason);
        let sig = armored_detached(&body, &root_secret, &root_fp);
        let statement = frame(begin, &body, sig_marker, &sig);
        let (parsed, canonical_body, dearmored) = parse_revocation_statement(&statement).unwrap();
        assert_eq!(parsed.fingerprint, root_fp);
        assert_eq!(parsed.created_unix, 1_700_000_000);
        assert_eq!(parsed.reason.as_str(), reason);
        assert_eq!(String::from_utf8(canonical_body.clone()).unwrap(), body);
        let keyid = keyid_bytes_from_fingerprint(&root_fp).unwrap();
        let outcome = verify_detached(&keyring, &canonical_body, &dearmored, &keyid).unwrap();
        assert!(matches!(outcome, VerifyOutcome::Trusted(_)));
    }

    // 64-hex v6 fingerprint and lowercase input are accepted/normalized
    let v6_fp = "b".repeat(64);
    let body = revocation_body(REVOCATION_FORMAT, &v6_fp, "1", "retired");
    let sig = armored_detached(&body, &root_secret, &root_fp);
    let statement = frame(begin, &body, sig_marker, &sig);
    let (parsed, _body, _sig) = parse_revocation_statement(&statement).unwrap();
    assert_eq!(parsed.fingerprint, v6_fp.to_uppercase());
}

#[test]
fn revocation_invalid_statements_are_rejected() {
    let card = revocation_card();
    let begin = text_at(&card, &["grammar", "document", "marker_statement_begin"]);
    let sig_marker = text_at(&card, &["grammar", "document", "marker_signature_begin"]);
    let (root_secret, _root_public, root_fp) = make_key("schema-revocation-root-bad");
    let good_body = revocation_body(REVOCATION_FORMAT, &root_fp, "1", "compromise");
    let good_sig = armored_detached(&good_body, &root_secret, &root_fp);
    let valid = frame(begin, &good_body, sig_marker, &good_sig);
    assert!(parse_revocation_statement(&valid).is_ok());

    let bad_doc = |body: &str| {
        let sig = armored_detached(body, &root_secret, &root_fp);
        frame(begin, body, sig_marker, &sig)
    };
    let mut cases: Vec<(&str, Vec<u8>)> = vec![
        ("missing statement marker", good_body.clone().into_bytes()),
        (
            "missing signature marker",
            format!("{begin}\n{good_body}").into_bytes(),
        ),
        (
            "signature marker before body",
            format!("{begin}\n{sig_marker}\n").into_bytes(),
        ),
        (
            "wrong format",
            bad_doc(&revocation_body(
                "TEBAKO-ROOT-REVOCATION-V2",
                &root_fp,
                "1",
                "compromise",
            )),
        ),
        (
            "short fingerprint",
            bad_doc(&revocation_body(
                REVOCATION_FORMAT,
                "ABCD",
                "1",
                "compromise",
            )),
        ),
        (
            "non-hex fingerprint",
            bad_doc(&revocation_body(
                REVOCATION_FORMAT,
                &"Z".repeat(40),
                "1",
                "compromise",
            )),
        ),
        (
            "negative created",
            bad_doc(&revocation_body(
                REVOCATION_FORMAT,
                &root_fp,
                "-1",
                "compromise",
            )),
        ),
        (
            "non-numeric created",
            bad_doc(&revocation_body(
                REVOCATION_FORMAT,
                &root_fp,
                "soon",
                "compromise",
            )),
        ),
        (
            "missing created",
            bad_doc(&format!(
                "format: {REVOCATION_FORMAT}\nfingerprint: {root_fp}\nreason: compromise\n"
            )),
        ),
        (
            "invalid reason",
            bad_doc(&revocation_body(REVOCATION_FORMAT, &root_fp, "1", "lost")),
        ),
        (
            "missing reason",
            bad_doc(&format!(
                "format: {REVOCATION_FORMAT}\nfingerprint: {root_fp}\ncreated: 1\n"
            )),
        ),
        (
            "signature does not dearmor",
            frame(begin, &good_body, sig_marker, b"not a signature\n"),
        ),
        ("non-UTF8 document", vec![0xFF, 0xFE, 0xFD]),
    ];
    cases.push(("empty", Vec::new()));
    for (name, document) in cases {
        assert!(
            parse_revocation_statement(&document).is_err(),
            "{name} must be rejected"
        );
    }
}
