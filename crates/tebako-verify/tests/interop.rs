//! Supply-chain interop integration tests (spec 53): a REAL Sigstore
//! bundle — ECDSA P-256 certificate chain, DSSE-signed in-toto/SLSA
//! statement, transparency-log entry with an RFC 6962 inclusion proof, a
//! signed checkpoint and a set — built in-process, then verified offline
//! through `tebako_verify::sigstore` and the `tebako-verify` binary;
//! plus the `provenance` and `policy` subcommands.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, KeyPair as _, ECDSA_P256_SHA256_ASN1_SIGNING};
use sha2::{Digest as _, Sha256};
use tebako_json::Value;

const B64: base64::engine::general_purpose::GeneralPurpose =
    base64::engine::general_purpose::STANDARD;

static SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-verify-interop-{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn b64(bytes: &[u8]) -> String {
    B64.encode(bytes)
}

// ---------------------------------------------------------------------
// Minimal DER writer + ECDSA P-256 keypair (ring)
// ---------------------------------------------------------------------

fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let len = content.len();
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let mut bytes = Vec::new();
        let mut l = len;
        while l > 0 {
            bytes.insert(0, (l & 0xff) as u8);
            l >>= 8;
        }
        out.push(0x80 | bytes.len() as u8);
        out.extend_from_slice(&bytes);
    }
    out.extend_from_slice(content);
    out
}

fn seq(parts: &[Vec<u8>]) -> Vec<u8> {
    tlv(0x30, &parts.concat())
}

fn oid(bytes: &[u8]) -> Vec<u8> {
    tlv(0x06, bytes)
}

fn integer(n: u8) -> Vec<u8> {
    tlv(0x02, &[n])
}

fn utctime(text: &str) -> Vec<u8> {
    tlv(0x17, text.as_bytes())
}

fn bitstring(bytes: &[u8]) -> Vec<u8> {
    let mut value = vec![0u8];
    value.extend_from_slice(bytes);
    tlv(0x03, &value)
}

const OID_EC_PUBLIC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const OID_P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
const OID_ECDSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];

struct SigningKey {
    pair: EcdsaKeyPair,
    rng: SystemRandom,
}

impl SigningKey {
    fn generate() -> SigningKey {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        SigningKey { pair, rng }
    }

    fn public_point(&self) -> Vec<u8> {
        self.pair.public_key().as_ref().to_vec()
    }

    fn spki(&self) -> Vec<u8> {
        let algorithm = seq(&[oid(OID_EC_PUBLIC_KEY), oid(OID_P256)]);
        seq(&[algorithm, bitstring(&self.public_point())])
    }

    fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.pair
            .sign(&self.rng, message)
            .unwrap()
            .as_ref()
            .to_vec()
    }
}

/// A minimal but structurally valid X.509 v3 certificate (empty issuer and
/// subject names — the verifier reads validity, SPKI and the signature).
fn certificate(
    subject_key: &SigningKey,
    issuer_key: &SigningKey,
    serial: u8,
    not_before: &str,
    not_after: &str,
) -> Vec<u8> {
    let tbs = seq(&[
        // version [0] EXPLICIT v3
        tlv(0xA0, &integer(2)),
        integer(serial),
        seq(&[oid(OID_ECDSA_SHA256)]),
        seq(&[]), // issuer
        seq(&[utctime(not_before), utctime(not_after)]),
        seq(&[]), // subject
        subject_key.spki(),
    ]);
    let signature = issuer_key.sign(&tbs);
    seq(&[tbs, seq(&[oid(OID_ECDSA_SHA256)]), bitstring(&signature)])
}

// ---------------------------------------------------------------------
// The Sigstore bundle fixture
// ---------------------------------------------------------------------

struct Fixture {
    dir: PathBuf,
    bundle: PathBuf,
    artifact: PathBuf,
    log_spki: Vec<u8>,
    root_der: Vec<u8>,
    other_log_spki: Vec<u8>,
    payload_digest_b64: String,
}

fn build_fixture(tag: &str, artifact_bytes: &[u8]) -> Fixture {
    let dir = scratch(tag);
    let artifact = dir.join("probe-1.0.0.tfs");
    fs::write(&artifact, artifact_bytes).unwrap();
    let artifact_sha = hex(&sha256(artifact_bytes));

    let leaf_key = SigningKey::generate();
    let root_key = SigningKey::generate();
    let log_key = SigningKey::generate();
    let other_log_key = SigningKey::generate();

    let root_der = certificate(&root_key, &root_key, 1, "250101000000Z", "350101000000Z");
    let leaf_der = certificate(&leaf_key, &root_key, 2, "250101000000Z", "350101000000Z");

    // -- the in-toto statement the DSSE envelope carries
    let statement =
        tebako_verify::provenance::statement(&tebako_verify::provenance::ProvenanceInput {
            name: "probe".to_string(),
            version: "1.0.0".to_string(),
            release: "tfs:github:acme/probe:1.0.0".to_string(),
            source: Some("acme/probe@0123abcd".to_string()),
            recipe: None,
            registry: None,
            subjects: vec![("probe-1.0.0.tfs".to_string(), artifact_sha.clone())],
            timestamp: Some("2027-01-01T00:00:00Z".to_string()),
        })
        .unwrap();
    let payload = tebako_json::to_line(&statement).into_bytes();
    let payload_type = "application/vnd.in-toto+json";

    // -- DSSE PAE over the payload, signed with the leaf key
    let mut pae = Vec::new();
    pae.extend_from_slice(format!("DSSEv1 {} ", payload_type.len()).as_bytes());
    pae.extend_from_slice(payload_type.as_bytes());
    pae.extend_from_slice(format!(" {} ", payload.len()).as_bytes());
    pae.extend_from_slice(&payload);
    let dsse_sig = leaf_key.sign(&pae);

    // -- the tlog entry body (kind dsse) and the Merkle root of a
    //    single-leaf tree (the leaf IS the root)
    let body = tebako_json::to_line(&Value::Object(vec![
        ("apiVersion".to_string(), Value::String("0.0.1".to_string())),
        ("kind".to_string(), Value::String("dsse".to_string())),
        (
            "spec".to_string(),
            Value::Object(vec![
                (
                    "payloadHash".to_string(),
                    Value::Object(vec![
                        ("algorithm".to_string(), Value::String("sha256".to_string())),
                        ("value".to_string(), Value::String(b64(&sha256(&payload)))),
                    ]),
                ),
                (
                    "signatures".to_string(),
                    Value::Array(vec![Value::Object(vec![
                        ("signature".to_string(), Value::String(b64(&dsse_sig))),
                        ("verifier".to_string(), Value::String(b64(&leaf_key.spki()))),
                    ])]),
                ),
            ]),
        ),
    ]));
    let canonical_body = body.as_bytes();
    let root_hash = tebako_verify::sigstore::leaf_hash(canonical_body);

    // -- the checkpoint note (c2sp.org/signed-note), signed by the log key
    let origin = "rekor.sigstore.invalid - 12345";
    let note_body = format!("{origin}\n1\n{}\n", b64(&root_hash));
    // the signed note message is the note body including its last newline
    let checkpoint_sig = log_key.sign(note_body.as_bytes());
    let log_spki = log_key.spki();
    let log_key_hash = sha256(&log_spki);
    let mut blob = log_key_hash[..4].to_vec();
    blob.extend_from_slice(&checkpoint_sig);
    let note = format!("{note_body}\n\u{2014} rekor.invalid {}\n", b64(&blob));
    let checkpoint_envelope = tebako_json::to_line(&Value::Object(vec![(
        "signed".to_string(),
        Value::String(note),
    )]));

    // -- the inclusion promise (SET): the log's signature over the body
    let set = log_key.sign(canonical_body);

    let tlog_entry = Value::Object(vec![
        ("logIndex".to_string(), Value::String("0".to_string())),
        (
            "logId".to_string(),
            Value::Object(vec![(
                "keyId".to_string(),
                Value::String(b64(&log_key_hash)),
            )]),
        ),
        (
            "kindVersion".to_string(),
            Value::Object(vec![
                ("kind".to_string(), Value::String("dsse".to_string())),
                ("version".to_string(), Value::String("0.0.2".to_string())),
            ]),
        ),
        (
            "integratedTime".to_string(),
            Value::String("1798761600".to_string()),
        ),
        (
            "inclusionPromise".to_string(),
            Value::Object(vec![(
                "signedEntryTimestamp".to_string(),
                Value::String(b64(&set)),
            )]),
        ),
        (
            "inclusionProof".to_string(),
            Value::Object(vec![
                ("logIndex".to_string(), Value::String("0".to_string())),
                ("rootHash".to_string(), Value::String(b64(&root_hash))),
                ("treeSize".to_string(), Value::String("1".to_string())),
                ("hashes".to_string(), Value::Array(Vec::new())),
                (
                    "checkpoint".to_string(),
                    Value::Object(vec![(
                        "envelope".to_string(),
                        Value::String(checkpoint_envelope),
                    )]),
                ),
            ]),
        ),
        (
            "canonicalizedBody".to_string(),
            Value::String(b64(canonical_body)),
        ),
    ]);

    let bundle_doc = Value::Object(vec![
        (
            "mediaType".to_string(),
            Value::String("application/vnd.dev.sigstore.bundle+json;version=0.3".to_string()),
        ),
        (
            "verificationMaterial".to_string(),
            Value::Object(vec![
                (
                    "x509CertificateChain".to_string(),
                    Value::Object(vec![(
                        "certificates".to_string(),
                        Value::Array(vec![
                            Value::Object(vec![(
                                "rawBytes".to_string(),
                                Value::String(b64(&leaf_der)),
                            )]),
                            Value::Object(vec![(
                                "rawBytes".to_string(),
                                Value::String(b64(&root_der)),
                            )]),
                        ]),
                    )]),
                ),
                ("tlogEntries".to_string(), Value::Array(vec![tlog_entry])),
            ]),
        ),
        (
            "dsseEnvelope".to_string(),
            Value::Object(vec![
                (
                    "payloadType".to_string(),
                    Value::String(payload_type.to_string()),
                ),
                ("payload".to_string(), Value::String(b64(&payload))),
                (
                    "signatures".to_string(),
                    Value::Array(vec![Value::Object(vec![(
                        "sig".to_string(),
                        Value::String(b64(&dsse_sig)),
                    )])]),
                ),
            ]),
        ),
    ]);
    let bundle = dir.join("bundle.json");
    fs::write(&bundle, tebako_json::to_string(&bundle_doc)).unwrap();

    Fixture {
        dir,
        bundle,
        artifact,
        log_spki,
        root_der,
        other_log_spki: other_log_key.spki(),
        payload_digest_b64: b64(&sha256(&payload)),
    }
}

fn anchored_options(fx: &Fixture) -> tebako_verify::sigstore::SigstoreOptions {
    tebako_verify::sigstore::SigstoreOptions {
        artifacts: vec![fx.artifact.clone()],
        log_keys: vec![fx.log_spki.clone()],
        fulcio_root: Some(fx.root_der.clone()),
        require_anchored: true,
        now_unix: None,
    }
}

// ---------------------------------------------------------------------
// sigstore-bundle verification
// ---------------------------------------------------------------------

#[test]
fn a_real_bundle_verifies_anchored_end_to_end() {
    let fx = build_fixture("anchored", b"probe artifact bytes");
    let report =
        tebako_verify::sigstore::verify_file(&fx.bundle, &anchored_options(&fx)).expect("verify");
    assert_eq!(report.kind, "dsse");
    assert!(report.signature_verified);
    assert_eq!(report.key_source, "certificate");
    assert!(report.tlog.inclusion_proof, "the Merkle proof verifies");
    assert!(report.tlog.checkpoint, "the checkpoint note verifies");
    assert_eq!(report.tlog.tree_size, Some(1));
    assert_eq!(report.tlog.log_index, Some(0));
    assert_eq!(report.tlog.set, "verified");
    assert_eq!(report.tlog.log_key, "pinned");
    assert_eq!(report.tlog.kind.as_deref(), Some("dsse"));
    let cert = report.certificate.as_ref().expect("a certificate");
    assert_eq!(cert.chain_len, 2);
    assert_eq!(cert.chain, "anchored");
    assert_eq!(cert.spki_alg, "ecdsa-p256");
    assert!(report.anchored);
    assert_eq!(report.artifacts.len(), 1);
    assert_eq!(
        report.artifacts[0].subject.as_deref(),
        Some("probe-1.0.0.tfs")
    );
    assert_eq!(report.subjects.len(), 1);
    assert_eq!(report.subjects[0].0, "probe-1.0.0.tfs");

    // the JSON document carries the same facts
    let json = report.to_json();
    assert_eq!(json.find("anchored"), Some(&Value::Bool(true)));
    assert_eq!(
        json.find("tlog").unwrap().find("inclusion_proof"),
        Some(&Value::Bool(true))
    );
    let _ = fs::remove_dir_all(&fx.dir);
}

#[test]
fn an_unanchored_bundle_is_reported_unanchored_and_refused_when_required() {
    let fx = build_fixture("unanchored", b"probe artifact bytes");
    let options = tebako_verify::sigstore::SigstoreOptions {
        artifacts: vec![fx.artifact.clone()],
        ..Default::default()
    };
    let report = tebako_verify::sigstore::verify_file(&fx.bundle, &options).expect("verify");
    assert!(report.signature_verified);
    assert!(report.tlog.inclusion_proof);
    assert!(!report.anchored, "no anchor was pinned");
    assert_eq!(report.tlog.log_key, "unanchored");
    assert_eq!(report.tlog.set, "unanchored");
    assert_eq!(report.certificate.as_ref().unwrap().chain, "self-carried");

    // --require-anchored refuses it (72)
    let strict = tebako_verify::sigstore::SigstoreOptions {
        require_anchored: true,
        ..options.clone()
    };
    let e = tebako_verify::sigstore::verify_file(&fx.bundle, &strict).unwrap_err();
    assert_eq!(e.code, 72, "{}", e.message);
    assert!(e.message.contains("not anchored"), "{}", e.message);

    // a pinned log key that is NOT the bundle's log → 72
    let wrong_log = tebako_verify::sigstore::SigstoreOptions {
        log_keys: vec![fx.other_log_spki.clone()],
        ..options
    };
    let e = tebako_verify::sigstore::verify_file(&fx.bundle, &wrong_log).unwrap_err();
    assert_eq!(e.code, 72, "{}", e.message);
    let _ = fs::remove_dir_all(&fx.dir);
}

#[test]
fn a_wrong_artifact_is_a_digest_mismatch_and_a_stranger_is_uncovered() {
    let fx = build_fixture("artifact", b"probe artifact bytes");
    let tampered = fx.dir.join("tampered-1.0.0").join("probe-1.0.0.tfs");
    fs::create_dir_all(tampered.parent().unwrap()).unwrap();
    fs::write(&tampered, b"other bytes").unwrap();
    let options = tebako_verify::sigstore::SigstoreOptions {
        artifacts: vec![tampered],
        log_keys: vec![fx.log_spki.clone()],
        fulcio_root: Some(fx.root_der.clone()),
        require_anchored: true,
        now_unix: None,
    };
    let e = tebako_verify::sigstore::verify_file(&fx.bundle, &options).unwrap_err();
    assert_eq!(e.code, 70, "{}", e.message);
    assert!(e.message.contains("digest mismatch"), "{}", e.message);

    let stranger = fx.dir.join("stranger.bin");
    fs::write(&stranger, b"stranger bytes").unwrap();
    let options = tebako_verify::sigstore::SigstoreOptions {
        artifacts: vec![stranger],
        ..anchored_options(&fx)
    };
    let e = tebako_verify::sigstore::verify_file(&fx.bundle, &options).unwrap_err();
    assert_eq!(e.code, 83, "{}", e.message);
    let _ = fs::remove_dir_all(&fx.dir);
}

fn get_path<'a>(root: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut current = root;
    for key in path {
        current = match current {
            Value::Object(members) => members.iter().find(|(k, _)| k == key).map(|(_, v)| v)?,
            Value::Array(items) => items.get(key.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

fn set_path(root: &mut Value, path: &[&str], new: Value) -> bool {
    let Some((first, rest)) = path.split_first() else {
        *root = new;
        return true;
    };
    match root {
        Value::Object(members) => {
            for (key, value) in members.iter_mut() {
                if key == first {
                    return set_path(value, rest, new);
                }
            }
            false
        }
        Value::Array(items) => match first.parse::<usize>() {
            Ok(index) => match items.get_mut(index) {
                Some(item) => set_path(item, rest, new),
                None => false,
            },
            Err(_) => false,
        },
        _ => false,
    }
}

#[test]
fn a_tampered_signature_payload_or_tlog_body_is_refused() {
    let fx = build_fixture("tamper", b"probe artifact bytes");
    let text = fs::read_to_string(&fx.bundle).unwrap();
    let doc = tebako_json::parse(&text).unwrap();

    // 1. flip the last byte of the DSSE signature → 71
    let sig_b64 = get_path(&doc, &["dsseEnvelope", "signatures", "0", "sig"])
        .and_then(Value::as_string)
        .unwrap();
    let mut sig = B64.decode(&sig_b64).unwrap();
    let last = sig.len() - 1;
    sig[last] ^= 0x01;
    let mut broken = doc.clone();
    assert!(set_path(
        &mut broken,
        &["dsseEnvelope", "signatures", "0", "sig"],
        Value::String(b64(&sig)),
    ));
    let broken_path = fx.dir.join("broken-sig.json");
    fs::write(&broken_path, tebako_json::to_string(&broken)).unwrap();
    let e = tebako_verify::sigstore::verify_file(&broken_path, &anchored_options(&fx)).unwrap_err();
    assert_eq!(e.code, 71, "{}", e.message);

    // 2. a different DSSE payload — the signature no longer verifies → 71
    let payload_b64 = get_path(&doc, &["dsseEnvelope", "payload"])
        .and_then(Value::as_string)
        .unwrap();
    let mut payload = B64.decode(&payload_b64).unwrap();
    payload.push(b' ');
    let mut altered = doc.clone();
    assert!(set_path(
        &mut altered,
        &["dsseEnvelope", "payload"],
        Value::String(b64(&payload)),
    ));
    let altered_path = fx.dir.join("altered-payload.json");
    fs::write(&altered_path, tebako_json::to_string(&altered)).unwrap();
    let e =
        tebako_verify::sigstore::verify_file(&altered_path, &anchored_options(&fx)).unwrap_err();
    assert_eq!(e.code, 71, "{}", e.message);

    // 3. the tlog body commits to a different payload digest → 70 (the
    //    entry no longer binds the bundle's content; the Merkle proof
    //    also breaks, both are the digest class)
    let body_b64 = get_path(
        &doc,
        &[
            "verificationMaterial",
            "tlogEntries",
            "0",
            "canonicalizedBody",
        ],
    )
    .and_then(Value::as_string)
    .unwrap();
    let body_text = String::from_utf8(B64.decode(&body_b64).unwrap()).unwrap();
    let altered_body = body_text.replace(&fx.payload_digest_b64, &b64(&[0u8; 32]));
    assert_ne!(
        body_text, altered_body,
        "the body carries the payload digest"
    );
    let mut swapped = doc.clone();
    assert!(set_path(
        &mut swapped,
        &[
            "verificationMaterial",
            "tlogEntries",
            "0",
            "canonicalizedBody",
        ],
        Value::String(b64(altered_body.as_bytes())),
    ));
    let swapped_path = fx.dir.join("swapped-body.json");
    fs::write(&swapped_path, tebako_json::to_string(&swapped)).unwrap();
    let e =
        tebako_verify::sigstore::verify_file(&swapped_path, &anchored_options(&fx)).unwrap_err();
    assert_eq!(e.code, 70, "{}", e.message);
    let _ = fs::remove_dir_all(&fx.dir);
}

// ---------------------------------------------------------------------
// The CLI surface (provenance / sigstore-bundle / policy)
// ---------------------------------------------------------------------

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako-verify"))
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(args: &[&str]) -> Run {
    let out = Command::new(bin())
        .args(args)
        .env_remove("TEBAKO_HOME")
        .env("TEBAKO_HOME", "/nonexistent/tebako-home-must-not-be-used")
        .output()
        .expect("spawn tebako-verify");
    Run {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn json_of(run: &Run) -> Value {
    tebako_json::parse(run.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout is not a JSON document ({e}):\nstdout: {}\nstderr: {}",
            run.stdout, run.stderr
        )
    })
}

#[test]
fn the_cli_verifies_a_provenance_statement_and_its_artifact() {
    let dir = scratch("cli-provenance");
    let artifact = dir.join("probe-1.0.0.tfs");
    fs::write(&artifact, b"probe artifact bytes").unwrap();
    let sha = hex(&sha256(b"probe artifact bytes"));
    let statement =
        tebako_verify::provenance::render(&tebako_verify::provenance::ProvenanceInput {
            name: "probe".to_string(),
            version: "1.0.0".to_string(),
            release: "tfs:github:acme/probe:1.0.0".to_string(),
            source: Some("acme/probe@0123abcd".to_string()),
            recipe: None,
            registry: None,
            subjects: vec![("probe-1.0.0.tfs".to_string(), sha.clone())],
            timestamp: Some("2027-01-01T00:00:00Z".to_string()),
        })
        .unwrap();
    let path = dir.join("provenance.intoto.json");
    fs::write(&path, &statement).unwrap();

    let r = run(&[
        "provenance",
        path.to_str().unwrap(),
        "--artifact",
        artifact.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let doc = json_of(&r);
    let result = doc.find("result").unwrap();
    assert_eq!(
        result.find("predicate_type").unwrap().as_string().unwrap(),
        "https://slsa.dev/provenance/v1.1"
    );
    assert_eq!(
        result.find("build_type").unwrap().as_string().unwrap(),
        "https://tebako.org/attestations/publish/v1"
    );
    assert_eq!(
        result.find("builder_id").unwrap().as_string().unwrap(),
        "https://tebako.org/builder/tebako-publish/v1"
    );
    assert_eq!(
        result.find("artifacts").unwrap(),
        &Value::Array(vec![Value::Object(vec![
            (
                "path".to_string(),
                Value::String(artifact.display().to_string())
            ),
            ("sha256".to_string(), Value::String(sha.clone())),
            (
                "subject".to_string(),
                Value::String("probe-1.0.0.tfs".to_string())
            ),
        ])])
    );

    // a same-named artifact with different bytes is a digest mismatch (70)
    let tampered = dir.join("tampered").join("probe-1.0.0.tfs");
    fs::create_dir_all(tampered.parent().unwrap()).unwrap();
    fs::write(&tampered, b"tampered bytes").unwrap();
    let r = run(&[
        "provenance",
        path.to_str().unwrap(),
        "--artifact",
        tampered.to_str().unwrap(),
    ]);
    assert_eq!(r.code, 70, "{}\n{}", r.stdout, r.stderr);

    // a stranger file is not covered by the statement (83)
    let stranger = dir.join("stranger.bin");
    fs::write(&stranger, b"stranger").unwrap();
    let r = run(&[
        "provenance",
        path.to_str().unwrap(),
        "--artifact",
        stranger.to_str().unwrap(),
    ]);
    assert_eq!(r.code, 83, "{}\n{}", r.stdout, r.stderr);

    // a malformed statement is refused (65)
    let bad = dir.join("bad.json");
    fs::write(&bad, "{\"_type\":\"https://in-toto.io/Statement/v0.2\"}").unwrap();
    let r = run(&["provenance", bad.to_str().unwrap()]);
    assert_eq!(r.code, 65, "{}\n{}", r.stdout, r.stderr);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_cli_verifies_a_sigstore_bundle_anchored_over_the_command_line() {
    let fx = build_fixture("cli-sigstore", b"probe artifact bytes");
    let log_key_path = fx.dir.join("log-key.der");
    fs::write(&log_key_path, &fx.log_spki).unwrap();
    let root_path = fx.dir.join("fulcio-root.der");
    fs::write(&root_path, &fx.root_der).unwrap();

    let r = run(&[
        "sigstore-bundle",
        fx.bundle.to_str().unwrap(),
        "--artifact",
        fx.artifact.to_str().unwrap(),
        "--log-key",
        log_key_path.to_str().unwrap(),
        "--fulcio-root",
        root_path.to_str().unwrap(),
        "--require-anchored",
        "--json",
    ]);
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    let doc = json_of(&r);
    let result = doc.find("result").unwrap();
    assert_eq!(result.find("anchored"), Some(&Value::Bool(true)));
    assert_eq!(
        result.find("tlog").unwrap().find("inclusion_proof"),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        result
            .find("tlog")
            .unwrap()
            .find("set")
            .unwrap()
            .as_string()
            .unwrap(),
        "verified"
    );
    assert_eq!(
        result
            .find("certificate")
            .unwrap()
            .find("chain")
            .unwrap()
            .as_string()
            .unwrap(),
        "anchored"
    );

    // without anchors: exit 0 but the summary says UNANCHORED
    let r = run(&[
        "sigstore-bundle",
        fx.bundle.to_str().unwrap(),
        "--artifact",
        fx.artifact.to_str().unwrap(),
    ]);
    assert_eq!(r.code, 0, "{}\n{}", r.stdout, r.stderr);
    assert!(r.stdout.contains("UNANCHORED"), "{}", r.stdout);

    // --require-anchored without anchors: exit 72
    let r = run(&[
        "sigstore-bundle",
        fx.bundle.to_str().unwrap(),
        "--artifact",
        fx.artifact.to_str().unwrap(),
        "--require-anchored",
    ]);
    assert_eq!(r.code, 72, "{}\n{}", r.stdout, r.stderr);

    // a non-bundle file: exit 65
    let not_bundle = fx.dir.join("not-a-bundle.json");
    fs::write(&not_bundle, "{\"mediaType\":\"application/json\"}").unwrap();
    let r = run(&["sigstore-bundle", not_bundle.to_str().unwrap()]);
    assert_eq!(r.code, 65, "{}\n{}", r.stdout, r.stderr);
    let _ = fs::remove_dir_all(&fx.dir);
}
