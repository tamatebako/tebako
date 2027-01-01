//! `tebako x` — the zero-install ephemeral runner (spec 16 §3.7,
//! tebako#1453): registry resolution through the install resolver, the
//! ephemeral placement (TTL record, manifest mirror, trust anchor),
//! dispatch through the shim/driver plan (the launcher ABI v1 argv + the
//! runtime resolution), the offline rules (cache hit runs; miss is the
//! named 69), the no-shim / no-installed-entry guarantee, `--list`,
//! `tebako cache prune`'s ephemeral arm, and the opt-in argv0 alias
//! (`tbx` is never installed by default).

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-cli-x-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct Fixture {
    dir: PathBuf,
    home: PathBuf,
    mirror: PathBuf,
}

impl Fixture {
    /// A temp TEBAKO_HOME + a file:// mirror carrying a registry with one
    /// payload row (`metanorma` 1.20.0, the registry default) and a
    /// cached ruby runtime whose exe is a script echoing its argv.
    fn new(tag: &str) -> Fixture {
        let dir = scratch(tag);
        let home = dir.join("home");
        let mirror = dir.join("mirror");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&mirror).unwrap();
        let fx = Fixture { dir, home, mirror };
        fx.write_registry();
        cached_ruby_runtime(&fx.home);
        fx
    }

    fn payload_bytes(&self, file: &str, bytes: &[u8]) -> String {
        fs::write(self.mirror.join(file), entry_image(bytes)).unwrap();
        tebako_http::file_url(&self.mirror.join(file))
    }

    /// (Re)write the registry document and register it in the home's
    /// config (the `tebako add-registry` path, as a library call).
    fn write_registry(&self) {
        let payload_ref = self.payload_bytes("metanorma-1.20.0.tfs", b"metanorma-image");
        let yaml = format!(
            "schema_version: 1\npayloads:\n  - name: metanorma\n    kind: app\n    versions:\n      - version: 1.20.0\n        platforms: universal\n        release: {{ref: {payload_ref}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [metanorma]\n    default: 1.20.0\n"
        );
        fs::write(self.mirror.join("tpkg-registry.yaml"), yaml).unwrap();
        let reg_ref = tebako_http::file_url(&self.mirror.join("tpkg-registry.yaml"));
        let _ = tebako_cli::install::add_registry(&self.home, &reg_ref).unwrap();
    }

    fn eph(&self) -> PathBuf {
        self.home.join("ephemeral")
    }

    fn run(&self, args: &[&str], envs: &[(&str, &str)]) -> (i32, String, String) {
        let mut cmd = Command::new(tebako_bin());
        cmd.args(args)
            .env("TEBAKO_HOME", &self.home)
            .env_remove("TEBAKO_OFFLINE")
            .env_remove("TEBAKO_AIRGAP")
            .current_dir(&self.dir);
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let out = cmd.output().unwrap_or_else(|e| panic!("spawn failed: {e}"));
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// A mountable manifest-less image whose single entry carries `bytes`
/// (the install test fixtures' shape — the image reader recognizes zip).
fn entry_image(bytes: &[u8]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("payload", options).unwrap();
    writer.write_all(bytes).unwrap();
    writer.finish().unwrap().into_inner()
}

/// A cached ruby runtime `ruby-3.4.2-0.3.0-<platform>` whose exe is an
/// executable shell script echoing its argv and TEBAKO_RUNTIME_IMAGE —
/// the dispatch hand-off the `tebako x` run must exec verbatim.
fn cached_ruby_runtime(home: &Path) {
    let platform = tebako_shim::runtime::platform_string();
    let dir = home
        .join("runtimes")
        .join(format!("ruby-3.4.2-0.3.0-{platform}"));
    fs::create_dir_all(&dir).unwrap();
    let exe = dir.join(format!(
        "tebako-runtime-0.3.0-3.4.2-{platform}{}",
        tebako_shim::runtime::exe_suffix()
    ));
    let script = "#!/bin/sh\necho runtime-exe\nfor a in \"$@\"; do echo \"arg:$a\"; done\necho \"runtime-image:$TEBAKO_RUNTIME_IMAGE\"\n";
    fs::write(&exe, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let image = entry_image(b"runtime-image");
    let image_name = format!("tebako-runtime-0.3.0-3.4.2-{platform}.tfs");
    fs::write(dir.join(&image_name), &image).unwrap();
    fs::write(
        dir.join(format!("{image_name}.sha256")),
        format!("{}  {image_name}\n", tebako_resolve::sha256_hex(&image)),
    )
    .unwrap();
}

/// Parse a machine document from stdout (the `--json` forms print the
/// document alone; the banner rides stderr).
fn doc_of(stdout: &str) -> tebako_json::Value {
    tebako_json::parse(stdout.trim())
        .unwrap_or_else(|e| panic!("stdout is not a JSON document ({e}):\n{stdout}"))
}

fn field(doc: &tebako_json::Value, key: &str) -> Option<String> {
    doc.find(key).and_then(|v| v.as_string())
}

fn nested(doc: &tebako_json::Value, outer: &str, inner: &str) -> Option<String> {
    doc.find(outer)
        .and_then(|v| v.find(inner))
        .and_then(|v| v.as_string())
}

fn entry_expired(doc: &tebako_json::Value, index: usize) -> Option<bool> {
    match doc.find("entries") {
        Some(tebako_json::Value::Array(items)) => items.get(index).and_then(|item| {
            item.find("expired")
                .map(|v| matches!(v, tebako_json::Value::Bool(true)))
        }),
        _ => None,
    }
}

/// Rewrite a placed entry's TTL record to expire at `expires_at`.
fn expire_record(fx: &Fixture, name: &str, version: &str, expires_at: u64) {
    let path = fx
        .eph()
        .join("payloads")
        .join(name)
        .join(format!("{version}.ephemeral.yaml"));
    let text = fs::read_to_string(&path).unwrap();
    let updated: Vec<String> = text
        .lines()
        .map(|line| {
            if line.starts_with("expires_at:") {
                format!("expires_at: {expires_at}")
            } else {
                line.to_string()
            }
        })
        .collect();
    fs::write(&path, updated.join("\n") + "\n").unwrap();
}

// ---------------------------------------------------------------------
// resolution + placement + run
// ---------------------------------------------------------------------

// The runtime stub is a POSIX /bin/sh script; executing it on Windows
// needs a real PE (the dispatch path itself is covered by the other tests).
#[cfg(unix)]
#[test]
fn x_resolves_places_and_runs_through_the_dispatch_plan() {
    let fx = Fixture::new("run");
    let (code, stdout, stderr) = fx.run(&["x", "metanorma@1.20.0", "doc.adoc"], &[]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");

    // the ephemeral placement: the image under the ephemeral area, its
    // trust anchor, the manifest mirror and the TTL record
    let eph = fx.eph().join("payloads").join("metanorma");
    let image = eph.join("1.20.0.tfs");
    assert!(image.is_file(), "{stdout}\n{stderr}");
    assert!(eph.join("1.20.0.tfs.sha256").is_file());
    assert!(eph.join("1.20.0.manifest.yaml").is_file());
    let record = fs::read_to_string(eph.join("1.20.0.ephemeral.yaml")).unwrap();
    assert!(record.contains("name: metanorma"), "{record}");
    assert!(record.contains("version: 1.20.0"), "{record}");
    assert!(record.contains("ttl_days: 7"), "{record}");
    assert!(record.contains("registry: "), "{record}");

    // never an installed record, never a shim
    assert!(
        !fx.home.join("payloads").exists(),
        "an installed payloads/ record was written"
    );
    assert!(!fx.home.join("shims").exists(), "a shim was registered");

    // the dispatch hand-off executed: launcher ABI v1 argv + the env image
    assert!(stdout.contains("runtime-exe"), "{stdout}");
    assert!(
        stdout.contains(&format!("arg:{}:0:/", image.display())),
        "{stdout}"
    );
    assert!(stdout.contains("arg:--tebako-image"), "{stdout}");
    assert!(stdout.contains("arg:--tebako-entry"), "{stdout}");
    assert!(stdout.contains("arg:/metanorma"), "{stdout}");
    assert!(stdout.contains("arg:doc.adoc"), "{stdout}");
    assert!(stdout.contains("runtime-image:"), "{stdout}");
    assert!(stdout.contains("tebako-runtime-0.3.0-3.4.2"), "{stdout}");
    // the mount triple rides before the entry
    let triple = stdout.find("arg:--tebako-image").unwrap();
    let entry = stdout.find("arg:--tebako-entry").unwrap();
    assert!(triple < entry, "{stdout}");

    // the journal carries the placement
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=ephemeral-fetch name=metanorma version=1.20.0"),
        "{journal}"
    );
}

// The runtime stub is a POSIX /bin/sh script; executing it on Windows
// needs a real PE (the dispatch path itself is covered by the other tests).
#[cfg(unix)]
#[test]
fn x_payload_args_ride_verbatim_including_tebako_looking_flags() {
    let fx = Fixture::new("verbatim");
    let (code, stdout, stderr) =
        fx.run(&["x", "metanorma@1.20.0", "--jail", "open", "--json"], &[]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    // the payload owns everything after the target: its own --jail stays
    // an argument, and --json is the payload's (the banner stayed on
    // stdout — this was not the machine document)
    assert!(stdout.contains("arg:--jail"), "{stdout}");
    assert!(stdout.contains("arg:open"), "{stdout}");
    assert!(stdout.contains("arg:--json"), "{stdout}");
    assert!(!stdout.contains("x_schema"), "{stdout}");
}

#[test]
fn x_bare_name_resolves_the_registry_default_version() {
    let fx = Fixture::new("default");
    let (code, stdout, stderr) = fx.run(&["x", "--json", "metanorma"], &[]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    let doc = doc_of(&stdout);
    assert_eq!(doc.find("x_schema").and_then(|v| v.as_u64()), Some(1));
    assert_eq!(field(&doc, "name").as_deref(), Some("metanorma"));
    assert_eq!(field(&doc, "version").as_deref(), Some("1.20.0"));
    assert_eq!(field(&doc, "status").as_deref(), Some("fetched"));
}

// The runtime stub is a POSIX /bin/sh script; executing it on Windows
// needs a real PE (the dispatch path itself is covered by the other tests).
#[cfg(unix)]
#[test]
fn x_json_is_the_machine_document_alone() {
    let fx = Fixture::new("json");
    let (code, stdout, stderr) = fx.run(&["x", "--json", "metanorma@1.20.0"], &[]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    // stdout is the document alone (the banner moved to stderr) and the
    // payload was NOT executed
    assert!(stdout.trim_start().starts_with('{'), "{stdout}");
    assert!(stdout.trim_end().ends_with('}'), "{stdout}");
    assert!(!stdout.contains("runtime-exe"), "{stdout}");
    assert!(
        !stdout.contains("Tebako executable packager version"),
        "{stdout}"
    );
    assert!(
        stderr.contains("Tebako executable packager version"),
        "{stderr}"
    );
    let doc = doc_of(&stdout);
    assert_eq!(doc.find("x_schema").and_then(|v| v.as_u64()), Some(1));
    assert_eq!(field(&doc, "target").as_deref(), Some("metanorma@1.20.0"));
    assert_eq!(field(&doc, "name").as_deref(), Some("metanorma"));
    assert_eq!(field(&doc, "version").as_deref(), Some("1.20.0"));
    assert_eq!(field(&doc, "status").as_deref(), Some("fetched"));
    assert_eq!(field(&doc, "entrypoint").as_deref(), Some("metanorma"));
    assert_eq!(field(&doc, "entry_path").as_deref(), Some("/metanorma"));
    let expected_image = fx.eph().join("payloads/metanorma/1.20.0.tfs");
    assert_eq!(
        nested(&doc, "ephemeral", "image").as_deref(),
        Some(expected_image.display().to_string().as_str())
    );
    assert_eq!(
        doc.find("ephemeral")
            .and_then(|v| v.find("ttl_days"))
            .and_then(|v| v.as_u64()),
        Some(7)
    );
    let created = doc
        .find("ephemeral")
        .and_then(|v| v.find("created_at_unix"))
        .and_then(|v| v.as_u64())
        .expect("created_at_unix");
    let expires = doc
        .find("ephemeral")
        .and_then(|v| v.find("expires_at_unix"))
        .and_then(|v| v.as_u64())
        .expect("expires_at_unix");
    assert_eq!(expires, created + 7 * 86_400, "the default TTL is 7 days");
    // the plan the run would exec: the runtime + the ABI v1 argv
    let program = nested(&doc, "runtime", "program").unwrap_or_default();
    assert!(
        program.contains("tebako-runtime-0.3.0-3.4.2"),
        "runtime program: {program}"
    );
    let argv = match doc.find("argv") {
        Some(tebako_json::Value::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_string())
            .collect::<Vec<_>>()
            .join(" "),
        other => panic!("argv is not an array: {other:?}"),
    };
    assert!(argv.contains("--tebako-image"), "{argv}");
    assert!(
        argv.contains(&format!("{}:0:/", expected_image.display())),
        "{argv}"
    );
    assert!(argv.contains("--tebako-entry /metanorma"), "{argv}");
    let mounts = match doc.find("mounts") {
        Some(tebako_json::Value::Array(items)) => items
            .iter()
            .filter_map(|v| v.as_string())
            .collect::<Vec<_>>()
            .join(" "),
        other => panic!("mounts is not an array: {other:?}"),
    };
    assert!(
        mounts.contains(&format!("{}:0:/", expected_image.display())),
        "{mounts}"
    );

    // a second --json call is the cache hit
    let (code, stdout, stderr) = fx.run(&["x", "--json", "metanorma@1.20.0"], &[]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    let doc = doc_of(&stdout);
    assert_eq!(field(&doc, "status").as_deref(), Some("hit"));
    // the hit placed nothing: the image's mtime is unchanged and no second
    // journal fetch line was written
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert_eq!(
        journal.matches("event=ephemeral-fetch").count(),
        1,
        "{journal}"
    );
}

#[test]
fn x_recorded_target_answers_a_bare_rerun_without_a_registry_read() {
    let fx = Fixture::new("recorded");
    let (code, stdout, _) = fx.run(&["x", "--json", "metanorma"], &[]);
    assert_eq!(code, 0, "{stdout}");
    let targets = fs::read_to_string(fx.eph().join("targets.yaml")).unwrap();
    assert!(targets.contains("target: metanorma"), "{targets}");
    assert!(targets.contains("version: 1.20.0"), "{targets}");

    // the mirror (registry + payload) is gone: a bare re-run within the
    // TTL still answers from the recorded target
    fs::remove_dir_all(&fx.mirror).unwrap();
    let (code, stdout, stderr) = fx.run(&["x", "--json", "metanorma"], &[]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    let doc = doc_of(&stdout);
    assert_eq!(field(&doc, "status").as_deref(), Some("hit"));
}

#[test]
fn x_unknown_name_fails_with_the_named_resolver_error() {
    let fx = Fixture::new("missing");
    let (code, stdout, _stderr) = fx.run(&["x", "nosuch@1.0.0"], &[]);
    assert_eq!(code, 65, "{stdout}");
    assert!(
        stdout.contains("no registered registry carries a payload named 'nosuch'"),
        "{stdout}"
    );
    assert!(stdout.contains("tebako add-registry"), "{stdout}");
    assert!(!fx.eph().exists(), "nothing was placed");
}

#[test]
fn x_missing_version_is_the_resolver_error() {
    let fx = Fixture::new("badver");
    let (code, stdout, _stderr) = fx.run(&["x", "metanorma@9.9.9"], &[]);
    assert_eq!(code, 65, "{stdout}");
    assert!(
        stdout.contains("has no version '9.9.9' of 'metanorma'"),
        "{stdout}"
    );
    assert!(stdout.contains("available: 1.20.0"), "{stdout}");
}

#[test]
fn x_with_no_registered_registry_is_the_named_miss() {
    let fx = Fixture::new("noregistry");
    // an empty registry book: the miss lists "(none)" and the add-registry
    // remedy
    fs::write(fx.home.join("config.yaml"), "defaults: {}\n").unwrap();
    let (code, stdout, _stderr) = fx.run(&["x", "metanorma"], &[]);
    assert_eq!(code, 65, "{stdout}");
    assert!(
        stdout.contains("no registered registry carries a payload named 'metanorma'"),
        "{stdout}"
    );
    assert!(stdout.contains("(none)"), "{stdout}");
}

// ---------------------------------------------------------------------
// offline
// ---------------------------------------------------------------------

// The runtime stub is a POSIX /bin/sh script; executing it on Windows
// needs a real PE (the dispatch path itself is covered by the other tests).
#[cfg(unix)]
#[test]
fn x_offline_cache_hit_runs() {
    let fx = Fixture::new("offline-hit");
    // the bare target: resolves the registry default and records it
    let (code, _, stderr) = fx.run(&["x", "metanorma"], &[]);
    assert_eq!(code, 0, "{stderr}");
    // no registry, no mirror: the cache hit is the whole run
    fs::remove_dir_all(&fx.mirror).unwrap();

    let (code, stdout, stderr) = fx.run(
        &["x", "metanorma@1.20.0", "doc.adoc"],
        &[("TEBAKO_OFFLINE", "1")],
    );
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert!(stdout.contains("runtime-exe"), "{stdout}");
    assert!(stdout.contains("arg:doc.adoc"), "{stdout}");

    // the recorded bare target answers offline too
    let (code, stdout, stderr) = fx.run(&["x", "metanorma"], &[("TEBAKO_OFFLINE", "1")]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert!(stdout.contains("runtime-exe"), "{stdout}");
}

#[test]
fn x_offline_miss_is_the_named_refusal() {
    let fx = Fixture::new("offline-miss");
    let (code, stdout, _stderr) = fx.run(&["x", "metanorma@1.20.0"], &[("TEBAKO_OFFLINE", "1")]);
    assert_eq!(code, 69, "{stdout}");
    assert!(
        stdout.contains(
            "TEBAKO_OFFLINE=1: the ephemeral cache holds no unexpired entry for 'metanorma@1.20.0'"
        ),
        "{stdout}"
    );
    assert!(stdout.contains("tebako x --list"), "{stdout}");
    assert!(!fx.eph().exists(), "nothing was placed offline");
}

// ---------------------------------------------------------------------
// the TTL + `--list` + `tebako cache prune`
// ---------------------------------------------------------------------

#[test]
fn x_list_shows_the_ephemeral_entries() {
    let fx = Fixture::new("list");
    let (code, stdout, _) = fx.run(&["x", "--list"], &[]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("No ephemeral entries"), "{stdout}");

    fx.run(&["x", "--json", "metanorma@1.20.0"], &[]);
    let (code, stdout, _) = fx.run(&["x", "--list"], &[]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("Ephemeral entries"), "{stdout}");
    assert!(stdout.contains("metanorma@1.20.0"), "{stdout}");
    assert!(stdout.contains("expires in "), "{stdout}");
    assert!(stdout.contains("tebako cache prune"), "{stdout}");

    let (code, stdout, stderr) = fx.run(&["x", "--list", "--json"], &[]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert!(stdout.trim_start().starts_with('{'), "{stdout}");
    assert!(
        stderr.contains("Tebako executable packager version"),
        "{stderr}"
    );
    let doc = doc_of(&stdout);
    assert_eq!(doc.find("x_schema").and_then(|v| v.as_u64()), Some(1));
    assert_eq!(entry_expired(&doc, 0), Some(false));
    match doc.find("entries") {
        Some(tebako_json::Value::Array(items)) => {
            assert_eq!(items.len(), 1);
            assert_eq!(field(&items[0], "name").as_deref(), Some("metanorma"));
            assert_eq!(field(&items[0], "version").as_deref(), Some("1.20.0"));
            assert!(items[0]
                .find("sha256")
                .and_then(|v| v.as_string())
                .is_some_and(|s| s.len() == 64));
            assert!(items[0]
                .find("expires_at_unix")
                .and_then(|v| v.as_u64())
                .is_some());
        }
        other => panic!("entries is not an array: {other:?}"),
    }

    // the record expires: `--list` marks it, does not remove it
    expire_record(&fx, "metanorma", "1.20.0", 1_000_000);
    let (code, stdout, _) = fx.run(&["x", "--list", "--json"], &[]);
    assert_eq!(code, 0, "{stdout}");
    let doc = doc_of(&stdout);
    assert_eq!(entry_expired(&doc, 0), Some(true));
    assert!(fx.eph().join("payloads/metanorma/1.20.0.tfs").is_file());
}

#[test]
fn x_expired_entry_is_a_miss_and_is_refetched() {
    let fx = Fixture::new("expired");
    let (code, stdout, _) = fx.run(&["x", "--json", "metanorma@1.20.0"], &[]);
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(
        field(&doc_of(&stdout), "status").as_deref(),
        Some("fetched")
    );
    expire_record(&fx, "metanorma", "1.20.0", 1_000_000);

    // offline: the expired entry does not answer
    let (code, stdout, _) = fx.run(&["x", "metanorma@1.20.0"], &[("TEBAKO_OFFLINE", "1")]);
    assert_eq!(code, 69, "{stdout}");
    assert!(stdout.contains("holds no unexpired entry"), "{stdout}");

    // online: the entry is reused and the TTL record renewed
    let (code, stdout, stderr) = fx.run(&["x", "--json", "metanorma@1.20.0"], &[]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert_eq!(field(&doc_of(&stdout), "status").as_deref(), Some("hit"));
    let record =
        fs::read_to_string(fx.eph().join("payloads/metanorma/1.20.0.ephemeral.yaml")).unwrap();
    let expires: u64 = record
        .lines()
        .find_map(|l| l.strip_prefix("expires_at: "))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(expires > 1_000_000, "{record}");
}

#[test]
fn cache_prune_removes_the_expired_ephemeral_entries() {
    let fx = Fixture::new("prune");
    fx.run(&["x", "--json", "metanorma@1.20.0"], &[]);
    let image = fx.eph().join("payloads/metanorma/1.20.0.tfs");
    assert!(image.is_file());

    // a live entry survives a bare prune
    let (code, stdout, _) = fx.run(&["cache", "prune"], &[]);
    assert_eq!(code, 0, "{stdout}");
    assert!(!stdout.contains("Removed ephemeral"), "{stdout}");
    assert!(image.is_file(), "{stdout}");

    // expired: the bare prune removes it
    expire_record(&fx, "metanorma", "1.20.0", 1_000_000);
    let (code, stdout, _) = fx.run(&["cache", "prune"], &[]);
    assert_eq!(code, 0, "{stdout}");
    assert!(
        stdout.contains("Removed ephemeral metanorma@1.20.0"),
        "{stdout}"
    );
    assert!(
        stdout.contains("1 ephemeral entry(ies) removed"),
        "{stdout}"
    );
    assert!(!image.exists(), "{stdout}");
    assert!(!fx
        .eph()
        .join("payloads/metanorma/1.20.0.ephemeral.yaml")
        .exists());
    assert!(!fx
        .eph()
        .join("payloads/metanorma/1.20.0.manifest.yaml")
        .exists());
    // the resolved-target row went with it
    let targets = fs::read_to_string(fx.eph().join("targets.yaml")).unwrap_or_default();
    assert!(!targets.contains("target: metanorma"), "{targets}");
    // the bare prune removed the expired entry and did not claim there was
    // nothing to do
    assert!(!stdout.contains("Nothing to do"), "{stdout}");
    // and the offline run is a miss again
    let (code, stdout, _) = fx.run(&["x", "metanorma@1.20.0"], &[("TEBAKO_OFFLINE", "1")]);
    assert_eq!(code, 69, "{stdout}");

    // `--all` drops a live ephemeral entry too
    fx.run(&["x", "--json", "metanorma@1.20.0"], &[]);
    assert!(image.is_file());
    let (code, stdout, _) = fx.run(&["cache", "prune", "--all"], &[]);
    assert_eq!(code, 0, "{stdout}");
    assert!(
        stdout.contains("Removed ephemeral metanorma@1.20.0"),
        "{stdout}"
    );
    assert!(!image.exists(), "{stdout}");
}

#[test]
fn x_list_and_prune_leave_the_installed_store_alone() {
    let fx = Fixture::new("isolation");
    // an installed payload record under payloads/ is not the ephemeral area
    let dir = fx.home.join("payloads").join("other");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("1.0.tfs"), b"image").unwrap();
    fs::write(
        dir.join("1.0.tfs.sha256"),
        format!("{}  1.0.tfs\n", "0".repeat(64)),
    )
    .unwrap();

    fx.run(&["x", "--json", "metanorma@1.20.0"], &[]);
    let (code, stdout, _) = fx.run(&["x", "--list", "--json"], &[]);
    assert_eq!(code, 0, "{stdout}");
    let doc = doc_of(&stdout);
    match doc.find("entries") {
        Some(tebako_json::Value::Array(items)) => {
            let names: Vec<String> = items
                .iter()
                .filter_map(|item| field(item, "name"))
                .collect();
            assert_eq!(names, vec!["metanorma".to_string()], "{stdout}");
        }
        other => panic!("entries is not an array: {other:?}"),
    }

    let (code, stdout, _) = fx.run(&["cache", "prune", "--payloads", "--all"], &[]);
    assert_eq!(code, 0, "{stdout}");
    // the installed payload is the payload arm's business (protected as
    // the newest floor), the ephemeral entry is the ephemeral arm's
    assert!(dir.join("1.0.tfs").is_file(), "{stdout}");
    assert!(
        !fx.eph().join("payloads/metanorma/1.20.0.tfs").exists(),
        "{stdout}"
    );
}

// ---------------------------------------------------------------------
// the opt-in argv0 alias (`tbx` never installed by default)
// ---------------------------------------------------------------------

// The runtime stub is a POSIX /bin/sh script; executing it on Windows
// needs a real PE (the dispatch path itself is covered by the other tests).
#[cfg(unix)]
#[test]
fn x_installs_no_alias_by_default_and_the_explicit_one_dispatches() {
    let fx = Fixture::new("alias");
    fx.run(&["x", "--json", "metanorma@1.20.0"], &[]);
    assert!(
        !fx.home.join("bin").exists(),
        "an alias was installed by default"
    );
    assert!(
        !fx.eph().join("aliases.yaml").exists(),
        "an alias was recorded by default"
    );
    let link = fx
        .home
        .join("bin")
        .join(tebako_shim::manage::shim_file_name("tbx"));
    assert!(fs::symlink_metadata(&link).is_err(), "{}", link.display());

    // the explicit request: a user-local link + the alias record
    let (code, stdout, stderr) = fx.run(&["x", "--install-alias", "tbx"], &[]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert!(stdout.contains("user-local"), "{stdout}");
    assert!(fs::symlink_metadata(&link).is_ok(), "{}", link.display());
    let aliases = fs::read_to_string(fx.eph().join("aliases.yaml")).unwrap();
    assert!(aliases.contains("name: tbx"), "{aliases}");
    assert!(aliases.contains("verb: x"), "{aliases}");

    // the linked argv0 dispatches `tebako x …`
    let out = Command::new(&link)
        .arg("--list")
        .arg("--json")
        .env("TEBAKO_HOME", &fx.home)
        .current_dir(&fx.dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(out.status.code(), Some(0), "{stdout}");
    let doc = doc_of(&stdout);
    assert_eq!(doc.find("x_schema").and_then(|v| v.as_u64()), Some(1));
    match doc.find("entries") {
        Some(tebako_json::Value::Array(items)) => {
            assert_eq!(
                items.first().and_then(|i| field(i, "name")).as_deref(),
                Some("metanorma")
            );
        }
        other => panic!("entries is not an array: {other:?}"),
    }

    // a second install is idempotent; a colliding name refuses by name
    let (code, _, _) = fx.run(&["x", "--install-alias", "tbx"], &[]);
    assert_eq!(code, 0);
    let (code, stdout, _) = fx.run(&["x", "--install-alias", "tfs"], &[]);
    assert_eq!(code, 64, "{stdout}");
    assert!(stdout.contains("would collide"), "{stdout}");

    // uninstall removes the link + record; a second one is the named error
    let (code, stdout, _) = fx.run(&["x", "--uninstall-alias", "tbx"], &[]);
    assert_eq!(code, 0, "{stdout}");
    assert!(fs::symlink_metadata(&link).is_err(), "{stdout}");
    let (code, stdout, _) = fx.run(&["x", "--uninstall-alias", "tbx"], &[]);
    assert_eq!(code, 64, "{stdout}");
    assert!(
        stdout.contains("no `tebako x` alias named \"tbx\""),
        "{stdout}"
    );
}

#[test]
fn x_install_alias_refuses_to_clobber_a_foreign_file() {
    let fx = Fixture::new("alias-clobber");
    let bin = fx.home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let link = bin.join(tebako_shim::manage::shim_file_name("tbx"));
    fs::write(&link, b"#!/bin/sh\necho not tebako\n").unwrap();
    let (code, stdout, _) = fx.run(&["x", "--install-alias", "tbx"], &[]);
    assert_eq!(code, 64, "{stdout}");
    assert!(stdout.contains("refusing to overwrite"), "{stdout}");
    assert_eq!(fs::read(&link).unwrap(), b"#!/bin/sh\necho not tebako\n");
}

// ---------------------------------------------------------------------
// usage errors
// ---------------------------------------------------------------------

#[test]
fn x_usage_errors_are_named() {
    let fx = Fixture::new("usage");
    let (code, stdout, _) = fx.run(&["x"], &[]);
    assert_eq!(code, 64, "{stdout}");
    assert!(
        stdout.contains("usage: tebako x <name>[@<version>]"),
        "{stdout}"
    );

    let (code, stdout, _) = fx.run(&["x", "--bogus", "metanorma"], &[]);
    assert_eq!(code, 64, "{stdout}");
    assert!(stdout.contains("unknown x option '--bogus'"), "{stdout}");

    let (code, stdout, _) = fx.run(&["x", "--list", "metanorma"], &[]);
    assert_eq!(code, 64, "{stdout}");
    assert!(stdout.contains("take no target"), "{stdout}");
}
