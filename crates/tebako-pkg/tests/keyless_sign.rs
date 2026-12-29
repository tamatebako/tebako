//! `tebako-pkg sign --keyless` end-to-end (spec 09 §11.8, tebako#1381):
//! a REAL loopback signing authority (scripted) and the real binary —
//! the OIDC token request, the request header, the response/refusal
//! envelopes, the attestation verification, the written arms and the
//! `event=keyless-sign` journal row. Plus the §11.7 passphrase-protected
//! key-file fallback through the same binary.

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tebako_signer::keyless::{
    parse_attestation, request_from_header, sha256_hex, sign_attestation, ArmSignature,
    Attestation, Identity, CLASSICAL_ARM, OIDC_ISSUER, PQC_ARM,
};

const ARTIFACT: &str = "tebako-runtime-0.17.0-ruby-4.0.7-macos-arm64";
const AUDIENCE: &str = "tebako-release";
const REQUEST_TOKEN: &str = "the-oidc-request-token";
const JWT: &str = "eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJyZXBvOnRhbWF0ZWJha28vdGViYWtvLXJ1bnRpbWUtcnVieTpyZWY6cmVmc190YWdzL3YwLjE3LjAifQ.c2lnbmF0dXJl";

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako-pkg"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-pkg-keyless-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[derive(Clone)]
struct RootLike {
    instrument: Vec<u8>,
    public: Vec<u8>,
    primary_fp: String,
    primary_keyid: String,
    subkey_keyid: String,
    pqc: Option<(String, Vec<u8>)>,
}

fn keyid_of(fp: &str) -> String {
    let bytes = tebako_signer::keyid_bytes_from_fingerprint(fp).unwrap();
    tebako_signer::hex_lower(&bytes)
}

/// The classical root-shaped instrument: certify-only Ed25519 primary +
/// Ed25519 signing subkey, exported as the authority's signing cut.
fn classical_root() -> RootLike {
    let ctx = rnp::Context::new().unwrap();
    let primary = rnp::KeyBuilder::new(rnp::Algorithm::Eddsa)
        .hash(rnp::Hash::Sha256)
        .userid("tebako test authority <authority@tebako.invalid>")
        .add_usage(rnp::KeyUsage::Certify)
        .build(&ctx)
        .unwrap();
    let primary_fp = primary.fingerprint().unwrap();
    rnp::SubkeyBuilder::new(rnp::Algorithm::Eddsa)
        .add_usage(rnp::KeyUsage::Sign)
        .build(&ctx, &primary)
        .unwrap();
    let primary = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(&primary_fp))
        .unwrap()
        .unwrap();
    let public = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS)
        .unwrap();
    let secret = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS)
        .unwrap();
    let instrument = tebako_signer::pqc::export_signing_instrument(&secret).unwrap();
    let subkey_fp = primary
        .subkeys()
        .unwrap()
        .into_iter()
        .next()
        .unwrap()
        .fingerprint()
        .unwrap();
    RootLike {
        instrument,
        public,
        primary_keyid: keyid_of(&primary_fp),
        subkey_keyid: keyid_of(&subkey_fp),
        primary_fp,
        pqc: None,
    }
}

/// The dual-mode root-shaped instrument: classical + composite arms.
fn dual_root() -> RootLike {
    let dm = tebako_signer::pqc::generate_dual_mode_key(
        "tebako test authority (dual) <dual@tebako.invalid>",
    )
    .unwrap();
    let instrument = tebako_signer::pqc::export_signing_instrument(&dm.secret_key).unwrap();
    RootLike {
        instrument,
        public: dm.public_key.clone(),
        primary_keyid: keyid_of(&dm.primary_fingerprint),
        subkey_keyid: keyid_of(&dm.classical_sub_fingerprint),
        primary_fp: dm.primary_fingerprint.clone(),
        pqc: Some((dm.pqc_sub_fingerprint.clone(), dm.secret_key.clone())),
    }
}

#[derive(Debug, Clone)]
struct Heard {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Heard {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

struct ServerConfig {
    root: RootLike,
    /// Arms the authority can serve.
    served_arms: Vec<String>,
    /// Programmed refusal: status + code.
    refusal: Option<(u16, String)>,
    /// Tamper the attestation: validly re-sign it with a wrong nonce.
    wrong_nonce: bool,
    /// Override the OIDC token endpoint's answer.
    oidc_override: Option<(u16, String)>,
    /// Every request heard so far.
    heard: Vec<Heard>,
}

impl ServerConfig {
    fn new(root: RootLike, served_arms: &[&str]) -> Self {
        Self {
            root,
            served_arms: served_arms.iter().map(|s| s.to_string()).collect(),
            refusal: None,
            wrong_nonce: false,
            oidc_override: None,
            heard: Vec::new(),
        }
    }
}

struct Authority {
    address: String,
    state: Arc<Mutex<ServerConfig>>,
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl Authority {
    fn start(config: ServerConfig) -> Self {
        let state = Arc::new(Mutex::new(config));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let state_thread = Arc::clone(&state);
        let join = std::thread::spawn(move || {
            while !stop_thread.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => serve(stream, &state_thread),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            address: format!("127.0.0.1:{port}"),
            state,
            stop,
            join: Some(join),
        }
    }

    fn base_url(&self) -> String {
        format!("http://{}", self.address)
    }

    fn oidc_url(&self) -> String {
        format!("http://{}/oidc?api-version=2.0", self.address)
    }

    fn heard(&self) -> Vec<Heard> {
        self.state.lock().unwrap().heard.clone()
    }
}

impl Drop for Authority {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn identity() -> Identity {
    Identity {
        issuer: OIDC_ISSUER.into(),
        subject: "repo:tamatebako/tebako-runtime-ruby:ref:refs/tags/v0.17.0".into(),
        repository: "tamatebako/tebako-runtime-ruby".into(),
        repository_id: "939148746".into(),
        repository_owner_id: "87628837".into(),
        workflow_ref:
            "tamatebako/tebako-runtime-ruby/.github/workflows/publish.yml@refs/heads/main".into(),
        job_workflow_ref:
            "tamatebako/tebako-runtime-ruby/.github/workflows/_build-platform.yml@refs/heads/main"
                .into(),
        ref_name: "refs/tags/v0.17.0".into(),
        sha: "0123456789abcdef0123456789abcdef01234567".into(),
        event_name: "push".into(),
        run_id: "1234567890".into(),
        run_attempt: "1".into(),
        environment: String::new(),
        runner_environment: "github-hosted".into(),
    }
}

fn armor(sig: &[u8]) -> Vec<u8> {
    rnp::armor_bytes(sig, rnp::ops::ArmorType::Signature).unwrap()
}

fn refusal_body(code: &str, detail: &str) -> String {
    format!(
        "{{\"format\":\"TEBAKO-SIGN-REFUSAL-V1\",\"code\":{},\"detail\":{}}}",
        json_string(code),
        json_string(detail)
    )
}

/// One connection: read the request, record it, answer per the script.
fn serve(mut stream: TcpStream, state: &Arc<Mutex<ServerConfig>>) {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut pending: Vec<u8> = Vec::new();
    let head_end = loop {
        if let Some(pos) = pending.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        let mut buf = [0u8; 4096];
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => pending.extend_from_slice(&buf[..n]),
        }
    };
    let head = String::from_utf8_lossy(&pending[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut headers = Vec::new();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_string();
            let value = value.trim().to_string();
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.parse().unwrap_or(0);
            }
            headers.push((name, value));
        }
    }
    let mut body = pending[head_end..].to_vec();
    while body.len() < content_length {
        let mut buf = [0u8; 8192];
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&buf[..n]),
        }
    }
    body.truncate(content_length);
    let heard = Heard {
        method,
        path,
        headers,
        body,
    };
    let reply = {
        let mut guard = state.lock().unwrap();
        let reply = answer(&guard, &heard);
        guard.heard.push(heard);
        reply
    };
    let (status, reason, body) = reply;
    let mut response = format!(
        "HTTP/1.1 {status} {reason}\r\ncontent-length: {}\r\nconnection: close\r\n",
        body.len()
    );
    if status == 200 && body.first() == Some(&b'{') {
        response.push_str("content-type: application/json\r\n");
    }
    response.push_str("\r\n");
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.write_all(&body);
    let _ = stream.flush();
}

fn answer(state: &ServerConfig, heard: &Heard) -> (u16, &'static str, Vec<u8>) {
    if heard.method == "GET" && heard.path.starts_with("/oidc") {
        if let Some((status, body)) = &state.oidc_override {
            return (*status, "Error", body.clone().into_bytes());
        }
        let authorized =
            heard.header("authorization") == Some(format!("Bearer {REQUEST_TOKEN}").as_str());
        if !authorized || !heard.path.contains(&format!("audience={AUDIENCE}")) {
            return (401, "Unauthorized", b"{\"error\":\"bad request\"}".to_vec());
        }
        return (
            200,
            "OK",
            format!("{{\"value\":{}}}", json_string(JWT)).into_bytes(),
        );
    }
    if heard.method == "POST" && heard.path == "/v1/sign" {
        if heard.header("authorization") != Some(format!("Bearer {JWT}").as_str()) {
            return (
                401,
                "Unauthorized",
                refusal_body("oidc-token-invalid", "bad bearer").into_bytes(),
            );
        }
        let Some(header) = heard.header("x-tebako-sign-request") else {
            return (
                400,
                "Bad Request",
                refusal_body("request-malformed", "no request header").into_bytes(),
            );
        };
        let Ok(request) = request_from_header(header) else {
            return (
                400,
                "Bad Request",
                refusal_body("request-malformed", "unparseable request").into_bytes(),
            );
        };
        if request.check_bytes(&heard.body).is_err() {
            return (
                400,
                "Bad Request",
                refusal_body("digest-mismatch", "bytes differ").into_bytes(),
            );
        }
        if let Some((status, code)) = &state.refusal {
            return (
                *status,
                "Forbidden",
                refusal_body(code, "scripted refusal").into_bytes(),
            );
        }
        let mut signatures: Vec<(String, Vec<u8>)> = Vec::new();
        for arm in &request.arms {
            if !state.served_arms.iter().any(|a| a == arm) {
                return (
                    403,
                    "Forbidden",
                    refusal_body("arm-unavailable", "arm not served").into_bytes(),
                );
            }
            if arm == CLASSICAL_ARM {
                let sig = tebako_signer::sign_detached(
                    &heard.body,
                    &state.root.instrument,
                    &state.root.primary_fp,
                )
                .unwrap();
                signatures.push((CLASSICAL_ARM.to_string(), armor(&sig)));
            } else if arm == PQC_ARM {
                let (pqc_fp, instrument) = state.root.pqc.as_ref().unwrap();
                // Sign the pqc arm with the dual-mode instrument (the
                // export carries both subkey secrets).
                let sig = tebako_signer::sign_detached(&heard.body, instrument, pqc_fp).unwrap();
                signatures.push((PQC_ARM.to_string(), armor(&sig)));
            }
        }
        let arms: Vec<ArmSignature> = signatures
            .iter()
            .map(|(arm, asc)| ArmSignature {
                arm: arm.clone(),
                signature_sha256: sha256_hex(asc),
            })
            .collect();
        let mut att = Attestation {
            artifact: request.artifact.clone(),
            digest: request.digest.clone(),
            request_sha256: sha256_hex(&request.render().unwrap()),
            signer_keyid: state.root.primary_keyid.clone(),
            signing_subkey_keyid: state.root.subkey_keyid.clone(),
            arms,
            identity: identity(),
            issued_at: 1_800_000_030,
            nonce: request.nonce.clone(),
        };
        if state.wrong_nonce {
            att.nonce = "f".repeat(32);
        }
        let envelope =
            sign_attestation(&att, &state.root.instrument, &state.root.primary_fp).unwrap();
        let sigs: Vec<String> = signatures
            .iter()
            .map(|(arm, asc)| {
                format!(
                    "{{\"arm\":{},\"asc\":{}}}",
                    json_string(arm),
                    json_string(&String::from_utf8_lossy(asc))
                )
            })
            .collect();
        let response = format!(
            "{{\"format\":\"TEBAKO-SIGN-RESPONSE-V1\",\"signatures\":[{}],\"attestation\":{}}}",
            sigs.join(","),
            json_string(&String::from_utf8_lossy(&envelope))
        );
        return (200, "OK", response.into_bytes());
    }
    (404, "Not Found", b"{}".to_vec())
}

/// Register the authority's public key into the home's trusted keyring
/// (the keyring `tebako-pkg verify` and the keyless verb verify against).
fn setup_home(root: &RootLike) -> PathBuf {
    let home = scratch("home");
    tebako_signer::register_trusted(&home, &root.public).unwrap();
    home
}

fn write_artifact(dir: &Path) -> (PathBuf, Vec<u8>) {
    let data = b"the runtime package bytes tebako-keyless signs\n".to_vec();
    let path = dir.join(ARTIFACT);
    std::fs::write(&path, &data).unwrap();
    (path, data)
}

fn run_sign(args: &[&str], home: &Path, cwd: &Path, envs: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(bin());
    cmd.arg("sign").args(args).current_dir(cwd);
    // Isolate the ambient environment: no home, no OIDC endpoint, no
    // authority, no passphrase unless the test sets them.
    for var in [
        "TEBAKO_HOME",
        "TEBAKO_SIGNING_AUTHORITY",
        "TEBAKO_SIGNING_AUDIENCE",
        "ACTIONS_ID_TOKEN_REQUEST_URL",
        "ACTIONS_ID_TOKEN_REQUEST_TOKEN",
        "TEBAKO_SIGNING_KEY_PASSPHRASE",
        "TEBAKO_SIGNING_KEY_PASSPHRASE_FILE",
    ] {
        cmd.env_remove(var);
    }
    cmd.env("TEBAKO_HOME", home);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn keyring_of(home: &Path) -> Vec<u8> {
    tebako_signer::verification_keyring(home).unwrap()
}

#[test]
fn keyless_sign_writes_the_arm_attestation_and_journals() {
    let root = classical_root();
    let home = setup_home(&root);
    let work = scratch("work");
    let (_, data) = write_artifact(&work);
    let authority = Authority::start(ServerConfig::new(root.clone(), &[CLASSICAL_ARM]));
    let base = authority.base_url();

    let out = run_sign(
        &[
            "--keyless",
            "--authority",
            &base,
            "--audience",
            AUDIENCE,
            "--no-sums",
            ARTIFACT,
        ],
        &home,
        &work,
        &[
            ("ACTIONS_ID_TOKEN_REQUEST_URL", &authority.oidc_url()),
            ("ACTIONS_ID_TOKEN_REQUEST_TOKEN", REQUEST_TOKEN),
        ],
    );
    assert!(
        out.status.success(),
        "keyless sign failed: {}",
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(
        text.contains(&format!(
            "signed 1 artifact(s) with key {}",
            root.primary_keyid
        )),
        "{text}"
    );
    assert!(
        text.contains(
            "identity: repository=tamatebako/tebako-runtime-ruby repository_id=939148746"
        ),
        "{text}"
    );
    assert!(
        text.contains(&format!("event=keyless-sign artifact={ARTIFACT} ")),
        "{text}"
    );

    // The arm verifies Trusted against the unchanged keyring.
    let asc = std::fs::read(work.join(format!("{ARTIFACT}.asc"))).expect("the .asc is written");
    let dearmored = rnp::dearmor_bytes(&asc).unwrap();
    match tebako_signer::verify_detached_full(&keyring_of(&home), &data, &dearmored).unwrap() {
        tebako_signer::VerifyOutcome::Trusted(keyid) => assert_eq!(keyid, root.subkey_keyid),
        other => panic!("the .asc must verify Trusted: {other:?}"),
    }
    assert!(
        !work.join(format!("{ARTIFACT}.pqc.asc")).exists(),
        "a classical-only answer writes no pqc arm"
    );
    let envelope =
        std::fs::read(work.join(format!("{ARTIFACT}.attestation"))).expect("attestation written");
    let (attestation, _, _) = parse_attestation(&envelope).expect("the attestation parses");
    assert_eq!(attestation.artifact, ARTIFACT);
    assert_eq!(attestation.digest, format!("sha256:{}", sha256_hex(&data)));
    assert_eq!(attestation.signer_keyid, root.primary_keyid);
    assert_eq!(attestation.signing_subkey_keyid, root.subkey_keyid);
    assert_eq!(attestation.identity.repository_id, "939148746");

    // The journal row (spec 09 §11.5): event=keyless-sign with the
    // identity, digest, signature hashes, keyids and nonce.
    let journal = std::fs::read_to_string(home.join("journal.log")).unwrap_or_default();
    let row = journal
        .lines()
        .find(|l| l.contains("event=keyless-sign"))
        .unwrap_or_else(|| panic!("no keyless-sign journal row: {journal}"));
    assert!(row.contains(&format!("artifact={ARTIFACT}")), "{row}");
    assert!(
        row.contains(&format!("digest=sha256:{}", sha256_hex(&data))),
        "{row}"
    );
    assert!(
        row.contains(&format!("signer_keyid={}", root.primary_keyid)),
        "{row}"
    );
    assert!(
        row.contains(&format!("signing_subkey_keyid={}", root.subkey_keyid)),
        "{row}"
    );
    assert!(
        row.contains(&format!("arm_classical={}", sha256_hex(&asc))),
        "{row}"
    );
    assert!(
        row.contains(&format!("nonce={}", attestation.nonce)),
        "{row}"
    );
    assert!(
        row.contains("repository=tamatebako/tebako-runtime-ruby"),
        "{row}"
    );
    assert!(row.contains("repository_id=939148746"), "{row}");
    assert!(row.contains("workflow_ref=tamatebako/tebako-runtime-ruby/.github/workflows/publish.yml@refs/heads/main"), "{row}");
    assert!(
        row.contains("identity_subject=repo:tamatebako/tebako-runtime-ruby:ref:refs/tags/v0.17.0"),
        "{row}"
    );

    // The wire: the token request carried the audience and the bearer;
    // the sign POST carried the request header naming the artifact.
    let heard = authority.heard();
    assert!(
        heard.iter().any(|h| h.method == "GET"
            && h.path
                .starts_with("/oidc?api-version=2.0&audience=tebako-release")
            && h.header("authorization") == Some(format!("Bearer {REQUEST_TOKEN}").as_str())),
        "{heard:?}"
    );
    let post = heard
        .iter()
        .find(|h| h.method == "POST")
        .expect("the sign POST");
    assert_eq!(post.path, "/v1/sign");
    assert_eq!(post.body, data);
    assert_eq!(
        post.header("authorization"),
        Some(format!("Bearer {JWT}").as_str())
    );
    assert_eq!(
        post.header("content-type"),
        Some("application/octet-stream")
    );
    let sent = request_from_header(post.header("x-tebako-sign-request").unwrap()).unwrap();
    assert_eq!(sent.artifact, ARTIFACT);
    assert_eq!(sent.digest, format!("sha256:{}", sha256_hex(&data)));
    assert_eq!(sent.arms, vec![CLASSICAL_ARM]);

    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn keyless_sign_writes_both_arms_when_the_authority_serves_pqc() {
    let root = dual_root();
    // The dual-mode keyring: verification_keyring carries the registered
    // public key.
    let home = setup_home(&root);
    let work = scratch("work-pqc");
    let (_, data) = write_artifact(&work);
    let authority = Authority::start(ServerConfig::new(
        RootLike {
            instrument: root.instrument.clone(),
            public: root.public.clone(),
            primary_fp: root.primary_fp.clone(),
            primary_keyid: root.primary_keyid.clone(),
            subkey_keyid: root.subkey_keyid.clone(),
            pqc: root.pqc.clone(),
        },
        &[CLASSICAL_ARM, PQC_ARM],
    ));
    let base = authority.base_url();

    let out = run_sign(
        &[
            "--keyless",
            "--authority",
            &base,
            "--audience",
            AUDIENCE,
            "--arms",
            "classical,pqc",
            "--no-sums",
            ARTIFACT,
        ],
        &home,
        &work,
        &[
            ("ACTIONS_ID_TOKEN_REQUEST_URL", &authority.oidc_url()),
            ("ACTIONS_ID_TOKEN_REQUEST_TOKEN", REQUEST_TOKEN),
        ],
    );
    assert!(
        out.status.success(),
        "keyless sign failed: {}",
        stderr(&out)
    );
    let keyring = keyring_of(&home);
    for suffix in [".asc", ".pqc.asc"] {
        let asc = std::fs::read(work.join(format!("{ARTIFACT}{suffix}")))
            .unwrap_or_else(|_| panic!("{ARTIFACT}{suffix} written"));
        let dearmored = rnp::dearmor_bytes(&asc).unwrap();
        assert!(
            matches!(
                tebako_signer::verify_detached_full(&keyring, &data, &dearmored).unwrap(),
                tebako_signer::VerifyOutcome::Trusted(_)
            ),
            "{suffix} must verify Trusted"
        );
    }
    let envelope = std::fs::read(work.join(format!("{ARTIFACT}.attestation"))).unwrap();
    let (attestation, _, _) = parse_attestation(&envelope).unwrap();
    assert!(attestation.arm_signature_sha256(CLASSICAL_ARM).is_some());
    assert!(attestation.arm_signature_sha256(PQC_ARM).is_some());
    let post = authority
        .heard()
        .into_iter()
        .find(|h| h.method == "POST")
        .unwrap();
    let sent = request_from_header(post.header("x-tebako-sign-request").unwrap()).unwrap();
    assert_eq!(sent.arms, vec![CLASSICAL_ARM, PQC_ARM]);

    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn keyless_sign_reads_the_authority_and_audience_from_the_env() {
    let root = classical_root();
    let home = setup_home(&root);
    let work = scratch("work-env");
    write_artifact(&work);
    let authority = Authority::start(ServerConfig::new(root.clone(), &[CLASSICAL_ARM]));
    let base = authority.base_url();

    let out = run_sign(
        &["--keyless", "--no-sums", ARTIFACT],
        &home,
        &work,
        &[
            ("TEBAKO_SIGNING_AUTHORITY", &base),
            ("TEBAKO_SIGNING_AUDIENCE", AUDIENCE),
            ("ACTIONS_ID_TOKEN_REQUEST_URL", &authority.oidc_url()),
            ("ACTIONS_ID_TOKEN_REQUEST_TOKEN", REQUEST_TOKEN),
        ],
    );
    assert!(
        out.status.success(),
        "keyless sign failed: {}",
        stderr(&out)
    );
    assert!(work.join(format!("{ARTIFACT}.asc")).is_file());

    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn keyless_sign_every_authority_refusal_fails_named_and_writes_nothing() {
    let root = classical_root();
    for code in [
        "oidc-token-invalid",
        "identity-not-authorized",
        "request-malformed",
        "digest-mismatch",
        "artifact-too-large",
        "arm-unavailable",
    ] {
        let home = setup_home(&root);
        let work = scratch("work-refusal");
        write_artifact(&work);
        let mut config = ServerConfig::new(root.clone(), &[CLASSICAL_ARM]);
        config.refusal = Some((403, code.to_string()));
        let authority = Authority::start(config);
        let base = authority.base_url();
        let out = run_sign(
            &[
                "--keyless",
                "--authority",
                &base,
                "--audience",
                AUDIENCE,
                "--no-sums",
                ARTIFACT,
            ],
            &home,
            &work,
            &[
                ("ACTIONS_ID_TOKEN_REQUEST_URL", &authority.oidc_url()),
                ("ACTIONS_ID_TOKEN_REQUEST_TOKEN", REQUEST_TOKEN),
            ],
        );
        assert!(
            !out.status.success(),
            "a {code} refusal must fail the verb: {}",
            stdout(&out)
        );
        let err = stderr(&out);
        assert!(err.contains("Error: sign failed:"), "{err}");
        assert!(err.contains(code), "expected `{code}` in: {err}");
        assert!(
            !work.join(format!("{ARTIFACT}.asc")).exists(),
            "{code}: no .asc on refusal"
        );
        assert!(
            !work.join(format!("{ARTIFACT}.attestation")).exists(),
            "{code}: no attestation on refusal"
        );
        let journal = std::fs::read_to_string(home.join("journal.log")).unwrap_or_default();
        assert!(
            !journal.contains("event=keyless-sign"),
            "{code}: no keyless-sign journal row on refusal: {journal}"
        );
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&work);
    }
}

#[test]
fn keyless_sign_missing_oidc_token_environment_is_named() {
    let root = classical_root();
    let home = setup_home(&root);
    let work = scratch("work-noidc");
    write_artifact(&work);
    let authority = Authority::start(ServerConfig::new(root.clone(), &[CLASSICAL_ARM]));
    let base = authority.base_url();
    let out = run_sign(
        &[
            "--keyless",
            "--authority",
            &base,
            "--audience",
            AUDIENCE,
            "--no-sums",
            ARTIFACT,
        ],
        &home,
        &work,
        &[],
    );
    assert!(!out.status.success());
    let err = stderr(&out);
    assert!(err.contains("oidc-token-unavailable"), "{err}");
    assert!(
        authority.heard().is_empty(),
        "no request leaves without a token"
    );
    assert!(!work.join(format!("{ARTIFACT}.asc")).exists());
    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn keyless_sign_rejects_a_tampered_attestation_named() {
    let root = classical_root();
    let home = setup_home(&root);
    let work = scratch("work-tamper");
    write_artifact(&work);
    let mut config = ServerConfig::new(root.clone(), &[CLASSICAL_ARM]);
    config.wrong_nonce = true;
    let authority = Authority::start(config);
    let base = authority.base_url();
    let out = run_sign(
        &[
            "--keyless",
            "--authority",
            &base,
            "--audience",
            AUDIENCE,
            "--no-sums",
            ARTIFACT,
        ],
        &home,
        &work,
        &[
            ("ACTIONS_ID_TOKEN_REQUEST_URL", &authority.oidc_url()),
            ("ACTIONS_ID_TOKEN_REQUEST_TOKEN", REQUEST_TOKEN),
        ],
    );
    assert!(!out.status.success());
    let err = stderr(&out);
    assert!(err.contains("binding-mismatch"), "{err}");
    assert!(!work.join(format!("{ARTIFACT}.asc")).exists());
    assert!(!work.join(format!("{ARTIFACT}.attestation")).exists());
    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn keyless_sign_requires_explicit_configuration_and_no_key_material() {
    let root = classical_root();
    let home = setup_home(&root);
    let work = scratch("work-config");
    write_artifact(&work);
    let authority = Authority::start(ServerConfig::new(root.clone(), &[CLASSICAL_ARM]));
    let base = authority.base_url();
    let oidc = [
        ("ACTIONS_ID_TOKEN_REQUEST_URL", authority.oidc_url()),
        ("ACTIONS_ID_TOKEN_REQUEST_TOKEN", REQUEST_TOKEN.to_string()),
    ];
    let oidc_refs: Vec<(&str, &str)> = oidc.iter().map(|(k, v)| (*k, v.as_str())).collect();

    // No authority configured.
    let out = run_sign(
        &["--keyless", "--audience", AUDIENCE, "--no-sums", ARTIFACT],
        &home,
        &work,
        &oidc_refs,
    );
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("missing-authority"),
        "{}",
        stderr(&out)
    );

    // No audience configured.
    let out = run_sign(
        &["--keyless", "--authority", &base, "--no-sums", ARTIFACT],
        &home,
        &work,
        &oidc_refs,
    );
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("missing-audience"),
        "{}",
        stderr(&out)
    );

    // The keyless mode reads no key material.
    let key_file = work.join("some.key");
    std::fs::write(&key_file, b"not even a key").unwrap();
    let out = run_sign(
        &[
            "--keyless",
            "--authority",
            &base,
            "--audience",
            AUDIENCE,
            "--key-file",
            key_file.to_str().unwrap(),
            "--no-sums",
            ARTIFACT,
        ],
        &home,
        &work,
        &oidc_refs,
    );
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("keyless mode reads no key material"),
        "{}",
        stderr(&out)
    );

    // --no-sums is required (the keyless verb signs the artifacts only).
    let out = run_sign(
        &[
            "--keyless",
            "--authority",
            &base,
            "--audience",
            AUDIENCE,
            ARTIFACT,
        ],
        &home,
        &work,
        &oidc_refs,
    );
    assert!(!out.status.success());
    assert!(stderr(&out).contains("--no-sums"), "{}", stderr(&out));

    // --authority without --keyless is a named usage error.
    let out = run_sign(
        &["--authority", &base, "--no-sums", ARTIFACT],
        &home,
        &work,
        &oidc_refs,
    );
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("only apply with --keyless"),
        "{}",
        stderr(&out)
    );

    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&work);
}

// ---------------------------------------------------------------------
// The §11.7 passphrase-protected key-file fallback
// ---------------------------------------------------------------------

fn generated_passphrase(tag: &str) -> String {
    // Generated at runtime so secret scanners do not flag a test fixture
    // as a hard-coded credential.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{tag}-{nanos:x}-{}", std::process::id())
}

/// Make a passphrase-protected armored secret key file.
fn protected_key_file(dir: &Path, password: &str) -> (PathBuf, Vec<u8>) {
    let ctx = rnp::Context::new().unwrap();
    let options = rnp::ProtectOptions::new().password(password);
    let key = rnp::KeyBuilder::new(rnp::Algorithm::Eddsa)
        .hash(rnp::Hash::Sha256)
        .userid("protected fallback key <fallback@tebako.invalid>")
        .add_usage(rnp::KeyUsage::Sign)
        .protection(&options)
        .build(&ctx)
        .unwrap();
    let public = key
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS)
        .unwrap();
    let secret = key
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS)
        .unwrap();
    let path = dir.join("fallback-key.asc");
    std::fs::write(&path, &secret).unwrap();
    (path, public)
}

#[test]
fn key_file_sign_with_a_protected_key_needs_the_right_passphrase() {
    let work = scratch("work-passphrase");
    let (artifact, data) = write_artifact(&work);
    let password = generated_passphrase("protected");
    let wrong_password = format!("{password}-wrong");
    let (key_file, public) = protected_key_file(&work, &password);
    let key_file_str = key_file.to_str().unwrap();
    let artifact_str = artifact.to_str().unwrap();

    // Missing passphrase: named, nothing signed.
    let home = scratch("home-passphrase-missing");
    let out = run_sign(
        &["--key-file", key_file_str, "--no-sums", artifact_str],
        &home,
        &work,
        &[],
    );
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("passphrase-missing"),
        "{}",
        stderr(&out)
    );
    assert!(!work.join(format!("{ARTIFACT}.asc")).exists());
    let _ = std::fs::remove_dir_all(&home);

    // Wrong passphrase: named, nothing signed.
    let home = scratch("home-passphrase-wrong");
    let out = run_sign(
        &["--key-file", key_file_str, "--no-sums", artifact_str],
        &home,
        &work,
        &[("TEBAKO_SIGNING_KEY_PASSPHRASE", wrong_password.as_str())],
    );
    assert!(!out.status.success());
    assert!(
        stderr(&out).contains("passphrase-invalid"),
        "{}",
        stderr(&out)
    );
    assert!(!work.join(format!("{ARTIFACT}.asc")).exists());
    let _ = std::fs::remove_dir_all(&home);

    // The right passphrase from the env source signs and verifies.
    let home = scratch("home-passphrase-ok");
    let out = run_sign(
        &["--key-file", key_file_str, "--no-sums", artifact_str],
        &home,
        &work,
        &[("TEBAKO_SIGNING_KEY_PASSPHRASE", password.as_str())],
    );
    assert!(out.status.success(), "sign failed: {}", stderr(&out));
    assert!(stdout(&out).contains("signed 1 artifact(s) with key"));
    let asc = std::fs::read(work.join(format!("{ARTIFACT}.asc"))).expect("the .asc is written");
    let dearmored = rnp::dearmor_bytes(&asc).unwrap();
    match tebako_signer::verify_detached_full(&public, &data, &dearmored).unwrap() {
        tebako_signer::VerifyOutcome::Trusted(_) => {}
        other => panic!("the protected key's .asc must verify Trusted: {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&home);

    // The passphrase from the file source also unlocks.
    let _ = std::fs::remove_file(work.join(format!("{ARTIFACT}.asc")));
    let pass_file = work.join("passphrase.txt");
    std::fs::write(&pass_file, format!("{password}\n")).unwrap();
    let home = scratch("home-passphrase-file");
    let out = run_sign(
        &["--key-file", key_file_str, "--no-sums", artifact_str],
        &home,
        &work,
        &[(
            "TEBAKO_SIGNING_KEY_PASSPHRASE_FILE",
            pass_file.to_str().unwrap(),
        )],
    );
    assert!(out.status.success(), "sign failed: {}", stderr(&out));
    assert!(work.join(format!("{ARTIFACT}.asc")).is_file());
    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_dir_all(&work);
}
