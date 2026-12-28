//! Daily-UX surface tests (issue #1351): shell completions + init-shell,
//! `tebako which`, signed `self-update` with rollback, doctor extension
//! findings/fixes, and clean uninstall. Temp homes and `file://` mirrors
//! only — no network.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tebako_cli::completions;
use tebako_cli::self_update::{self, UpdateOptions};
use tebako_cli::shell_init::{self, InitShell};

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("tebako-cli-daily-ux-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_cli(home: &Path, cwd: &Path, args: &[&str], envs: &[(&str, &str)]) -> (i32, String, String) {
    let mut cmd = Command::new(tebako_bin());
    cmd.args(args)
        .env("TEBAKO_HOME", home)
        .current_dir(cwd)
        .env_remove("TEBAKO_OFFLINE")
        .env_remove("TEBAKO_REQUIRE_SIGNED");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn tebako");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn new_payload_with_runtime(home: &Path, name: &str, version: &str, tool: &str, runtime: bool) {
    let dir = home.join("payloads").join(name);
    fs::create_dir_all(&dir).unwrap();
    let image = dir.join(format!("{version}.tfs"));
    let bytes = format!("fake payload image {name} {version}\n");
    fs::write(&image, &bytes).unwrap();
    fs::write(
        dir.join(format!("{version}.tfs.sha256")),
        format!(
            "{}  {version}.tfs\n",
            tebako_resolve::sha256_hex(bytes.as_bytes())
        ),
    )
    .unwrap();
    fs::write(
        dir.join(format!("{version}.manifest.yaml")),
        format!(
            "identity:\n  schema_version: 1\n  kind: app\n  name: {name}\n  version: \"{version}\"\n  producer: {{tool: tests, tool_version: \"1\"}}\n  created: \"2026-01-01T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{tree}\"\n    blob_sha256: {blob}\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  entrypoints:\n    - name: {tool}\n      path: /app/bin/{tool}\n      runtime_requirement: {{engine: ruby, constraint: \">= 3.3, < 5.0\"}}\n  platforms: universal\n  capabilities: {{exec: true, read: true}}\n",
            tree = "a".repeat(64),
            blob = "b".repeat(64),
        ),
    )
    .unwrap();
    if runtime {
        let platform = tpkg::runtime_store::platform_string();
        let rdir = home
            .join("runtimes")
            .join(format!("ruby-4.0.6-0.18.0-{platform}"));
        fs::create_dir_all(&rdir).unwrap();
        let base = format!("tebako-runtime-0.18.0-4.0.6-{platform}");
        let exe = if cfg!(windows) {
            format!("{base}.exe")
        } else {
            base.clone()
        };
        fs::write(rdir.join(&exe), b"runtime exe").unwrap();
        fs::write(
            rdir.join("sha256"),
            format!("{}  {exe}\n", tebako_resolve::sha256_hex(b"runtime exe")),
        )
        .unwrap();
        let image = format!("{base}.tfs");
        fs::write(rdir.join(&image), b"runtime image").unwrap();
        fs::write(
            rdir.join(format!("{image}.sha256")),
            format!(
                "{}  {image}\n",
                tebako_resolve::sha256_hex(b"runtime image")
            ),
        )
        .unwrap();
    }
}

// ---------------------------------------------------------------------
// completions + init-shell
// ---------------------------------------------------------------------

#[test]
fn completions_render_for_every_shell_and_bash_parses() {
    for shell in completions::SHELLS {
        let script = completions::generate(shell).unwrap();
        assert!(!script.is_empty(), "{shell}");
        assert!(script.contains("tebako"), "{shell}");
        for verb in ["which", "self-update", "init-shell", "completions"] {
            assert!(script.contains(verb), "{shell} lacks {verb}");
        }
    }
    // bash -n when bash is available (posix hosts; the windows runner's
    // bash shim is not a reliable `-n` surface).
    if cfg!(unix) {
        if let Ok(bash) = which_bin("bash") {
            let dir = scratch("bash-n");
            let script = completions::generate("bash").unwrap();
            let path = dir.join("tebako.bash");
            fs::write(&path, &script).unwrap();
            let out = Command::new(bash).arg("-n").arg(&path).output().unwrap();
            assert!(
                out.status.success(),
                "bash -n failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let _ = fs::remove_dir_all(&dir);
        }
    }

    // CLI stdout is the script alone (the banner rides stderr).
    let dir = scratch("completions-cli");
    let home = dir.join("home");
    let (code, stdout, _stderr) = run_cli(&home, &dir, &["completions", "bash"], &[]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.starts_with("_tebako_completions()"), "{stdout}");
    assert!(!stdout.contains("Tebako executable packager"), "{stdout}");
    let (code, stdout, _stderr) = run_cli(&home, &dir, &["completions", "tcsh"], &[]);
    assert_ne!(code, 0, "{stdout}");
    assert!(stdout.contains("unsupported shell 'tcsh'"), "{stdout}");
    assert!(stdout.contains("bash, zsh, fish, powershell"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

fn which_bin(name: &str) -> Result<PathBuf, ()> {
    let out = Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {name}"))
        .output()
        .map_err(|_| ())?;
    if !out.status.success() {
        return Err(());
    }
    let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if path.is_empty() {
        Err(())
    } else {
        Ok(PathBuf::from(path))
    }
}

#[test]
fn init_shell_print_install_uninstall_and_refusal() {
    let dir = scratch("init-shell");
    let home = dir.join("home");
    let (code, stdout, _stderr) = run_cli(
        &home,
        &dir,
        &["init-shell", "--shell", "bash", "--print"],
        &[],
    );
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(stdout.contains("$HOME/.tebako/shims"), "{stdout}");
    assert!(stdout.contains("tebako completions bash"), "{stdout}");
    assert!(!stdout.contains("Tebako executable packager"), "{stdout}");

    let (code, stdout, _stderr) = run_cli(
        &home,
        &dir,
        &["init-shell", "--shell", "fish", "--print"],
        &[],
    );
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("set -gx PATH"), "{stdout}");
    assert!(stdout.contains("completions fish | source"), "{stdout}");

    let (code, stdout, _stderr) = run_cli(
        &home,
        &dir,
        &["init-shell", "--shell", "powershell", "--print"],
        &[],
    );
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("$env:Path"), "{stdout}");
    assert!(stdout.contains("completions powershell"), "{stdout}");

    let (code, stdout, _stderr) = run_cli(&home, &dir, &["init-shell", "--shell", "csh"], &[]);
    assert_ne!(code, 0, "{stdout}");
    assert!(stdout.contains("unsupported shell \"csh\""), "{stdout}");
    assert!(stdout.contains("bash, zsh, fish, powershell"), "{stdout}");

    // Install into a temp HOME's .bashrc, idempotently, then uninstall.
    let user_home = dir.join("user");
    fs::create_dir_all(&user_home).unwrap();
    let rc = user_home.join(".bashrc");
    fs::write(&rc, "# user line\n").unwrap();
    let home_s = user_home.to_string_lossy().into_owned();
    let (code, _out, _err) = run_cli(
        &home,
        &dir,
        &["init-shell", "--shell", "bash"],
        &[("HOME", &home_s)],
    );
    assert_eq!(code, 0);
    let first = fs::read_to_string(&rc).unwrap();
    assert!(first.contains(shell_init::BEGIN_MARKER), "{first}");
    assert!(first.contains("tebako completions bash"), "{first}");
    let (code, _out, _err) = run_cli(
        &home,
        &dir,
        &["init-shell", "--shell", "bash"],
        &[("HOME", &home_s)],
    );
    assert_eq!(code, 0);
    assert_eq!(fs::read_to_string(&rc).unwrap(), first);
    let (code, _out, _err) = run_cli(
        &home,
        &dir,
        &["init-shell", "--uninstall"],
        &[("HOME", &home_s), ("SHELL", "/bin/bash")],
    );
    assert_eq!(code, 0);
    assert_eq!(fs::read_to_string(&rc).unwrap(), "# user line\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn shell_init_library_rejects_unsupported_shells() {
    for bad in ["csh", "tcsh", "ion"] {
        assert!(InitShell::parse(bad).is_err(), "{bad}");
    }
    assert_eq!(InitShell::detect(Some("/bin/zsh")).unwrap(), InitShell::Zsh);
}

// ---------------------------------------------------------------------
// which
// ---------------------------------------------------------------------

#[test]
fn which_explains_resolution_and_emits_the_json_contract() {
    let dir = scratch("which-cli");
    let home = dir.join("home");
    let proj = dir.join("proj");
    fs::create_dir_all(&proj).unwrap();
    new_payload_with_runtime(&home, "demo", "1.2.3", "demo", true);
    fs::write(proj.join(".tebako-tools.yaml"), "demo: 1.2.3\n").unwrap();

    let (code, stdout, _stderr) = run_cli(&home, &proj, &["which", "demo", "--json"], &[]);
    assert_eq!(code, 0, "{stdout}");
    let doc = tebako_json::parse(stdout.trim()).unwrap();
    assert_eq!(doc.find("which_schema").unwrap().as_u64(), Some(1));
    assert_eq!(
        doc.find("provider").unwrap().as_string().as_deref(),
        Some("demo")
    );
    assert_eq!(
        doc.find("version_source")
            .and_then(|v| v.find("kind"))
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("project-file")
    );
    assert_eq!(
        doc.find("provider_kind").unwrap().as_string().as_deref(),
        Some("own")
    );
    assert_eq!(
        doc.find("signature")
            .and_then(|v| v.find("state"))
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("unsigned")
    );
    assert_eq!(
        doc.find("signature")
            .and_then(|v| v.find("trust_anchor"))
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("verified")
    );
    assert_eq!(
        doc.find("runtime")
            .and_then(|v| v.find("cache_state"))
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("cached")
    );
    // banner moved to stderr: stdout is the document alone
    assert!(!stdout.contains("Tebako executable packager"), "{stdout}");

    let (code, stdout, _stderr) = run_cli(
        &home,
        &proj,
        &["which", "demo"],
        &[("TEBAKO_DEMO_VERSION", "1.2.3")],
    );
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("env TEBAKO_DEMO_VERSION"), "{stdout}");
    assert!(stdout.contains("signature: unsigned"), "{stdout}");
    assert!(stdout.contains("trust anchor: verified"), "{stdout}");
    assert!(stdout.contains("--tebako-entry"), "{stdout}");

    // A missing runtime is a named cache-only error carrying the next command.
    let empty_cache = dir.join("home-bare");
    fs::create_dir_all(&empty_cache).unwrap();
    new_payload_with_runtime(&empty_cache, "demo", "1.2.3", "demo", false);
    let (code, stdout, _stderr) = run_cli(&empty_cache, &proj, &["which", "demo"], &[]);
    assert_ne!(code, 0, "{stdout}");
    assert!(stdout.contains("runtime is not cached"), "{stdout}");
    assert!(stdout.contains("tebako install demo@1.2.3"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// self-update
// ---------------------------------------------------------------------

const TOOLS: [&str; 4] = ["tebako", "tebako-shim", "tfs", "tebako-pkg"];

struct UpdateFixture {
    dir: PathBuf,
    home: PathBuf,
    mirror: PathBuf,
    prefix: PathBuf,
    url: String,
    version: String,
    key: tebako_signer::PressKey,
}

impl UpdateFixture {
    fn new(tag: &str) -> UpdateFixture {
        let dir = scratch(&format!("self-update-{tag}"));
        let home = dir.join("home");
        let mirror = dir.join("mirror");
        let prefix = dir.join("prefix");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&mirror).unwrap();
        fs::create_dir_all(&prefix).unwrap();
        let key = tebako_signer::press_local_key(&dir.join("signer")).unwrap();
        tebako_signer::register_trusted(&home, &key.public_key).unwrap();
        let url = tebako_http::file_url(&mirror);
        let fx = UpdateFixture {
            dir,
            home,
            mirror,
            prefix,
            url,
            version: "9.9.9".to_string(),
            key,
        };
        for tool in TOOLS {
            let target = fx.prefix.join(installed_name(tool));
            write_script(&target, &format!("old-{tool}"));
        }
        fx
    }

    fn asset(&self, tool: &str) -> String {
        self_update::asset_name(tool, &self.version, tpkg::runtime_store::platform_string())
    }

    /// Write the four tool assets + sidecars + classical signatures.
    fn write_release(&self) {
        for tool in TOOLS {
            self.write_asset_script(
                tool,
                &format!("#!/bin/sh\necho \"{tool} {}\"\n", self.version),
            );
        }
    }

    fn write_asset_script(&self, tool: &str, script: &str) {
        let asset = self.asset(tool);
        let bytes = script.as_bytes();
        fs::write(self.mirror.join(&asset), bytes).unwrap();
        fs::write(
            self.mirror.join(format!("{asset}.sha256")),
            format!("{}  {asset}\n", tebako_resolve::sha256_hex(bytes)),
        )
        .unwrap();
        let asc = tebako_signer::sign_detached(bytes, &self.key.secret_key, &self.key.fingerprint)
            .unwrap();
        fs::write(self.mirror.join(format!("{asset}.asc")), asc).unwrap();
    }

    fn mirror_url(&self) -> &str {
        &self.url
    }

    fn opts<'a>(&'a self, env: &'a BTreeMap<String, String>) -> UpdateOptions<'a> {
        UpdateOptions {
            home: &self.home,
            version: Some(&self.version),
            from: Some(self.mirror_url()),
            prefix: Some(&self.prefix),
            env,
        }
    }

    fn old_binaries_intact(&self) -> bool {
        TOOLS.iter().all(|tool| {
            let target = self.prefix.join(installed_name(tool));
            fs::read_to_string(&target)
                .map(|t| t.contains(&format!("old-{tool}")))
                .unwrap_or(false)
        })
    }
}

impl Drop for UpdateFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn installed_name(tool: &str) -> String {
    format!("{tool}{}", tpkg::runtime_store::exe_suffix())
}

fn write_script(path: &Path, marker: &str) {
    fs::write(path, format!("#!/bin/sh\necho \"{marker}\"\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn self_update_happy_path_swaps_and_journals() {
    let fx = UpdateFixture::new("happy");
    fx.write_release();
    let env = BTreeMap::new();
    let outcome = self_update::self_update(&fx.opts(&env)).unwrap();
    assert_eq!(outcome.version, fx.version);
    assert_eq!(outcome.tools.len(), 4);
    assert!(outcome.signer.is_some(), "the classical arm verified");
    for tool in TOOLS {
        let target = fx.prefix.join(installed_name(tool));
        let text = fs::read_to_string(&target).unwrap();
        assert!(text.contains(&format!("{tool} {}", fx.version)), "{text}");
    }
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=self-update version=9.9.9"),
        "{journal}"
    );
    // staging/backup dirs cleaned up
    for entry in fs::read_dir(&fx.prefix).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        assert!(!name.contains("self-update"), "leftover {name}");
    }

    // CLI invocation through the binary (prefix temp — the test binary is untouched).
    let fx2 = UpdateFixture::new("happy-cli");
    fx2.write_release();
    let (code, stdout, stderr) = run_cli(
        &fx2.home,
        &fx2.dir,
        &[
            "self-update",
            "--version",
            "9.9.9",
            "--from",
            fx2.mirror_url(),
            "--prefix",
            &fx2.prefix.to_string_lossy(),
        ],
        &[],
    );
    assert_eq!(code, 0, "stdout={stdout}\nstderr={stderr}");
    assert!(
        stdout.contains("updated the tebako tool set to 9.9.9"),
        "{stdout}"
    );
    for tool in TOOLS {
        let target = fx2.prefix.join(installed_name(tool));
        let text = fs::read_to_string(&target).unwrap();
        assert!(text.contains(&format!("{tool} 9.9.9")), "{text}");
    }
}

#[cfg(unix)]
#[test]
fn self_update_rolls_back_when_a_new_binary_fails_version() {
    let fx = UpdateFixture::new("rollback");
    fx.write_release();
    // Replace one asset with a binary that passes sidecar+signature but
    // fails `--version`.
    fx.write_asset_script("tebako", "#!/bin/sh\nexit 1\n");
    let env = BTreeMap::new();
    let err = self_update::self_update(&fx.opts(&env)).unwrap_err();
    assert_eq!(err.code, 69, "{err}");
    assert!(err.message.contains("rolled back"), "{err}");
    assert!(
        fx.old_binaries_intact(),
        "the previous tool set must be restored"
    );
    for entry in fs::read_dir(&fx.prefix).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        assert!(!name.contains("self-update"), "leftover {name}");
    }
}

#[cfg(unix)]
#[test]
fn self_update_refuses_tampered_sidecar_signature_and_unsigned_when_required() {
    // Tampered sidecar: valid asset + signature, wrong sidecar hash.
    let fx = UpdateFixture::new("sidecar");
    fx.write_release();
    let asset = fx.asset("tfs");
    fs::write(
        fx.mirror.join(format!("{asset}.sha256")),
        format!("{}  {asset}\n", "0".repeat(64)),
    )
    .unwrap();
    let env = BTreeMap::new();
    let err = self_update::self_update(&fx.opts(&env)).unwrap_err();
    assert_eq!(err.code, 70, "{err}");
    assert!(err.message.contains("sha256 mismatch"), "{err}");
    assert!(err.message.contains("tampered"), "{err}");
    assert!(fx.old_binaries_intact());

    // Tampered signature: sidecar matches, signature signs other bytes.
    let fx = UpdateFixture::new("sig");
    fx.write_release();
    let asset = fx.asset("tebako-pkg");
    let bad_sig =
        tebako_signer::sign_detached(b"other bytes", &fx.key.secret_key, &fx.key.fingerprint)
            .unwrap();
    fs::write(fx.mirror.join(format!("{asset}.asc")), bad_sig).unwrap();
    let err = self_update::self_update(&fx.opts(&env)).unwrap_err();
    assert_eq!(err.code, 71, "{err}");
    assert!(err.message.contains("does not verify"), "{err}");
    assert!(fx.old_binaries_intact());

    // Unsigned asset under TEBAKO_REQUIRE_SIGNED=1 fails closed.
    let fx = UpdateFixture::new("required");
    fx.write_release();
    let asset = fx.asset("tebako");
    fs::remove_file(fx.mirror.join(format!("{asset}.asc"))).unwrap();
    let mut required = BTreeMap::new();
    required.insert("TEBAKO_REQUIRE_SIGNED".to_string(), "1".to_string());
    let err = self_update::self_update(&fx.opts(&required)).unwrap_err();
    assert_eq!(err.code, 71, "{err}");
    assert!(err.message.contains("TEBAKO_REQUIRE_SIGNED=1"), "{err}");
    assert!(fx.old_binaries_intact());

    // Offline refusal (even with a local mirror available).
    let fx = UpdateFixture::new("offline");
    fx.write_release();
    let mut offline = BTreeMap::new();
    offline.insert("TEBAKO_OFFLINE".to_string(), "1".to_string());
    let err = self_update::self_update(&fx.opts(&offline)).unwrap_err();
    assert_eq!(err.code, 69, "{err}");
    assert!(err.message.contains("TEBAKO_OFFLINE"), "{err}");
    assert!(fx.old_binaries_intact());
}

// ---------------------------------------------------------------------
// doctor extensions
// ---------------------------------------------------------------------

#[test]
fn doctor_catches_stale_tmp_orphan_payload_bad_ca_and_outdated_runtime_with_fixes() {
    let dir = scratch("doctor-ext");
    let home = dir.join("home");
    fs::create_dir_all(home.join("payloads").join("empty")).unwrap();
    fs::create_dir_all(home.join("shims")).unwrap();
    // stale tmp entry (aged with set_modified when available)
    let tmp_dir = home.join("tmp");
    fs::create_dir_all(&tmp_dir).unwrap();
    let stale = tmp_dir.join("crashed.part");
    fs::write(&stale, b"leftover").unwrap();
    if let Ok(f) = fs::File::options().write(true).open(&stale) {
        let _ = f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(600));
    }
    // corrupt CA entry
    let ca_dir = tpkg::runtime_store::trust_ca_dir(&home);
    fs::create_dir_all(&ca_dir).unwrap();
    fs::write(ca_dir.join("broken.pem"), b"not a pem\n").unwrap();
    // two cached runtimes of one engine: the older tebako line is outdated
    let platform = tpkg::runtime_store::platform_string();
    for ver in ["0.17.0", "0.18.0"] {
        let rdir = home
            .join("runtimes")
            .join(format!("ruby-4.0.6-{ver}-{platform}"));
        fs::create_dir_all(&rdir).unwrap();
        let base = format!("tebako-runtime-{ver}-4.0.6-{platform}");
        let exe = if cfg!(windows) {
            format!("{base}.exe")
        } else {
            base.clone()
        };
        let bytes = format!("runtime {ver}");
        fs::write(rdir.join(&exe), &bytes).unwrap();
        fs::write(
            rdir.join("sha256"),
            format!("{}  {exe}\n", tebako_resolve::sha256_hex(bytes.as_bytes())),
        )
        .unwrap();
    }
    // PATH without the shims dir → PATH problem with a fix hint
    let env_path = format!(
        "PATH={}",
        std::env::join_paths([Path::new("/usr/bin")])
            .unwrap()
            .to_string_lossy()
    );
    let (code, stdout, stderr) = run_cli(
        &home,
        &dir,
        &["doctor"],
        &[
            ("PATH", env_path.strip_prefix("PATH=").unwrap()),
            ("TEBAKO_OFFLINE", "1"),
        ],
    );
    let all = format!("{stdout}{stderr}");
    assert_ne!(code, 0, "{all}");
    assert!(all.contains("stale tmp entry"), "{all}");
    assert!(all.contains("orphaned directory"), "{all}");
    assert!(all.contains("TLS trust CA 'broken'"), "{all}");
    assert!(all.contains("outdated runtime"), "{all}");
    assert!(all.contains("fix: rm -rf"), "{all}");
    assert!(all.contains("fix: tebako trust remove broken"), "{all}");
    assert!(all.contains("fix: tebako init-shell"), "{all}");
    assert!(all.contains("cache usage:"), "{all}");

    // JSON findings carry the optional fix field additively.
    let (code, stdout, _stderr) = run_cli(
        &home,
        &dir,
        &["doctor", "--json"],
        &[("TEBAKO_OFFLINE", "1")],
    );
    assert_ne!(code, 0);
    let doc = tebako_json::parse(stdout.trim()).unwrap();
    assert_eq!(doc.find("doctor_schema").unwrap().as_u64(), Some(1));
    let mut saw_fix = false;
    if let Some(tebako_json::Value::Array(sections)) = doc.find("sections") {
        for section in sections {
            if let Some(tebako_json::Value::Array(findings)) = section.find("findings") {
                for finding in findings {
                    if finding.find("fix").is_some() {
                        saw_fix = true;
                    }
                }
            }
        }
    }
    assert!(saw_fix, "doctor JSON should carry fix hints: {stdout}");

    // Permissions check (unix): world-writable store root is a named problem.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&home, fs::Permissions::from_mode(0o777)).unwrap();
        let (_, out, _) = run_cli(&home, &dir, &["doctor"], &[("TEBAKO_OFFLINE", "1")]);
        assert!(out.contains("world-writable"), "{out}");
        assert!(out.contains("chmod go-w"), "{out}");
        fs::set_permissions(&home, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// clean uninstall
// ---------------------------------------------------------------------

#[test]
fn uninstall_clean_temp_home_requires_confirmation_and_keeps_cache_on_request() {
    let dir = scratch("uninstall");
    let home = dir.join("home");
    fs::create_dir_all(home.join("shims")).unwrap();
    fs::create_dir_all(home.join("payloads").join("app")).unwrap();
    fs::create_dir_all(home.join("runtimes").join("ruby-4.0.6-0.18.0-x")).unwrap();
    fs::write(home.join("config.yaml"), "defaults: {}\n").unwrap();
    fs::write(home.join("journal.log"), "old\n").unwrap();
    let app_shim = tebako_shim::manage::shim_file_name("app");
    fs::write(home.join("shims").join(&app_shim), b"link").unwrap();
    fs::write(home.join("payloads").join("app").join("1.0.tfs"), b"img").unwrap();

    // An explicit "n" answer cancels with a named refusal, nothing removed.
    // (An EOF / closed stdin keeps the historical non-interactive behaviour;
    // scripted callers pass --yes.)
    {
        use std::io::Write as _;
        use std::process::Stdio;
        let mut child = Command::new(tebako_bin())
            .args(["uninstall", "app"])
            .env("TEBAKO_HOME", &home)
            .env_remove("TEBAKO_OFFLINE")
            .env_remove("TEBAKO_REQUIRE_SIGNED")
            .current_dir(&dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"n\n").unwrap();
        let out = child.wait_with_output().unwrap();
        let stdout = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.code(), Some(64), "{stdout}");
        assert!(stdout.contains("nothing was removed"), "{stdout}");
        assert!(stdout.contains("pass --yes"), "{stdout}");
        assert!(stdout.contains("tebako uninstall app --yes"), "{stdout}");
    }
    assert!(home.join("payloads").join("app").exists());

    // --all --yes: removes everything (home itself goes too) and strips the
    // managed shell hook from the user's startup file.
    let user_home = dir.join("user");
    fs::create_dir_all(&user_home).unwrap();
    let rc = user_home.join(".bashrc");
    fs::write(&rc, "# user\n").unwrap();
    shell_init::install(InitShell::Bash, &rc, tebako_shim::shell::Position::Prepend).unwrap();
    let user_home_s = user_home.to_string_lossy().into_owned();
    let (code, stdout, stderr) = run_cli(
        &home,
        &dir,
        &["uninstall", "--all", "--yes"],
        &[("HOME", &user_home_s)],
    );
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.contains("removed "), "{stdout}");
    assert!(stdout.contains("removed shell hook from"), "{stdout}");
    assert_eq!(fs::read_to_string(&rc).unwrap(), "# user\n");
    assert!(stdout.contains("tebako uninstall --all: "), "{stdout}");
    assert!(
        !home.exists(),
        "clean uninstall leaves no store entries behind"
    );

    // --all --yes --keep-cache keeps payloads/ and runtimes/ only.
    let home2 = dir.join("home2");
    fs::create_dir_all(home2.join("shims")).unwrap();
    fs::create_dir_all(home2.join("payloads").join("app")).unwrap();
    fs::create_dir_all(home2.join("runtimes").join("ruby-4.0.6-0.18.0-x")).unwrap();
    fs::write(home2.join("config.yaml"), "defaults: {}\n").unwrap();
    let (code, stdout, _stderr) = run_cli(
        &home2,
        &dir,
        &["uninstall", "--all", "--yes", "--keep-cache"],
        &[],
    );
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("kept "), "{stdout}");
    assert!(home2.join("payloads").join("app").exists());
    assert!(home2.join("runtimes").exists());
    assert!(!home2.join("shims").exists());
    assert!(!home2.join("config.yaml").exists());

    // Per-payload --keep-cache removes shims but keeps the cached payload.
    let home3 = dir.join("home3");
    fs::create_dir_all(home3.join("shims")).unwrap();
    fs::create_dir_all(home3.join("payloads").join("app")).unwrap();
    let app_shim = tebako_shim::manage::shim_file_name("app");
    fs::write(home3.join("shims").join(&app_shim), b"link").unwrap();
    fs::write(home3.join("payloads").join("app").join("1.0.tfs"), b"img").unwrap();
    let (code, stdout, _stderr) = run_cli(
        &home3,
        &dir,
        &["uninstall", "app", "--yes", "--keep-cache"],
        &[],
    );
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("removed app"), "{stdout}");
    assert!(stdout.contains("unlinked "), "{stdout}");
    assert!(stdout.contains("kept cached payload"), "{stdout}");
    assert!(!home3.join("shims").join(&app_shim).exists());
    assert!(home3.join("payloads").join("app").join("1.0.tfs").exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn unknown_command_names_the_help_command() {
    let dir = scratch("unknown");
    let home = dir.join("home");
    let (code, stdout, stderr) = run_cli(&home, &dir, &["nope"], &[]);
    let all = format!("{stdout}{stderr}");
    assert_ne!(code, 0, "{all}");
    assert!(all.contains("unknown command 'nope'"), "{all}");
    assert!(all.contains("tebako --help"), "{all}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn uninstall_prompt_accepts_piped_yes_and_declines_other_answers() {
    use std::io::Write as _;
    use std::process::Stdio;
    let dir = scratch("uninstall-prompt");
    let home = dir.join("home");
    fs::create_dir_all(home.join("shims")).unwrap();
    fs::create_dir_all(home.join("payloads").join("app")).unwrap();
    let app_shim = tebako_shim::manage::shim_file_name("app");
    fs::write(home.join("shims").join(&app_shim), b"link").unwrap();
    fs::write(home.join("payloads").join("app").join("1.0.tfs"), b"img").unwrap();

    let mut child = Command::new(tebako_bin())
        .args(["uninstall", "app"])
        .env("TEBAKO_HOME", &home)
        .env_remove("TEBAKO_OFFLINE")
        .env_remove("TEBAKO_REQUIRE_SIGNED")
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"n\n").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_ne!(out.status.code(), Some(0));
    assert!(home.join("payloads").join("app").exists());
    assert!(home.join("shims").join(&app_shim).exists());

    let mut child = Command::new(tebako_bin())
        .args(["uninstall", "app"])
        .env("TEBAKO_HOME", &home)
        .env_remove("TEBAKO_OFFLINE")
        .env_remove("TEBAKO_REQUIRE_SIGNED")
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"y\n").unwrap();
    let out = child.wait_with_output().unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains("removed app"), "{text}");
    assert!(!home.join("payloads").join("app").exists());
    let _ = fs::remove_dir_all(&dir);
}
