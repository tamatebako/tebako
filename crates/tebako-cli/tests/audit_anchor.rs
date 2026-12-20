//! `tebako audit --seal --anchor <log>` and `--verify --anchor <log>`
//! (spec 40 §4.4–4.5, tebako#1269): anchoring a journal checkpoint in an
//! opt-in, append-only transparency log, verifying the journal against it
//! WITHOUT the operator's local seal file, and the named findings on a
//! tampered journal segment (edit / delete / insert) or a tampered anchor.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

const LINES: [&str; 4] = [
    "1761000000 event=fetch origin=https://example.test/a.tfs sha256=abc",
    "1761000001 event=runtime-fetch-verified sha256=abc verdict=ok",
    "1761000002 event=jail-deny path=/etc/shadow op=read source=policy.yaml",
    "1761000003 event=payload-installed name=metanorma version=1.17.0",
];

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

struct Fixture {
    dir: PathBuf,
    home: PathBuf,
    journal: PathBuf,
    anchor: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "tebako-cli-audit-anchor-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        let journal = dir.join("journal.log");
        fs::write(&journal, format!("{}\n", LINES.join("\n"))).unwrap();
        let anchor = dir.join("anchor.log");
        Fixture {
            dir,
            home,
            journal,
            anchor,
        }
    }

    fn run_env(&self, args: &[&str], sign: Option<&str>) -> (i32, String, String) {
        let mut cmd = Command::new(tebako_bin());
        cmd.args(args)
            .env("TEBAKO_HOME", &self.home)
            .env("TEBAKO_JAIL_JOURNAL", &self.journal);
        match sign {
            Some(value) => cmd.env("TEBAKO_SIGN", value),
            None => cmd.env_remove("TEBAKO_SIGN"),
        };
        let out = cmd.output().unwrap_or_else(|e| panic!("spawn failed: {e}"));
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// Unsigned runs (`TEBAKO_SIGN=0`) unless `sign` overrides it.
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        self.run_env(args, Some("0"))
    }

    fn json(&self, args: &[&str]) -> (i32, tebako_json::Value, String, String) {
        let (code, stdout, stderr) = self.run(args);
        let json_text = stdout
            .split("Tebako script failed:")
            .next()
            .unwrap_or_default()
            .trim();
        let doc =
            tebako_json::parse(json_text).unwrap_or_else(|e| panic!("bad JSON ({e}): {json_text}"));
        (code, doc, stdout, stderr)
    }

    fn seal_anchored(&self) {
        let (code, _stdout, stderr) =
            self.run(&["audit", "--seal", "--anchor", self.anchor.to_str().unwrap()]);
        assert_eq!(code, 0, "seal --anchor failed: {stderr}");
    }

    fn verify_anchored(&self) -> (i32, tebako_json::Value, String) {
        let (code, doc, stdout, _stderr) = self.json(&[
            "audit",
            "--verify",
            "--anchor",
            self.anchor.to_str().unwrap(),
            "--json",
        ]);
        (code, doc, stdout)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn get<'a>(value: &'a tebako_json::Value, path: &[&str]) -> Option<&'a tebako_json::Value> {
    let mut cur = value;
    for key in path {
        cur = cur.find(key)?;
    }
    Some(cur)
}

fn string_at(value: &tebako_json::Value, path: &[&str]) -> Option<String> {
    get(value, path).and_then(|v| v.as_string())
}

fn u64_at(value: &tebako_json::Value, path: &[&str]) -> Option<u64> {
    get(value, path).and_then(|v| v.as_u64())
}

#[test]
fn seal_anchors_a_checkpoint_and_verify_does_not_trust_the_local_seal_file() {
    let fx = Fixture::new("sealed");
    let (code, doc, stdout, _stderr) = fx.json(&[
        "audit",
        "--seal",
        "--anchor",
        fx.anchor.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(u64_at(&doc, &["audit_schema"]), Some(1));
    assert_eq!(u64_at(&doc, &["seal", "lines"]), Some(4));
    assert_eq!(u64_at(&doc, &["anchor", "anchor_schema"]), Some(1));
    assert_eq!(u64_at(&doc, &["anchor", "lines"]), Some(4));
    assert_eq!(u64_at(&doc, &["anchor", "seq"]), Some(0));
    assert_eq!(string_at(&doc, &["anchor", "prev"]).as_deref(), Some("-"));
    let seal_head = string_at(&doc, &["seal", "head"]).unwrap();
    let anchor_head = string_at(&doc, &["anchor", "head"]).unwrap();
    assert_eq!(anchor_head, seal_head);
    assert_eq!(
        string_at(&doc, &["anchor", "root"]).unwrap().len(),
        64,
        "{stdout}"
    );
    // The checkpoint was appended to the anchor log as one head record.
    let log = fs::read_to_string(&fx.anchor).unwrap();
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.contains(" lines=4 "), "{log}");
    assert!(log.contains(" prev=- "), "{log}");

    // The auditor does not need the operator's local seal file at all.
    let seal_file = fx.journal.with_file_name("journal.log.seal");
    assert!(seal_file.is_file());
    fs::remove_file(&seal_file).unwrap();

    let (code, doc, stdout) = fx.verify_anchored();
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(
        string_at(&doc, &["verify", "outcome"]).as_deref(),
        Some("sealed")
    );
    assert_eq!(
        get(&doc, &["verify", "finding"]),
        Some(&tebako_json::Value::Null)
    );
    assert_eq!(
        get(&doc, &["verify", "anchor", "sound"]),
        Some(&tebako_json::Value::Bool(true))
    );
    assert_eq!(u64_at(&doc, &["verify", "anchor", "checkpoints"]), Some(1));
    assert_eq!(u64_at(&doc, &["verify", "anchor", "seq"]), Some(0));
    assert_eq!(
        string_at(&doc, &["verify", "anchor", "signature"]).as_deref(),
        Some("unsigned")
    );
    assert_eq!(
        get(&doc, &["verify", "anchor", "finding"]),
        Some(&tebako_json::Value::Null)
    );

    // Without --anchor the missing local seal is the named unsealed error.
    let (code, stdout, _stderr) = fx.run(&["audit", "--verify"]);
    assert_eq!(code, 74, "{stdout}");
}

#[test]
fn a_second_anchor_appends_the_next_seq_linked_by_prev() {
    let fx = Fixture::new("chain");
    fx.seal_anchored();
    fx.seal_anchored();
    let log = fs::read_to_string(&fx.anchor).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2, "{log}");
    assert!(lines[0].starts_with("0 "), "{lines:?}");
    assert!(lines[1].starts_with("1 "), "{lines:?}");
    let root0 = lines[0]
        .split(' ')
        .find_map(|t| t.strip_prefix("root="))
        .unwrap();
    assert!(lines[1].contains(&format!("prev={root0} ")), "{lines:?}");

    let (code, doc, _stdout) = fx.verify_anchored();
    assert_eq!(code, 0);
    assert_eq!(u64_at(&doc, &["verify", "anchor", "checkpoints"]), Some(2));
    assert_eq!(u64_at(&doc, &["verify", "anchor", "seq"]), Some(1));
}

#[test]
fn editing_one_journal_line_fails_the_anchor_check_with_the_altered_finding() {
    let fx = Fixture::new("edit");
    fx.seal_anchored();
    fs::remove_file(fx.journal.with_file_name("journal.log.seal")).unwrap();

    let tampered = fs::read_to_string(&fx.journal)
        .unwrap()
        .replace("event=jail-deny", "event=jail-allow");
    fs::write(&fx.journal, tampered).unwrap();

    let (code, doc, stdout) = fx.verify_anchored();
    assert_eq!(code, 80, "{stdout}");
    assert_eq!(
        string_at(&doc, &["verify", "outcome"]).as_deref(),
        Some("tampered")
    );
    assert_eq!(
        string_at(&doc, &["verify", "finding"]).as_deref(),
        Some("altered")
    );
    assert_eq!(
        u64_at(&doc, &["verify", "divergence", "from_line"]),
        Some(1)
    );
    assert_eq!(u64_at(&doc, &["verify", "divergence", "to_line"]), Some(4));
    assert_eq!(
        string_at(&doc, &["verify", "anchor", "finding"]).as_deref(),
        Some("altered")
    );
    let detail = string_at(&doc, &["verify", "detail"]).unwrap();
    assert!(detail.contains("altered"), "{detail}");
}

#[test]
fn deleting_a_journal_line_fails_the_anchor_check_with_the_removed_finding() {
    let fx = Fixture::new("delete");
    fx.seal_anchored();
    fs::write(&fx.journal, format!("{}\n", LINES[..2].join("\n"))).unwrap();

    let (code, doc, stdout) = fx.verify_anchored();
    assert_eq!(code, 80, "{stdout}");
    assert_eq!(
        string_at(&doc, &["verify", "outcome"]).as_deref(),
        Some("tampered")
    );
    assert_eq!(
        string_at(&doc, &["verify", "finding"]).as_deref(),
        Some("removed")
    );
    assert_eq!(
        u64_at(&doc, &["verify", "divergence", "from_line"]),
        Some(3)
    );
    assert_eq!(u64_at(&doc, &["verify", "divergence", "to_line"]), Some(4));
    let detail = string_at(&doc, &["verify", "detail"]).unwrap();
    assert!(detail.contains("GONE"), "{detail}");
}

#[test]
fn inserting_a_journal_line_fails_the_anchor_check() {
    let fx = Fixture::new("insert");
    fx.seal_anchored();
    let mut lines: Vec<&str> = LINES.to_vec();
    lines.insert(1, "1760999999 event=exec argv=injected");
    fs::write(&fx.journal, format!("{}\n", lines.join("\n"))).unwrap();

    let (code, doc, stdout) = fx.verify_anchored();
    assert_eq!(code, 80, "{stdout}");
    assert_eq!(
        string_at(&doc, &["verify", "outcome"]).as_deref(),
        Some("tampered")
    );
    assert_eq!(
        string_at(&doc, &["verify", "finding"]).as_deref(),
        Some("altered")
    );
    assert_eq!(
        u64_at(&doc, &["verify", "divergence", "from_line"]),
        Some(1)
    );
    assert_eq!(u64_at(&doc, &["verify", "divergence", "to_line"]), Some(4));
}

fn rewrite_anchor_token(path: &std::path::Path, line_index: usize, key: &str, value: &str) {
    let text = fs::read_to_string(path).unwrap();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let tokens: Vec<String> = lines[line_index]
        .split(' ')
        .map(|t| {
            if t.starts_with(&format!("{key}=")) {
                format!("{key}={value}")
            } else {
                t.to_string()
            }
        })
        .collect();
    lines[line_index] = tokens.join(" ");
    fs::write(path, format!("{}\n", lines.join("\n"))).unwrap();
}

#[test]
fn a_tampered_anchor_log_is_a_named_anchor_finding() {
    // A fork: the second head names a prev that is not the first root.
    let fx = Fixture::new("fork");
    fx.seal_anchored();
    fx.seal_anchored();
    rewrite_anchor_token(&fx.anchor, 1, "prev", &"f".repeat(64));
    let (code, doc, stdout) = fx.verify_anchored();
    assert_eq!(code, 80, "{stdout}");
    assert_eq!(
        string_at(&doc, &["verify", "finding"]).as_deref(),
        Some("anchor-fork")
    );
    assert_eq!(
        get(&doc, &["verify", "anchor", "sound"]),
        Some(&tebako_json::Value::Bool(false))
    );

    // A seq gap: the second head's sequence number was edited.
    let fx = Fixture::new("gap");
    fx.seal_anchored();
    fx.seal_anchored();
    rewrite_anchor_token(&fx.anchor, 1, "ts", "9999999999");
    let text = fs::read_to_string(&fx.anchor).unwrap();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    lines[1] = lines[1].replacen("1 ts=", "7 ts=", 1);
    fs::write(&fx.anchor, format!("{}\n", lines.join("\n"))).unwrap();
    // The head's own signature is unsigned, so only the structural gap binds.
    let (code, doc, stdout) = fx.verify_anchored();
    assert_eq!(code, 80, "{stdout}");
    assert_eq!(
        string_at(&doc, &["verify", "finding"]).as_deref(),
        Some("anchor-seq-gap")
    );

    // A damaged anchor line is refused by name (exit 80), never skipped.
    let fx = Fixture::new("malformed");
    fx.seal_anchored();
    fs::write(&fx.anchor, "not an anchor head\n").unwrap();
    let (code, stdout, stderr) = fx.run(&[
        "audit",
        "--verify",
        "--anchor",
        fx.anchor.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 80, "{stdout} {stderr}");
    assert!(stdout.contains("anchor-malformed"), "{stdout} {stderr}");

    // An empty anchor log is the anchor-empty finding (exit 80).
    let fx = Fixture::new("empty");
    fs::write(&fx.anchor, "").unwrap();
    let (code, stdout, stderr) = fx.run(&[
        "audit",
        "--verify",
        "--anchor",
        fx.anchor.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 80, "{stdout} {stderr}");
    assert!(stdout.contains("anchor-empty"), "{stdout} {stderr}");

    // A missing anchor log is the named IO error with the remedy (exit 74).
    let fx = Fixture::new("missing");
    let (code, stdout, stderr) =
        fx.run(&["audit", "--verify", "--anchor", fx.anchor.to_str().unwrap()]);
    assert_eq!(code, 74, "{stdout} {stderr}");
    assert!(stdout.contains("--seal --anchor"), "{stdout} {stderr}");
}

#[test]
fn a_signed_anchor_reports_a_tampered_head_as_the_signature_class() {
    let fx = Fixture::new("signed");
    let (code, stdout, stderr) = fx.run_env(
        &[
            "audit",
            "--seal",
            "--anchor",
            fx.anchor.to_str().unwrap(),
            "--json",
        ],
        None,
    );
    assert_eq!(code, 0, "{stdout} {stderr}");
    let doc = tebako_json::parse(stdout.trim()).expect("the seal document is one JSON value");
    let signer = string_at(&doc, &["anchor", "signer"]).expect("signed anchor carries a signer");
    assert_eq!(signer.len(), 16, "{stdout}");

    let (code, doc, stdout, _stderr) = fx.json(&[
        "audit",
        "--verify",
        "--anchor",
        fx.anchor.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(
        string_at(&doc, &["verify", "outcome"]).as_deref(),
        Some("sealed")
    );
    assert_eq!(
        string_at(&doc, &["verify", "anchor", "signature"]).as_deref(),
        Some("valid")
    );

    // Editing any signed field of the anchor head is a 71-class forgery.
    rewrite_anchor_token(&fx.anchor, 0, "lines", "3");
    let (code, doc, stdout) = fx.verify_anchored();
    assert_eq!(code, 71, "{stdout}");
    assert_eq!(
        string_at(&doc, &["verify", "outcome"]).as_deref(),
        Some("tampered")
    );
    assert_eq!(
        string_at(&doc, &["verify", "finding"]).as_deref(),
        Some("anchor-signature-invalid")
    );
    assert_eq!(
        string_at(&doc, &["verify", "anchor", "signature"]).as_deref(),
        Some("invalid")
    );
}

#[test]
fn anchor_is_refused_outside_seal_and_verify() {
    let fx = Fixture::new("usage");
    let (code, stdout, stderr) = fx.run(&["audit", "--anchor", fx.anchor.to_str().unwrap()]);
    assert_eq!(code, 64, "{stdout} {stderr}");
    assert!(stdout.contains("--anchor attaches to"), "{stdout} {stderr}");

    let (code, stdout, stderr) = fx.run(&["audit", "--seal", "--anchor"]);
    assert_eq!(code, 64, "{stdout} {stderr}");
    assert!(
        stdout.contains("--anchor needs a value"),
        "{stdout} {stderr}"
    );
}
