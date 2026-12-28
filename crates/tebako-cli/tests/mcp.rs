//! `tebako mcp` — the spec 46 agent-native tool gateway: discovery, the
//! stdio MCP JSON-RPC server, the JSON-lines call mode, tighten-only
//! policy composition, the structured result and the `event=mcp-call`
//! journal record.
//!
//! Fixtures are the shim tests' shape: a temp `TEBAKO_HOME` with installed
//! payload records (image + trust anchor + manifest mirror) and one
//! zero-runtime entrypoint materialized into the `.tree/` as a POSIX shell
//! script. No network, no runtime cache.

#![cfg(unix)]

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use tebako_json::Value as J;

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-mcp-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

const PROBE_SCRIPT: &str = r#"#!/bin/sh
if [ "$1" = "fail" ]; then
  echo boom >&2
  exit 3
fi
for a in "$@"; do
  printf 'ARG=%s\n' "$a"
done
printf 'JAIL=%s\n' "${TEBAKO_JAIL-UNSET}"
printf 'JAIL-SOURCE=%s\n' "${TEBAKO_JAIL_SOURCE-UNSET}"
printf 'PATH=%s\n' "${PATH-UNSET}"
printf 'CWD=%s\n' "$(pwd)"
printf 'CALLER_ENV=%s\n' "${CALLER_ENV-UNSET}"
printf 'SECRET_TOKEN=%s\n' "${SECRET_TOKEN-UNSET}"
exit 0
"#;

fn probe_manifest() -> String {
    let tree = "a".repeat(64);
    let blob = "b".repeat(64);
    format!(
        r#"identity:
  schema_version: 1
  kind: app
  name: probe
  version: "1.0.0"
  producer: {{tool: tebako-mcp-tests, tool_version: "1"}}
  created: "2026-07-27T00:00:00Z"
  digest:
    tree_hash: "sha256:{tree}"
    blob_sha256: "{blob}"
  signing: {{state: unsigned}}
  encryption: {{state: none}}
provides:
  entrypoints:
    - name: probe
      path: /app/bin/probe
  platforms: universal
  capabilities:
    exec: true
    read: true
    host:
      default: deny
      resources:
        cpu_seconds: 60
        memory: 256M
        processes: 64
        wall_seconds: 30
"#
    )
}

fn signed_manifest(name: &str) -> String {
    let tree = "a".repeat(64);
    let blob = "b".repeat(64);
    format!(
        r#"identity:
  schema_version: 1
  kind: app
  name: {name}
  version: "1.0.0"
  producer: {{tool: tebako-mcp-tests, tool_version: "1"}}
  created: "2026-07-27T00:00:00Z"
  digest:
    tree_hash: "sha256:{tree}"
    blob_sha256: "{blob}"
  signing: {{state: signed, keyid: "0123456789abcdef", mechanism: openpgp}}
  encryption: {{state: none}}
provides:
  entrypoints:
    - name: {name}
      path: /app/bin/{name}
  platforms: universal
  capabilities: {{exec: true, read: true}}
"#
    )
}

/// Write one installed payload record; returns the image path.
fn write_payload(home: &Path, name: &str, version: &str, manifest_yaml: &str) -> PathBuf {
    let dir = home.join("payloads").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let image = dir.join(format!("{version}.tfs"));
    let bytes = format!("fake tfs image {name} {version}\n");
    std::fs::write(&image, &bytes).unwrap();
    std::fs::write(
        dir.join(format!("{version}.tfs.sha256")),
        format!("{}  {version}.tfs\n", sha256_hex(bytes.as_bytes())),
    )
    .unwrap();
    std::fs::write(dir.join(format!("{version}.manifest.yaml")), manifest_yaml).unwrap();
    image
}

/// Stage the zero-runtime materialization tree (the install-time
/// extraction the dispatcher runs the entrypoint from).
fn materialize_probe(home: &Path, name: &str, version: &str) -> PathBuf {
    let entry = home
        .join("payloads")
        .join(name)
        .join(format!("{version}.tree"))
        .join("app/bin/probe");
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, PROBE_SCRIPT).unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o755)).unwrap();
    entry
}

fn probe_home(tag: &str) -> (PathBuf, PathBuf) {
    let dir = scratch(tag);
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let image = write_payload(&home, "probe", "1.0.0", &probe_manifest());
    materialize_probe(&home, "probe", "1.0.0");
    write_payload(&home, "signedtool", "1.0.0", &signed_manifest("signedtool"));
    // The authored user defaults the version chain resolves through
    // (`tebako-shim use probe 1.0.0`).
    std::fs::write(
        home.join("config.yaml"),
        "defaults:\n  probe: \"1.0.0\"\n  signedtool: \"1.0.0\"\n",
    )
    .unwrap();
    (dir, image)
}

fn run_tebako(home: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(tebako_bin())
        .args(args)
        .env("TEBAKO_HOME", home)
        .env("TEBAKO_OFFLINE", "1")
        .output()
        .unwrap_or_else(|e| panic!("spawn failed: {e}"));
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn run_with_stdin(
    home: &Path,
    args: &[&str],
    extra_env: &[(&str, &str)],
    input: &str,
) -> (i32, String, String) {
    let mut cmd = Command::new(tebako_bin());
    cmd.args(args)
        .env("TEBAKO_HOME", home)
        .env("TEBAKO_OFFLINE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap_or_else(|e| panic!("spawn failed: {e}"));
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn parse_json(text: &str) -> J {
    tebako_json::parse(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
}

fn json_lines(stdout: &str) -> Vec<J> {
    stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(parse_json)
        .collect()
}

fn find<'a>(value: &'a J, key: &str) -> &'a J {
    value
        .find(key)
        .unwrap_or_else(|| panic!("missing key {key} in {}", tebako_json::to_string(value)))
}

fn str_of(value: &J) -> String {
    value
        .as_string()
        .unwrap_or_else(|| panic!("not a string: {value:?}"))
}

fn num_of(value: &J) -> u64 {
    value
        .as_u64()
        .unwrap_or_else(|| panic!("not a number: {value:?}"))
}

fn signed_num(value: &J) -> i64 {
    match value {
        J::Number(n) => n.parse().unwrap_or_else(|_| panic!("not a number: {n}")),
        _ => panic!("not a number: {value:?}"),
    }
}

fn find_tool<'a>(tools: &'a J, name: &str) -> &'a J {
    let J::Array(items) = tools else {
        panic!("tools is not an array");
    };
    items
        .iter()
        .find(|t| t.find("name").and_then(J::as_string).as_deref() == Some(name))
        .unwrap_or_else(|| panic!("tool {name} not listed"))
}

#[test]
fn discovery_lists_digest_entrypoint_policy_and_signature_state() {
    let (_dir, image) = probe_home("list");
    let home = image
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let (code, stdout, stderr) = run_tebako(&home, &["mcp", "--list", "--json"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    // stdout is the document alone — the banner moved to stderr.
    assert!(
        !stdout.contains("Tebako executable packager version"),
        "{stdout}"
    );
    assert!(
        stderr.contains("Tebako executable packager version"),
        "{stderr}"
    );
    let doc = parse_json(&stdout);
    assert_eq!(num_of(find(&doc, "mcp_tools_schema")), 1);
    assert_eq!(str_of(find(&doc, "home")), home.display().to_string());
    let tools = find(&doc, "tools");

    let probe = find_tool(tools, "probe");
    assert_eq!(str_of(find(find(probe, "payload"), "name")), "probe");
    assert_eq!(str_of(find(find(probe, "payload"), "version")), "1.0.0");
    let expected_digest = sha256_hex(b"fake tfs image probe 1.0.0\n");
    assert_eq!(
        str_of(find(find(probe, "digest"), "sha256")),
        expected_digest
    );
    assert_eq!(
        str_of(find(find(probe, "entrypoint"), "path")),
        "/app/bin/probe"
    );
    assert_eq!(str_of(find(find(probe, "signature"), "state")), "unsigned");
    let policy = find(probe, "effective_policy");
    assert_eq!(str_of(find(policy, "source")), "manifest");
    assert_eq!(str_of(find(policy, "default")), "deny");
    let resources = find(policy, "resources");
    assert_eq!(num_of(find(resources, "cpu_seconds")), 60);
    assert_eq!(num_of(find(resources, "memory")), 256 * 1024 * 1024);
    assert_eq!(num_of(find(resources, "processes")), 64);
    assert_eq!(num_of(find(resources, "wall_seconds")), 30);
    let jail = str_of(find(policy, "jail"));
    assert!(jail.starts_with("deny;"), "{jail}");
    assert!(
        jail.contains("resources:cpu_seconds=60,memory=268435456,processes=64,wall_seconds=30"),
        "{jail}"
    );
    let schema = find(probe, "inputSchema");
    assert_eq!(str_of(find(schema, "type")), "object");

    // A signed payload whose signer is not in this store's keyring is
    // `unverified` (never silently `verified`).
    let signed = find_tool(tools, "signedtool");
    let signature = find(signed, "signature");
    assert_eq!(str_of(find(signature, "state")), "unverified");
    assert_eq!(str_of(find(signature, "keyid")), "0123456789abcdef");
    assert_eq!(str_of(find(signature, "mechanism")), "openpgp");

    // The human form names the tool too, and `--json` alone is the same
    // discovery document.
    let (code, human, _stderr) = run_tebako(&home, &["mcp", "--list"]);
    assert_eq!(code, 0);
    assert!(human.contains("probe"), "{human}");
    assert!(human.contains("signature: unsigned"), "{human}");
    let (code, json_alone, _stderr) = run_tebako(&home, &["mcp", "--json"]);
    assert_eq!(code, 0);
    assert_eq!(parse_json(&json_alone), doc);
}

#[test]
fn mcp_server_round_trip_and_pure_protocol_stdout() {
    let (dir, image) = probe_home("serve");
    let home = image
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let call_dir = dir.join("work");
    std::fs::create_dir_all(&call_dir).unwrap();
    let canonical_call_dir = call_dir.canonicalize().unwrap_or(call_dir.clone());
    let call = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{{\"name\":\"probe\",\"arguments\":{{\"argv\":[\"alpha\",\"two words\"],\"cwd\":\"{}\",\"env\":{{\"CALLER_ENV\":\"1\"}}}}}}}}",
        call_dir.display()
    );
    let input = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{{\"protocolVersion\":\"2025-03-26\",\"capabilities\":{{}},\"clientInfo\":{{\"name\":\"test\",\"version\":\"1\"}}}}}}\n\
         {{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}}\n\
         {{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}}\n\
         {call}\n\
         {{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"shutdown\"}}\n"
    );
    let (code, stdout, stderr) =
        run_with_stdin(&home, &["mcp"], &[("SECRET_TOKEN", "leak-me")], &input);
    assert_eq!(code, 0, "stderr: {stderr}");
    let lines = json_lines(&stdout);
    // initialize, tools/list, tools/call, shutdown — the notification gets
    // no response. Every stdout line is protocol JSON (no banner).
    assert_eq!(lines.len(), 4, "stdout: {stdout}");

    let init = find(&lines[0], "result");
    assert_eq!(str_of(find(init, "protocolVersion")), "2025-03-26");
    assert_eq!(str_of(find(find(init, "serverInfo"), "name")), "tebako");
    assert!(matches!(
        find(find(init, "capabilities"), "tools"),
        J::Object(_)
    ));

    let list = find(&lines[1], "result");
    let tools = find(list, "tools");
    let probe = find_tool(tools, "probe");
    let expected_digest = sha256_hex(b"fake tfs image probe 1.0.0\n");
    assert_eq!(
        str_of(find(find(probe, "digest"), "sha256")),
        expected_digest
    );
    assert_eq!(str_of(find(find(probe, "signature"), "state")), "unsigned");

    let call_result = find(&lines[2], "result");
    assert_eq!(call_result.find("isError"), Some(&J::Bool(false)));
    let structured = find(call_result, "structuredContent");
    assert_eq!(num_of(find(structured, "exit_code")), 0);
    assert_eq!(structured.find("tebako_error"), Some(&J::Null));
    let out = str_of(find(structured, "stdout"));
    assert!(out.contains("ARG=alpha"), "{out}");
    assert!(out.contains("ARG=two words"), "{out}");
    assert!(out.contains("CALLER_ENV=1"), "{out}");
    // The host's secrets never reach the payload; the host PATH does not
    // leak — PATH is the packaged entrypoint bin dir only.
    assert!(out.contains("SECRET_TOKEN=UNSET"), "{out}");
    let expected_path = home
        .join("payloads/probe/1.0.0.tree/app/bin")
        .display()
        .to_string();
    let path_line = out
        .lines()
        .find(|l| l.starts_with("PATH="))
        .unwrap_or_else(|| panic!("PATH missing: {out}"));
    assert_eq!(path_line, format!("PATH={expected_path}"), "{out}");
    // cwd is the caller's directory.
    let cwd_line = out
        .lines()
        .find(|l| l.starts_with("CWD="))
        .unwrap_or_else(|| panic!("CWD missing: {out}"));
    assert_eq!(
        cwd_line,
        format!("CWD={}", canonical_call_dir.display()),
        "{out}"
    );
    // The manifest's declared jail reached the process unchanged.
    assert!(
        out.contains(
            "JAIL=deny;resources:cpu_seconds=60,memory=268435456,processes=64,wall_seconds=30"
        ),
        "{out}"
    );
    assert!(out.contains("JAIL-SOURCE=manifest"), "{out}");

    // The journal record exists, is in spec 40's line grammar, and the
    // result's journal_ref points at it.
    let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
    let journal_ref = find(structured, "journal_ref");
    let line_no = num_of(find(journal_ref, "line")) as usize;
    assert_eq!(
        str_of(find(journal_ref, "path")),
        home.join("journal.log").display().to_string()
    );
    let line = journal
        .lines()
        .nth(line_no - 1)
        .unwrap_or_else(|| panic!("journal has no line {line_no}: {journal}"));
    assert!(line.contains("event=mcp-call"), "{line}");
    assert!(line.contains("tool=probe"), "{line}");
    assert!(
        line.contains(&format!("digest={expected_digest}")),
        "{line}"
    );
    assert!(line.contains("outcome=executed"), "{line}");
    assert!(line.contains("exit=0"), "{line}");

    let shutdown = find(&lines[3], "result");
    assert_eq!(shutdown, &J::Null);
}

#[test]
fn calls_mode_tighten_only_and_named_refusals() {
    let (_dir, image) = probe_home("calls");
    let home = image
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let input = [
        "{\"tool\":\"probe\",\"argv\":[],\"limits\":{\"wall_seconds\":10,\"memory\":\"64M\"}}",
        "{\"tool\":\"probe\",\"argv\":[],\"limits\":{\"wall_seconds\":300}}",
        "{\"tool\":\"probe\",\"argv\":[],\"limits\":{\"wall_seconds\":0}}",
        "{\"tool\":\"probe\",\"argv\":[],\"limits\":{\"bogus\":1}}",
        "{\"tool\":\"probe\",\"argv\":[],\"limits\":{\"memory\":\"12X\"}}",
        "{\"tool\":\"probe\",\"argv\":[],\"env\":{\"PATH\":\"/tmp\"}}",
        "{\"tool\":\"probe\",\"argv\":[],\"env\":{\"TEBAKO_JAIL\":\"open\"}}",
        "{\"tool\":\"nosuch\",\"argv\":[]}",
        "{\"tool\":\"probe\",\"argv\":[\"fail\"]}",
    ]
    .join("\n")
        + "\n";
    let (code, stdout, stderr) = run_with_stdin(&home, &["mcp", "--calls"], &[], &input);
    assert_eq!(code, 0, "stderr: {stderr}");
    let lines = json_lines(&stdout);
    assert_eq!(lines.len(), 9, "stdout: {stdout}");

    // 0 — a tighter ceiling is accepted and becomes the effective policy.
    let tighter = &lines[0];
    assert_eq!(tighter.find("is_error"), Some(&J::Bool(false)));
    assert_eq!(num_of(find(tighter, "exit_code")), 0);
    let policy = find(tighter, "effective_policy");
    assert_eq!(str_of(find(policy, "source")), "manifest+user");
    let resources = find(policy, "resources");
    assert_eq!(num_of(find(resources, "cpu_seconds")), 60);
    assert_eq!(num_of(find(resources, "memory")), 64 * 1024 * 1024);
    assert_eq!(num_of(find(resources, "processes")), 64);
    assert_eq!(num_of(find(resources, "wall_seconds")), 10);
    let out = str_of(find(tighter, "stdout"));
    assert!(
        out.contains(
            "JAIL=deny;resources:cpu_seconds=60,memory=67108864,processes=64,wall_seconds=10"
        ),
        "{out}"
    );
    assert!(out.contains("JAIL-SOURCE=manifest+user"), "{out}");

    // 1 — a looser bound is refused by name (73), never silently clamped.
    let looser = &lines[1];
    assert_eq!(looser.find("is_error"), Some(&J::Bool(true)));
    assert_eq!(looser.find("exit_code"), Some(&J::Null));
    let error = find(looser, "tebako_error");
    assert_eq!(num_of(find(error, "code")), 73);
    assert_eq!(str_of(find(error, "name")), "EX_TEBAKO_JAIL");
    assert!(
        str_of(find(error, "message")).contains("looser"),
        "{error:?}"
    );
    assert_eq!(str_of(find(looser, "stdout")), "");

    // 2-4 — zero, an unknown key and a bad memory unit are named 73s.
    for (idx, needle) in [
        (2usize, "positive"),
        (3usize, "unknown resources key"),
        (4usize, "unknown unit"),
    ] {
        let error = find(&lines[idx], "tebako_error");
        assert_eq!(num_of(find(error, "code")), 73, "{error:?}");
        assert_eq!(str_of(find(error, "name")), "EX_TEBAKO_JAIL");
        assert!(
            str_of(find(error, "message")).contains(needle),
            "{needle} missing: {error:?}"
        );
    }

    // 5-6 — PATH and TEBAKO_* are reserved environment names.
    for idx in [5usize, 6usize] {
        let error = find(&lines[idx], "tebako_error");
        assert_eq!(num_of(find(error, "code")), 73, "{error:?}");
        assert!(
            str_of(find(error, "message")).contains("reserved"),
            "{error:?}"
        );
    }

    // 7 — an unknown tool is refused by name (65), never run.
    let unknown = &lines[7];
    assert_eq!(unknown.find("is_error"), Some(&J::Bool(true)));
    let error = find(unknown, "tebako_error");
    assert_eq!(num_of(find(error, "code")), 65);
    assert_eq!(str_of(find(error, "name")), "EX_TEBAKO_MANIFEST");
    assert!(
        str_of(find(error, "message")).contains("nosuch"),
        "{error:?}"
    );

    // 8 — a tool process failure is a result with isError true, the
    // process's own exit code, and no tebako_error.
    let failed = &lines[8];
    assert_eq!(failed.find("is_error"), Some(&J::Bool(true)));
    assert_eq!(num_of(find(failed, "exit_code")), 3);
    assert_eq!(failed.find("tebako_error"), Some(&J::Null));
    assert!(str_of(find(failed, "stderr")).contains("boom"));

    // Every well-formed call left one journal record (the 9 lines).
    let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
    let records: Vec<&str> = journal
        .lines()
        .filter(|l| l.contains("event=mcp-call"))
        .collect();
    assert_eq!(records.len(), 9, "{journal}");
    assert!(
        records[1].contains("outcome=refused") && records[1].contains("error=73"),
        "{}",
        records[1]
    );
    assert!(
        records[7].contains("tool=nosuch") && records[7].contains("error=65"),
        "{}",
        records[7]
    );
    assert!(
        records[8].contains("outcome=executed") && records[8].contains("exit=3"),
        "{}",
        records[8]
    );

    // The records parse as spec 40 ledger records (`tebako audit`'s own
    // reader: no malformed line) and are queryable by the event name.
    let (acode, audit_out, astderr) =
        run_tebako(&home, &["audit", "--event", "mcp-call", "--json-doc"]);
    assert_eq!(acode, 0, "stderr: {astderr}");
    let doc = parse_json(&audit_out);
    assert_eq!(num_of(find(&doc, "matched")), 9);
    assert_eq!(num_of(find(&doc, "total")), 9);
    assert!(matches!(find(&doc, "malformed"), J::Array(items) if items.is_empty()));
    let J::Array(rows) = find(&doc, "records") else {
        panic!("records is not an array");
    };
    let fields = find(&rows[1], "fields");
    assert_eq!(str_of(find(fields, "event")), "mcp-call");
    assert_eq!(str_of(find(fields, "outcome")), "refused");
    assert_eq!(str_of(find(fields, "error")), "73");
}

#[test]
fn json_rpc_protocol_errors_are_errors_and_policy_refusals_are_results() {
    let (_dir, image) = probe_home("rpc");
    let home = image
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let input = [
        "{not json",
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"no/such\"}",
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"probe\",\"arguments\":{\"argv\":\"not-an-array\"}}}",
        "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"probe\",\"arguments\":{\"limits\":{\"wall_seconds\":300}}}}",
        "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"nosuch\"}}",
        "{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tools/list\"}",
        "{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"shutdown\"}",
    ]
    .join("\n")
        + "\n";
    let (code, stdout, stderr) = run_with_stdin(&home, &["mcp"], &[], &input);
    assert_eq!(code, 0, "stderr: {stderr}");
    let lines = json_lines(&stdout);
    assert_eq!(lines.len(), 7, "stdout: {stdout}");

    // 0 — unparseable JSON: -32700 with a null id.
    assert_eq!(signed_num(find(find(&lines[0], "error"), "code")), -32700);
    assert_eq!(lines[0].find("id"), Some(&J::Null));

    // 1 — unknown method: -32601.
    assert_eq!(
        str_of(find(find(&lines[1], "error"), "message")),
        "method not found: no/such"
    );

    // 2 — malformed arguments: -32602.
    let error = find(&lines[2], "error");
    assert_eq!(signed_num(find(error, "code")), -32602);
    assert!(str_of(find(error, "message")).contains("argv"), "{error:?}");

    // 3 — a looser limit is a structured tool result with the named 73,
    // not a protocol error.
    let result = find(&lines[3], "result");
    assert_eq!(result.find("isError"), Some(&J::Bool(true)));
    assert_eq!(lines[3].find("error"), None);
    let structured = find(result, "structuredContent");
    let tebako_error = find(structured, "tebako_error");
    assert_eq!(num_of(find(tebako_error, "code")), 73);
    assert_eq!(str_of(find(tebako_error, "name")), "EX_TEBAKO_JAIL");

    // 4 — an unknown tool is a structured result naming the tool (65).
    let result = find(&lines[4], "result");
    assert_eq!(result.find("isError"), Some(&J::Bool(true)));
    let structured = find(result, "structuredContent");
    let tebako_error = find(structured, "tebako_error");
    assert_eq!(num_of(find(tebako_error, "code")), 65);
    assert!(str_of(find(tebako_error, "message")).contains("nosuch"));

    // 5 — tools/list still answers after the errors.
    let result = find(&lines[5], "result");
    find_tool(find(result, "tools"), "probe");

    // The protocol-invalid calls (parse error, unknown method, malformed
    // arguments) wrote no journal record; the two well-formed calls did.
    let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
    let records: Vec<&str> = journal
        .lines()
        .filter(|l| l.contains("event=mcp-call"))
        .collect();
    assert_eq!(records.len(), 2, "{journal}");
}

#[test]
fn calls_mode_structural_errors_are_ex_usage_lines() {
    let (_dir, image) = probe_home("invalid");
    let home = image
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let input = [
        "not json",
        "{\"argv\":[]}",
        "{\"tool\":\"probe\",\"bogus\":1}",
        "{\"tool\":\"probe\",\"argv\":\"nope\"}",
    ]
    .join("\n")
        + "\n";
    let (code, stdout, stderr) = run_with_stdin(&home, &["mcp", "--calls"], &[], &input);
    assert_eq!(code, 0, "stderr: {stderr}");
    let lines = json_lines(&stdout);
    assert_eq!(lines.len(), 4, "stdout: {stdout}");
    for line in &lines {
        assert_eq!(line.find("is_error"), Some(&J::Bool(true)));
        let error = find(line, "tebako_error");
        assert_eq!(num_of(find(error, "code")), 64, "{error:?}");
        assert_eq!(str_of(find(error, "name")), "EX_USAGE");
        assert_eq!(line.find("journal_ref"), Some(&J::Null));
    }
    assert!(
        !home.join("journal.log").exists()
            || !std::fs::read_to_string(home.join("journal.log"))
                .unwrap()
                .contains("event=mcp-call"),
        "protocol-invalid lines write no journal record"
    );
}
