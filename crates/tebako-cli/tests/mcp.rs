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
        "{\"tool\":\"probe\",\"argv\":\"nope\"}",
        "{\"tool\":\"probe\",\"bogus\":1}",
    ]
    .join("\n")
        + "\n";
    let (code, stdout, stderr) = run_with_stdin(&home, &["mcp", "--calls"], &[], &input);
    assert_eq!(code, 0, "stderr: {stderr}");
    let lines = json_lines(&stdout);
    assert_eq!(lines.len(), 4, "stdout: {stdout}");
    // The three structurally invalid lines are EX_USAGE (64) and are not
    // calls: no journal record.
    for line in &lines[..3] {
        assert_eq!(line.find("is_error"), Some(&J::Bool(true)));
        let error = find(line, "tebako_error");
        assert_eq!(num_of(find(error, "code")), 64, "{error:?}");
        assert_eq!(str_of(find(error, "name")), "EX_USAGE");
        assert_eq!(line.find("journal_ref"), Some(&J::Null));
    }
    // A member outside the gateway's four is a parameter the payload
    // manifest does not declare (spec 46 §3.5): a well-formed call
    // refused BY NAME, journaled like any other refusal.
    let error = find(&lines[3], "tebako_error");
    assert_eq!(num_of(find(error, "code")), 65, "{error:?}");
    assert_eq!(str_of(find(error, "name")), "EX_TEBAKO_MANIFEST");
    assert!(
        str_of(find(error, "message")).contains("'bogus'"),
        "{error:?}"
    );
    let journal = mcp_calls(&home);
    assert_eq!(journal.len(), 1, "{journal:?}");
    assert!(
        journal[0].contains("decision=deny reason=schema"),
        "{journal:?}"
    );
}

// ---------------------------------------------------------------------
// spec 51 — per-agent identity, allowlists, bounds, the kill switch
// ---------------------------------------------------------------------

fn write_agent_policy(home: &Path, id: &str, credential: &str, tools: &[&str], limits: &str) {
    let dir = home.join("agents");
    std::fs::create_dir_all(&dir).unwrap();
    let tool_list = tools
        .iter()
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let limits_block = if limits.is_empty() {
        String::new()
    } else {
        format!("  limits:\n{}", limits)
    };
    let doc = format!(
        "agent:\n  schema_version: 1\n  id: {id}\n  description: \"test agent {id}\"\n  credential_sha256: \"{}\"\n  tools: [{tool_list}]\n{limits_block}",
        sha256_hex(credential.as_bytes())
    );
    std::fs::write(dir.join(format!("{id}.yaml")), doc).unwrap();
}

fn materialize_tool(home: &Path, name: &str, version: &str) -> PathBuf {
    let entry = home
        .join("payloads")
        .join(name)
        .join(format!("{version}.tree"))
        .join("app/bin")
        .join(name);
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, PROBE_SCRIPT).unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o755)).unwrap();
    entry
}

fn agent_home(tag: &str) -> PathBuf {
    let (_dir, image) = probe_home(tag);
    let home = image
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    materialize_tool(&home, "signedtool", "1.0.0");
    write_agent_policy(
        &home,
        "alpha",
        "alpha-secret",
        &["probe"],
        "    wall_seconds: 5\n",
    );
    write_agent_policy(&home, "beta", "beta-secret", &["signedtool"], "");
    home
}

fn mcp_calls(home: &Path) -> Vec<String> {
    std::fs::read_to_string(home.join("journal.log"))
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains("event=mcp-call"))
        .map(str::to_string)
        .collect()
}

#[test]
fn agent_identity_allowlist_bounds_and_distinct_identities() {
    let home = agent_home("agent-calls");
    let input = [
        "{\"tool\":\"probe\",\"argv\":[]}",
        "{\"tool\":\"signedtool\",\"argv\":[]}",
        "{\"tool\":\"probe\",\"argv\":[],\"limits\":{\"wall_seconds\":10}}",
        "{\"tool\":\"probe\",\"argv\":[],\"limits\":{\"wall_seconds\":3}}",
    ]
    .join("\n")
        + "\n";
    let (code, stdout, stderr) = run_with_stdin(
        &home,
        &["mcp", "--calls"],
        &[
            ("TEBAKO_AGENT_ID", "alpha"),
            ("TEBAKO_AGENT_CREDENTIAL", "alpha-secret"),
        ],
        &input,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let lines = json_lines(&stdout);
    assert_eq!(lines.len(), 4, "stdout: {stdout}");

    // 0 — the allowlisted tool runs; the agent's limits tighten the declared bound.
    assert_eq!(lines[0].find("is_error"), Some(&J::Bool(false)));
    let policy = find(&lines[0], "effective_policy");
    assert_eq!(str_of(find(policy, "source")), "manifest+user");
    assert_eq!(num_of(find(find(policy, "resources"), "wall_seconds")), 5);
    let out = str_of(find(&lines[0], "stdout"));
    assert!(
        out.contains(
            "JAIL=deny;resources:cpu_seconds=60,memory=268435456,processes=64,wall_seconds=5"
        ),
        "{out}"
    );

    // 1 — a tool outside the identity's allowlist is refused by name.
    let denied = &lines[1];
    assert_eq!(denied.find("is_error"), Some(&J::Bool(true)));
    let error = find(denied, "tebako_error");
    assert_eq!(num_of(find(error, "code")), 73);
    assert_eq!(str_of(find(error, "name")), "EX_TEBAKO_JAIL");
    let message = str_of(find(error, "message"));
    assert!(
        message.contains("not in the allowlist of agent 'alpha'"),
        "{message}"
    );
    assert!(message.contains("signedtool"), "{message}");

    // 2 — a limit looser than the agent ceiling is refused by name (tighten-only).
    let bounds = &lines[2];
    assert_eq!(bounds.find("is_error"), Some(&J::Bool(true)));
    let error = find(bounds, "tebako_error");
    assert_eq!(num_of(find(error, "code")), 73);
    let message = str_of(find(error, "message"));
    assert!(message.contains("looser"), "{message}");
    assert!(message.contains("5"), "{message}");

    // 3 — a tighter limit is accepted.
    assert_eq!(lines[3].find("is_error"), Some(&J::Bool(false)));
    let policy = find(&lines[3], "effective_policy");
    assert_eq!(num_of(find(find(policy, "resources"), "wall_seconds")), 3);

    // The journal carries agent id + credential fingerprint + decision + reason.
    let records = mcp_calls(&home);
    assert_eq!(records.len(), 4, "{records:?}");
    let fp = sha256_hex(b"alpha-secret");
    assert!(records[0].contains("agent=alpha"), "{}", records[0]);
    assert!(
        records[0].contains(&format!("credential={fp}")),
        "{}",
        records[0]
    );
    assert!(records[0].contains("decision=allow"), "{}", records[0]);
    assert!(records[0].contains("reason=-"), "{}", records[0]);
    assert!(
        records[1].contains("decision=deny") && records[1].contains("reason=allowlist"),
        "{}",
        records[1]
    );
    assert!(
        records[2].contains("decision=deny") && records[2].contains("reason=bounds"),
        "{}",
        records[2]
    );
    assert!(records[3].contains("decision=allow"), "{}", records[3]);

    // A second identity with a distinct credential and allowlist.
    let beta_input = "{\"tool\":\"probe\",\"argv\":[]}\n{\"tool\":\"signedtool\",\"argv\":[]}\n";
    let (code, stdout, stderr) = run_with_stdin(
        &home,
        &["mcp", "--calls"],
        &[
            ("TEBAKO_AGENT_ID", "beta"),
            ("TEBAKO_AGENT_CREDENTIAL", "beta-secret"),
        ],
        beta_input,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let lines = json_lines(&stdout);
    assert_eq!(lines.len(), 2, "stdout: {stdout}");
    let error = find(&lines[0], "tebako_error");
    assert_eq!(num_of(find(error, "code")), 73);
    assert!(str_of(find(error, "message")).contains("beta"), "{error:?}");
    assert_eq!(lines[1].find("is_error"), Some(&J::Bool(false)));
    let records = mcp_calls(&home);
    let beta_fp = sha256_hex(b"beta-secret");
    assert_eq!(records.len(), 6, "{records:?}");
    assert!(
        records[4].contains("agent=beta") && records[4].contains(&format!("credential={beta_fp}")),
        "{}",
        records[4]
    );
    assert!(records[4].contains("reason=allowlist"), "{}", records[4]);
    assert!(records[5].contains("decision=allow"), "{}", records[5]);
}

#[test]
#[allow(clippy::type_complexity)]
fn agent_credential_failures_and_malformed_ids_fail_closed() {
    let home = agent_home("agent-cred");
    let input = "{\"tool\":\"probe\",\"argv\":[]}\n";
    let cases: [(&[(&str, &str)], &str, &str); 4] = [
        (
            &[
                ("TEBAKO_AGENT_ID", "alpha"),
                ("TEBAKO_AGENT_CREDENTIAL", "wrong"),
            ],
            "credential",
            "does not match",
        ),
        (
            &[("TEBAKO_AGENT_ID", "alpha")],
            "credential",
            "no credential",
        ),
        (
            &[
                ("TEBAKO_AGENT_ID", "ghost"),
                ("TEBAKO_AGENT_CREDENTIAL", "alpha-secret"),
            ],
            "identity",
            "unknown agent identity 'ghost'",
        ),
        (
            &[("TEBAKO_AGENT_ID", "bad id")],
            "identity",
            "not a valid agent id",
        ),
    ];
    for (envs, reason, needle) in cases {
        let (code, stdout, stderr) = run_with_stdin(&home, &["mcp", "--calls"], envs, input);
        assert_eq!(code, 0, "stderr: {stderr}");
        let line = &json_lines(&stdout)[0];
        assert_eq!(line.find("is_error"), Some(&J::Bool(true)));
        let error = find(line, "tebako_error");
        assert_eq!(num_of(find(error, "code")), 73, "{error:?}");
        assert!(
            str_of(find(error, "message")).contains(needle),
            "{needle} missing: {error:?}"
        );
        let records = mcp_calls(&home);
        let last = records.last().unwrap();
        assert!(last.contains("decision=deny"), "{last}");
        assert!(last.contains(&format!("reason={reason}")), "{last}");
    }
    // The wrong credential never reaches the journal: only its sha256 does.
    let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
    assert!(!journal.contains("wrong"), "{journal}");
}

#[test]
fn agent_revocation_halts_running_gateway_and_is_journaled() {
    use std::io::BufRead as _;
    let home = agent_home("agent-kill");
    // A live stdio server, running as alpha.
    let mut child = Command::new(tebako_bin())
        .args(["mcp"])
        .env("TEBAKO_HOME", &home)
        .env("TEBAKO_OFFLINE", "1")
        .env("TEBAKO_AGENT_ID", "alpha")
        .env("TEBAKO_AGENT_CREDENTIAL", "alpha-secret")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut reader = std::io::BufReader::new(child.stdout.take().unwrap());
    let call_line = |id: u32| {
        format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"tools/call\",\"params\":{{\"name\":\"probe\",\"arguments\":{{\"argv\":[]}}}}}}\n"
        )
    };

    stdin.write_all(call_line(1).as_bytes()).unwrap();
    stdin.flush().unwrap();
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let first = parse_json(line.trim());
    let structured = find(find(&first, "result"), "structuredContent");
    assert_eq!(structured.find("tebako_error"), Some(&J::Null));
    assert_eq!(num_of(find(structured, "exit_code")), 0);

    // The operator revokes the identity while the gateway process is alive.
    let (rcode, rout, rerr) = run_tebako(
        &home,
        &["agent", "revoke", "alpha", "--reason", "incident-42"],
    );
    assert_eq!(rcode, 0, "stdout: {rout} stderr: {rerr}");
    assert!(rout.contains("revoked agent 'alpha'"), "{rout}");
    assert!(home.join("agents/alpha.revoked").exists());

    // The VERY NEXT dispatch on the same gateway process fails closed.
    line.clear();
    stdin.write_all(call_line(2).as_bytes()).unwrap();
    stdin.flush().unwrap();
    reader.read_line(&mut line).unwrap();
    let second = parse_json(line.trim());
    let result = find(&second, "result");
    assert_eq!(result.find("isError"), Some(&J::Bool(true)));
    let structured = find(result, "structuredContent");
    let error = find(structured, "tebako_error");
    assert_eq!(num_of(find(error, "code")), 73);
    assert!(
        str_of(find(error, "message")).contains("revoked"),
        "{error:?}"
    );

    stdin
        .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"shutdown\"}\n")
        .unwrap();
    drop(stdin);
    let _ = child.wait();

    // The revocation is journaled in spec 40's grammar and is a policy record.
    let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
    assert!(
        journal.lines().any(|l| l.contains("event=agent-revoke")
            && l.contains("agent=alpha")
            && l.contains("reason=incident-42")),
        "{journal}"
    );
    let records = mcp_calls(&home);
    let last = records.last().unwrap();
    assert!(
        last.contains("decision=deny") && last.contains("reason=revoked"),
        "{last}"
    );

    // `tebako agent list` shows the revoked state; restore makes it active again.
    let (lcode, lout, _) = run_tebako(&home, &["agent", "list", "--json"]);
    assert_eq!(lcode, 0);
    let doc = parse_json(&lout);
    assert_eq!(num_of(find(&doc, "agent_list_schema")), 1);
    let J::Array(agents) = find(&doc, "agents") else {
        panic!("agents is not an array");
    };
    let alpha = agents
        .iter()
        .find(|a| a.find("id").and_then(J::as_string).as_deref() == Some("alpha"))
        .unwrap();
    assert_eq!(alpha.find("revoked"), Some(&J::Bool(true)));
    assert_eq!(str_of(find(alpha, "revoked_reason")), "incident-42");

    let (scode, sout, _) = run_tebako(&home, &["agent", "restore", "alpha"]);
    assert_eq!(scode, 0);
    assert!(sout.contains("restored agent 'alpha'"), "{sout}");
    let (code, stdout, stderr) = run_with_stdin(
        &home,
        &["mcp", "--calls"],
        &[
            ("TEBAKO_AGENT_ID", "alpha"),
            ("TEBAKO_AGENT_CREDENTIAL", "alpha-secret"),
        ],
        "{\"tool\":\"probe\",\"argv\":[]}\n",
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(
        json_lines(&stdout)[0].find("is_error"),
        Some(&J::Bool(false))
    );

    // The global halt refuses every gateway call — identity or not — until resume.
    let (hcode, hout, _) = run_tebako(&home, &["agent", "halt", "--reason", "drill"]);
    assert_eq!(hcode, 0);
    assert!(hout.contains("halted the agent gateway"), "{hout}");
    let (code, stdout, stderr) = run_with_stdin(
        &home,
        &["mcp", "--calls"],
        &[
            ("TEBAKO_AGENT_ID", "alpha"),
            ("TEBAKO_AGENT_CREDENTIAL", "alpha-secret"),
        ],
        "{\"tool\":\"probe\",\"argv\":[]}\n",
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let line = &json_lines(&stdout)[0];
    let error = find(line, "tebako_error");
    assert_eq!(num_of(find(error, "code")), 73);
    assert!(
        str_of(find(error, "message")).contains("halted"),
        "{error:?}"
    );
    let (code, stdout, _) = run_with_stdin(
        &home,
        &["mcp", "--calls"],
        &[],
        "{\"tool\":\"probe\",\"argv\":[]}\n",
    );
    assert_eq!(code, 0);
    assert_eq!(
        json_lines(&stdout)[0].find("is_error"),
        Some(&J::Bool(true))
    );
    let records = mcp_calls(&home);
    assert!(
        records.last().unwrap().contains("reason=halted"),
        "{}",
        records.last().unwrap()
    );

    let (rcode, _, rerr) = run_tebako(&home, &["agent", "resume"]);
    assert_eq!(rcode, 0, "{rerr}");
    let (code, stdout, _) = run_with_stdin(
        &home,
        &["mcp", "--calls"],
        &[
            ("TEBAKO_AGENT_ID", "alpha"),
            ("TEBAKO_AGENT_CREDENTIAL", "alpha-secret"),
        ],
        "{\"tool\":\"probe\",\"argv\":[]}\n",
    );
    assert_eq!(code, 0);
    assert_eq!(
        json_lines(&stdout)[0].find("is_error"),
        Some(&J::Bool(false))
    );
    let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
    assert!(journal
        .lines()
        .any(|l| l.contains("event=agent-halt") && l.contains("reason=drill")));
    assert!(journal.lines().any(|l| l.contains("event=agent-resume")));
    assert!(journal
        .lines()
        .any(|l| l.contains("event=agent-restore") && l.contains("agent=alpha")));
}

#[test]
fn agent_evidence_report_and_cef_siem_export() {
    let home = agent_home("agent-evidence");
    let input = [
        "{\"tool\":\"probe\",\"argv\":[]}",
        "{\"tool\":\"signedtool\",\"argv\":[]}",
        "{\"tool\":\"probe\",\"argv\":[],\"limits\":{\"wall_seconds\":10}}",
    ]
    .join("\n")
        + "\n";
    let (code, _stdout, stderr) = run_with_stdin(
        &home,
        &["mcp", "--calls"],
        &[
            ("TEBAKO_AGENT_ID", "alpha"),
            ("TEBAKO_AGENT_CREDENTIAL", "alpha-secret"),
        ],
        &input,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let (code, _, stderr) = run_tebako(&home, &["agent", "revoke", "alpha", "--reason", "drill"]);
    assert_eq!(code, 0, "stderr: {stderr}");

    // CEF: one compact line per call carrying agent id + tool + decision.
    let (ecode, cef, estderr) = run_tebako(
        &home,
        &["audit", "export", "--event", "mcp-call", "--format", "cef"],
    );
    assert_eq!(ecode, 0, "stderr: {estderr}");
    let lines: Vec<&str> = cef.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(lines.len(), 3, "{cef}");
    let fp = sha256_hex(b"alpha-secret");
    for l in &lines {
        assert!(l.starts_with("CEF:0|Tebako|tebako|"), "{l}");
        assert!(l.contains("suser=alpha"), "{l}");
        assert!(l.contains(&format!("suid={fp}")), "{l}");
        assert!(l.contains("cs3=alpha"), "{l}");
    }
    assert!(
        lines[0].contains("act=probe") && lines[0].contains("cs4=allow"),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].contains("act=signedtool")
            && lines[1].contains("cs4=deny")
            && lines[1].contains("cs5=allowlist"),
        "{}",
        lines[1]
    );
    assert!(
        lines[2].contains("cs4=deny") && lines[2].contains("cs5=bounds"),
        "{}",
        lines[2]
    );

    // OTLP still carries the agent fields as span attributes.
    let (ocode, otlp, ostderr) = run_tebako(
        &home,
        &[
            "audit",
            "export",
            "--event",
            "mcp-call",
            "--format",
            "otlp-json",
        ],
    );
    assert_eq!(ocode, 0, "stderr: {ostderr}");
    assert!(
        otlp.contains("tebako.detail.agent") && otlp.contains("tebako.detail.decision"),
        "{otlp}"
    );

    // The per-agent evidence report.
    let (rcode, report, rerr) =
        run_tebako(&home, &["audit", "report", "--agent", "alpha", "--json"]);
    assert_eq!(rcode, 0, "stderr: {rerr}");
    let doc = parse_json(&report);
    let ev = find(&doc, "agent_evidence");
    assert_eq!(str_of(find(ev, "agent")), "alpha");
    assert_eq!(num_of(find(ev, "calls")), 3);
    assert_eq!(num_of(find(ev, "allowed")), 1);
    assert_eq!(num_of(find(ev, "denials")), 2);
    assert_eq!(num_of(find(ev, "bounds_hits")), 1);
    assert_eq!(num_of(find(ev, "allowlist_denials")), 1);
    assert_eq!(num_of(find(ev, "revocations")), 1);
    assert_eq!(ev.find("revoked"), Some(&J::Bool(true)));
    let policy = find(ev, "policy");
    assert_eq!(str_of(find(policy, "id")), "alpha");
    assert_eq!(
        str_of(find(policy, "credential_sha256")),
        sha256_hex(b"alpha-secret")
    );
    let J::Array(tools) = find(ev, "tools") else {
        panic!("tools is not an array");
    };
    let probe = tools
        .iter()
        .find(|t| t.find("tool").and_then(J::as_string).as_deref() == Some("probe"))
        .unwrap();
    assert_eq!(num_of(find(probe, "calls")), 2);
    assert_eq!(num_of(find(probe, "denials")), 1);
    let J::Array(checklist) = find(ev, "ncsc_checklist") else {
        panic!("ncsc_checklist is not an array");
    };
    let item = |id: &str| -> &J {
        checklist
            .iter()
            .find(|i| i.find("id").and_then(J::as_string).as_deref() == Some(id))
            .unwrap_or_else(|| panic!("checklist item {id} missing"))
    };
    assert_eq!(str_of(find(item("NCSC-1"), "status")), "satisfied");
    assert_eq!(str_of(find(item("NCSC-2"), "status")), "satisfied");
    assert_eq!(str_of(find(item("NCSC-3"), "status")), "satisfied");
    assert_eq!(str_of(find(item("NCSC-4"), "status")), "satisfied");
    assert_eq!(str_of(find(item("NCSC-5"), "status")), "partial");
    assert_eq!(str_of(find(item("EU-AI-ACT-12"), "status")), "partial");
    assert_eq!(
        str_of(find(item("EU-AI-ACT-14"), "status")),
        "not-exercised"
    );
    for entry in checklist {
        for key in ["id", "framework", "item", "status", "evidence"] {
            find(entry, key);
        }
    }
    // The text renderer names the agent evidence section too.
    let (tcode, txt, _) = run_tebako(
        &home,
        &["audit", "report", "--agent", "alpha", "--format", "txt"],
    );
    assert_eq!(tcode, 0);
    assert!(txt.contains("Agent evidence (alpha)"), "{txt}");
    assert!(txt.contains("NCSC-4"), "{txt}");
}

// ---------------------------------------------------------------------
// spec 46 §10 — the warm worker pool
// ---------------------------------------------------------------------

// The payload's PATH is the packaged bins only (spec 46 §4.5), so the
// script reaches `ps` by absolute path and trims with the shell's own
// `read` — no sed, no PATH lookup.
const WARM_SCRIPT: &str = r#"#!/bin/sh
printf 'PPID=%s\n' "$PPID"
parent=$(/bin/ps -o command= -p "$PPID" 2>/dev/null)
if [ -z "$parent" ]; then
  parent=$(/usr/bin/ps -o command= -p "$PPID" 2>/dev/null)
fi
read -r parent <<PARENT_EOF
$parent
PARENT_EOF
printf 'PARENT=%s\n' "$parent"
for a in "$@"; do
  printf 'ARG=%s\n' "$a"
done
printf 'JAIL=%s\n' "${TEBAKO_JAIL-UNSET}"
printf 'AGENT_ENV=%s\n' "${TEBAKO_AGENT_ID-UNSET}"
printf 'CREDENTIAL_ENV=%s\n' "${TEBAKO_AGENT_CREDENTIAL-UNSET}"
exit 0
"#;

fn warm_manifest() -> String {
    let tree = "a".repeat(64);
    let blob = "b".repeat(64);
    format!(
        r#"identity:
  schema_version: 1
  kind: app
  name: warntool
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
    - name: warntool
      path: /app/bin/warntool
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

/// A home with the `warntool` payload (a script that reports its own
/// parent process — the warm worker or the gateway) and the two agent
/// identities `alpha` and `beta`, both allowed the tool.
fn warm_home(tag: &str) -> PathBuf {
    let dir = scratch(tag);
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    write_payload(&home, "warntool", "1.0.0", &warm_manifest());
    let entry = home.join("payloads/warntool/1.0.0.tree/app/bin/warntool");
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, WARM_SCRIPT).unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        home.join("config.yaml"),
        "defaults:\n  warntool: \"1.0.0\"\n",
    )
    .unwrap();
    write_agent_policy(&home, "alpha", "alpha-secret", &["warntool"], "");
    write_agent_policy(&home, "beta", "beta-secret", &["warntool"], "");
    home
}

/// A live stdio gateway (`tebako mcp`) the test can talk to.
struct Gateway {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    reader: std::io::BufReader<std::process::ChildStdout>,
}

impl Gateway {
    fn start(home: &Path, env: &[(&str, &str)]) -> Gateway {
        let mut cmd = Command::new(tebako_bin());
        cmd.args(["mcp"])
            .env("TEBAKO_HOME", home)
            .env("TEBAKO_OFFLINE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().unwrap_or_else(|e| panic!("spawn failed: {e}"));
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        Gateway {
            child,
            stdin,
            reader: std::io::BufReader::new(stdout),
        }
    }

    fn pid(&self) -> u32 {
        self.child.id()
    }

    /// One `tools/call`; returns the JSON-RPC `result` object.
    fn call(&mut self, id: u32, tool: &str, argv: &[&str]) -> J {
        use std::io::BufRead as _;
        let argv_json = argv
            .iter()
            .map(|a| format!("\"{a}\""))
            .collect::<Vec<_>>()
            .join(",");
        let line = format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"tools/call\",\"params\":{{\"name\":\"{tool}\",\"arguments\":{{\"argv\":[{argv_json}]}}}}}}\n"
        );
        self.stdin.write_all(line.as_bytes()).unwrap();
        self.stdin.flush().unwrap();
        let mut reply = String::new();
        self.reader.read_line(&mut reply).unwrap();
        let parsed = parse_json(reply.trim());
        parsed.find("result").cloned().unwrap_or(parsed)
    }

    fn shutdown(mut self) {
        let _ = self
            .stdin
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":9999,\"method\":\"shutdown\"}\n");
        let _ = self.stdin.flush();
        drop(self.stdin);
        let _ = self.child.wait();
    }
}

/// `KEY=value` out of a call result's stdout.
fn stdout_field(result: &J, key: &str) -> String {
    let stdout = str_of(find(find(result, "structuredContent"), "stdout"));
    stdout
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")))
        .unwrap_or("")
        .to_string()
}

/// The live children of `parent` whose command line carries `needle`.
fn child_pids(parent: u32, needle: &str) -> Vec<u32> {
    let out = Command::new("ps")
        .args(["-ax", "-o", "pid=,ppid=,command="])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let mut pids = Vec::new();
    for line in text.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 3 {
            continue;
        }
        let Ok(pid) = tokens[0].parse::<u32>() else {
            continue;
        };
        let Ok(ppid) = tokens[1].parse::<u32>() else {
            continue;
        };
        if ppid == parent && tokens[2..].join(" ").contains(needle) {
            pids.push(pid);
        }
    }
    pids
}

fn wait_until<F: Fn() -> bool>(timeout_ms: u64, condition: F) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    loop {
        if condition() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// A journal record without its leading timestamp and its `duration_ms`
/// (the two fields a warm call and a cold call legitimately differ in).
fn record_without_duration(line: &str) -> String {
    line.split_whitespace()
        .skip(1)
        .filter(|t| !t.starts_with("duration_ms="))
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn warm_pool_runs_each_call_in_a_fresh_worker_and_matches_the_cold_path() {
    let home = warm_home("warm-reuse");
    let cold_home = warm_home("warm-reuse-cold");

    // The cold path: TEBAKO_MCP_WARM=0 — the payload's parent is the gateway.
    let mut cold = Gateway::start(&cold_home, &[("TEBAKO_MCP_WARM", "0")]);
    let cold_pid = cold.pid();
    let cold_first = cold.call(1, "warntool", &["one"]);
    let cold_second = cold.call(2, "warntool", &["two"]);
    for result in [&cold_first, &cold_second] {
        assert_eq!(
            num_of(find(find(result, "structuredContent"), "exit_code")),
            0
        );
        assert_eq!(stdout_field(result, "PPID"), cold_pid.to_string());
        assert!(
            !stdout_field(result, "PARENT").contains("--warm-worker"),
            "{}",
            stdout_field(result, "PARENT")
        );
    }
    assert!(
        child_pids(cold_pid, "--warm-worker").is_empty(),
        "the kill switch must leave no warm worker behind"
    );
    cold.shutdown();

    // The warm path (default): each call runs in a fresh worker process.
    let mut warm = Gateway::start(&home, &[]);
    let warm_pid = warm.pid();
    let warm_first = warm.call(1, "warntool", &["one"]);
    let warm_second = warm.call(2, "warntool", &["two"]);
    let mut worker_pids = Vec::new();
    for result in [&warm_first, &warm_second] {
        assert_eq!(
            num_of(find(find(result, "structuredContent"), "exit_code")),
            0
        );
        let ppid = stdout_field(result, "PPID");
        assert_ne!(ppid, warm_pid.to_string(), "a warm call runs in a worker");
        assert!(
            stdout_field(result, "PARENT").contains("--warm-worker"),
            "{}",
            stdout_field(result, "PARENT")
        );
        worker_pids.push(ppid);
    }
    // One call per worker: the second call cannot be the first worker.
    assert_ne!(worker_pids[0], worker_pids[1]);
    warm.shutdown();

    // Same jail, bounds, result fields and journal record as the cold path.
    for (cold, warm) in [(&cold_first, &warm_first), (&cold_second, &warm_second)] {
        let cold_structured = find(cold, "structuredContent");
        let warm_structured = find(warm, "structuredContent");
        assert_eq!(
            find(cold_structured, "effective_policy"),
            find(warm_structured, "effective_policy")
        );
        assert_eq!(
            cold_structured.find("tebako_error"),
            warm_structured.find("tebako_error")
        );
        for key in ["JAIL", "ARG", "AGENT_ENV", "CREDENTIAL_ENV"] {
            assert_eq!(stdout_field(cold, key), stdout_field(warm, key), "{key}");
        }
        assert!(find(warm_structured, "journal_ref") != &J::Null);
    }
    let cold_records = mcp_calls(&cold_home);
    let warm_records = mcp_calls(&home);
    assert_eq!(cold_records.len(), 2, "{cold_records:?}");
    assert_eq!(warm_records.len(), 2, "{warm_records:?}");
    for i in 0..2 {
        assert_eq!(
            record_without_duration(&cold_records[i]),
            record_without_duration(&warm_records[i])
        );
    }
}

#[test]
fn warm_pool_revocation_kills_the_identity_workers_and_fails_closed() {
    let home = warm_home("warm-revoke");
    let mut gateway = Gateway::start(
        &home,
        &[
            ("TEBAKO_AGENT_ID", "alpha"),
            ("TEBAKO_AGENT_CREDENTIAL", "alpha-secret"),
        ],
    );
    let gateway_pid = gateway.pid();
    let first = gateway.call(1, "warntool", &[]);
    assert_eq!(
        num_of(find(find(&first, "structuredContent"), "exit_code")),
        0
    );
    assert!(stdout_field(&first, "PARENT").contains("--warm-worker"));

    // The pool holds a spare worker after the first call (K = 2).
    assert!(
        wait_until(5_000, || !child_pids(gateway_pid, "--warm-worker")
            .is_empty()),
        "the pool must hold a pre-booted worker"
    );
    let pooled = child_pids(gateway_pid, "--warm-worker");
    assert!(!pooled.is_empty());

    // The operator revokes the identity while the session is alive.
    let (rcode, rout, rerr) = run_tebako(
        &home,
        &["agent", "revoke", "alpha", "--reason", "incident-42"],
    );
    assert_eq!(rcode, 0, "stdout: {rout} stderr: {rerr}");

    // The identity's pooled workers die.
    assert!(
        wait_until(5_000, || child_pids(gateway_pid, "--warm-worker")
            .is_empty()),
        "a revoke lock must kill the identity's pooled workers"
    );

    // The next call fails closed, naming the revocation.
    let second = gateway.call(2, "warntool", &[]);
    assert_eq!(find(&second, "isError"), &J::Bool(true));
    let structured = find(&second, "structuredContent");
    let error = find(structured, "tebako_error");
    assert_eq!(num_of(find(error, "code")), 73);
    assert!(
        str_of(find(error, "message")).contains("revoked"),
        "{error:?}"
    );
    assert!(
        wait_until(5_000, || child_pids(gateway_pid, "--warm-worker")
            .is_empty()),
        "a refused call must not leave a warm worker behind"
    );
    gateway.shutdown();

    let records = mcp_calls(&home);
    let last = records.last().unwrap();
    assert!(
        last.contains("agent=alpha")
            && last.contains("decision=deny")
            && last.contains("reason=revoked"),
        "{last}"
    );
}

#[test]
fn warm_pools_are_isolated_between_agent_identities_and_halt_kills_them() {
    let home = warm_home("warm-isolation");
    let alpha_credential = sha256_hex(b"alpha-secret");
    let beta_credential = sha256_hex(b"beta-secret");
    let mut alpha = Gateway::start(
        &home,
        &[
            ("TEBAKO_AGENT_ID", "alpha"),
            ("TEBAKO_AGENT_CREDENTIAL", "alpha-secret"),
        ],
    );
    let mut beta = Gateway::start(
        &home,
        &[
            ("TEBAKO_AGENT_ID", "beta"),
            ("TEBAKO_AGENT_CREDENTIAL", "beta-secret"),
        ],
    );
    let alpha_pid = alpha.pid();
    let beta_pid = beta.pid();

    let alpha_call = alpha.call(1, "warntool", &[]);
    let beta_call = beta.call(1, "warntool", &[]);
    for result in [&alpha_call, &beta_call] {
        assert_eq!(
            num_of(find(find(result, "structuredContent"), "exit_code")),
            0
        );
        assert!(stdout_field(result, "PARENT").contains("--warm-worker"));
        // The worker is the identity's own process, and the payload's
        // environment still carries no identity or credential.
        assert_eq!(stdout_field(result, "AGENT_ENV"), "UNSET");
        assert_eq!(stdout_field(result, "CREDENTIAL_ENV"), "UNSET");
    }
    assert!(stdout_field(&alpha_call, "PPID") != stdout_field(&beta_call, "PPID"));

    assert!(wait_until(5_000, || {
        !child_pids(alpha_pid, "--warm-worker").is_empty()
            && !child_pids(beta_pid, "--warm-worker").is_empty()
    }));
    let alpha_workers = child_pids(alpha_pid, "--warm-worker");
    let beta_workers = child_pids(beta_pid, "--warm-worker");
    assert!(alpha_workers.iter().all(|p| !beta_workers.contains(p)));

    // The journal attributes each call to its own identity.
    let records = mcp_calls(&home);
    assert!(
        records.iter().any(|l| l.contains("agent=alpha")
            && l.contains(&format!("credential={alpha_credential}"))
            && l.contains("decision=allow")),
        "{records:?}"
    );
    assert!(
        records.iter().any(|l| l.contains("agent=beta")
            && l.contains(&format!("credential={beta_credential}"))
            && l.contains("decision=allow")),
        "{records:?}"
    );

    // Revoking alpha kills alpha's workers and leaves beta's pool and
    // calls untouched.
    let (rcode, _, rerr) = run_tebako(&home, &["agent", "revoke", "alpha", "--reason", "drill"]);
    assert_eq!(rcode, 0, "{rerr}");
    assert!(wait_until(5_000, || child_pids(alpha_pid, "--warm-worker").is_empty()));
    assert!(!child_pids(beta_pid, "--warm-worker").is_empty());
    let beta_again = beta.call(2, "warntool", &[]);
    assert_eq!(
        num_of(find(find(&beta_again, "structuredContent"), "exit_code")),
        0
    );
    let alpha_again = alpha.call(2, "warntool", &[]);
    assert_eq!(find(&alpha_again, "isError"), &J::Bool(true));
    assert_eq!(
        num_of(find(
            find(find(&alpha_again, "structuredContent"), "tebako_error"),
            "code"
        )),
        73
    );

    // The global halt kills the remaining pool and refuses every call.
    let (hcode, _, herr) = run_tebako(&home, &["agent", "halt", "--reason", "drill"]);
    assert_eq!(hcode, 0, "{herr}");
    assert!(wait_until(5_000, || child_pids(beta_pid, "--warm-worker").is_empty()));
    let beta_halted = beta.call(3, "warntool", &[]);
    assert_eq!(find(&beta_halted, "isError"), &J::Bool(true));
    let error = find(find(&beta_halted, "structuredContent"), "tebako_error");
    assert_eq!(num_of(find(error, "code")), 73);
    assert!(
        str_of(find(error, "message")).contains("halted"),
        "{error:?}"
    );

    alpha.shutdown();
    beta.shutdown();
}

#[test]
fn warm_pool_works_in_calls_mode_and_the_kill_switch_takes_the_cold_path() {
    let home = warm_home("warm-calls");
    let input = "{\"tool\":\"warntool\",\"argv\":[]}\n{\"tool\":\"warntool\",\"argv\":[\"b\"]}\n";

    // Warm (default) in `--calls` mode: the payload's parent is a worker.
    let (code, stdout, stderr) = run_with_stdin(&home, &["mcp", "--calls"], &[], input);
    assert_eq!(code, 0, "stderr: {stderr}");
    let lines = json_lines(&stdout);
    assert_eq!(lines.len(), 2, "{stdout}");
    for line in &lines {
        assert_eq!(num_of(find(line, "exit_code")), 0);
        let parent = str_of(find(line, "stdout"))
            .lines()
            .find_map(|l| l.strip_prefix("PARENT="))
            .unwrap_or("")
            .to_string();
        assert!(parent.contains("--warm-worker"), "{parent}");
        assert!(find(line, "journal_ref") != &J::Null);
    }

    // TEBAKO_MCP_WARM=0: the same two calls take the cold path.
    let (code, stdout, stderr) = run_with_stdin(
        &home,
        &["mcp", "--calls"],
        &[("TEBAKO_MCP_WARM", "0")],
        input,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let lines = json_lines(&stdout);
    assert_eq!(lines.len(), 2, "{stdout}");
    for line in &lines {
        assert_eq!(num_of(find(line, "exit_code")), 0);
        let parent = str_of(find(line, "stdout"))
            .lines()
            .find_map(|l| l.strip_prefix("PARENT="))
            .unwrap_or("")
            .to_string();
        assert!(!parent.contains("--warm-worker"), "{parent}");
    }
}

// ---------------------------------------------------------------------
// The fabric v2 surface (spec 46 §2.3/§3.5, spec 51 §4.1–§4.3): the
// HTTP/SSE transport, manifest-derived tool schemas, the egress
// allowlist, descriptor-delivered secrets and per-agent quotas.
// ---------------------------------------------------------------------

/// Write an agent policy with extra `agent:`-level blocks (already
/// indented two spaces, one per line).
fn write_agent_policy_extra(
    home: &Path,
    id: &str,
    credential: &str,
    tools: &[&str],
    extra: &[&str],
) {
    let dir = home.join("agents");
    std::fs::create_dir_all(&dir).unwrap();
    let tool_list = tools
        .iter()
        .map(|t| format!("\"{t}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let mut doc = format!(
        "agent:\n  schema_version: 1\n  id: {id}\n  credential_sha256: \"{}\"\n  tools: [{tool_list}]\n",
        sha256_hex(credential.as_bytes())
    );
    for block in extra {
        doc.push_str(block);
    }
    std::fs::write(dir.join(format!("{id}.yaml")), doc).unwrap();
}

/// Stage one zero-runtime payload: manifest mirror + materialized script.
fn stage_payload(home: &Path, name: &str, manifest: &str, script: &str) {
    write_payload(home, name, "1.0.0", manifest);
    let entry = home
        .join("payloads")
        .join(name)
        .join("1.0.0.tree/app/bin")
        .join(name);
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, script).unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn payload_manifest(name: &str, host_block: &str, params_block: &str) -> String {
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
  signing: {{state: unsigned}}
  encryption: {{state: none}}
provides:
  entrypoints:
    - name: {name}
      path: /app/bin/{name}
{params_block}  platforms: universal
  capabilities:
    exec: true
    read: true
{host_block}"#
    )
}

const ARG_ECHO_SCRIPT: &str = r#"#!/bin/sh
printf 'PID=%s\n' "$$"
for a in "$@"; do
  printf 'ARG=%s\n' "$a"
done
printf 'JAIL=%s\n' "${TEBAKO_JAIL-UNSET}"
exit 0
"#;

// --- a tiny raw HTTP/1.1 client (the tests speak to the socket the way
// --- an external MCP client does; no HTTP crate in the test build)

fn http_exchange(
    addr: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, String, String) {
    use std::io::{Read as _, Write as _};
    let mut stream =
        std::net::TcpStream::connect(addr).unwrap_or_else(|e| panic!("connect {addr}: {e}"));
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(60)))
        .unwrap();
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nhost: {addr}\r\ncontent-length: {}\r\nconnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    let response = String::from_utf8_lossy(&response).into_owned();
    let (head, body) = response.split_once("\r\n\r\n").unwrap_or((&response, ""));
    let status: u16 = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("no status line in {response:?}"));
    (status, head.to_string(), body.to_string())
}

/// A live HTTP/SSE gateway (`tebako mcp --http 127.0.0.1:0`).
struct HttpGateway {
    child: std::process::Child,
    addr: String,
    token: Option<String>,
    stderr: std::sync::Arc<std::sync::Mutex<String>>,
}

impl HttpGateway {
    fn start(home: &Path, env: &[(&str, &str)]) -> HttpGateway {
        let mut cmd = Command::new(tebako_bin());
        cmd.args(["mcp", "--http", "127.0.0.1:0"])
            .env("TEBAKO_HOME", home)
            .env("TEBAKO_OFFLINE", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().unwrap_or_else(|e| panic!("spawn failed: {e}"));
        let stderr = child.stderr.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let buffer = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let sink = std::sync::Arc::clone(&buffer);
        std::thread::spawn(move || {
            use std::io::BufRead as _;
            let mut reader = std::io::BufReader::new(stderr);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                if let Some(rest) = line
                    .trim()
                    .strip_prefix("tebako mcp: http listening on http://")
                {
                    let _ = tx.send(rest.trim_end_matches("/mcp").to_string());
                }
                sink.lock().unwrap().push_str(&line);
                line.clear();
            }
        });
        let addr = rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap_or_else(|e| panic!("the gateway reported no listening address: {e}"));
        let token = env
            .iter()
            .find(|(k, _)| *k == "TEBAKO_MCP_HTTP_TOKEN")
            .map(|(_, v)| v.to_string());
        HttpGateway {
            child,
            addr,
            token,
            stderr: buffer,
        }
    }

    /// The `Authorization` header value of the gateway's token, if any.
    fn bearer(&self) -> Option<String> {
        self.token.as_ref().map(|t| format!("Bearer {t}"))
    }

    /// One JSON-RPC message over `POST /mcp` with a JSON reply.
    fn post(&self, message: &str) -> J {
        let bearer = self.bearer();
        let mut headers: Vec<(&str, &str)> = vec![("content-type", "application/json")];
        if let Some(bearer) = &bearer {
            headers.push(("authorization", bearer.as_str()));
        }
        let (status, head, body) = http_exchange(&self.addr, "POST", "/mcp", &headers, message);
        assert_eq!(status, 200, "head: {head}\nbody: {body}");
        parse_json(body.trim())
    }

    /// One JSON-RPC message over `POST /mcp` asking for an SSE reply: the
    /// single `event: message` frame's data, parsed.
    fn post_sse(&self, message: &str) -> J {
        let bearer = self.bearer();
        let mut headers: Vec<(&str, &str)> = vec![
            ("content-type", "application/json"),
            ("accept", "text/event-stream"),
        ];
        if let Some(bearer) = &bearer {
            headers.push(("authorization", bearer.as_str()));
        }
        let (status, head, body) = http_exchange(&self.addr, "POST", "/mcp", &headers, message);
        assert_eq!(status, 200, "head: {head}\nbody: {body}");
        assert!(
            head.to_ascii_lowercase().contains("text/event-stream"),
            "{head}"
        );
        let mut lines = body.lines();
        assert_eq!(lines.next(), Some("event: message"), "body: {body}");
        let data = lines
            .next()
            .and_then(|l| l.strip_prefix("data: "))
            .unwrap_or_else(|| panic!("no data line in {body:?}"));
        parse_json(data)
    }

    /// Open `GET /mcp` (the server→client SSE stream) and return the
    /// first frame's text.
    fn sse_stream_first_frame(&self) -> String {
        use std::io::{Read as _, Write as _};
        let mut stream = std::net::TcpStream::connect(&self.addr).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(30)))
            .unwrap();
        let request = format!(
            "GET /mcp HTTP/1.1\r\nhost: {}\r\naccept: text/event-stream\r\n\r\n",
            self.addr
        );
        stream.write_all(request.as_bytes()).unwrap();
        stream.flush().unwrap();
        let mut seen = String::new();
        let mut chunk = [0u8; 512];
        while !seen.contains("data: ") {
            let n = stream.read(&mut chunk).unwrap_or(0);
            if n == 0 {
                break;
            }
            seen.push_str(&String::from_utf8_lossy(&chunk[..n]));
        }
        seen
    }

    fn stderr_text(&self) -> String {
        self.stderr.lock().unwrap().clone()
    }

    /// `shutdown` then wait for the clean exit.
    fn shutdown(mut self) -> i32 {
        let reply = self.post("{\"jsonrpc\":\"2.0\",\"id\":9999,\"method\":\"shutdown\"}");
        assert_eq!(reply.find("result"), Some(&J::Null));
        let status = self.child.wait().unwrap();
        status.code().unwrap_or(-1)
    }
}

/// The comparable policy outcome of one `tools/call` result: everything
/// but the wall time and the journal reference.
fn outcome_fingerprint(result: &J) -> String {
    let structured = find(result, "structuredContent");
    let error = match find(structured, "tebako_error") {
        J::Null => "-".to_string(),
        e => format!(
            "{}/{}:{}",
            num_of(find(e, "code")),
            str_of(find(e, "name")),
            str_of(find(e, "message"))
        ),
    };
    format!(
        "isError={:?} exit={:?} error={error} stdout={:?} stderr={:?} policy={}",
        find(result, "isError"),
        find(structured, "exit_code"),
        find(structured, "stdout").clone(),
        find(structured, "stderr").clone(),
        tebako_json::to_string(find(structured, "effective_policy")),
    )
}

#[test]
fn http_sse_transport_and_stdio_make_the_same_policy_decisions() {
    let home = agent_home("http-same-policy");
    // An executed call, a bounds refusal, an allowlist refusal and an
    // unknown-tool refusal — over both transports in one identity.
    let calls = [
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"probe\",\"arguments\":{\"argv\":[\"hello\"]}}}",
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"probe\",\"arguments\":{\"limits\":{\"wall_seconds\":300}}}}",
        "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"signedtool\",\"arguments\":{\"argv\":[]}}}",
        "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":{\"name\":\"nosuch\",\"arguments\":{}}}",
    ];
    let agent_env = [
        ("TEBAKO_AGENT_ID", "alpha"),
        ("TEBAKO_AGENT_CREDENTIAL", "alpha-secret"),
    ];

    // --- stdio: the four calls in one session.
    let mut session = String::new();
    session.push_str("{\"jsonrpc\":\"2.0\",\"id\":0,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-06-18\"}}\n");
    for call in &calls {
        session.push_str(call);
        session.push('\n');
    }
    session.push_str("{\"jsonrpc\":\"2.0\",\"id\":99,\"method\":\"shutdown\"}\n");
    let (code, stdout, stderr) = run_with_stdin(&home, &["mcp"], &agent_env, &session);
    assert_eq!(code, 0, "stderr: {stderr}");
    let stdio_lines = json_lines(&stdout);
    let stdio_results: Vec<J> = stdio_lines
        .iter()
        .skip(1)
        .take(calls.len())
        .map(|l| find(l, "result").clone())
        .collect();
    let stdio_journal: Vec<String> = mcp_calls(&home)
        .iter()
        .map(|l| record_without_duration(l))
        .collect();
    assert_eq!(stdio_journal.len(), 4, "{stdio_journal:?}");

    // --- HTTP/SSE: the same four calls, two JSON-framed and two
    // SSE-framed, in the same session.
    let before = mcp_calls(&home).len();
    let gateway = HttpGateway::start(&home, &agent_env);
    assert_eq!(
        gateway
            .post("{\"jsonrpc\":\"2.0\",\"id\":0,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-06-18\"}}")
            .find("result")
            .map(|r| r.find("protocolVersion").is_some()),
        Some(true)
    );
    let http_results = [
        gateway.post(calls[0]).find("result").cloned().unwrap(),
        gateway.post_sse(calls[1]).find("result").cloned().unwrap(),
        gateway.post(calls[2]).find("result").cloned().unwrap(),
        gateway.post_sse(calls[3]).find("result").cloned().unwrap(),
    ];
    // The tool list is the same over both transports too.
    let stdio_tools = {
        let (_, out, _) = run_with_stdin(
            &home,
            &["mcp"],
            &agent_env,
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"shutdown\"}\n",
        );
        let lines = json_lines(&out);
        tebako_json::to_string(find(find(&lines[0], "result"), "tools"))
    };
    let http_tools = tebako_json::to_string(find(
        find(
            &gateway.post("{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"tools/list\"}"),
            "result",
        ),
        "tools",
    ));
    assert_eq!(stdio_tools, http_tools);

    // The server→client SSE stream answers with the endpoint frame.
    let frame = gateway.sse_stream_first_frame();
    assert!(frame.contains("text/event-stream"), "{frame}");
    assert!(frame.contains("event: endpoint"), "{frame}");
    assert!(frame.contains("data: /mcp"), "{frame}");

    let stderr_text = gateway.stderr_text();
    assert_eq!(gateway.shutdown(), 0, "stderr: {stderr_text}");

    // Identical outcomes call by call.
    for (i, (stdio, http)) in stdio_results.iter().zip(http_results.iter()).enumerate() {
        assert_eq!(
            outcome_fingerprint(stdio),
            outcome_fingerprint(http),
            "call {i} differs between stdio and HTTP/SSE"
        );
    }
    // The expected outcomes, pinned: executed, bounds refusal, allowlist
    // refusal (signedtool is outside alpha's allowlist), allowlist refusal
    // (an unknown tool an identity may not call is an allowlist refusal —
    // spec 51 §3, before the tool is resolved).
    let structured = find(&http_results[0], "structuredContent");
    assert_eq!(
        num_of(find(structured, "exit_code")),
        0,
        "{}",
        tebako_json::to_string(&http_results[0])
    );
    assert_eq!(find(&http_results[0], "isError"), &J::Bool(false));
    for (i, code) in [(1usize, 73u64), (2, 73), (3, 73)] {
        let structured = find(&http_results[i], "structuredContent");
        assert_eq!(find(structured, "exit_code"), &J::Null, "call {i}");
        let error = find(structured, "tebako_error");
        assert_eq!(num_of(find(error, "code")), code, "call {i}");
        assert_eq!(
            find(&http_results[i], "isError"),
            &J::Bool(true),
            "call {i}"
        );
    }

    // Identical journal records: the last four records are the HTTP
    // calls, and they match the stdio records field for field.
    let all = mcp_calls(&home);
    let http_journal: Vec<String> = all[before..]
        .iter()
        .map(|l| record_without_duration(l))
        .collect();
    assert_eq!(http_journal.len(), 4, "{all:?}");
    assert_eq!(stdio_journal, http_journal);
}

#[test]
fn the_http_face_requires_its_bearer_token_when_one_is_configured() {
    let (_dir, image) = probe_home("http-token");
    let home = image
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let gateway = HttpGateway::start(&home, &[("TEBAKO_MCP_HTTP_TOKEN", "tok-123")]);
    let ping = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}";
    let (status, _, body) = http_exchange(&gateway.addr, "POST", "/mcp", &[], ping);
    assert_eq!(status, 401, "{body}");
    assert!(body.contains("unauthorized"), "{body}");
    let (status, _, _) = http_exchange(
        &gateway.addr,
        "POST",
        "/mcp",
        &[("authorization", "Bearer wrong")],
        ping,
    );
    assert_eq!(status, 401);
    let (status, _, body) = http_exchange(
        &gateway.addr,
        "POST",
        "/mcp",
        &[("authorization", "Bearer tok-123")],
        ping,
    );
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        parse_json(body.trim()).find("result"),
        Some(&J::Object(Vec::new()))
    );
    // Not a call: no journal record for the unauthorized request.
    assert!(mcp_calls(&home).is_empty());
    // An unknown path is a 404 naming what the gateway does serve.
    let (status, _, body) = http_exchange(
        &gateway.addr,
        "POST",
        "/nope",
        &[("authorization", "Bearer tok-123")],
        ping,
    );
    assert_eq!(status, 404, "{body}");
    assert!(body.contains("/mcp"), "{body}");
    assert_eq!(gateway.shutdown(), 0);
}

#[test]
fn a_non_loopback_http_bind_is_refused_by_name() {
    let (_dir, image) = probe_home("http-bind");
    let home = image
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    // The CLI reports an EX_USAGE (64) refusal as its usage error: the
    // named message on stderr, a non-zero exit, no socket.
    let (code, _stdout, stderr) = run_tebako(&home, &["mcp", "--http", "0.0.0.0:18765"]);
    assert_ne!(code, 0, "stderr: {stderr}");
    assert!(stderr.contains("loopback"), "{stderr}");
    let (code, _stdout, stderr) = run_tebako(&home, &["mcp", "--http", "not-an-address"]);
    assert_ne!(code, 0, "stderr: {stderr}");
    assert!(stderr.contains("--http"), "{stderr}");
    let (code, _stdout, stderr) = run_tebako(&home, &["mcp", "--http"]);
    assert_ne!(code, 0, "stderr: {stderr}");
    assert!(stderr.contains("--http"), "{stderr}");
    let (code, _stdout, stderr) = run_tebako(&home, &["mcp", "--http", "127.0.0.1:0", "--list"]);
    assert_ne!(code, 0, "stderr: {stderr}");
    assert!(stderr.contains("--http"), "{stderr}");
}

#[test]
fn manifest_declared_params_drive_the_tool_schema_and_refuse_undeclared_by_name() {
    let dir = scratch("params");
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let manifest = payload_manifest(
        "paramtool",
        "",
        "      params:\n        - name: pattern\n          type: string\n          description: \"the text to match\"\n          required: true\n        - name: count\n          type: integer\n        - name: loud\n          type: boolean\n        - name: greeting\n          type: string\n          argv: [\"--greet\", \"hi-{value}\"]\n",
    );
    stage_payload(&home, "paramtool", &manifest, ARG_ECHO_SCRIPT);
    std::fs::write(
        home.join("config.yaml"),
        "defaults:\n  paramtool: \"1.0.0\"\n",
    )
    .unwrap();

    // 1. The schema is derived from the manifest: one property per
    // declared parameter, the declared types, the declared `required`.
    let (code, stdout, stderr) = run_tebako(&home, &["mcp", "--list", "--json"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let doc = parse_json(&stdout);
    let tool = find_tool(find(&doc, "tools"), "paramtool");
    let schema = find(tool, "inputSchema");
    let properties = find(schema, "properties");
    for (name, kind) in [
        ("pattern", "string"),
        ("count", "integer"),
        ("loud", "boolean"),
        ("greeting", "string"),
        ("argv", "array"),
        ("cwd", "string"),
        ("env", "object"),
        ("limits", "object"),
    ] {
        assert_eq!(
            str_of(find(find(properties, name), "type")),
            kind,
            "property {name}: {}",
            tebako_json::to_string(schema)
        );
    }
    assert_eq!(
        str_of(find(find(properties, "pattern"), "description")),
        "the text to match"
    );
    let J::Array(required) = find(schema, "required") else {
        panic!(
            "required is not an array: {}",
            tebako_json::to_string(schema)
        );
    };
    assert_eq!(required, &vec![J::String("pattern".to_string())]);
    assert_eq!(find(schema, "additionalProperties"), &J::Bool(false));

    // 2. Declared parameters bind to argv in declaration order; the
    // custom argv template is applied; the script sees the tokens.
    let input = [
        "{\"tool\":\"paramtool\",\"pattern\":\"abc\",\"count\":2,\"loud\":true}",
        "{\"tool\":\"paramtool\",\"pattern\":\"abc\",\"greeting\":\"bob\"}",
        "{\"tool\":\"paramtool\",\"pattern\":\"abc\",\"count\":2,\"loud\":false}",
        "{\"tool\":\"paramtool\"}",
        "{\"tool\":\"paramtool\",\"pattern\":\"a\",\"colour\":\"red\"}",
        "{\"tool\":\"paramtool\",\"pattern\":5}",
        "{\"tool\":\"paramtool\",\"pattern\":\"a\",\"argv\":[\"tail\"]}",
    ]
    .join("\n")
        + "\n";
    let (code, stdout, stderr) = run_with_stdin(&home, &["mcp", "--calls"], &[], &input);
    assert_eq!(code, 0, "stderr: {stderr}");
    let lines = json_lines(&stdout);
    assert_eq!(lines.len(), 7, "{stdout}");

    let args_of = |line: &J| -> Vec<String> {
        str_of(find(line, "stdout"))
            .lines()
            .filter_map(|l| l.strip_prefix("ARG="))
            .map(str::to_string)
            .collect()
    };
    assert_eq!(
        args_of(&lines[0]),
        vec!["--pattern", "abc", "--count", "2", "--loud"],
        "{}",
        tebako_json::to_string(&lines[0])
    );
    assert_eq!(
        args_of(&lines[1]),
        vec!["--pattern", "abc", "--greet", "hi-bob"]
    );
    assert_eq!(args_of(&lines[2]), vec!["--pattern", "abc", "--count", "2"]);
    // A declared-parameter call composes with the caller's structural argv.
    assert_eq!(args_of(&lines[6]), vec!["--pattern", "a", "tail"]);

    // 3. The undeclared parameter, the wrong type and the missing
    // required parameter are refused BY NAME (65, journal reason=schema).
    for (i, needle) in [(3usize, "pattern"), (4, "colour"), (5, "pattern")] {
        let error = find(&lines[i], "tebako_error");
        assert_eq!(
            num_of(find(error, "code")),
            65,
            "line {i}: {}",
            tebako_json::to_string(&lines[i])
        );
        let message = str_of(find(error, "message"));
        assert!(message.contains(needle), "line {i}: {message}");
        assert_eq!(find(&lines[i], "exit_code"), &J::Null, "line {i}");
    }
    assert!(str_of(find(find(&lines[4], "tebako_error"), "message")).contains("not declared"));
    assert!(str_of(find(find(&lines[4], "tebako_error"), "message")).contains("pattern"));
    assert!(str_of(find(find(&lines[5], "tebako_error"), "message")).contains("must be a string"));

    // 4. The refusals are journaled as policy denials: reason=schema.
    let journal = mcp_calls(&home);
    let schema_denials: Vec<&String> = journal
        .iter()
        .filter(|l| l.contains("decision=deny reason=schema"))
        .collect();
    assert_eq!(schema_denials.len(), 3, "{journal:?}");
    let executed: Vec<&String> = journal
        .iter()
        .filter(|l| l.contains("outcome=executed"))
        .collect();
    assert_eq!(executed.len(), 4, "{journal:?}");
}

const NET_MANIFEST_HOST: &str = "    host:\n      default: deny\n      network: [\"example.com:443\"]\n      resources:\n        cpu_seconds: 60\n        wall_seconds: 30\n";

#[test]
fn the_egress_allowlist_is_deny_by_default_and_the_denial_is_named_and_journaled() {
    let dir = scratch("egress");
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let manifest = payload_manifest("nettool", NET_MANIFEST_HOST, "");
    stage_payload(&home, "nettool", &manifest, ARG_ECHO_SCRIPT);
    std::fs::write(
        home.join("config.yaml"),
        "defaults:\n  nettool: \"1.0.0\"\n",
    )
    .unwrap();
    write_agent_policy_extra(
        &home,
        "allowed",
        "allowed-secret",
        &["nettool"],
        &["  network:\n    allow:\n      - example.com:443\n"],
    );
    write_agent_policy_extra(&home, "closed", "closed-secret", &["nettool"], &[]);
    write_agent_policy_extra(
        &home,
        "wrongport",
        "wrongport-secret",
        &["nettool"],
        &["  network:\n    allow:\n      - example.com:8443\n      - 10.0.0.0/8\n"],
    );

    let call = "{\"tool\":\"nettool\",\"argv\":[]}\n";
    // Allowed: the declared grant is inside the allowlist — the call runs.
    let (code, stdout, stderr) = run_with_stdin(
        &home,
        &["mcp", "--calls"],
        &[
            ("TEBAKO_AGENT_ID", "allowed"),
            ("TEBAKO_AGENT_CREDENTIAL", "allowed-secret"),
        ],
        call,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let line = &json_lines(&stdout)[0];
    assert_eq!(
        find(line, "exit_code"),
        &J::Number("0".to_string()),
        "{}",
        tebako_json::to_string(line)
    );
    let stdout_text = str_of(find(line, "stdout"));
    assert!(stdout_text.contains("JAIL="), "{stdout_text}");
    assert!(
        stdout_text.contains("net:example.com:443"),
        "the declared grant stays the payload's own: {stdout_text}"
    );

    // Denied (no network.allow at all): the grant is refused BY NAME.
    let (code, stdout, stderr) = run_with_stdin(
        &home,
        &["mcp", "--calls"],
        &[
            ("TEBAKO_AGENT_ID", "closed"),
            ("TEBAKO_AGENT_CREDENTIAL", "closed-secret"),
        ],
        call,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let line = &json_lines(&stdout)[0];
    let error = find(line, "tebako_error");
    assert_eq!(
        num_of(find(error, "code")),
        73,
        "{}",
        tebako_json::to_string(line)
    );
    let message = str_of(find(error, "message"));
    assert!(message.contains("example.com:443"), "{message}");
    assert!(message.contains("closed"), "{message}");
    assert!(message.contains("deny-by-default"), "{message}");
    assert_eq!(find(line, "exit_code"), &J::Null);

    // Denied (the allowlist names the host on another port, and a CIDR
    // that does not cover the grant): still refused by name.
    let (code, stdout, stderr) = run_with_stdin(
        &home,
        &["mcp", "--calls"],
        &[
            ("TEBAKO_AGENT_ID", "wrongport"),
            ("TEBAKO_AGENT_CREDENTIAL", "wrongport-secret"),
        ],
        call,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let line = &json_lines(&stdout)[0];
    assert_eq!(num_of(find(find(line, "tebako_error"), "code")), 73);
    assert!(str_of(find(find(line, "tebako_error"), "message")).contains("example.com:8443"));

    // The denials are journaled with reason=egress; the allowed call is not.
    let journal = mcp_calls(&home);
    let egress_denials: Vec<&String> = journal
        .iter()
        .filter(|l| l.contains("decision=deny reason=egress"))
        .collect();
    assert_eq!(egress_denials.len(), 2, "{journal:?}");
    for record in &egress_denials {
        assert!(record.contains("agent=closed") || record.contains("agent=wrongport"));
        assert!(record.contains("outcome=refused"));
    }
    assert_eq!(
        journal
            .iter()
            .filter(|l| l.contains("outcome=executed"))
            .count(),
        1,
        "{journal:?}"
    );
}

/// A `/bin/sh` echo of the secret descriptor's content and the
/// environment the child was given.
const SECRET_SCRIPT: &str = r#"#!/bin/sh
line=UNREADABLE
if [ -e /dev/fd/7 ]; then
  line=$(/bin/cat <&7 2>/dev/null)
  [ -n "$line" ] || line=UNREADABLE
fi
printf 'FD_SECRET=%s\n' "$line"
printf 'FDS_ENV=%s\n' "${TEBAKO_SECRET_FDS-UNSET}"
printf 'SECRET_TOKEN=%s\n' "${SECRET_TOKEN-UNSET}"
exit 0
"#;

/// Run `tebako mcp --calls` with one extra inheritable descriptor (7)
/// holding `secret`'s bytes.
fn run_with_secret_fd(
    home: &Path,
    extra_env: &[(&str, &str)],
    secret: &str,
    input: &str,
) -> (i32, String, String) {
    use std::io::Write as _;
    use std::os::unix::io::AsRawFd as _;
    use std::os::unix::process::CommandExt as _;
    let path = home.join("secret.fd");
    std::fs::write(&path, secret).unwrap();
    let file = std::fs::File::open(&path).unwrap();
    let source_fd = file.as_raw_fd();
    let mut cmd = Command::new(tebako_bin());
    cmd.args(["mcp", "--calls"])
        .env("TEBAKO_HOME", home)
        .env("TEBAKO_OFFLINE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(source_fd, 7) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::fcntl(7, libc::F_SETFD, 0);
            Ok(())
        });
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

#[test]
fn secrets_ride_inherited_descriptors_and_never_reach_env_or_journal() {
    let dir = scratch("secrets");
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let manifest = payload_manifest("secrettool", "", "");
    stage_payload(&home, "secrettool", &manifest, SECRET_SCRIPT);
    std::fs::write(
        home.join("config.yaml"),
        "defaults:\n  secrettool: \"1.0.0\"\n",
    )
    .unwrap();
    write_agent_policy_extra(
        &home,
        "carol",
        "carol-secret",
        &["secrettool"],
        &["  secrets: [SECRET_TOKEN]\n"],
    );
    write_agent_policy_extra(&home, "dave", "dave-secret", &["secrettool"], &[]);
    let secret = "fd-secret-5f3a9c0e-value";
    let call = "{\"tool\":\"secrettool\",\"argv\":[]}\n";

    // Granted: the payload reads the secret from descriptor 7; the child
    // is told the granted pairs only; the value is in no env.
    let (code, stdout, stderr) = run_with_secret_fd(
        &home,
        &[
            ("TEBAKO_AGENT_ID", "carol"),
            ("TEBAKO_AGENT_CREDENTIAL", "carol-secret"),
            ("TEBAKO_SECRET_FDS", "SECRET_TOKEN=7"),
        ],
        secret,
        call,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let line = &json_lines(&stdout)[0];
    assert_eq!(find(line, "exit_code"), &J::Number("0".to_string()));
    let out = str_of(find(line, "stdout"));
    assert!(out.contains(&format!("FD_SECRET={secret}")), "{out}");
    assert!(out.contains("FDS_ENV=SECRET_TOKEN=7"), "{out}");
    assert!(out.contains("SECRET_TOKEN=UNSET"), "{out}");
    assert!(
        !stderr.contains(secret),
        "the value reached stderr: {stderr}"
    );

    // Not granted (the policy declares no secrets): the descriptor is
    // closed on exec and the child is told nothing.
    let (code, stdout, stderr) = run_with_secret_fd(
        &home,
        &[
            ("TEBAKO_AGENT_ID", "dave"),
            ("TEBAKO_AGENT_CREDENTIAL", "dave-secret"),
            ("TEBAKO_SECRET_FDS", "SECRET_TOKEN=7"),
        ],
        secret,
        call,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let line = &json_lines(&stdout)[0];
    assert_eq!(find(line, "exit_code"), &J::Number("0".to_string()));
    let out = str_of(find(line, "stdout"));
    assert!(out.contains("FD_SECRET=UNREADABLE"), "{out}");
    assert!(out.contains("FDS_ENV=UNSET"), "{out}");
    assert!(out.contains("SECRET_TOKEN=UNSET"), "{out}");

    // The value is in no journal record and no gateway output.
    let journal = std::fs::read_to_string(home.join("journal.log")).unwrap_or_default();
    assert!(
        !journal.contains(secret),
        "the secret value reached the journal"
    );
    assert!(!journal.is_empty());
    assert!(
        !stdout.contains(secret),
        "the value reached the gateway's stdout? {stdout}"
    );
    assert_eq!(mcp_calls(&home).len(), 2);

    // A malformed contract fails the call closed by name.
    let (code, stdout, stderr) = run_with_secret_fd(
        &home,
        &[
            ("TEBAKO_AGENT_ID", "carol"),
            ("TEBAKO_AGENT_CREDENTIAL", "carol-secret"),
            ("TEBAKO_SECRET_FDS", "SECRET_TOKEN"),
        ],
        secret,
        call,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let line = &json_lines(&stdout)[0];
    assert_eq!(num_of(find(find(line, "tebako_error"), "code")), 73);
    assert!(str_of(find(find(line, "tebako_error"), "message")).contains("TEBAKO_SECRET_FDS"));
    let journal = std::fs::read_to_string(home.join("journal.log")).unwrap_or_default();
    assert!(
        journal.contains("decision=deny reason=secrets"),
        "{journal}"
    );
}

const QUOTA_SCRIPT: &str = r#"#!/bin/sh
if [ "$1" = "slow" ]; then
  sleep 1
fi
printf 'PID=%s\n' "$$"
for a in "$@"; do
  printf 'ARG=%s\n' "$a"
done
exit 0
"#;

#[test]
fn quota_exhaustion_is_named_and_journaled_and_parallel_calls_are_isolated() {
    let dir = scratch("quota");
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let manifest = payload_manifest("quotatool", "", "");
    stage_payload(&home, "quotatool", &manifest, QUOTA_SCRIPT);
    std::fs::write(
        home.join("config.yaml"),
        "defaults:\n  quotatool: \"1.0.0\"\n",
    )
    .unwrap();
    write_agent_policy_extra(
        &home,
        "quota",
        "quota-secret",
        &["quotatool"],
        &["  quotas:\n    calls_per_minute: 2\n"],
    );
    write_agent_policy_extra(
        &home,
        "bytesq",
        "bytesq-secret",
        &["quotatool"],
        &["  quotas:\n    bytes: 10\n"],
    );
    write_agent_policy_extra(&home, "parallel", "parallel-secret", &["quotatool"], &[]);

    // calls/min: two execute, the third is refused by name.
    let call = "{\"tool\":\"quotatool\",\"argv\":[\"x\"]}\n";
    let input = format!("{call}{call}{call}");
    let (code, stdout, stderr) = run_with_stdin(
        &home,
        &["mcp", "--calls"],
        &[
            ("TEBAKO_AGENT_ID", "quota"),
            ("TEBAKO_AGENT_CREDENTIAL", "quota-secret"),
        ],
        &input,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let lines = json_lines(&stdout);
    assert_eq!(lines.len(), 3, "{stdout}");
    assert_eq!(find(&lines[0], "exit_code"), &J::Number("0".to_string()));
    assert_eq!(find(&lines[1], "exit_code"), &J::Number("0".to_string()));
    let error = find(&lines[2], "tebako_error");
    assert_eq!(
        num_of(find(error, "code")),
        73,
        "{}",
        tebako_json::to_string(&lines[2])
    );
    let message = str_of(find(error, "message"));
    assert!(
        message.contains("calls_per_minute budget 2 exhausted"),
        "{message}"
    );
    assert!(message.contains("agent 'quota'"), "{message}");
    assert_eq!(find(&lines[2], "exit_code"), &J::Null);
    let journal = mcp_calls(&home);
    assert!(
        journal
            .iter()
            .any(|l| l.contains("agent=quota") && l.contains("decision=deny reason=quota")),
        "{journal:?}"
    );

    // bytes: one call's output exceeds the budget, the next is refused.
    let (code, stdout, stderr) = run_with_stdin(
        &home,
        &["mcp", "--calls"],
        &[
            ("TEBAKO_AGENT_ID", "bytesq"),
            ("TEBAKO_AGENT_CREDENTIAL", "bytesq-secret"),
        ],
        &input,
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let lines = json_lines(&stdout);
    assert_eq!(find(&lines[0], "exit_code"), &J::Number("0".to_string()));
    let message = str_of(find(find(&lines[1], "tebako_error"), "message"));
    assert!(message.contains("bytes budget 10 exhausted"), "{message}");
    assert_eq!(lines.len(), 3);
    assert_eq!(num_of(find(find(&lines[2], "tebako_error"), "code")), 73);

    // Parallel calls over the HTTP transport: two concurrent slow calls
    // run at the same time (serialized they would need > 2s), each returns
    // its own argv and its own process.
    let gateway = HttpGateway::start(
        &home,
        &[
            ("TEBAKO_AGENT_ID", "parallel"),
            ("TEBAKO_AGENT_CREDENTIAL", "parallel-secret"),
            ("TEBAKO_MCP_WARM", "0"),
        ],
    );
    let addr = gateway.addr.clone();
    let request = |id: u32, arg: &str| {
        format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"tools/call\",\"params\":{{\"name\":\"quotatool\",\"arguments\":{{\"argv\":[\"slow\",\"{arg}\"]}}}}}}"
        )
    };
    let started = std::time::Instant::now();
    let first = {
        let addr = addr.clone();
        std::thread::spawn(move || http_exchange(&addr, "POST", "/mcp", &[], &request(1, "one")))
    };
    let second = {
        let addr = addr.clone();
        std::thread::spawn(move || http_exchange(&addr, "POST", "/mcp", &[], &request(2, "two")))
    };
    let (status_a, _, body_a) = first.join().unwrap();
    let (status_b, _, body_b) = second.join().unwrap();
    let elapsed = started.elapsed();
    assert_eq!(status_a, 200, "{body_a}");
    assert_eq!(status_b, 200, "{body_b}");
    assert!(
        elapsed < std::time::Duration::from_millis(1800),
        "two 1s calls took {elapsed:?}: the HTTP face ran them one after the other"
    );
    let result_a = parse_json(body_a.trim()).find("result").cloned().unwrap();
    let result_b = parse_json(body_b.trim()).find("result").cloned().unwrap();
    let field = |result: &J, key: &str| -> Vec<String> {
        str_of(find(find(result, "structuredContent"), "stdout"))
            .lines()
            .filter_map(|l| l.strip_prefix(&format!("{key}=")))
            .map(str::to_string)
            .collect()
    };
    // Each call saw only its own argument and its own process.
    assert_eq!(field(&result_a, "ARG"), vec!["slow", "one"]);
    assert_eq!(field(&result_b, "ARG"), vec!["slow", "two"]);
    let pid_a = field(&result_a, "PID");
    let pid_b = field(&result_b, "PID");
    assert_eq!(pid_a.len(), 1);
    assert_eq!(pid_b.len(), 1);
    assert_ne!(pid_a, pid_b, "two concurrent calls shared a process");
    for result in [&result_a, &result_b] {
        assert_eq!(
            find(result, "isError"),
            &J::Bool(false),
            "{}",
            tebako_json::to_string(result)
        );
    }
    assert_eq!(gateway.shutdown(), 0);
    // Two more executed records for the parallel identity, each its own.
    let journal = mcp_calls(&home);
    let parallel_records: Vec<&String> = journal
        .iter()
        .filter(|l| l.contains("agent=parallel"))
        .collect();
    assert_eq!(parallel_records.len(), 2, "{journal:?}");
    for record in parallel_records {
        assert!(record.contains("decision=allow"), "{record}");
        assert!(record.contains("outcome=executed"), "{record}");
    }
}
