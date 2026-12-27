//! End-to-end tests for the tebako CLI: lean press of the simple-script
//! and Gemfile scenarios, cache management, option error codes, and the
//! side-by-side golden against the reference Ruby gem.
//!
//! Gates:
//! - the press tests need a mkdwarfs binary ($TEBAKO_MKDWARFS or PATH)
//!   and network access for the runtime download (skipped when
//!   TEBAKO_CLI_SKIP_E2E is set);
//! - every press dogfoods the in-workspace Rust bootstrap
//!   (target/debug/tebako-bootstrap). `cargo test -p tebako-cli` alone
//!   never builds it (tebako-bootstrap is a lib dependency): build it
//!   first (`cargo build -p tebako-bootstrap`) or run the suite as CI
//!   does (`cargo build --workspace` then `cargo test --workspace`).
//!   The harness fails fast when it is missing (see dogfood_bootstrap) —
//!   without it every press would stop dogfooding and fall to the spec 19
//!   §4 store flow (a network fetch of the released bootstrap). The v1
//!   C++ bootstrap download fallback whose handoff the image-era runtime
//!   driver rejects at run time stays retired;
//! - the golden test additionally needs $TEBAKO_REFERENCE_GEM pointing at
//!   a checkout of the reference gem (tamatebako/tebako, the three-part
//!   model) and a host ruby with the thor gem.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

/// The heavy presses share ~/.tebako; serialize them so first-run layout
/// extraction cannot race (the reference gem accepts the same race).
fn press_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn e2e_allowed() -> bool {
    std::env::var_os("TEBAKO_CLI_SKIP_E2E").is_none()
}

/// The in-workspace Rust bootstrap every e2e press dogfoods
/// ($TEBAKO_BOOTSTRAP → the binary next to the tebako bin). REQUIRED:
/// with no local bootstrap the press resolves the released bootstrap
/// through the spec 19 §4 store flow instead of dogfooding the
/// in-workspace build (the v1 C++ bootstrap download stays retired: its
/// argv0-verbatim handoff, no L2 package-manifest selection, no `;image`
/// facet fetch, is rejected by the image-era runtime driver at run time).
/// The harness still fails fast on its own so the suite never pays a
/// store fetch for a bootstrap it must not use, and `cargo test -p
/// tebako-cli` alone does not build the sibling; build it first (`cargo
/// build -p tebako-bootstrap`) or run the suite as CI does (`cargo build
/// --workspace` then `cargo test --workspace`).
fn dogfood_bootstrap() -> PathBuf {
    let sibling = tebako_bin().parent().unwrap().join(if cfg!(windows) {
        "tebako-bootstrap.exe"
    } else {
        "tebako-bootstrap"
    });
    assert!(
        sibling.is_file(),
        "the in-workspace tebako-bootstrap binary is missing ({}): build it first \
         (cargo build -p tebako-bootstrap) or run the suite via cargo test --workspace — \
         without it every press falls to the store flow (a network fetch of the \
         released bootstrap) instead of dogfooding the in-workspace build",
        sibling.display()
    );
    sibling
}

fn workdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-cli-e2e-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Run a command; returns (exit code, combined stdout+stderr).
fn run(cmd: &mut Command) -> (i32, String) {
    let out = cmd.output().unwrap_or_else(|e| panic!("spawn failed: {e}"));
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (
        out.status.code().unwrap_or(-1),
        strip_progress(&strip_legacy_warning(&strip_lazy_seed_warning(&text))),
    )
}

/// Spec 06 §5: fetches print progress on stderr BY DESIGN (phase lines +
/// one quiet cache-hit line even non-TTY). The C++ oracle and the gem's
/// golden outputs predate that contract, so comparisons strip these
/// additive lines (error bodies are untouched — golden parity holds).
/// Same shape as tebako-bootstrap's harness strip; the exact transcript
/// is asserted in tebako-bootstrap's tests/progress.rs.
fn strip_progress(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let is_progress = line.starts_with("resolving ")
            || line.starts_with("downloading ")
            || line.starts_with("installed ")
            || line == "verifying sha256"
            || line == "installing (locked)"
            || (line.starts_with("runtime ") && line.ends_with(" (cached)"));
        if !is_progress {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Unsigned packages (the default, per the opt-in rule) make the bootstrap
/// print a loud warning on stderr BY DESIGN (two lines). Since tebako#856
/// the wording distinguishes the two shapes — "no signature (unsigned
/// package)" for an era-2 press, the v1 trailer sentence for a legacy
/// one — and both are stripped here for output comparison. The warning's
/// emission is covered by the bootstrap chain tests.
fn strip_legacy_warning(text: &str) -> String {
    let mut out = String::new();
    let mut skip_next = false;
    for line in text.lines() {
        if skip_next {
            skip_next = false;
            continue;
        }
        if line.starts_with("tebako-bootstrap: WARNING: ")
            && (line.contains("unsigned v1 (legacy) tpkg trailer")
                || line.contains("no signature (unsigned package)"))
        {
            skip_next = true;
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Spec 23 §13's lazy seed: when the cache already holds a
/// same-name@version payload under a DIFFERENT digest than the package's
/// carried copy (digest drift — this harness's press phase primes the
/// cache, the package then carries its own build), the bootstrap prints a
/// loud skip warning on stderr BY DESIGN (two lines; the run serves the
/// carried bytes, unaffected). Strip it for output comparison — the
/// warning's emission and text are pinned by tebako-bootstrap's compose
/// tests (src/lib.rs's two seed sites).
fn strip_lazy_seed_warning(text: &str) -> String {
    let mut out = String::new();
    let mut skip_next = false;
    for line in text.lines() {
        if skip_next {
            skip_next = false;
            continue;
        }
        if line.starts_with("tebako-bootstrap: WARNING: lazy seed of ") {
            skip_next = true;
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for child in fs::read_dir(src).unwrap() {
        let child = child.unwrap();
        let target = dst.join(child.file_name());
        if child.path().is_dir() {
            copy_dir(&child.path(), &target);
        } else {
            fs::copy(child.path(), &target).unwrap();
        }
    }
}

/// A scratch press environment: the fixture root copied into a temp dir,
/// an empty packaging prefix (the CLI builds images in-process — no
/// mkdwarfs to provision; the golden's reference gem still provisions
/// its own, see golden_scenario).
struct PressEnv {
    work: PathBuf,
    root: PathBuf,
    prefix: PathBuf,
}

fn press_env(tag: &str, fixture: &str) -> Option<PressEnv> {
    if !e2e_allowed() {
        eprintln!("skipping {tag}: TEBAKO_CLI_SKIP_E2E is set");
        return None;
    }
    let work = workdir(tag);
    let root = work.join("root");
    copy_dir(&fixtures().join(fixture), &root);
    let prefix = work.join("prefix");
    fs::create_dir_all(prefix.join("deps")).unwrap();
    // Seed the CLI's cache version key so the cache guard stays silent
    // (and does not clean prefix/deps). The golden re-seeds the reference
    // gem's key before the gem press.
    seed_rs_version_file(&prefix);
    Some(PressEnv { work, root, prefix })
}

/// The CLI's own cache version key ("<version> at <crate manifest dir>").
fn seed_rs_version_file(prefix: &Path) {
    fs::write(
        prefix.join("deps").join(".environment.version"),
        format!(
            "{} at {}",
            tebako_cli::DEFAULT_TEBAKO_VERSION,
            env!("CARGO_MANIFEST_DIR")
        ),
    )
    .unwrap();
}

/// The last runtime line that publishes ruby 3.3.14 on every platform.
/// Fixtures whose Gemfile pins `ruby "3.3.14"` press against this line
/// explicitly — the default pair moved to 4.1.0 / 0.18.0 (the 0.18.0
/// line carries 4.1.0 alone; the 3.3.14 / 4.0.10 tips stay on the
/// 0.17.25 / 0.17.26 lines). 0.17.25 is the last line with macOS rows
/// for 3.3.14 (0.17.26's macOS shard carries 4.0.10 only).
const RUBY_3_3_RUNTIME_VERSION: &str = "0.17.25";

fn press_command(env: &PressEnv, entry: &str, output: &Path) -> Command {
    press_command_for(env, entry, output, tebako_cli::DEFAULT_TEBAKO_VERSION)
}

fn press_command_for(env: &PressEnv, entry: &str, output: &Path, tebako_version: &str) -> Command {
    let mut cmd = Command::new(tebako_bin());
    cmd.arg("press")
        .arg("-r")
        .arg(&env.root)
        .arg("-e")
        .arg(entry)
        .arg("-o")
        .arg(output)
        .arg("-p")
        .arg(&env.prefix)
        // These fixtures pin the runtime line they were authored against on
        // purpose: an unconstrained press now takes the registries' default
        // pair (tebako#895), which is a moving target. The default's own
        // behavior is exercised by `press_unconstrained_takes_the_registry_pair`.
        .arg("--tebako-version")
        .arg(tebako_version);
    // Dogfood the in-workspace Rust bootstrap (required — without it the
    // press falls to the spec 19 §4 store flow instead of dogfooding).
    cmd.env("TEBAKO_BOOTSTRAP", dogfood_bootstrap());
    cmd
}

#[test]
fn press_simple_script_runs() {
    let _guard = press_lock().lock().unwrap();
    let Some(env) = press_env("simple", "test-00") else {
        return;
    };
    let package = env.work.join("test-00");
    let (code, log) = run(&mut press_command(&env, "test.rb", &package));
    assert!(code == 0, "press failed:\n{log}");
    assert!(
        log.contains(&format!(
            "Created tebako package at \"{}\"",
            package.display()
        )),
        "unexpected press output:\n{log}"
    );
    // Default press = limnifs (spec 20 §6): the app slot carries the
    // format_id 5 hint.
    let mut f = fs::File::open(&package).unwrap();
    let trailer = tpkg::read_from(&mut f).unwrap();
    assert_eq!(
        trailer.slots[0].format_id,
        tpkg::TPKG_FORMAT_LIMNIFS,
        "the default press stamps the limnifs format hint"
    );
    if published_runtime_reads_default_payloads() {
        let (code, out) = run(&mut Command::new(&package));
        assert_eq!(code, 0, "packaged binary failed:\n{out}");
        assert_eq!(out, "Hello!  This is test-00 talking from inside DwarFS\n");
    }
}

#[test]
fn press_gemfile_runs() {
    let _guard = press_lock().lock().unwrap();
    let Some(env) = press_env("gemfile", "gemfile-app") else {
        return;
    };
    let package = env.work.join("gemfile-app");
    let (code, log) = run(&mut press_command(&env, "main.rb", &package));
    assert!(code == 0, "press failed:\n{log}");
    if published_runtime_reads_default_payloads() {
        let (code, out) = run(&mut Command::new(&package));
        assert_eq!(code, 0, "packaged binary failed:\n{out}");
        assert!(
            out.starts_with("Hello from gemfile app with rake "),
            "unexpected output: {out}"
        );
    }
}

// ---------------------------------------------------------------------
// Roadmap 25 items 4-5 (the fontist feedstock): bundler resolution and
// platform gems in the Gemfile deploy
// ---------------------------------------------------------------------

/// The bundler platform tag whose precompiled gem variant the press must
/// select; None where the native-gem tests do not apply (Windows).
fn bundler_platform_tag() -> Option<String> {
    let tag = match tebako_cli::options::host_platform().ok()?.as_str() {
        "macos-arm64" => "arm64-darwin",
        "macos-x86_64" => "x86_64-darwin",
        "linux-gnu-arm64" => "aarch64-linux-gnu",
        "linux-gnu-x86_64" => "x86_64-linux-gnu",
        "linux-musl-arm64" => "aarch64-linux-musl",
        "linux-musl-x86_64" => "x86_64-linux-musl",
        _ => return None,
    };
    Some(tag.to_string())
}

/// Item 4 (GREEN): a Gemfile app with real dependencies resolves through
/// the modern compact index and presses END-TO-END — fontist 3.0.10 with
/// its full dependency tree (the --prefer-local era yielded the
/// dependency-free 0.1.0), natives pinned to the runtime-carried
/// versions, and ffi landing as the precompiled platform gem (the
/// forced-ruby-platform era attempted a source build instead).
///
/// History: this test used to assert the RuntimeSdk gap (roadmap 25,
/// item 1) — that a ruby-platform-only native (json/bigdecimal/racc/
/// brotli) stops the press for lack of headers. The ecosystem drifted:
/// precompiled variants of the remaining natives shipped to rubygems,
/// and the press now succeeds. That success IS the intended product
/// behavior (the fontist feedstock presses in tebako-packages CI), so
/// the test asserts the green path and runs the packaged binary.
#[test]
fn press_gemfile_fontist_modern_resolution_and_platform_gems() {
    let _guard = press_lock().lock().unwrap();
    let Some(tag) = bundler_platform_tag() else {
        eprintln!("skipping fontist press: no platform tag for this host");
        return;
    };
    let Some(env) = press_env("fontist", "fontist-app") else {
        return;
    };
    let package = env.work.join("fontist-app");
    let mut cmd = press_command_for(&env, "main.rb", &package, RUBY_3_3_RUNTIME_VERSION);
    // Press dwarfs explicitly: the fontist tree's lz4-HC metadata blob
    // (~3 MiB) overshoots the limnifs inline ceiling, so the default
    // format stops this tree at the spec 20 §5.3 "too large for this
    // format today" named error. Resolution and platform gems are this
    // test's subject, not the image format (the fontist feedstock's
    // press must pass --format dwarfs the same way).
    cmd.arg("--format").arg("dwarfs");
    cmd.env("VERBOSE", "yes"); // surface the deploy driver's bundle output
    let (code, log) = run(&mut cmd);

    // The fixture's lockfile pins the modern resolution: fontist 3.0.10
    // with its full dependency tree (the --prefer-local era yielded the
    // dependency-free 0.1.0).
    let lock = fs::read_to_string(env.root.join("Gemfile.lock")).unwrap();
    assert!(lock.contains("fontist (3.0.10)"), "{lock}");

    assert!(code == 0, "press failed:\n{log}");

    // ffi (fontist → canon → table_tennis) has a precompiled variant: it
    // must land as the platform gem — the forced-ruby-platform era
    // attempted a source build instead.
    let ffi = format!("ffi 1.17.4 ({tag})");
    let ffi_cached = env
        .prefix
        .join("o/s/lib/ruby/gems/3.3.0/cache")
        .join(format!("ffi-1.17.4-{tag}.gem"))
        .is_file();
    assert!(
        log.contains(&ffi) || ffi_cached,
        "ffi must land as the precompiled {tag} gem:\n{log}"
    );

    // force_ruby_platform is gone from the deploy (the SDK build hints
    // stay for the day it is ported). Bundler's local config keys are
    // the env-style spellings (BUNDLE_BUILD__NOKOGIRI & co.).
    assert!(!log.contains("force_ruby_platform"), "{log}");
    let config =
        fs::read_to_string(env.prefix.join("o/s/local/.bundle/config")).unwrap_or_default();
    assert!(config.contains("BUNDLE_BUILD__NOKOGIRI"), "{config}");
    assert!(!config.contains("FORCE_RUBY_PLATFORM"), "{config}");

    // The packaged binary runs: fontist and its native deps load from
    // the image.
    if published_runtime_runs_press_output() {
        let (code, out) = run(&mut Command::new(&package));
        assert_eq!(code, 0, "packaged binary failed:\n{out}");
        assert_eq!(out, "fontist 3.0.10\n");
    }
}

/// Item 5's green path: with --prefer-local the resolution prefers the
/// runtime's own gems (racc stays at the bundled 1.7.3 and is used in
/// place) and nokogiri installs as the precompiled platform gem — no
/// source build, and the packaged app loads it and runs. (The modern
/// default resolves racc to the newest ruby-platform release, whose
/// build needs the RuntimeSdk — the documented trade-off of the flag.)
#[test]
fn press_gemfile_nokogiri_precompiled_runs() {
    let _guard = press_lock().lock().unwrap();
    let Some(tag) = bundler_platform_tag() else {
        eprintln!("skipping nokogiri press: no platform tag for this host");
        return;
    };
    let Some(env) = press_env("nokogiri", "nokogiri-app") else {
        return;
    };
    let package = env.work.join("nokogiri-app");
    let mut cmd = press_command_for(&env, "main.rb", &package, RUBY_3_3_RUNTIME_VERSION);
    cmd.arg("--prefer-local").env("VERBOSE", "yes");
    let (code, log) = run(&mut cmd);
    assert!(code == 0, "press failed:\n{log}");
    assert!(
        log.contains(&format!("Installing nokogiri 1.19.4 ({tag})")),
        "nokogiri must install as the precompiled {tag} gem:\n{log}"
    );
    assert!(
        !log.contains("error occurred while installing"),
        "no gem may attempt a source build:\n{log}"
    );
    assert!(
        log.contains("bundle install") && log.contains("--prefer-local"),
        "the flag must reach the bundle install op:\n{log}"
    );
    assert!(!log.contains("force_ruby_platform"), "{log}");

    if published_runtime_reads_default_payloads() {
        let (code, out) = run(&mut Command::new(&package));
        assert_eq!(code, 0, "packaged binary failed:\n{out}");
        assert_eq!(out, "Hello from nokogiri app with nokogiri 1.19.4\n");
    }
}

/// tebako#895: a press that names no version takes the registries' default
/// pair — the same one `tebako install` resolves — instead of the crate
/// constants. The proof is the store: an empty `TEBAKO_HOME` ends up with
/// ONE runtime entry for the press, and it is not the pinned era-1 line.
#[test]
fn press_unconstrained_takes_the_registry_pair() {
    let _guard = press_lock().lock().unwrap();
    let Some(env) = press_env("default-pair", "test-00") else {
        return;
    };
    let home = env.work.join("home");
    fs::create_dir_all(&home).unwrap();
    let package = env.work.join("test-00");
    let mut cmd = Command::new(tebako_bin());
    cmd.arg("press")
        .arg("-r")
        .arg(&env.root)
        .arg("-e")
        .arg("test.rb")
        .arg("-o")
        .arg(&package)
        .arg("-p")
        .arg(&env.prefix)
        .env("TEBAKO_BOOTSTRAP", dogfood_bootstrap())
        .env("TEBAKO_HOME", &home);
    let (code, log) = run(&mut cmd);
    assert!(code == 0, "unconstrained press failed:\n{log}");

    let runtimes: Vec<String> = fs::read_dir(home.join("runtimes"))
        .expect("the press installed a runtime into TEBAKO_HOME")
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("ruby-"))
        .collect();
    assert_eq!(
        runtimes.len(),
        1,
        "one press must leave one runtime entry, got {runtimes:?}"
    );
    let entry = &runtimes[0];
    // The press must resolve the current default pair. (tebako#1059 moved
    // the contract: the compile-time constant TRACKS the line, so the old
    // name-inequality proxy — "anything but the constant" — is vacuous;
    // the guard is now the direct property: the resolution landed on the
    // default line. A resolution drift red by name, here.)
    assert!(
        entry.contains(&format!("-{}-", tebako_cli::DEFAULT_TEBAKO_VERSION)),
        "the unconstrained press resolved off the default line: {entry}"
    );
    // The default pair is now the registry default (4.1.0 / 0.18.0), so
    // the old "announces a ruby other than the constant" proxy would be
    // vacuous — assert the direct property: the banner carries the
    // resolved default pair's ruby.
    assert!(
        log.contains("Ruby version:")
            && log.contains(&format!("'{}'", tebako_cli::scenario::DEFAULT_RUBY_VERSION)),
        "the press must announce the resolved default pair's ruby:\n{log}"
    );
}

#[test]
fn press_missing_entry_point_is_106() {
    let _guard = press_lock().lock().unwrap();
    let Some(env) = press_env("e106", "test-00") else {
        return;
    };
    let package = env.work.join("nope-pkg");
    let (code, log) = run(&mut press_command(&env, "nope.rb", &package));
    assert_eq!(code, 106, "expected exit 106:\n{log}");
    assert!(log.contains("[106]"), "expected the 106 tag:\n{log}");
}

/// tebako#400 / spec 23 §14: the `quiet_notices` registry setting bakes
/// TPKG_FLAG_QUIET_NOTICES from ANY channel — CLI flag, env var, compose
/// key — the CLI's explicit negation outranks the document, and the
/// default press leaves the bit clear. (Run-side behavior — the
/// suppressed warning/progress, REQUIRE_SIGNED's precedence — is pinned
/// by tebako-bootstrap's chain tests.)
#[test]
fn press_quiet_notices_bakes_the_bit_from_any_channel() {
    let _guard = press_lock().lock().unwrap();
    let Some(env) = press_env("quiet", "test-00") else {
        return;
    };
    let bit = |pkg: &Path| {
        let mut f = fs::File::open(pkg).unwrap();
        tpkg::read_from(&mut f).unwrap().package_flags & tpkg::TPKG_FLAG_QUIET_NOTICES != 0
    };

    // Default: clear.
    let plain = env.work.join("plain-app");
    let (code, log) = run(&mut press_command(&env, "test.rb", &plain));
    assert!(code == 0, "press failed:\n{log}");
    assert!(!bit(&plain), "default press leaves the bit clear");

    // CLI channel.
    let cli = env.work.join("quiet-cli");
    let (code, log) = run(press_command(&env, "test.rb", &cli).arg("--quiet-notices"));
    assert!(code == 0, "press failed:\n{log}");
    assert!(bit(&cli), "--quiet-notices bakes the bit");

    // ENV channel.
    let env_pkg = env.work.join("quiet-env");
    let (code, log) =
        run(press_command(&env, "test.rb", &env_pkg).env("TEBAKO_QUIET_NOTICES", "1"));
    assert!(code == 0, "press failed:\n{log}");
    assert!(bit(&env_pkg), "TEBAKO_QUIET_NOTICES=1 bakes the bit");

    // Config channel: the compose document's `quiet_notices: true`.
    // The runtime requirement must cover the pressed (default) ruby.
    let compose = env.work.join("tebako.yaml");
    let ruby_requirement = {
        let parts: Vec<&str> = tebako_cli::scenario::DEFAULT_RUBY_VERSION
            .split('.')
            .collect();
        format!("ruby@~> {}.{}", parts[0], parts[1])
    };
    fs::write(
        &compose,
        format!("version: 1\nruntime: {{ref: \"{ruby_requirement}\"}}\nquiet_notices: true\n"),
    )
    .unwrap();
    let cfg = env.work.join("quiet-cfg");
    let (code, log) = run(press_command(&env, "test.rb", &cfg)
        .arg("--compose")
        .arg(&compose));
    assert!(code == 0, "compose press failed:\n{log}");
    assert!(bit(&cfg), "the compose key bakes the bit");

    // The CLI's explicit negation outranks the document (precedence).
    let neg = env.work.join("loud-cfg");
    let (code, log) = run(press_command(&env, "test.rb", &neg)
        .arg("--compose")
        .arg(&compose)
        .arg("--no-quiet-notices"));
    assert!(code == 0, "press failed:\n{log}");
    assert!(!bit(&neg), "--no-quiet-notices overrides the document");
}

#[test]
fn cache_list_and_prune() {
    let work = workdir("cache");
    let home = work.join("home");
    let entry = home.join("runtimes").join("ruby-9.9.9-0.0.1-testplatform");
    fs::create_dir_all(&entry).unwrap();
    fs::write(
        entry.join("tebako-runtime-0.0.1-9.9.9-testplatform"),
        b"fake",
    )
    .unwrap();

    let (code, out) = run(Command::new(tebako_bin())
        .args(["cache", "list"])
        .env("TEBAKO_HOME", &home));
    assert_eq!(code, 0);
    assert!(out.contains("ruby-9.9.9-0.0.1-testplatform"), "{out}");
    assert!(out.contains("Total (1 package(s))"), "{out}");

    let (code, out) = run(Command::new(tebako_bin())
        .args(["cache", "prune"])
        .env("TEBAKO_HOME", &home));
    assert_eq!(code, 0);
    assert!(
        out.contains("Nothing to do: pass --all or --older-than Nd"),
        "{out}"
    );

    let (code, out) = run(Command::new(tebako_bin())
        .args(["cache", "prune", "--all"])
        .env("TEBAKO_HOME", &home));
    assert_eq!(code, 0);
    assert!(
        out.contains("Removed ruby-9.9.9-0.0.1-testplatform"),
        "{out}"
    );
    assert!(out.contains("1 cached runtime package(s) removed"), "{out}");
    assert!(!entry.exists());
}

#[test]
fn cache_list_json() {
    let work = workdir("cachejson");
    let home = work.join("home");

    // A runtime entry with trust anchor + origin markers.
    let entry = home.join("runtimes").join("ruby-9.9.9-0.0.1-testplatform");
    fs::create_dir_all(&entry).unwrap();
    fs::write(
        entry.join("tebako-runtime-0.0.1-9.9.9-testplatform"),
        b"fake",
    )
    .unwrap();
    fs::write(entry.join("sha256"), format!("{}\n", "0".repeat(64))).unwrap();
    fs::write(entry.join("origin"), "https://example.test/runtime\n").unwrap();

    // A payload entry (spec 05 layout: artifact + .sha256 + .origin).
    let payload_dir = home.join("payloads").join("metanorma");
    fs::create_dir_all(&payload_dir).unwrap();
    fs::write(payload_dir.join("1.2.3.tfs"), b"payload-bytes").unwrap();
    fs::write(
        payload_dir.join("1.2.3.tfs.sha256"),
        format!("{}  1.2.3.tfs\n", "b".repeat(64)),
    )
    .unwrap();
    fs::write(
        payload_dir.join("1.2.3.tfs.origin"),
        "https://example.test/metanorma-1.2.3.tfs\n",
    )
    .unwrap();

    let out = Command::new(tebako_bin())
        .args(["cache", "list", "--json"])
        .env("TEBAKO_HOME", &home)
        .output()
        .unwrap();
    assert_eq!(out.status.code().unwrap_or(-1), 0);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    // The banner moves to stderr for the machine contract.
    assert!(stderr.contains("Tebako executable packager"), "{stderr}");
    let doc = tebako_pkg::json_parse(&stdout).expect("stdout must be one JSON document");
    assert_eq!(
        doc.find("info_schema").and_then(|v| v.as_u64()),
        Some(1),
        "{stdout}"
    );
    let runtimes = doc.find("runtimes").unwrap();
    let tebako_pkg::JsonValue::Array(rts) = runtimes else {
        panic!("runtimes must be an array: {stdout}")
    };
    assert_eq!(rts.len(), 1, "{stdout}");
    assert_eq!(
        rts[0].find("name").and_then(|v| v.as_string()).as_deref(),
        Some("ruby-9.9.9-0.0.1-testplatform")
    );
    assert_eq!(
        rts[0]
            .find("trust_anchor_sha256")
            .and_then(|v| v.as_string())
            .as_deref()
            .map(str::len),
        Some(64)
    );
    assert_eq!(
        rts[0].find("origin").and_then(|v| v.as_string()).as_deref(),
        Some("https://example.test/runtime")
    );
    let payloads = doc.find("payloads").unwrap();
    let tebako_pkg::JsonValue::Array(pls) = payloads else {
        panic!("payloads must be an array: {stdout}")
    };
    assert_eq!(pls.len(), 1, "{stdout}");
    assert_eq!(
        pls[0].find("name").and_then(|v| v.as_string()).as_deref(),
        Some("metanorma")
    );
    assert_eq!(
        pls[0]
            .find("version")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("1.2.3")
    );
    assert_eq!(pls[0].find("size_bytes").and_then(|v| v.as_u64()), Some(13));
    let total = doc.find("total_bytes").and_then(|v| v.as_u64()).unwrap();
    assert!(total >= 13 + 4, "{stdout}");

    // Unknown cache option stays a usage error.
    let out = Command::new(tebako_bin())
        .args(["cache", "list", "--frobnicate"])
        .env("TEBAKO_HOME", &home)
        .output()
        .unwrap();
    assert_eq!(out.status.code().unwrap_or(-1), 1);
}

#[test]
fn press_option_errors() {
    let fixture = fixtures().join("test-00");
    // Zero-ceremony press (tebako#1162): a missing root in a directory
    // with no project marker is a NAMED refusal ("no project detected"),
    // never a guess — and the case must not depend on the test runner's
    // own cwd (it carries a Cargo.toml on some hosts).
    let empty = std::env::temp_dir().join(format!("tebako-press-empty-{}", std::process::id()));
    std::fs::create_dir_all(&empty).expect("empty fixture dir");
    let cases: Vec<(Vec<String>, i32, &str)> = vec![
        (
            vec![
                "press".into(),
                "-c".into(),
                empty.to_string_lossy().into_owned(),
            ],
            1,
            "no project detected in",
        ),
        (
            vec![
                "press".into(),
                "-r".into(),
                "/nonexistent-tebako-root".into(),
                "-e".into(),
                "x.rb".into(),
            ],
            107,
            "[107]",
        ),
        (
            vec![
                "press".into(),
                "-r".into(),
                fixture.to_string_lossy().into_owned(),
                "-e".into(),
                "/etc/passwd".into(),
            ],
            114,
            "[114]",
        ),
        (
            vec![
                "press".into(),
                "-r".into(),
                fixture.to_string_lossy().into_owned(),
                "-e".into(),
                "test.rb".into(),
                "-R".into(),
                "9.9.9".into(),
            ],
            110,
            "[110]",
        ),
        (
            vec![
                "press".into(),
                "-r".into(),
                fixture.to_string_lossy().into_owned(),
                "-e".into(),
                "test.rb".into(),
                "-R".into(),
                "3.3".into(),
            ],
            109,
            "[109]",
        ),
        (
            vec![
                "press".into(),
                "-r".into(),
                fixture.to_string_lossy().into_owned(),
                "-e".into(),
                "test.rb".into(),
                "-m".into(),
                "runtime".into(),
            ],
            133,
            "[133]",
        ),
        (
            vec![
                "press".into(),
                "-r".into(),
                fixture.to_string_lossy().into_owned(),
                "-e".into(),
                "test.rb".into(),
                "-m".into(),
                "classic".into(),
            ],
            255,
            "later tebako-rs milestone",
        ),
    ];
    for (args, want_code, want_text) in cases {
        let (code, out) = run(Command::new(tebako_bin()).args(&args));
        assert_eq!(code, want_code, "args {args:?}:\n{out}");
        assert!(
            out.contains(want_text),
            "args {args:?} want '{want_text}':\n{out}"
        );
    }
    let _ = std::fs::remove_dir_all(&empty);
}

// ---------------------------------------------------------------------
// Golden: side-by-side with the reference Ruby gem's lean press
// ---------------------------------------------------------------------

struct GoldenGem {
    root: PathBuf,
    version: String,
}

fn reference_gem() -> Option<GoldenGem> {
    let dir = std::env::var("TEBAKO_REFERENCE_GEM").ok()?;
    let root = fs::canonicalize(dir).ok()?;
    if !root.join("lib").join("tebako.rb").is_file() || !root.join("exe").join("tebako").is_file() {
        eprintln!("skipping golden: {root:?} is not a reference gem checkout");
        return None;
    }
    // thor is the gem's only non-stdlib dependency
    let (code, _) = run(Command::new("ruby").args(["-e", "require \"thor\""]));
    if code != 0 {
        eprintln!("skipping golden: host ruby lacks the thor gem");
        return None;
    }
    let version_rb = fs::read_to_string(root.join("lib").join("tebako").join("version.rb")).ok()?;
    let version = version_rb.split('"').nth(1).unwrap_or_default().to_string();
    if version != tebako_cli::DEFAULT_TEBAKO_VERSION {
        eprintln!(
            "skipping golden: reference gem is {version}, the CLI presses with {}",
            tebako_cli::DEFAULT_TEBAKO_VERSION
        );
        return None;
    }
    Some(GoldenGem { root, version })
}

/// Seed the gem's cache version file so its version_cache_check stays
/// silent ("<version> at <gem source>").
fn seed_gem_version_file(gem: &GoldenGem, prefix: &Path) {
    let deps = prefix.join("deps");
    fs::create_dir_all(&deps).unwrap();
    fs::write(
        deps.join(".environment.version"),
        format!("{} at {}", gem.version, gem.root.display()),
    )
    .unwrap();
}

fn gem_press_command(gem: &GoldenGem, env: &PressEnv, entry: &str, output: &Path) -> Command {
    let mut cmd = Command::new("ruby");
    cmd.arg("-I")
        .arg(gem.root.join("lib"))
        .arg(gem.root.join("exe").join("tebako"))
        .arg("press")
        .arg("-r")
        .arg(&env.root)
        .arg("-e")
        .arg(entry)
        .arg("-o")
        .arg(output)
        .arg("-p")
        .arg(&env.prefix);
    cmd
}

/// Lines that legitimately differ between the two presses:
/// - the RuntimeSdk provisioning (the documented deviation: the CLI does
///   not download the ruby src release — pure-ruby deploys never need
///   it);
/// - the `--tebako-extract` layout extraction, which only the FIRST
///   press on a cold runtime cache performs (whichever tool runs first —
///   an environment-state difference, not a behavioral one);
/// - the image build lines: the gem shells out to mkdwarfs ("-- Running
///   mkdwarfs script" + the "   ... @ <mkdwarfs> ..." echo) while the CLI
///   builds in-process ("-- Building dwarfs image ..." — the gem's
///   capitalized "-- Building DwarFS image" spelling is the oracle's) —
///   the owner rule is no mkdwarfs anywhere on the Rust side. The golden
///   rs press pins `--format dwarfs` (like-for-like with the dwarfs-only
///   gem; the CLI default is limnifs, spec 20 §6);
/// - the bundler deploy ops the gem still emits but the CLI dropped
///   (roadmap 25 items 4–5): the `force_ruby_platform` config op and the
///   install op's `--prefer-local` (the retired dependency API / the
///   unported RuntimeSdk — see the README's deviation entry);
/// - the `/private` prefix macOS adds when a path is canonicalized: the
///   CLI's ScenarioManager canonicalizes the root, the gem prints it as
///   passed (a path spelling difference, not a behavioral one).
fn normalize_press_log(log: &str) -> String {
    log.lines()
        .filter(|line| {
            let gem_image_build = line.starts_with("-- Running mkdwarfs script")
                || (line.starts_with("   ... @ ") && line.contains("mkdwarfs"));
            !line.starts_with("-- Provisioning the runtime SDK")
                && !line.starts_with("   ... tfs-ruby-")
                && !line.contains(" --tebako-extract ")
                && !line.starts_with("-- Building DwarFS image")
                && !line.starts_with("-- Building dwarfs image")
                && !line.contains("bundle config set --local force_ruby_platform")
                && !gem_image_build
        })
        .map(|line| {
            line.replace(" --prefer-local", "")
                .replace("/private/var/", "/var/")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The reference gem still shells out to mkdwarfs; it is provisioned for
/// its press only (TEBAKO_MKDWARFS or PATH).
fn mkdwarfs_for_gem() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("TEBAKO_MKDWARFS") {
        if Path::new(&p).is_file() {
            return Some(PathBuf::from(p));
        }
    }
    let path_var = std::env::var("PATH").ok()?;
    for dir in path_var.split(if cfg!(windows) { ';' } else { ':' }) {
        let candidate = Path::new(dir).join("mkdwarfs");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn golden_scenario(gem: &GoldenGem, tag: &str, fixture: &str, entry: &str, expect: &str) {
    let Some(env) = press_env(tag, fixture) else {
        return;
    };
    let package = env.work.join("pkg");

    // The gem errors 128 without <prefix>/deps/bin/mkdwarfs*; the CLI
    // needs nothing (in-process Writer).
    let mkdwarfs = mkdwarfs_for_gem().expect("golden requires mkdwarfs for the reference gem");
    let deps_bin = env.prefix.join("deps").join("bin");
    fs::create_dir_all(&deps_bin).unwrap();
    fs::copy(&mkdwarfs, deps_bin.join(mkdwarfs.file_name().unwrap())).unwrap();

    seed_gem_version_file(gem, &env.prefix);
    let (code, gem_log) = run(&mut gem_press_command(gem, &env, entry, &package));
    assert!(code == 0, "reference gem press failed:\n{gem_log}");
    let (code, gem_out) = run(&mut Command::new(&package));
    assert_eq!(code, 0, "gem-pressed binary failed:\n{gem_out}");

    // The gem's press left its own version key; re-seed the CLI's so its
    // cache guard stays silent as well. The rs press pins `--format
    // dwarfs`: the golden compares like-for-like against the dwarfs-only
    // reference gem (the CLI default is limnifs, spec 20 §6).
    seed_rs_version_file(&env.prefix);
    let (code, rs_log) = run(press_command(&env, entry, &package)
        .arg("--format")
        .arg("dwarfs"));
    assert!(code == 0, "tebako-rs press failed:\n{rs_log}");
    // The run half gates on the published runtime line: on macOS the rs
    // press output is ad-hoc-signed by construction (spec 31 §1.2), which
    // a driver predating the logical-EOF trailer locator cannot read
    // (spec 02 §1). The press-log parity below asserts regardless.
    let rs_out = if published_runtime_runs_press_output() {
        let (code, rs_out) = run(&mut Command::new(&package));
        assert_eq!(code, 0, "tebako-rs-pressed binary failed:\n{rs_out}");
        Some(rs_out)
    } else {
        None
    };

    let gem_log = normalize_press_log(&gem_log);
    let rs_log = normalize_press_log(&rs_log);
    assert_eq!(
        gem_log.trim_end(),
        rs_log.trim_end(),
        "press outputs diverge (gem left, tebako-rs right)"
    );
    if let Some(rs_out) = rs_out {
        assert_eq!(gem_out, rs_out, "packaged binary outputs diverge");
        assert!(
            rs_out.contains(expect),
            "unexpected binary output: {rs_out}"
        );
    }
}

#[test]
fn golden_side_by_side_with_the_gem() {
    let _guard = press_lock().lock().unwrap();
    if !e2e_allowed() || mkdwarfs_for_gem().is_none() {
        eprintln!("skipping golden: e2e disabled or no mkdwarfs for the reference gem");
        return;
    }
    let Some(gem) = reference_gem() else {
        return;
    };
    golden_scenario(
        &gem,
        "golden-simple",
        "test-00",
        "test.rb",
        "Hello!  This is test-00 talking from inside DwarFS",
    );
    golden_scenario(
        &gem,
        "golden-gemfile",
        "gemfile-app",
        "main.rb",
        "Hello from gemfile app with rake ",
    );
}

#[test]
fn cache_version_guard_matches_the_gem() {
    // A press that fails fast (missing root) AFTER the guard ran: the
    // guard's lines must precede the error, and the guard must act.
    let run_press = |prefix: &Path, extra: &[&str]| {
        let mut cmd = Command::new(tebako_bin());
        cmd.arg("press")
            .arg("-r")
            .arg("/nonexistent-tebako-root")
            .arg("-e")
            .arg("x.rb")
            .arg("-p")
            .arg(prefix)
            .args(extra);
        run(&mut cmd)
    };

    // Fresh prefix: "not recognized" + clean_cache (both lines), then 107.
    let work = workdir("vcache-fresh");
    let prefix = work.join("prefix");
    let (code, out) = run_press(&prefix, &[]);
    assert_eq!(code, 107, "{out}");
    assert!(
        out.contains(
            "CMake cache version was not recognized, cleaning up\nCleaning tebako packaging environment\n"
        ),
        "{out}"
    );

    // Stale version: "created by a gem version" + clean_cache.
    let work = workdir("vcache-stale");
    let prefix = work.join("prefix");
    let deps = prefix.join("deps");
    fs::create_dir_all(&deps).unwrap();
    fs::write(deps.join(".environment.version"), "0.0.0 at somewhere").unwrap();
    fs::create_dir_all(prefix.join("o")).unwrap();
    let (code, out) = run_press(&prefix, &[]);
    assert_eq!(code, 107, "{out}");
    assert!(
        out.contains(&format!(
            "Tebako cache was created by a gem version 0.0.0 and cannot be used for gem version {}",
            tebako_cli::DEFAULT_TEBAKO_VERSION
        )),
        "{out}"
    );
    assert!(!deps.exists(), "stale cache must be cleaned");
    assert!(!prefix.join("o").exists(), "stale output must be cleaned");

    // Foreign source: "different source directory" + clean_output only.
    let work = workdir("vcache-foreign");
    let prefix = work.join("prefix");
    let deps = prefix.join("deps");
    fs::create_dir_all(&deps).unwrap();
    fs::write(
        deps.join(".environment.version"),
        format!(
            "{} at /some/other/source",
            tebako_cli::DEFAULT_TEBAKO_VERSION
        ),
    )
    .unwrap();
    fs::create_dir_all(prefix.join("o")).unwrap();
    let (code, out) = run_press(&prefix, &[]);
    assert_eq!(code, 107, "{out}");
    assert!(
        out.contains(
            "CMake cache was created for a different source directory '/some/other/source'"
        ),
        "{out}"
    );
    assert!(deps.exists(), "deps survive a source mismatch");
    assert!(!prefix.join("o").exists(), "output is cleaned");

    // Own key: silent. Devmode: silent even with a foreign key.
    let work = workdir("vcache-own");
    let prefix = work.join("prefix");
    let deps = prefix.join("deps");
    fs::create_dir_all(&deps).unwrap();
    fs::write(
        deps.join(".environment.version"),
        format!(
            "{} at {}",
            tebako_cli::DEFAULT_TEBAKO_VERSION,
            env!("CARGO_MANIFEST_DIR")
        ),
    )
    .unwrap();
    let (code, out) = run_press(&prefix, &[]);
    assert_eq!(code, 107, "{out}");
    assert!(!out.contains("CMake cache"), "{out}");

    let (code, out) = run_press(&prefix, &["-D"]);
    assert_eq!(code, 107, "{out}");
    assert!(!out.contains("CMake cache"), "{out}");
}

// ---------------------------------------------------------------------
// item 30b e2e (gated on TEBAKO_IMAGE_FIXTURES = the tebako-runtime-ruby
// runtime-packages dir holding the real interpreter + .tfs/.dwarfs
// images): press against a file:// mirror whose index carries the image
// entry, then a cold first run — the bootstrap resolves interpreter +
// image, the app runs, and the cache holds the image + markers only.
// ---------------------------------------------------------------------

fn image_era_fixture(tag: &str) -> Option<(PathBuf, String, String, String)> {
    let dir = std::env::var("TEBAKO_IMAGE_FIXTURES")
        .ok()
        .map(PathBuf::from)?;
    let plat = tebako_cli::options::host_platform().ok()?;
    let ver = tebako_cli::DEFAULT_TEBAKO_VERSION;
    if !runtime_line_is_post_flip(ver) {
        eprintln!(
            "skipping {tag}: runtime line {ver} predates the post-flip floor {}.{}.{} — the fixture runtime's embedded driver cannot read this CLI's payloads yet",
            POST_FLIP_RUNTIME_FLOOR.0, POST_FLIP_RUNTIME_FLOOR.1, POST_FLIP_RUNTIME_FLOOR.2
        );
        return None;
    }
    let ruby = tebako_cli::scenario::DEFAULT_RUBY_VERSION;
    // Find the fixture pair by pattern, never a hand-built name: the
    // asset grammar moves between eras (the 0.17 line carries the
    // language segment), and a constructed name silently rots
    // (tebako#1059's CI red).
    let exe_src = std::fs::read_dir(&dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .find(|n| {
            n.starts_with(&format!("tebako-runtime-{ver}-"))
                && n.ends_with(&format!("-{plat}"))
                && n.contains(&format!("-{ruby}-"))
        })
        .map(|n| dir.join(&n))?;
    let asset = exe_src.file_name()?.to_string_lossy().into_owned();
    let image_name = format!("{asset}.tfs");
    let img_src = [dir.join(&image_name), dir.join(format!("{asset}.dwarfs"))]
        .into_iter()
        .find(|p| p.is_file());
    let Some(img_src) = img_src else {
        eprintln!(
            "skipping {tag}: no runtime image fixture in {}",
            dir.display()
        );
        return None;
    };
    if !exe_src.is_file() {
        eprintln!(
            "skipping {tag}: no runtime executable fixture in {}",
            dir.display()
        );
        return None;
    }

    let work = workdir(tag);
    let mirror_root = work.join("mirror");
    let mirror = mirror_root.join(format!("v{ver}"));
    fs::create_dir_all(&mirror).unwrap();
    fs::copy(&exe_src, mirror.join(&asset)).unwrap();
    fs::copy(&img_src, mirror.join(&image_name)).unwrap();
    let sha_exe = sha256_hex(&mirror.join(&asset));
    let sha_img = sha256_hex(&mirror.join(&image_name));
    fs::write(
        mirror.join("manifest.json"),
        format!(
            "[\n  {{\n    \"tebako_version\": \"{ver}\",\n    \"contract_era\": 2,\n    \"contract_version\": 2,\n    \"mount_root\": \"/__tfs__\",\n    \"ruby_version\": \"{ruby}\",\n    \"platform\": \"{plat}\",\n    \"filename\": \"{asset}\",\n    \"sha256\": \"{sha_exe}\",\n    \"size_bytes\": 1,\n    \"image\": {{\"filename\": \"{image_name}\", \"sha256\": \"{sha_img}\", \"size_bytes\": 1}}\n  }}\n]\n"
        ),
    )
    .unwrap();
    fs::write(
        mirror.join("SHA256SUMS.txt"),
        format!("{sha_exe}  {asset}\n{sha_img}  {image_name}\n"),
    )
    .unwrap();
    Some((
        work,
        mirror_root.to_string_lossy().into_owned(),
        asset,
        image_name,
    ))
}

fn sha256_hex(path: &Path) -> String {
    use sha2::Digest;
    let bytes = fs::read(path).unwrap();
    let digest = sha2::Sha256::digest(&bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn press_against_mirror(
    work: &Path,
    fixture: &str,
    entry: &str,
    package: &Path,
    mirror_root: &str,
    extra_env: &[(String, String)],
) -> (i32, String) {
    let root = work.join("root");
    copy_dir(&fixtures().join(fixture), &root);
    let prefix = work.join("prefix");
    fs::create_dir_all(prefix.join("deps")).unwrap();
    seed_rs_version_file(&prefix);
    let mut cmd = Command::new(tebako_bin());
    cmd.arg("press")
        .arg("-r")
        .arg(&root)
        .arg("-e")
        .arg(entry)
        .arg("-o")
        .arg(package)
        .arg("-p")
        .arg(&prefix)
        .arg("-R")
        .arg(tebako_cli::scenario::DEFAULT_RUBY_VERSION)
        .env(
            "TEBAKO_RUNTIME_MIRROR",
            tebako_http::file_url(Path::new(&mirror_root)),
        )
        .env("TEBAKO_HOME", work.join("home"));
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
    cmd.env("TEBAKO_BOOTSTRAP", dogfood_bootstrap());
    run(&mut cmd)
}

#[test]
fn image_era_press_and_cold_run() {
    let _guard = press_lock().lock().unwrap();
    if !e2e_allowed() {
        return;
    }
    let Some((work, mirror_root, asset, image_name)) = image_era_fixture("image-era") else {
        return;
    };
    let home = work.join("home");
    let package = work.join("pkg");

    // Press (simple script): the runtime image is extracted in-process.
    let (code, log) =
        press_against_mirror(&work, "test-00", "test.rb", &package, &mirror_root, &[]);
    assert!(code == 0, "press failed:\n{log}");
    assert!(
        log.contains("extracting the runtime image"),
        "press must seed from the image:\n{log}"
    );

    // The trailer carries the `;image` flag.
    let mut f = fs::File::open(&package).unwrap();
    let manifest = tpkg::read_from(&mut f).unwrap();
    let runtime_ref = manifest.runtime_ref_str().unwrap().to_string();
    assert!(
        runtime_ref.contains(";image"),
        "runtime_ref must carry the ;image flag: {runtime_ref}"
    );

    // The press installed the image into the cache (bootstrap interop).
    let entry_dir = home.join("runtimes").join(format!(
        "ruby-{}-{}-{}",
        tebako_cli::scenario::DEFAULT_RUBY_VERSION,
        tebako_cli::DEFAULT_TEBAKO_VERSION,
        tebako_cli::options::host_platform().unwrap()
    ));
    assert!(entry_dir.join(&asset).is_file(), "interpreter missing");
    assert!(entry_dir.join(&image_name).is_file(), "image missing");
    assert!(
        entry_dir.join(format!("{image_name}.sha256")).is_file(),
        "trusted marker missing"
    );
    assert!(
        !entry_dir.join("layout").exists(),
        "no extracted tree in the cache"
    );

    // Cold run: wipe the cache — the bootstrap downloads interpreter +
    // image from the mirror and the app runs.
    if published_runtime_runs_press_output() {
        fs::remove_dir_all(&home).unwrap();
        let mut cold = Command::new(&package);
        cold.env(
            "TEBAKO_RUNTIME_MIRROR",
            tebako_http::file_url(Path::new(&mirror_root)),
        )
        .env("TEBAKO_HOME", &home);
        let (code, out) = run(&mut cold);
        assert_eq!(code, 0, "cold run failed:\n{out}");
        assert!(
            out.contains("Hello!  This is test-00 talking from inside DwarFS"),
            "{out}"
        );
    }

    // The cache holds interpreter + immutable image + markers — nothing else.
    assert!(entry_dir.join(&asset).is_file());
    let image = entry_dir.join(&image_name);
    assert!(image.is_file());
    assert!(entry_dir.join(format!("{image_name}.sha256")).is_file());
    assert!(entry_dir.join(format!("{image_name}.origin")).is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(&image).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o444, "image must be read-only: {mode:o}");
    }
    assert!(
        !entry_dir.join("layout").exists(),
        "no extracted tree in the cache"
    );

    // The runtime executes a stub from the standalone image (the driver
    // mounts it, zero driver change): wrap the image as a tpkg package
    // and hand it over via the v1 --tebako-image mechanism.
    let base = work.join("empty.base");
    fs::write(&base, b"").unwrap();
    let wrapped = work.join("wrapped-runtime.pkg");
    tebako_pkg::bundle_exact(
        &base,
        &[tebako_pkg::PackageImage {
            path: entry_dir.join(&image_name),
            mount_point: "/__tfs__".to_string(),
            format_id: tpkg::TPKG_FORMAT_DWARFS,
        }],
        &wrapped,
        &tebako_pkg::PackageOptions {
            runtime_ref: runtime_ref.clone(),
            package_flags: tpkg::TPKG_FLAG_LEAN,
            launcher_abi: 1,
            ..Default::default()
        },
    )
    .unwrap();
    let mut wrapped_run = Command::new(entry_dir.join(&asset));
    wrapped_run
        .arg("--tebako-image")
        .arg(format!("{}:0:/__tfs__", wrapped.display()));
    let (code, out) = run(&mut wrapped_run);
    assert_eq!(code, 0, "standalone image mount failed:\n{out}");
    assert!(
        out.contains("Tebako runtime stub"),
        "the runtime image's own stub must execute from the mount:\n{out}"
    );
}

/// The first runtime line whose embedded driver reads post-flip
/// limnifs payloads (the limnifs 0.3.0 flip, spec 20 §8). The driver
/// lives INSIDE the published runtime exe, so its limnifs reader is
/// only as new as that exe's own build: a pre-flip runtime EINVALs
/// the post-flip payloads this CLI presses — fail-closed by design.
/// The official-pair e2es re-activate by themselves once
/// DEFAULT_TEBAKO_VERSION names a post-flip runtime line. (Interim
/// floor: the runtime manifest's declared format floor replaces this
/// version check — spec 20 §8 negotiation.)
const POST_FLIP_RUNTIME_FLOOR: (u64, u64, u64) = (0, 16, 11);

fn parse_runtime_line(ver: &str) -> (u64, u64, u64) {
    let mut parts = ver.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

fn runtime_line_at_least(ver: &str, floor: (u64, u64, u64)) -> bool {
    parse_runtime_line(ver) >= floor
}

fn runtime_line_is_post_flip(ver: &str) -> bool {
    runtime_line_at_least(ver, POST_FLIP_RUNTIME_FLOOR)
}

/// The first runtime line whose embedded driver locates the trailer by
/// spec 02 §1's LOGICAL EOF — required to RUN macOS press output: the
/// CLI ad-hoc signs it (spec 31 §1.2 — an unsigned arm64 Mach-O is
/// killed at exec), and codesign appends the code-signature superblob
/// AFTER the trailer, so the driver must find the trailer before the
/// superblob. A pre-locator driver reads the physical EOF, finds
/// superblob bytes, and EINVALs the payload mount. The macOS run halves
/// re-activate by themselves once DEFAULT_TEBAKO_VERSION names this
/// line; pressing is unaffected (it never involves a runtime). The
/// VALUE flows from tebako-resolve — the single owner (press refuses a
/// codesigned output below it, tebako#738); never hand-copy it here.
fn signed_pkg_runtime_floor() -> (u64, u64, u64) {
    parse_runtime_line(tebako_cli::SIGNED_PKG_RUNTIME_FLOOR)
}

/// True when the published runtime line can RUN this CLI's press output.
/// Off macOS the output is unsigned and any post-flip driver reads it;
/// on macOS the ad-hoc-signed output needs the logical-EOF trailer
/// locator in the runtime's embedded driver.
fn published_runtime_runs_press_output() -> bool {
    if !cfg!(target_os = "macos") {
        return true;
    }
    let ver = tebako_cli::DEFAULT_TEBAKO_VERSION;
    if runtime_line_at_least(ver, signed_pkg_runtime_floor()) {
        return true;
    }
    eprintln!(
        "skipping the packaged run: runtime line {ver} predates the signed-package floor {} — the published runtime's embedded driver cannot locate the trailer of a codesigned package (spec 02 §1's logical EOF) yet",
        tebako_cli::SIGNED_PKG_RUNTIME_FLOOR
    );
    false
}

/// True when the published runtime line can execute this CLI's DEFAULT
/// (limnifs) payloads. The packaged-run half of the default-press e2es
/// gates on this: pressing never involves a runtime, but running the
/// package resolves the PUBLISHED runtime — whose embedded driver is
/// only as new as that release. Pre-flip that driver EINVALs the
/// limnifs slots (fail-closed by design, spec 20 §8), so execution
/// skips until DEFAULT_TEBAKO_VERSION names a post-flip line. The press
/// half — format hint included — asserts regardless. On macOS the run
/// additionally needs the signed-package locator floor (the CLI ad-hoc
/// signs its press output; spec 31 §1.2).
fn published_runtime_reads_default_payloads() -> bool {
    let ver = tebako_cli::DEFAULT_TEBAKO_VERSION;
    if !runtime_line_is_post_flip(ver) {
        eprintln!(
            "skipping the packaged run: runtime line {ver} predates the post-flip floor {}.{}.{} — the published runtime's embedded driver cannot read this CLI's limnifs payloads yet",
            POST_FLIP_RUNTIME_FLOOR.0, POST_FLIP_RUNTIME_FLOOR.1, POST_FLIP_RUNTIME_FLOOR.2
        );
        return false;
    }
    published_runtime_runs_press_output()
}

/// Build an image-era mirror from the OFFICIAL released runtime pair:
/// the released exe and its factory-imaged `.tfs` counterpart, carried
/// byte-for-byte — resolution (item 30b) installs the image as the exe's
/// sibling in the same cache entry.
fn official_pair_fixture(tag: &str) -> Option<(PathBuf, String, String, String)> {
    let plat = tebako_cli::options::host_platform().ok()?;
    let ver = tebako_cli::DEFAULT_TEBAKO_VERSION;
    if !runtime_line_is_post_flip(ver) {
        eprintln!(
            "skipping official-pair fixture: runtime line {ver} predates the post-flip floor {}.{}.{} — the published runtime's embedded driver cannot read this CLI's payloads yet",
            POST_FLIP_RUNTIME_FLOOR.0, POST_FLIP_RUNTIME_FLOOR.1, POST_FLIP_RUNTIME_FLOOR.2
        );
        return None;
    }
    let ruby = tebako_cli::scenario::DEFAULT_RUBY_VERSION;

    let work = workdir(tag);
    let mirror_root = work.join("mirror");
    let mirror = mirror_root.join(format!("v{ver}"));
    fs::create_dir_all(&mirror).unwrap();

    // Resolve the official runtime pair through the CLI itself (live
    // download or the shared cache); resolve_runtime installs — and on a
    // stale entry backfills — the runtime image (item 30b) next to the
    // exe in the same cache entry.
    let resolver = tebako_cli::resolve::Resolver::new();
    let resolved = resolver.resolve_runtime(ruby, &plat, ver).ok()?;
    // The names come from the resolved pair, never a hand-built spelling:
    // the asset grammar moves between eras (the 0.17 line carries the
    // language segment), and a constructed name silently rots (the
    // tebako#1059 CI red).
    let asset = resolved
        .executable
        .file_name()?
        .to_string_lossy()
        .into_owned();
    let image_name = resolved.image.as_ref()?.filename.clone();
    fs::copy(&resolved.executable, mirror.join(&asset)).unwrap();

    // The official image: the factory-imaged counterpart of this exact
    // exe, copied untouched from the resolved cache entry — the mirror's
    // pair is byte-for-byte the release's own.
    let image_ref = resolved
        .image
        .expect("image-era runtime resolution must yield the image reference");
    assert_eq!(image_ref.filename, image_name);
    let image_src = resolved.executable.with_file_name(&image_name);
    fs::copy(&image_src, mirror.join(&image_name))
        .unwrap_or_else(|e| panic!("official image missing at {}: {e}", image_src.display()));

    let sha_exe = sha256_hex(&mirror.join(&asset));
    let sha_img = sha256_hex(&mirror.join(&image_name));
    fs::write(
        mirror.join("manifest.json"),
        format!(
            "[\n  {{\n    \"tebako_version\": \"{ver}\",\n    \"contract_era\": 2,\n    \"contract_version\": 2,\n    \"mount_root\": \"/__tfs__\",\n    \"ruby_version\": \"{ruby}\",\n    \"platform\": \"{plat}\",\n    \"filename\": \"{asset}\",\n    \"sha256\": \"{sha_exe}\",\n    \"size_bytes\": 1,\n    \"image\": {{\"filename\": \"{image_name}\", \"sha256\": \"{sha_img}\", \"size_bytes\": 1}}\n  }}\n]\n"
        ),
    )
    .unwrap();
    fs::write(
        mirror.join("SHA256SUMS.txt"),
        format!("{sha_exe}  {asset}\n{sha_img}  {image_name}\n"),
    )
    .unwrap();
    Some((
        work,
        mirror_root.to_string_lossy().into_owned(),
        asset,
        image_name,
    ))
}

#[test]
fn image_era_full_flow_official_pair() {
    let _guard = press_lock().lock().unwrap();
    if !e2e_allowed() {
        return;
    }
    let Some((work, mirror_root, _asset, image_name)) = official_pair_fixture("image-era-official")
    else {
        eprintln!("skipping official-pair image-era e2e: runtime resolution failed");
        return;
    };
    let home = work.join("home");
    let entry_dir = home.join("runtimes").join(format!(
        "ruby-{}-{}-{}",
        tebako_cli::scenario::DEFAULT_RUBY_VERSION,
        tebako_cli::DEFAULT_TEBAKO_VERSION,
        tebako_cli::options::host_platform().unwrap()
    ));

    let runnable = published_runtime_runs_press_output();
    for (fixture, entry, expect) in [
        (
            "test-00",
            "test.rb",
            "Hello!  This is test-00 talking from inside DwarFS",
        ),
        (
            "gemfile-app",
            "main.rb",
            "Hello from gemfile app with rake ",
        ),
    ] {
        let package = work.join(format!("pkg-{fixture}"));
        let (code, log) = press_against_mirror(&work, fixture, entry, &package, &mirror_root, &[]);
        assert!(code == 0, "{fixture} press failed:\n{log}");
        if !runnable {
            continue;
        }

        // Cold run: wipe the cache; the bootstrap resolves interpreter +
        // image from the mirror and the app runs.
        fs::remove_dir_all(&home).unwrap();
        let mut cold = Command::new(&package);
        cold.env(
            "TEBAKO_RUNTIME_MIRROR",
            tebako_http::file_url(Path::new(&mirror_root)),
        )
        .env("TEBAKO_HOME", &home);
        let (code, out) = run(&mut cold);
        assert_eq!(code, 0, "{fixture} cold run failed:\n{out}");
        assert!(out.contains(expect), "{fixture}: {out}");
        assert!(
            entry_dir.join(&image_name).is_file(),
            "{fixture}: image missing"
        );
        assert!(
            !entry_dir.join("layout").exists(),
            "{fixture}: no extracted tree"
        );
    }
}

// ---------------------------------------------------------------------
// roadmap 25 e2e: native-extension deploy. A Gemfile app whose vendored
// toyext gem carries a C extension presses against an image-era runtime:
// the deploy provisions the runtime SDK (headers replayed from the
// runtime's own configure provenance + a symbol stub from its exported
// symbols) and the extension builds inside the runtime's own ruby — the
// built artifact lands in the app image at its gem-correct path and
// loads from the memfs at runtime.
// ---------------------------------------------------------------------

/// Mirror the ruby src release the runtime was built from into a local
/// directory, so the press exercises the SDK's file:// fetch path
/// (TEBAKO_OFFLINE-compatible) while still sha-verifying against the
/// release's real SHA256SUMS.
fn sdk_mirror_fixture(work: &Path, ruby: &str) -> Option<PathBuf> {
    let mirror = work.join("sdk-mirror");
    let release = mirror.join(tebako_cli::sdk::DEFAULT_SRC_RELEASE);
    fs::create_dir_all(&release).unwrap();
    let base = format!(
        "{}/{}",
        tebako_cli::sdk::DEFAULT_MIRROR,
        tebako_cli::sdk::DEFAULT_SRC_RELEASE
    );
    let sums = tebako_http::get_text(&format!("{base}/SHA256SUMS")).ok()?;
    fs::write(release.join("SHA256SUMS"), &sums).unwrap();
    let filename = format!("tfs-ruby-{ruby}-src.tar.gz");
    let tarball = tebako_http::get(&format!("{base}/{filename}")).ok()?;
    fs::write(release.join(filename), &tarball).unwrap();
    Some(mirror)
}

/// Run the runtime against a throwaway driver image whose /local/stub.rb
/// is `stub_source` — the same launcher-ABI handoff the CLI's deploy uses
/// (the driver image is the full runtime layout plus the stub). No jail is
/// installed, so the stub reads/writes host paths directly.
fn runtime_driver_exec(
    work: &Path,
    layout_src: &Path,
    runtime: &Path,
    stub_source: &str,
) -> (i32, String) {
    let seed = work.join("driver-seed");
    let _ = fs::remove_dir_all(&seed);
    copy_dir(layout_src, &seed);
    fs::write(seed.join("local").join("stub.rb"), stub_source).unwrap();
    let image = work.join("driver.tfs");
    let _ = fs::remove_file(&image);
    let mut writer = dwarfs_t::Writer::new(dwarfs_t::WriterOptions::default()).unwrap();
    writer.add_tree(&seed, "/").unwrap();
    writer.write(&image).unwrap();
    let base = work.join("driver.base");
    fs::write(&base, b"").unwrap();
    let pkg = work.join("driver.pkg");
    let _ = fs::remove_file(&pkg);
    tebako_pkg::bundle_exact(
        &base,
        &[tebako_pkg::PackageImage {
            path: image,
            mount_point: "/__tfs__".to_string(),
            format_id: tpkg::TPKG_FORMAT_DWARFS,
        }],
        &pkg,
        &tebako_pkg::PackageOptions {
            runtime_ref: "ruby@3.3.7;tebako=0.15.9".to_string(),
            package_flags: tpkg::TPKG_FLAG_LEAN,
            launcher_abi: 1,
            ..Default::default()
        },
    )
    .unwrap();
    let mut cmd = Command::new(runtime);
    // The v2 handoff needs the entry explicitly (spec 17 §1 — without it
    // the boot is the smoke form and the stub never runs; see deploy.rs).
    cmd.arg("--tebako-image")
        .arg(format!("{}:0:/__tfs__", pkg.display()))
        .arg("--tebako-entry")
        .arg("/local/stub.rb");
    run(&mut cmd)
}

/// Seed the driver image's runtime layout (`work/layout-src`): extract
/// the mirror's env image through the tfs C ABI — the same mechanism the
/// packager's `extract_runtime_image` uses. The driver image must carry
/// the layout itself (the released exe's baked-in driver mounts exactly
/// one image at the runtime root; there is no TEBAKO_RUNTIME_IMAGE here).
fn seed_layout_src(work: &Path, mirror_root: &str, image_name: &str) -> PathBuf {
    let layout = work.join("layout-src");
    let _ = fs::remove_dir_all(&layout);
    fs::create_dir_all(&layout).unwrap();
    let image = Path::new(mirror_root)
        .join(format!("v{}", tebako_cli::DEFAULT_TEBAKO_VERSION))
        .join(image_name);
    let image_c = std::ffi::CString::new(image.to_string_lossy().as_bytes()).unwrap();
    let mount = std::ffi::CString::new("/mnt").unwrap();
    let dest = std::ffi::CString::new(layout.to_string_lossy().as_bytes()).unwrap();
    unsafe {
        assert_eq!(
            tfs::c_api::tebako_fs_init_from_file(image_c.as_ptr(), mount.as_ptr()),
            0,
            "env image mount failed for {}",
            image.display()
        );
        assert_eq!(
            tfs::c_api::tebako_fs_extract_all(dest.as_ptr()),
            0,
            "env image extraction failed for {}",
            image.display()
        );
        tfs::c_api::tebako_fs_unmount();
    }
    layout
}

/// Build toyext-0.1.0.gem from the fixture source with the resolved
/// runtime itself (`gem build` — no host ruby anywhere).
fn build_fixture_gem(work: &Path, mirror_root: &str, asset: &str) -> PathBuf {
    let build = work.join("gem-build");
    copy_dir(&fixtures().join("native-ext-gem"), &build);
    let runtime = Path::new(mirror_root)
        .join(format!("v{}", tebako_cli::DEFAULT_TEBAKO_VERSION))
        .join(asset);
    let stub = format!(
        "require \"rubygems\"\nrequire \"rubygems/gem_runner\"\nDir.chdir({})\nGem::GemRunner.new.run([\"build\", \"toyext.gemspec\"])\n",
        tebako_cli::deploy::rb_str(&build.to_string_lossy())
    );
    // The layout seeded here also serves the bad-fixture build below
    // (same work dir, same env image).
    let layout = seed_layout_src(work, mirror_root, &format!("{asset}.tfs"));
    let (code, out) = runtime_driver_exec(work, &layout, &runtime, &stub);
    assert_eq!(code, 0, "gem build failed:\n{out}");
    let gem = build.join("toyext-0.1.0.gem");
    assert!(gem.is_file(), "gem build produced no artifact:\n{out}");
    gem
}

#[test]
fn native_ext_press_builds_and_packages() {
    let _guard = press_lock().lock().unwrap();
    if !e2e_allowed() {
        return;
    }
    let Some((work, mirror_root, asset, _image_name)) = official_pair_fixture("native-ext") else {
        eprintln!("skipping native-ext e2e: runtime resolution failed");
        return;
    };
    let Some(sdk_mirror) = sdk_mirror_fixture(&work, tebako_cli::scenario::DEFAULT_RUBY_VERSION)
    else {
        eprintln!("skipping native-ext e2e: cannot mirror the ruby src release");
        return;
    };
    let gem = build_fixture_gem(&work, &mirror_root, &asset);

    // The app: the vendored .gem in vendor/cache satisfies the locked
    // dependency without any remote fetch (TEBAKO_OFFLINE-compatible);
    // installing a .gem builds its extension at install time (the fontist
    // path — bundler deliberately skips extension builds for path gems).
    let root = work.join("root");
    copy_dir(&fixtures().join("native-ext-app"), &root);
    let cache_dir = root.join("vendor").join("cache");
    fs::create_dir_all(&cache_dir).unwrap();
    fs::copy(&gem, cache_dir.join("toyext-0.1.0.gem")).unwrap();

    let prefix = work.join("prefix");
    fs::create_dir_all(prefix.join("deps")).unwrap();
    seed_rs_version_file(&prefix);
    let package = work.join("pkg-native-ext");
    let mut cmd = Command::new(tebako_bin());
    cmd.arg("press")
        .arg("-r")
        .arg(&root)
        .arg("-e")
        .arg("main.rb")
        .arg("-o")
        .arg(&package)
        .arg("-p")
        .arg(&prefix)
        .arg("-R")
        .arg(tebako_cli::scenario::DEFAULT_RUBY_VERSION)
        .env(
            "TEBAKO_RUNTIME_MIRROR",
            tebako_http::file_url(Path::new(&mirror_root)),
        )
        .env("TEBAKO_HOME", work.join("home"))
        .env("TEBAKO_SDK_SRC_MIRROR", tebako_http::file_url(&sdk_mirror));
    let sibling = dogfood_bootstrap();
    cmd.env("TEBAKO_BOOTSTRAP", &sibling);
    let (code, log) = run(&mut cmd);
    assert!(code == 0, "native-ext press failed:\n{log}");
    assert!(
        log.contains("-- Provisioning the runtime SDK"),
        "the press must provision the runtime SDK:\n{log}"
    );

    // The built extension sits in the app image at its gem-correct path
    // (a .gem install drops the built artifact into the gem's lib tree).
    let image = work.join("prefix").join("o").join("p").join("fs.tfs");
    // The default press writes limnifs (spec 20 §6): inspect the app
    // image through the format-neutral backend, never a format-specific
    // reader.
    let mount = tfs::mount::build_from_file(&image.to_string_lossy(), "/mnt-native-ext")
        .expect("the app image mounts");
    let ext = if cfg!(target_os = "macos") {
        "bundle"
    } else {
        "so"
    };
    let ruby_api = tebako_cli::scenario::api_version(tebako_cli::scenario::DEFAULT_RUBY_VERSION);
    let artifact = format!("lib/ruby/gems/{ruby_api}/gems/toyext-0.1.0/lib/toyext/toyext.{ext}");
    assert!(
        mount.backend.stat(&artifact).is_ok(),
        "built extension missing from the app image at {artifact}"
    );

    // Cold run: the packaged app loads the extension from the memfs.
    if published_runtime_runs_press_output() {
        let home = work.join("home-cold");
        let mut cold = Command::new(&package);
        cold.env(
            "TEBAKO_RUNTIME_MIRROR",
            tebako_http::file_url(Path::new(&mirror_root)),
        )
        .env("TEBAKO_HOME", &home);
        let (code, out) = run(&mut cold);
        assert_eq!(code, 0, "cold run failed:\n{out}");
        assert!(
            out.contains("native-ext app: toyext.answer = 42"),
            "unexpected output: {out}"
        );
    }

    // A failing extension build fails the press loudly: the deploy driver
    // exits non-zero and the ext build output tail rides the error. The
    // same prefix is reused, so the SDK is already provisioned.
    let bad_build = work.join("gem-build-bad");
    copy_dir(&fixtures().join("native-ext-gem"), &bad_build);
    fs::write(
        bad_build.join("ext").join("toyext").join("toyext.c"),
        "#error \"intentional native-ext fixture failure\"\n",
    )
    .unwrap();
    let stub = format!(
        "require \"rubygems\"\nrequire \"rubygems/gem_runner\"\nDir.chdir({})\nGem::GemRunner.new.run([\"build\", \"toyext.gemspec\"])\n",
        tebako_cli::deploy::rb_str(&bad_build.to_string_lossy())
    );
    let runtime = Path::new(&mirror_root)
        .join(format!("v{}", tebako_cli::DEFAULT_TEBAKO_VERSION))
        .join(&asset);
    // work/layout-src was seeded by build_fixture_gem above (same env image).
    let (code, out) = runtime_driver_exec(&work, &work.join("layout-src"), &runtime, &stub);
    assert_eq!(code, 0, "bad-fixture gem build failed:\n{out}");

    let root_bad = work.join("root-bad");
    copy_dir(&fixtures().join("native-ext-app"), &root_bad);
    let cache_bad = root_bad.join("vendor").join("cache");
    fs::create_dir_all(&cache_bad).unwrap();
    fs::copy(
        bad_build.join("toyext-0.1.0.gem"),
        cache_bad.join("toyext-0.1.0.gem"),
    )
    .unwrap();
    let package_bad = work.join("pkg-native-ext-bad");
    let mut cmd = Command::new(tebako_bin());
    cmd.arg("press")
        .arg("-r")
        .arg(&root_bad)
        .arg("-e")
        .arg("main.rb")
        .arg("-o")
        .arg(&package_bad)
        .arg("-p")
        .arg(&prefix)
        .arg("-R")
        .arg(tebako_cli::scenario::DEFAULT_RUBY_VERSION)
        .env(
            "TEBAKO_RUNTIME_MIRROR",
            tebako_http::file_url(Path::new(&mirror_root)),
        )
        .env("TEBAKO_HOME", work.join("home"))
        .env("TEBAKO_SDK_SRC_MIRROR", tebako_http::file_url(&sdk_mirror));
    cmd.env("TEBAKO_BOOTSTRAP", &sibling);
    let (code, log) = run(&mut cmd);
    assert_eq!(
        code, 255,
        "a failing extension build must fail the press with the gem's deploy-failure code"
    );
    assert!(
        log.contains("Failed to run"),
        "the deploy failure must surface the driver output:\n{log}"
    );
    assert!(
        log.contains("intentional native-ext fixture failure"),
        "the ext build tail must surface in the error:\n{log}"
    );
}
