//! The structured audit event record and its CLI surface (spec 40 §5,
//! tebako#1352): `tebako audit --json` JSONL projection, `--json --follow`,
//! `tebako audit export` (JSONL / OTLP JSON / opt-in OTLP HTTP send),
//! `tebako audit verify` (hash chain/anchor + named findings), and the
//! privacy/redaction rules.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const LINES: [&str; 5] = [
    "1761000000 event=dispatch name=metanorma version=1.17.0 sha256=abc123 actor=alice parent=shim pid=1234 ppid=1 engine=ruby lang_version=3.3.6 runtime_sha256=def456 argv=[\"metanorma\",\"--output\",\"out.pdf\"] jail=strict resources=cpu=1 mount=/app signer=key1",
    "1761000001 event=start name=metanorma version=1.17.0 sha256=abc123 engine=ruby lang_version=3.3.6 runtime_sha256=def456",
    "1761000002 event=jail-deny path=/etc/shadow op=read source=policy.yaml",
    "1761000003 event=jail-resource bound=wall_seconds value=60 op=kill cause=wall source=manifest+user",
    "1761000004 event=exit exit_code=0 exit_name=ok duration_ms=123",
];

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

struct Fixture {
    dir: PathBuf,
    home: PathBuf,
    journal: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "tebako-cli-audit-events-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        let journal = dir.join("journal.log");
        fs::write(&journal, format!("{}\n", LINES.join("\n"))).unwrap();
        Fixture { dir, home, journal }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(tebako_bin());
        cmd.args(args)
            .env("TEBAKO_HOME", &self.home)
            .env("TEBAKO_JAIL_JOURNAL", &self.journal)
            .env_remove("TEBAKO_SIGN")
            .env_remove("TEBAKO_AUDIT_REDACT")
            .env_remove("TEBAKO_OTEL_ENDPOINT")
            .env_remove("HTTPS_PROXY")
            .env_remove("https_proxy")
            .env_remove("HTTP_PROXY")
            .env_remove("http_proxy")
            .env_remove("ALL_PROXY")
            .env_remove("all_proxy");
        cmd
    }

    fn run_with(
        &self,
        args: &[&str],
        envs: &[(&str, &str)],
        removed: &[&str],
    ) -> (i32, String, String) {
        let mut cmd = self.command(args);
        for (k, v) in envs {
            cmd.env(k, v);
        }
        for k in removed {
            cmd.env_remove(k);
        }
        let out = cmd.output().unwrap_or_else(|e| panic!("spawn failed: {e}"));
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        self.run_with(args, &[], &[])
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn parse_lines(stdout: &str) -> Vec<tebako_json::Value> {
    stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| tebako_json::parse(l).unwrap_or_else(|e| panic!("bad JSON line ({e}): {l}")))
        .collect()
}

fn strings(value: &tebako_json::Value, path: &[&str]) -> Option<Vec<String>> {
    let mut cur = value;
    for key in path {
        cur = cur.find(key)?;
    }
    let tebako_json::Value::Array(items) = cur else {
        return None;
    };
    Some(
        items
            .iter()
            .map(|v| v.as_string().expect("string array element"))
            .collect(),
    )
}

fn string_at(value: &tebako_json::Value, path: &[&str]) -> Option<String> {
    let mut cur = value;
    for key in path {
        cur = cur.find(key)?;
    }
    cur.as_string()
}

#[test]
fn audit_json_emits_schema_versioned_jsonl_records_with_every_field() {
    let fx = Fixture::new("schema");
    let (code, stdout, stderr) = fx.run(&["audit", "--json"]);
    assert_eq!(code, 0, "{stderr}");
    let records = parse_lines(&stdout);
    assert_eq!(records.len(), 5, "{stdout}");
    let required = [
        "schema_version",
        "timestamp",
        "unix",
        "event",
        "journal_event",
        "journal_id",
        "journal_line",
        "actor",
        "parent",
        "tool",
        "runtime",
        "argv",
        "policy",
        "mounts",
        "exit",
        "duration_ms",
        "signature",
        "detail",
    ];
    for (i, rec) in records.iter().enumerate() {
        for key in required {
            assert!(
                rec.find(key).is_some(),
                "record {i} missing {key}: {stdout}"
            );
        }
        assert_eq!(rec.find("schema_version").and_then(|v| v.as_u64()), Some(1));
        assert_eq!(
            rec.find("journal_line").and_then(|v| v.as_u64()),
            Some((i + 1) as u64)
        );
    }
    let dispatch = &records[0];
    assert_eq!(string_at(dispatch, &["event"]).as_deref(), Some("dispatch"));
    assert_eq!(
        string_at(dispatch, &["journal_event"]).as_deref(),
        Some("dispatch")
    );
    assert_eq!(
        string_at(dispatch, &["timestamp"]).as_deref(),
        Some("2025-10-20T22:40:00Z")
    );
    assert_eq!(
        dispatch.find("unix").and_then(|v| v.as_u64()),
        Some(1_761_000_000)
    );
    assert_eq!(
        string_at(dispatch, &["journal_id"]).map(|s| s.len()),
        Some(64)
    );
    assert_eq!(
        string_at(dispatch, &["actor", "name"]).as_deref(),
        Some("alice")
    );
    assert_eq!(
        dispatch
            .find("actor")
            .and_then(|a| a.find("pid"))
            .and_then(|v| v.as_u64()),
        Some(1234)
    );
    assert_eq!(
        string_at(dispatch, &["parent", "name"]).as_deref(),
        Some("shim")
    );
    assert_eq!(
        dispatch
            .find("parent")
            .and_then(|p| p.find("pid"))
            .and_then(|v| v.as_u64()),
        Some(1)
    );
    assert_eq!(
        string_at(dispatch, &["tool", "name"]).as_deref(),
        Some("metanorma")
    );
    assert_eq!(
        string_at(dispatch, &["tool", "version"]).as_deref(),
        Some("1.17.0")
    );
    assert_eq!(
        string_at(dispatch, &["tool", "digest"]).as_deref(),
        Some("abc123")
    );
    assert_eq!(
        string_at(dispatch, &["runtime", "engine"]).as_deref(),
        Some("ruby")
    );
    assert_eq!(
        string_at(dispatch, &["runtime", "version"]).as_deref(),
        Some("3.3.6")
    );
    assert_eq!(
        string_at(dispatch, &["runtime", "digest"]).as_deref(),
        Some("def456")
    );
    assert_eq!(
        strings(dispatch, &["argv"]),
        Some(vec![
            "metanorma".to_string(),
            "--output".to_string(),
            "out.pdf".to_string()
        ])
    );
    assert_eq!(
        string_at(dispatch, &["policy", "jail"]).as_deref(),
        Some("strict")
    );
    assert_eq!(
        string_at(dispatch, &["policy", "resources"]).as_deref(),
        Some("cpu=1")
    );
    assert_eq!(
        strings(dispatch, &["mounts"]),
        Some(vec!["/app".to_string()])
    );
    assert_eq!(
        string_at(dispatch, &["signature", "state"]).as_deref(),
        Some("signed")
    );
    assert_eq!(
        string_at(dispatch, &["signature", "signer"]).as_deref(),
        Some("key1")
    );

    let denial = &records[2];
    assert_eq!(string_at(denial, &["event"]).as_deref(), Some("denial"));
    assert_eq!(
        string_at(denial, &["journal_event"]).as_deref(),
        Some("jail-deny")
    );
    assert_eq!(
        string_at(denial, &["detail", "path"]).as_deref(),
        Some("/etc/shadow")
    );
    assert_eq!(
        string_at(denial, &["detail", "op"]).as_deref(),
        Some("read")
    );
    assert_eq!(
        string_at(denial, &["detail", "source"]).as_deref(),
        Some("policy.yaml")
    );
    assert_eq!(
        denial.find("exit").and_then(|e| e.find("code")),
        Some(&tebako_json::Value::Null)
    );

    let kill = &records[3];
    assert_eq!(
        string_at(kill, &["event"]).as_deref(),
        Some("resource-kill")
    );
    assert_eq!(
        string_at(kill, &["policy", "resources"]).as_deref(),
        Some("bound=wall_seconds value=60")
    );
    assert_eq!(
        string_at(kill, &["detail", "cause"]).as_deref(),
        Some("wall")
    );

    let exit = &records[4];
    assert_eq!(string_at(exit, &["event"]).as_deref(), Some("exit"));
    assert_eq!(
        exit.find("exit")
            .and_then(|e| e.find("code"))
            .and_then(|v| v.as_u64()),
        Some(0)
    );
    assert_eq!(string_at(exit, &["exit", "name"]).as_deref(), Some("ok"));
    assert_eq!(exit.find("duration_ms").and_then(|v| v.as_u64()), Some(123));

    // The same journal produces byte-identical JSONL across runs.
    let (code2, stdout2, _) = fx.run(&["audit", "--json"]);
    assert_eq!(code2, 0);
    assert_eq!(stdout, stdout2);

    // `--json-doc` keeps the audit_schema: 1 document contract.
    let (code, doc, stderr) = fx.run(&["audit", "--json-doc"]);
    assert_eq!(code, 0, "{stderr}");
    let doc = tebako_json::parse(doc.trim()).expect("audit_schema doc parses");
    assert_eq!(doc.find("audit_schema").and_then(|v| v.as_u64()), Some(1));
    assert_eq!(doc.find("matched").and_then(|v| v.as_u64()), Some(5));
    assert!(doc.find("records").is_some());
}

#[test]
fn since_and_until_filter_the_jsonl_stream_and_export() {
    let fx = Fixture::new("since");
    let (code, stdout, _) = fx.run(&["audit", "--json", "--since", "1761000002"]);
    assert_eq!(code, 0);
    let records = parse_lines(&stdout);
    assert_eq!(records.len(), 3, "{stdout}");
    assert_eq!(
        string_at(&records[0], &["journal_event"]).as_deref(),
        Some("jail-deny")
    );
    let (code, stdout, _) = fx.run(&[
        "audit",
        "--json",
        "--since",
        "2025-10-20T22:40:01Z",
        "--until",
        "2025-10-20T22:40:03Z",
    ]);
    assert_eq!(code, 0);
    assert_eq!(parse_lines(&stdout).len(), 3);
    // `audit export --since --until --format jsonl` matches the query view.
    let (code, exported, _) = fx.run(&[
        "audit",
        "export",
        "--since",
        "1761000002",
        "--format",
        "jsonl",
    ]);
    assert_eq!(code, 0);
    let exported_records = parse_lines(&exported);
    assert_eq!(exported_records.len(), 3);
    assert_eq!(
        string_at(&exported_records[0], &["journal_id"]),
        string_at(&records[0], &["journal_id"])
    );
    // `--out` writes the same bytes and leaves stdout empty.
    let out_path = fx.dir.join("export.jsonl");
    let (code, stdout, stderr) = fx.run(&[
        "audit",
        "export",
        "--since",
        "1761000002",
        "--out",
        out_path.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.is_empty(),
        "stdout must stay empty with --out: {stdout}"
    );
    assert_eq!(fs::read_to_string(&out_path).unwrap(), exported);
}

#[test]
fn redaction_hides_env_values_and_policy_secrets_and_argv_is_logged_by_default() {
    let fx = Fixture::new("redact");
    let secret_line = "1761000005 event=exec argv=[\"tool\",\"--token\",\"argv-secret-123\",\"--ok\"] path=/home/u/private";
    let env_line = "1761000006 event=replay-env run=r1 key=API_TOKEN value=replay-env-secret-789";
    let text = format!("{}\n{secret_line}\n{env_line}\n", LINES.join("\n"));
    fs::write(&fx.journal, &text).unwrap();

    let envs = [
        ("TEBAKO_AUDIT_REDACT", "--token,path"),
        ("TEBAKO_APP_SECRET", "process-env-secret-000"),
    ];
    let (code, stdout, stderr) = fx.run_with(&["audit", "--json"], &envs, &[]);
    assert_eq!(code, 0, "{stderr}");
    let records = parse_lines(&stdout);
    assert_eq!(records.len(), 7);
    for secret in [
        "argv-secret-123",
        "replay-env-secret-789",
        "process-env-secret-000",
        "/home/u/private",
    ] {
        assert!(!stdout.contains(secret), "secret {secret} leaked: {stdout}");
    }
    let exec = &records[5];
    assert_eq!(
        strings(exec, &["argv"]),
        Some(vec![
            "tool".to_string(),
            "--token".to_string(),
            "***".to_string(),
            "--ok".to_string()
        ])
    );
    assert_eq!(string_at(exec, &["detail", "path"]).as_deref(), Some("***"));
    assert!(!stdout.contains("API_TOKEN value"), "{stdout}");

    // OTLP export carries the same redacted record.
    let (code, otlp, stderr) =
        fx.run_with(&["audit", "export", "--format", "otlp-json"], &envs, &[]);
    assert_eq!(code, 0, "{stderr}");
    for secret in [
        "argv-secret-123",
        "replay-env-secret-789",
        "process-env-secret-000",
        "/home/u/private",
    ] {
        assert!(
            !otlp.contains(secret),
            "secret {secret} leaked in OTLP: {otlp}"
        );
    }
    assert!(otlp.contains("***"), "{otlp}");

    // Default posture: argv is logged (no redaction policy set), env values
    // still never enter a record.
    let (code, stdout, _) = fx.run_with(
        &["audit", "--json"],
        &[("TEBAKO_APP_SECRET", "process-env-secret-000")],
        &[],
    );
    assert_eq!(code, 0);
    assert!(stdout.contains("argv-secret-123"), "{stdout}");
    assert!(!stdout.contains("replay-env-secret-789"), "{stdout}");
    assert!(!stdout.contains("process-env-secret-000"), "{stdout}");
}

#[test]
fn audit_verify_reports_ok_and_fails_named_on_tamper_and_anchor_gap() {
    let fx = Fixture::new("verify");
    let (code, _, stderr) = fx.run_with(&["audit", "--seal"], &[("TEBAKO_SIGN", "0")], &[]);
    assert_eq!(code, 0, "{stderr}");
    let (code, stdout, stderr) =
        fx.run(&["audit", "verify", "--journal", fx.journal.to_str().unwrap()]);
    assert_eq!(code, 0, "{stdout} {stderr}");
    assert!(stdout.contains("OK:"), "{stdout}");

    // JSON verify report on success.
    let (code, stdout, _) = fx.run(&[
        "audit",
        "verify",
        "--journal",
        fx.journal.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 0);
    let doc = tebako_json::parse(stdout.trim()).expect("verify doc parses");
    assert_eq!(
        string_at(&doc, &["verify", "outcome"]).as_deref(),
        Some("sealed")
    );
    assert_eq!(doc.find("total").and_then(|v| v.as_u64()), Some(5));

    // Edit one covered line -> named `altered` finding, exit 80.
    let tampered = fs::read_to_string(&fx.journal)
        .unwrap()
        .replace("event=jail-deny", "event=jail-allow");
    fs::write(&fx.journal, &tampered).unwrap();
    let (code, stdout, stderr) = fx.run(&[
        "audit",
        "verify",
        "--journal",
        fx.journal.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 80, "{stdout} {stderr}");
    let json_text = stdout
        .split("Tebako script failed:")
        .next()
        .unwrap_or_default()
        .trim();
    let doc = tebako_json::parse(json_text).expect("verify doc parses");
    assert_eq!(
        string_at(&doc, &["verify", "finding"]).as_deref(),
        Some("altered")
    );
    assert!(stdout.contains("altered"), "{stdout}");

    // Delete a covered line -> named `removed` finding.
    fs::write(&fx.journal, format!("{}\n", LINES[..3].join("\n"))).unwrap();
    let (code, stdout, _) = fx.run(&["audit", "verify", "--journal", fx.journal.to_str().unwrap()]);
    assert_eq!(code, 80, "{stdout}");
    assert!(stdout.contains("removed"), "{stdout}");

    // An anchor log with a seq gap is a named anchor finding.
    let fx = Fixture::new("verify-gap");
    let anchor = fx.dir.join("anchor.log");
    let (code, _, stderr) = fx.run_with(
        &["audit", "--seal", "--anchor", anchor.to_str().unwrap()],
        &[("TEBAKO_SIGN", "0")],
        &[],
    );
    assert_eq!(code, 0, "{stderr}");
    let (code, _, stderr) = fx.run_with(
        &["audit", "--seal", "--anchor", anchor.to_str().unwrap()],
        &[("TEBAKO_SIGN", "0")],
        &[],
    );
    assert_eq!(code, 0, "{stderr}");
    let log = fs::read_to_string(&anchor).unwrap();
    let mut lines: Vec<String> = log.lines().map(str::to_string).collect();
    lines[1] = lines[1].replacen("1 ", "7 ", 1);
    fs::write(&anchor, format!("{}\n", lines.join("\n"))).unwrap();
    let (code, stdout, _) = fx.run(&[
        "audit",
        "verify",
        "--journal",
        fx.journal.to_str().unwrap(),
        "--anchor",
        anchor.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 80, "{stdout}");
    assert!(stdout.contains("anchor-seq-gap"), "{stdout}");
}

fn read_request(mut stream: TcpStream) -> (String, BTreeMap<String, String>, String) {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut data = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = stream.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
        if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&data[..pos]).into_owned();
            let mut lines = headers.lines();
            let request_line = lines.next().unwrap_or_default().to_string();
            let mut map = BTreeMap::new();
            for line in lines {
                if let Some((k, v)) = line.split_once(':') {
                    map.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                }
            }
            let content_length: usize = map
                .get("content-length")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let body_start = pos + 4;
            while data.len() < body_start + content_length {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                data.extend_from_slice(&buf[..n]);
            }
            let body = String::from_utf8_lossy(
                &data[body_start..data.len().min(body_start + content_length)],
            )
            .into_owned();
            return (request_line, map, body);
        }
    }
    unreachable!("connection closed before request headers")
}

fn serve_once(
    listener: TcpListener,
    status: u16,
) -> std::thread::JoinHandle<(String, BTreeMap<String, String>, String)> {
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept");
        let request = read_request(stream.try_clone().unwrap());
        let mut stream = stream;
        let reason = if status == 200 {
            "OK"
        } else {
            "Internal Server Error"
        };
        let body = if status == 200 {
            "{}"
        } else {
            "{\"error\":\"boom\"}"
        };
        let response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
        request
    })
}

#[test]
fn otlp_export_sends_one_span_per_record_only_when_explicitly_enabled() {
    let fx = Fixture::new("otlp");
    // Local OTLP JSON without --send: prints the payload, never contacts
    // the network even when TEBAKO_OTEL_ENDPOINT names a loopback server.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    let endpoint = format!("http://{addr}/v1/traces");
    let (code, stdout, stderr) = fx.run_with(
        &["audit", "export", "--format", "otlp-json"],
        &[("TEBAKO_OTEL_ENDPOINT", &endpoint)],
        &[],
    );
    assert_eq!(code, 0, "{stderr}");
    let payload = tebako_json::parse(stdout.trim()).expect("OTLP JSON parses");
    let resource_spans = payload.find("resourceSpans").expect("resourceSpans");
    let tebako_json::Value::Array(rs) = resource_spans else {
        panic!("resourceSpans array");
    };
    assert_eq!(rs.len(), 1);
    let spans_holder = rs[0].find("scopeSpans").unwrap();
    let tebako_json::Value::Array(ss) = spans_holder else {
        panic!("scopeSpans array");
    };
    let tebako_json::Value::Array(spans) = ss[0].find("spans").unwrap() else {
        panic!("spans array");
    };
    assert_eq!(spans.len(), 5);
    assert_eq!(
        string_at(&spans[0], &["name"]).as_deref(),
        Some("tebako.dispatch")
    );
    assert_eq!(
        string_at(&spans[2], &["name"]).as_deref(),
        Some("tebako.denial")
    );
    assert_eq!(
        spans[2]
            .find("status")
            .and_then(|s| s.find("code"))
            .and_then(|v| v.as_u64()),
        Some(2)
    );
    assert!(stdout.contains("service.name"), "{stdout}");
    assert!(stdout.contains("tebako"), "{stdout}");
    // Prove nothing was posted: no connection reached the listening socket.
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        listener.accept().is_err(),
        "export must not contact TEBAKO_OTEL_ENDPOINT without --send"
    );
    drop(listener);

    // One span per call to a local collector via TEBAKO_OTEL_ENDPOINT + --send.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = serve_once(listener, 200);
    let endpoint = format!("http://{addr}/v1/traces");
    let (code, stdout, stderr) = fx.run_with(
        &["audit", "export", "--format", "otlp-json", "--send"],
        &[("TEBAKO_OTEL_ENDPOINT", &endpoint)],
        &[],
    );
    assert_eq!(code, 0, "{stdout} {stderr}");
    assert!(stderr.contains("sent 5 OTLP span(s)"), "{stderr}");
    let (request_line, headers, body) = server.join().unwrap();
    assert!(
        request_line.starts_with("POST /v1/traces "),
        "{request_line}"
    );
    assert_eq!(
        headers.get("content-type").map(String::as_str),
        Some("application/json")
    );
    let posted = tebako_json::parse(&body).expect("posted OTLP body parses");
    let tebako_json::Value::Array(rs) = posted.find("resourceSpans").unwrap() else {
        panic!("resourceSpans array");
    };
    let tebako_json::Value::Array(ss) = rs[0].find("scopeSpans").unwrap() else {
        panic!("scopeSpans array");
    };
    let tebako_json::Value::Array(spans) = ss[0].find("spans").unwrap() else {
        panic!("spans array");
    };
    assert_eq!(spans.len(), 5);
    // `--since` narrows the posted payload too.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = serve_once(listener, 200);
    let endpoint = format!("http://{addr}/v1/traces");
    let (code, _, stderr) = fx.run_with(
        &[
            "audit",
            "export",
            "--since",
            "1761000003",
            "--otel-endpoint",
            &endpoint,
        ],
        &[],
        &[],
    );
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("sent 2 OTLP span(s)"), "{stderr}");
    let (_, _, body) = server.join().unwrap();
    assert!(body.contains("tebako.resource-kill"), "{body}");
    assert!(body.contains("tebako.exit"), "{body}");
    assert!(!body.contains("tebako.denial"), "{body}");

    // --send with no endpoint is a named usage error; no network attempted.
    let (code, stdout, stderr) = fx.run(&["audit", "export", "--send"]);
    assert_eq!(code, 64, "{stdout} {stderr}");
    assert!(stdout.contains("TEBAKO_OTEL_ENDPOINT"), "{stdout}");
    // --send with a non-otlp format is refused by name.
    let (code, stdout, _) = fx.run_with(
        &["audit", "export", "--format", "jsonl", "--send"],
        &[("TEBAKO_OTEL_ENDPOINT", "http://127.0.0.1:1/v1/traces")],
        &[],
    );
    assert_eq!(code, 64, "{stdout}");
    assert!(stdout.contains("otlp-json"), "{stdout}");
}

#[test]
fn a_failed_otlp_send_fails_named_and_keeps_the_local_export() {
    let fx = Fixture::new("otlp-fail");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = serve_once(listener, 500);
    let out_path = fx.dir.join("local.otlp.json");
    let endpoint = format!("http://{addr}/v1/traces");
    let (code, stdout, stderr) = fx.run_with(
        &[
            "audit",
            "export",
            "--format",
            "otlp-json",
            "--out",
            out_path.to_str().unwrap(),
            "--otel-endpoint",
            &endpoint,
        ],
        &[],
        &[],
    );
    let _ = server.join().unwrap();
    assert_eq!(code, 74, "{stdout} {stderr}");
    assert!(stdout.contains("OTLP export"), "{stdout}");
    assert!(stdout.contains("HTTP 500"), "{stdout}");
    // The local export was written before the send and is intact.
    let local = fs::read_to_string(&out_path).expect("local export intact");
    let parsed = tebako_json::parse(local.trim()).expect("local OTLP payload parses");
    assert!(parsed.find("resourceSpans").is_some());
}

#[test]
fn follow_streams_existing_and_newly_appended_jsonl_records_until_interrupted() {
    let fx = Fixture::new("follow");
    fs::write(&fx.journal, format!("{}\n", LINES[0])).unwrap();
    let mut child = fx
        .command(&[
            "audit",
            "--json",
            "--follow",
            "--journal",
            fx.journal.to_str().unwrap(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn follow");
    let stdout = child.stdout.take().expect("stdout piped");
    let (tx, rx) = mpsc::channel::<String>();
    let reader = std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            match line {
                Ok(line) => {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    let first = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("first (existing) record streamed");
    let first_json = tebako_json::parse(&first).expect("first JSONL line parses");
    assert_eq!(
        first_json.find("journal_line").and_then(|v| v.as_u64()),
        Some(1)
    );

    // Append a second line; the follower emits it without restart.
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(&fx.journal)
        .unwrap();
    writeln!(file, "{}", LINES[1]).unwrap();
    file.flush().unwrap();
    let second = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("appended record streamed");
    let second_json = tebako_json::parse(&second).expect("second JSONL line parses");
    assert_eq!(
        second_json.find("journal_line").and_then(|v| v.as_u64()),
        Some(2)
    );
    assert_eq!(
        string_at(&second_json, &["event"]).as_deref(),
        Some("start")
    );

    let _ = child.kill();
    let _ = child.wait();
    let _ = reader.join();
}

/// Spec 08 §2.5 (tebako#1464): the cgroup v2 tier's limit verdicts are
/// `jail-resource` events in the same field shape the wall watchdog
/// writes, so `tebako audit` surfaces them without a second pipeline:
/// the OOM kill projects as `resource-kill` with `bound=memory`, the
/// pids ceiling as a policy record with `bound=processes`.
#[test]
fn cgroup_limit_verdicts_surface_in_audit_with_bound_and_cause() {
    let dir = std::env::temp_dir().join(format!(
        "tebako-cli-audit-cgroup-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let journal = dir.join("journal.log");
    fs::write(
        &journal,
        "1761000100 event=jail-resource bound=memory value=268435456 op=kill cause=cgroup-oom source=manifest+user\n\
         1761000101 event=jail-resource bound=processes value=64 op=refuse cause=cgroup-pids source=manifest+user\n",
    )
    .unwrap();
    let run = |args: &[&str]| -> (i32, String, String) {
        let out = Command::new(tebako_bin())
            .args(args)
            .env("TEBAKO_HOME", &home)
            .env("TEBAKO_JAIL_JOURNAL", &journal)
            .output()
            .expect("spawn");
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    // The plain ledger view: `--event jail-resource` selects both lines.
    let (code, stdout, stderr) = run(&["audit", "--event", "jail-resource", "--json"]);
    assert_eq!(code, 0, "{stderr}");
    let records = parse_lines(&stdout);
    assert_eq!(records.len(), 2, "{stdout}");
    assert_eq!(
        string_at(&records[0], &["event"]).as_deref(),
        Some("resource-kill"),
        "the cgroup OOM kill projects as a resource kill"
    );
    assert_eq!(
        string_at(&records[0], &["policy", "resources"]).as_deref(),
        Some("bound=memory value=268435456")
    );
    assert_eq!(
        string_at(&records[0], &["detail", "cause"]).as_deref(),
        Some("cgroup-oom")
    );
    assert_eq!(
        string_at(&records[1], &["policy", "resources"]).as_deref(),
        Some("bound=processes value=64")
    );
    assert_eq!(
        string_at(&records[1], &["detail", "cause"]).as_deref(),
        Some("cgroup-pids")
    );
    let _ = fs::remove_dir_all(&dir);
}
