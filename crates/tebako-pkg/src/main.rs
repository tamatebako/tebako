//! tebako-pkg — the tebako package (tpkg) trailer surgery CLI.
//!
//! Subcommands (the C++ tebakofs package ops, item 25's scoping: TPKG
//! TRAILER operations ONLY — generic image ops belong to the future
//! tfs-cli):
//!
//! ```text
//! tebako-pkg info [--full|--slot N|--json|--verify|--depth N|--require-signed] <archive>
//! tebako-pkg validate [--require-signed] <binary>
//! tebako-pkg bundle --bootstrap <exe> --image <img[:mountpoint]>... -o <file>
//!                    [--runtime-ref <ref>] [--lean] [--exact-mounts] [--launcher-abi <n>]
//!                    [--package-manifest <file.yaml>]
//! tebako-pkg unbundle <binary> -o <dir>
//! tebako-pkg reassemble <dir> -o <file>
//! tebako-pkg insert-image <binary> <img[:mountpoint]>
//! tebako-pkg remove-image <binary> <slot>
//! tebako-pkg set-runtime <binary> <runtime-file>
//! tebako-pkg sign [--key <keyid>|--key-file <path>] [--pqc-key <keyid>|--pqc-key-file <path>]
//!                 [--no-sums] <artifact...>
//!                  (--keyless --authority <url> --audience <aud> [--arms classical[,pqc]]
//!                   --no-sums: keyless/OIDC signing, spec 09 §11.8)
//! tebako-pkg release-index <release-ref> [--out <dir>] [--check]
//! ```
//!
//! Exit codes: 0 success, 1 any error; `info --verify` and `validate`
//! exit with the spec-15 §5 codes (0/65/70/71/72) plus 77 for the
//! spec-18 C6 contract gate (era-1 or era-mismatch refusal). Errors print
//! `Error: <cmd> failed: <message>` to stderr (matching the C++ tool).
//! The flag-less `info` output keeps byte-parity with the C++ oracle.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use tebako_pkg::{
    bundle, bundle_exact, default_mount, info, info_rich, insert_image, parse_image_spec,
    reassemble, remove_image, set_runtime, unbundle, validate, InfoOptions, PackageImage,
    PackageOptions, SignRequest,
};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        print_help();
        return ExitCode::SUCCESS;
    }

    let cmd = args[0].as_str();
    let rest = &args[1..];
    match cmd {
        "--version" | "-V" => {
            println!("tebako-pkg {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        "help" | "--help" | "-h" => {
            print_help();
            ExitCode::SUCCESS
        }
        "info" => cmd_info(rest),
        "validate" => cmd_validate(rest),
        "bundle" => cmd_bundle(rest),
        "unbundle" => cmd_unbundle(rest),
        "reassemble" => cmd_reassemble(rest),
        "insert-image" => cmd_insert_image(rest),
        "remove-image" => cmd_remove_image(rest),
        "set-runtime" => cmd_set_runtime(rest),
        "sign" => cmd_sign(rest),
        "verify" => cmd_verify(rest),
        "release-index" => cmd_release_index(rest),
        other => {
            eprintln!("Error: Unknown command: {other}");
            eprintln!("Use 'tebako-pkg help' for usage information");
            ExitCode::FAILURE
        }
    }
}

// ---------------------------------------------------------------------
// Tiny flag parser (argtable-compatible for the flags we support:
// "--name value", "--name=value", "-o value", "-o=value", "-v")
// ---------------------------------------------------------------------

#[derive(Default)]
struct Args {
    positional: Vec<String>,
    bootstrap: Option<String>,
    images: Vec<String>,
    output: Option<String>,
    runtime_ref: Option<String>,
    package_manifest: Option<String>,
    lean: bool,
    exact_mounts: bool,
    launcher_abi: Option<i64>,
    verbose: bool,
    sign: Option<SignRequest>,
    /// The key that signs the `.pqc.asc` arm (a keyid under $TEBAKO_HOME/keys).
    pqc_sign: Option<String>,
    key_file: Option<String>,
    pqc_key_file: Option<String>,
    /// sign --keyless (spec 09 §11.8): the keyless OIDC signing verb.
    keyless: bool,
    /// --authority <url>: the signing authority base URL (keyless).
    authority: Option<String>,
    /// --audience <aud>: the exact OIDC audience (keyless).
    audience: Option<String>,
    /// --arms classical[,pqc]: the requested signature arms (keyless).
    arms: Option<String>,
    no_sums: bool,
    full: bool,
    slot: Option<String>,
    json: bool,
    verify: bool,
    require_signed: bool,
    depth: Option<String>,
    /// release-index --check: audit the published monoliths against the
    /// shard-derived index (read-only).
    check: bool,
}

impl Args {
    fn parse(rest: &[String]) -> Result<Args, String> {
        let mut a = Args::default();
        let mut i = 0;
        while i < rest.len() {
            let arg = rest[i].as_str();
            let (name, mut value): (&str, Option<String>) = match arg.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (arg, None),
            };
            let mut take_value = |i: &mut usize| -> Result<String, String> {
                if let Some(v) = value.take() {
                    return Ok(v);
                }
                *i += 1;
                rest.get(*i)
                    .cloned()
                    .ok_or_else(|| format!("missing value for {name}"))
            };
            match name {
                "-v" | "--verbose" => a.verbose = true,
                "--lean" => a.lean = true,
                "--exact-mounts" => a.exact_mounts = true,
                "--full" => a.full = true,
                "--json" => a.json = true,
                "--verify" => a.verify = true,
                "--require-signed" => a.require_signed = true,
                "--check" => a.check = true,
                "--slot" => a.slot = Some(take_value(&mut i)?),
                "--depth" => a.depth = Some(take_value(&mut i)?),
                "--sign" => {
                    // --sign (press-local key) or --sign=<keyid> (a secret
                    // key from $TEBAKO_HOME/keys). The space form is not
                    // consumed: a bare --sign never eats a positional.
                    a.sign = Some(match value.take() {
                        Some(keyid) => SignRequest::Keyid(keyid),
                        None => SignRequest::PressLocal,
                    });
                }
                "--bootstrap" => a.bootstrap = Some(take_value(&mut i)?),
                "--key-file" => a.key_file = Some(take_value(&mut i)?),
                "--pqc-key-file" => a.pqc_key_file = Some(take_value(&mut i)?),
                "--keyless" => a.keyless = true,
                "--authority" => a.authority = Some(take_value(&mut i)?),
                "--audience" => a.audience = Some(take_value(&mut i)?),
                "--arms" => a.arms = Some(take_value(&mut i)?),
                "--pqc-key" => {
                    let v = take_value(&mut i)?;
                    a.pqc_sign = Some(v);
                }
                "--no-sums" => a.no_sums = true,
                "--key" => {
                    let v = take_value(&mut i)?;
                    a.sign = Some(SignRequest::Keyid(v));
                }
                "--image" => a.images.push(take_value(&mut i)?),
                "-o" | "--output" | "--out" => a.output = Some(take_value(&mut i)?),
                "--runtime-ref" => a.runtime_ref = Some(take_value(&mut i)?),
                "--package-manifest" => a.package_manifest = Some(take_value(&mut i)?),
                "--launcher-abi" => {
                    let v = take_value(&mut i)?;
                    a.launcher_abi = Some(
                        v.parse()
                            .map_err(|_| format!("invalid --launcher-abi value: {v}"))?,
                    );
                }
                _ if arg.starts_with('-') => return Err(format!("unknown option: {arg}")),
                _ => a.positional.push(arg.to_string()),
            }
            i += 1;
        }
        Ok(a)
    }

    fn need_positional(&self, n: usize, usage: &str) -> Result<(), String> {
        if self.positional.len() != n {
            return Err(format!("wrong number of arguments\nusage: {usage}"));
        }
        Ok(())
    }

    fn need_output(&self) -> Result<&String, String> {
        self.output
            .as_ref()
            .ok_or_else(|| "missing required option --output".to_string())
    }
}

fn fail(cmd: &str, msg: &str) -> ExitCode {
    eprintln!("Error: {cmd} failed: {msg}");
    ExitCode::FAILURE
}

// ---------------------------------------------------------------------
// Subcommands
// ---------------------------------------------------------------------

fn cmd_info(rest: &[String]) -> ExitCode {
    let a = match Args::parse(rest) {
        Ok(a) => a,
        Err(e) => return fail("info", &e),
    };
    if let Err(e) = a.need_positional(
        1,
        "tebako-pkg info [--full|--slot N|--json|--verify|--depth N|--require-signed] <archive>",
    ) {
        return fail("info", &e);
    }
    let binary = Path::new(&a.positional[0]);
    let opts = match info_options(&a) {
        Ok(o) => o,
        Err(e) => return fail("info", &e),
    };
    // The spec-18 C6 contract gate rides the strict path (exit 77).
    if opts.verify {
        match tebako_pkg::check_contract(binary) {
            Ok(Some(e)) => {
                eprintln!("Error: {e}");
                return ExitCode::from(e.exit_code() as u8);
            }
            Ok(None) => {}
            Err(e) => return fail("info", &e),
        }
    }
    if opts.any_rich() {
        return match info_rich(binary, &opts) {
            Ok((text, code)) => {
                print!("{text}");
                ExitCode::from(code as u8)
            }
            Err(e) => {
                eprintln!("Error: {e}");
                ExitCode::FAILURE
            }
        };
    }
    match info(binary) {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn info_options(a: &Args) -> Result<InfoOptions, String> {
    if a.require_signed && !a.verify {
        return Err("--require-signed only applies with --verify".to_string());
    }
    let slot = match &a.slot {
        Some(text) => Some(
            text.parse::<u32>()
                .map_err(|_| format!("invalid --slot value: {text}"))?,
        ),
        None => None,
    };
    let depth = match &a.depth {
        Some(text) => {
            let d = text
                .parse::<u8>()
                .map_err(|_| format!("invalid --depth value: {text} (want 0, 1 or 2)"))?;
            if d > 2 {
                return Err(format!("invalid --depth value: {text} (want 0, 1 or 2)"));
            }
            Some(d)
        }
        None => None,
    };
    Ok(InfoOptions {
        full: a.full,
        slot,
        json: a.json,
        verify: a.verify,
        require_signed: a.require_signed,
        depth,
    })
}

fn cmd_validate(rest: &[String]) -> ExitCode {
    let a = match Args::parse(rest) {
        Ok(a) => a,
        Err(e) => return fail("validate", &e),
    };
    if let Err(e) = a.need_positional(1, "tebako-pkg validate [--require-signed] <binary>") {
        return fail("validate", &e);
    }
    // The spec-18 C6 contract gate (fail-closed, exit 77): era-1 and
    // era-mismatch refusals are the typed ContractError's distinct paths.
    match tebako_pkg::check_contract(Path::new(&a.positional[0])) {
        Ok(Some(e)) => {
            eprintln!("Error: {e}");
            return ExitCode::from(e.exit_code() as u8);
        }
        Ok(None) => {}
        Err(e) => return fail("validate", &e),
    }
    match validate(Path::new(&a.positional[0]), a.require_signed) {
        Ok((text, code)) => {
            print!("{text}");
            ExitCode::from(code as u8)
        }
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_bundle(rest: &[String]) -> ExitCode {
    let a = match Args::parse(rest) {
        Ok(a) => a,
        Err(e) => return fail("bundle", &e),
    };
    if !a.positional.is_empty() {
        return fail("bundle", "unexpected positional arguments");
    }
    let output = match a.need_output() {
        Ok(o) => o.clone(),
        Err(e) => return fail("bundle", &e),
    };
    if a.images.is_empty() {
        return fail("bundle", "missing required option --image");
    }
    let Some(bootstrap) = a.bootstrap else {
        return fail("bundle", "missing required option --bootstrap");
    };
    let images: Vec<PackageImage> = a.images.iter().map(|s| parse_image_spec(s)).collect();
    // The L2 package manifest (spec 03 §6): authored YAML, embedded as
    // extension block type 2 (spec 02 §5b).
    let package_manifest = match &a.package_manifest {
        Some(path) => {
            let text = match std::fs::read_to_string(path) {
                Ok(t) => t,
                Err(e) => {
                    return fail(
                        "bundle",
                        &format!("cannot read the package manifest {path}: {e}"),
                    )
                }
            };
            match tpkg::PackageManifest::from_yaml(&text) {
                Ok(pm) => Some(pm),
                Err(e) => return fail("bundle", &format!("invalid package manifest {path}: {e}")),
            }
        }
        None => None,
    };
    let opts = PackageOptions {
        runtime_ref: a.runtime_ref.unwrap_or_default(),
        package_flags: if a.lean { tpkg::TPKG_FLAG_LEAN } else { 0 },
        launcher_abi: a
            .launcher_abi
            .map_or(0, |n| if n < 0 { 0 } else { n as u32 }),
        sign: a.sign.unwrap_or_default(),
        package_manifest,
    };
    // --exact-mounts (spec 30 §1 / spec 23 §13.6): mount points are used
    // exactly as given — an <img> with no `:mount` carries an EMPTY mount
    // point. Required when the press carries lock-claimed slots (a carried
    // runtime pair, a carried spawned-runtime pair): those slots are never
    // mounted, and recording the default `/__tfs_N__` spelling would lie in
    // the trailer.
    let result = if a.exact_mounts {
        bundle_exact(Path::new(&bootstrap), &images, Path::new(&output), &opts)
    } else {
        bundle(Path::new(&bootstrap), &images, Path::new(&output), &opts)
    };
    match result {
        Ok(()) => {
            if a.verbose {
                println!("Wrote package: {output} ({} image slot(s))", images.len());
            }
            ExitCode::SUCCESS
        }
        Err(e) => fail("bundle", &e),
    }
}

fn cmd_unbundle(rest: &[String]) -> ExitCode {
    let a = match Args::parse(rest) {
        Ok(a) => a,
        Err(e) => return fail("unbundle", &e),
    };
    if let Err(e) = a.need_positional(1, "tebako-pkg unbundle <binary> --output <dir>") {
        return fail("unbundle", &e);
    }
    let output = match a.need_output() {
        Ok(o) => o,
        Err(e) => return fail("unbundle", &e),
    };
    let binary = &a.positional[0];
    match unbundle(Path::new(binary), Path::new(output)) {
        Ok(()) => {
            if a.verbose {
                println!("Unbundled {binary} into: {output}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => fail("unbundle", &e),
    }
}

fn cmd_reassemble(rest: &[String]) -> ExitCode {
    let a = match Args::parse(rest) {
        Ok(a) => a,
        Err(e) => return fail("reassemble", &e),
    };
    if let Err(e) = a.need_positional(1, "tebako-pkg reassemble <dir> --output <file>") {
        return fail("reassemble", &e);
    }
    let output = match a.need_output() {
        Ok(o) => o,
        Err(e) => return fail("reassemble", &e),
    };
    let dir = &a.positional[0];
    match reassemble(Path::new(dir), Path::new(output)) {
        Ok(()) => {
            if a.verbose {
                println!("Reassembled {dir} into: {output}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => fail("reassemble", &e),
    }
}

fn cmd_insert_image(rest: &[String]) -> ExitCode {
    let a = match Args::parse(rest) {
        Ok(a) => a,
        Err(e) => return fail("insert-image", &e),
    };
    if let Err(e) = a.need_positional(2, "tebako-pkg insert-image <binary> <img[:mountpoint]>") {
        return fail("insert-image", &e);
    }
    let binary = &a.positional[0];
    let image = parse_image_spec(&a.positional[1]);
    match insert_image(Path::new(binary), &image.path, &image.mount_point) {
        Ok(()) => {
            if a.verbose {
                println!("Inserted {} into: {binary}", image.path.display());
            }
            ExitCode::SUCCESS
        }
        Err(e) => fail("insert-image", &e),
    }
}

fn cmd_remove_image(rest: &[String]) -> ExitCode {
    let a = match Args::parse(rest) {
        Ok(a) => a,
        Err(e) => return fail("remove-image", &e),
    };
    if let Err(e) = a.need_positional(2, "tebako-pkg remove-image <binary> <slot>") {
        return fail("remove-image", &e);
    }
    let binary = &a.positional[0];
    let slot: u32 = match a.positional[1].parse() {
        Ok(s) => s,
        Err(_) => {
            return fail(
                "remove-image",
                &format!("invalid slot index: {}", a.positional[1]),
            )
        }
    };
    match remove_image(Path::new(binary), slot) {
        Ok(()) => {
            if a.verbose {
                println!("Removed slot {slot} from: {binary}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => fail("remove-image", &e),
    }
}

fn cmd_set_runtime(rest: &[String]) -> ExitCode {
    let a = match Args::parse(rest) {
        Ok(a) => a,
        Err(e) => return fail("set-runtime", &e),
    };
    if let Err(e) = a.need_positional(2, "tebako-pkg set-runtime <binary> <runtime-file>") {
        return fail("set-runtime", &e);
    }
    let binary = &a.positional[0];
    let runtime = &a.positional[1];
    match set_runtime(Path::new(binary), Path::new(runtime)) {
        Ok(()) => {
            if a.verbose {
                println!("Replaced the bootstrap portion of: {binary}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => fail("set-runtime", &e),
    }
}

fn print_help() {
    println!("tebako-pkg - tebako package (tpkg) trailer surgery\n");
    println!("Usage: tebako-pkg <command> [options]\n");
    println!("Commands:");
    println!("  info          Dump a three-part package trailer (or archive summary);");
    println!("                --full container report, --slot N payload, --json document,");
    println!("                --verify strict checks, --depth 0|1|2");
    println!("  validate      Strict package verification (exit 0/65/70/71/72/77)");
    println!("  bundle        Assemble a three-part package (bootstrap + images + trailer);");
    println!("                a Mach-O bootstrap's stale code signature is excised —");
    println!("                macOS output is unsigned by construction: codesign before");
    println!("                distribution (arm64 refuses unsigned executables)");
    println!("  unbundle      Decompose a three-part package into a directory");
    println!("  reassemble    Rebuild a binary from an unbundled directory");
    println!("  insert-image  Append an image slot to a package (in place)");
    println!("  remove-image  Remove an image slot from a package (in place)");
    println!("  set-runtime   Replace the bootstrap portion of a package (in place)");
    println!("  sign          Sign artifacts (detached .asc per artifact + signed SHA256SUMS);");
    println!("                --keyless --authority <url> --audience <aud> --no-sums asks the");
    println!("                signing authority for the signatures (OIDC, no key material,");
    println!("                spec 09 §11.8); --arms classical[,pqc] requests the pqc arm");
    println!("  verify        Verify artifacts against the trusted keyring");
    println!("  release-index Derive the monolithic manifest.json + SHA256SUMS.txt from a");
    println!("                release's per-identity shard cards; --check audits published");
    println!("                monoliths against the derivation (read-only, exit 1 on drift)");
    println!("  help          Show this help\n");
    println!("Signing is OPT-IN: packages are unsigned unless `bundle --sign[=keyid]`");
    println!("is given (--sign uses the press-local key, generated on first use;");
    println!("--sign=<keyid> selects a secret key from $TEBAKO_HOME/keys). A");
    println!("passphrase-protected signing key (spec 09 §11.7) is unlocked from the");
    println!("non-argv source TEBAKO_SIGNING_KEY_PASSPHRASE or");
    println!("TEBAKO_SIGNING_KEY_PASSPHRASE_FILE; a missing or wrong passphrase");
    println!("fails named. Rewrite");
    println!("operations preserve the input's signing state. Verification of signed");
    println!("packages at run time is always strict.");
    println!("`bundle --package-manifest <file.yaml>` embeds the L2 package manifest");
    println!("(ext block type 2) — the press adds the");
    println!("contract declaration (contract_era/pressed_by/reader_era) to it; rewrites");
    println!("preserve extension blocks, and `info --full` prints the package section");
    println!("when present. `validate` / `info --verify` enforce the contract gate");
    println!("(exit 77: pre-era or era-mismatch refusal).");
    println!("Options vary per command; the default mountpoint for image slot 0 is");
    println!("{} (slot N: {}).", default_mount(0), default_mount(1));
}

// ---------------------------------------------------------------------
// sign / verify (release tooling: detached .asc per artifact + signed
// SHA256SUMS; consumers verify against the trusted keyring)
// ---------------------------------------------------------------------

const SIGN_USAGE: &str = "usage: tebako-pkg sign [--key <keyid>|--key-file <path>] [--pqc-key <keyid>|--pqc-key-file <path>] [--no-sums] <artifact...>\n       tebako-pkg sign --keyless --authority <url> --audience <aud> [--arms classical[,pqc]] --no-sums <artifact...>";

fn cmd_sign(rest: &[String]) -> ExitCode {
    let a = match Args::parse(rest) {
        Ok(a) => a,
        Err(e) => return fail("sign", &e),
    };
    if a.positional.is_empty() {
        return fail("sign", SIGN_USAGE);
    }
    let artifacts: Vec<std::path::PathBuf> = a
        .positional
        .iter()
        .map(Path::new)
        .map(Path::to_path_buf)
        .collect();
    let home = match tebako_signer::default_home() {
        Ok(h) => h,
        Err(e) => return fail("sign", &e.to_string()),
    };
    if a.keyless {
        return cmd_sign_keyless(&a, &home, &artifacts);
    }
    if a.authority.is_some() || a.audience.is_some() || a.arms.is_some() {
        return fail(
            "sign",
            "--authority / --audience / --arms only apply with --keyless (spec 09 §11.8)",
        );
    }
    let keyid = match &a.sign {
        Some(SignRequest::Keyid(keyid)) => Some(keyid.as_str()),
        _ => None,
    };
    let out = match tebako_pkg::sign::sign_files(
        &home,
        &tebako_pkg::sign::SignSpec {
            keyid,
            key_file: a.key_file.as_deref().map(Path::new),
            pqc_keyid: a.pqc_sign.as_deref(),
            pqc_key_file: a.pqc_key_file.as_deref().map(Path::new),
            no_sums: a.no_sums,
            sums_dir: None,
            passphrase: None,
            artifacts: &artifacts,
            pqc_profile: None,
            require_pqc_only: false,
        },
    ) {
        Ok(out) => out,
        Err(e) => return fail("sign", &e),
    };

    println!(
        "signed {} artifact(s) with key {}",
        out.files.len(),
        out.keyid
    );
    if let Some(issuer) = out.subkey_issuer {
        println!(
            "signing subkey keyid: {issuer} (registry signature pins name the primary {})",
            out.keyid
        );
    }
    ExitCode::SUCCESS
}

/// `tebako-pkg sign --keyless` (spec 09 §11.8): the keyless OIDC signing
/// verb. No key material — the job's GitHub Actions OIDC token proves the
/// identity to the signing authority; the returned arms verify against
/// the trusted keyring through the unchanged consumer path.
fn cmd_sign_keyless(a: &Args, home: &Path, artifacts: &[PathBuf]) -> ExitCode {
    if a.sign.is_some() || a.key_file.is_some() || a.pqc_sign.is_some() || a.pqc_key_file.is_some()
    {
        return fail(
            "sign",
            "the keyless mode reads no key material — drop --key/--key-file/--pqc-key/--pqc-key-file (spec 09 §11.7)",
        );
    }
    if !a.no_sums {
        return fail(
            "sign",
            "the keyless mode signs the artifacts only — pass --no-sums (spec 09 §11.8)",
        );
    }
    let arms: Vec<&str> = match a.arms.as_deref() {
        Some(value) => value
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect(),
        None => vec!["classical"],
    };
    if arms.first().is_none_or(|arm| *arm != "classical") {
        return fail(
            "sign",
            "the --arms list must name classical first (arms: classical or classical,pqc — spec 09 §5b)",
        );
    }
    let out = match tebako_pkg::keyless_sign::sign_keyless_files(
        home,
        &tebako_pkg::keyless_sign::KeylessSpec {
            authority: a.authority.as_deref(),
            audience: a.audience.as_deref(),
            arms: &arms,
            artifacts,
        },
    ) {
        Ok(out) => out,
        Err(e) => return fail("sign", &e),
    };
    let Some(first) = out.files.first() else {
        return fail("sign", "no artifact was signed");
    };
    println!(
        "signed {} artifact(s) with key {}",
        out.files.len(),
        first.attestation.signer_keyid
    );
    println!("{}", first.attestation.identity_line());
    for file in &out.files {
        println!("attestation: {}", file.attestation_path.display());
        println!("{}", file.attestation.journal_line());
    }
    ExitCode::SUCCESS
}

fn cmd_verify(rest: &[String]) -> ExitCode {
    let a = match Args::parse(rest) {
        Ok(a) => a,
        Err(e) => return fail("verify", &e),
    };
    if a.positional.is_empty() {
        return fail(
            "verify",
            "usage: tebako-pkg verify [--key-file <path>] <artifact...>",
        );
    }
    let keyring = match &a.key_file {
        Some(path) => match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => return fail("verify", &format!("cannot read the keyring {path}: {e}")),
        },
        None => {
            let home = match tebako_signer::default_home() {
                Ok(h) => h,
                Err(e) => return fail("verify", &e.to_string()),
            };
            // spec 09 §9's zero-interaction rule: the user's trusted
            // keyring plus the embedded root (and its predecessors) and
            // the pinned-key trust store — the SAME keyring every other
            // consumer-side verification uses. A fresh TEBAKO_HOME must
            // verify first-party releases without a key-import step.
            match tebako_signer::verification_keyring(&home) {
                Ok(b) => b,
                Err(e) => return fail("verify", &e.to_string()),
            }
        }
    };

    let mut all_trusted = true;
    let capability = tebako_signer::pqc::capability();
    for artifact in &a.positional {
        let path = Path::new(artifact);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let asc = path.with_file_name(format!("{name}.asc"));
        let pqc_asc = path.with_file_name(format!("{name}.pqc.asc"));
        let classical_declared = asc.exists();
        let pqc_declared = pqc_asc.exists();
        if !classical_declared && !pqc_declared {
            return fail(
                "verify",
                &format!(
                    "cannot read {}: no signature file (.asc / .pqc.asc)",
                    path.display()
                ),
            );
        }
        let data = match std::fs::read(path) {
            Ok(d) => d,
            Err(e) => return fail("verify", &format!("cannot read {}: {e}", path.display())),
        };
        // spec 09 §5b: verify every DECLARED arm (the declared-arms rule;
        // a declared PQC arm verifies only when the capability is enabled
        // — a capability-missing arm is the UNVERIFIED class, never a
        // silent skip).
        let mut classical_verdict = None;
        if classical_declared {
            let sig = match read_dearmored(&asc) {
                Ok(s) => s,
                Err(e) => return fail("verify", &e),
            };
            match tebako_signer::verify_detached_full(&keyring, &data, &sig) {
                Ok(v) => classical_verdict = Some(arm_verdict(v)),
                Err(e) => return fail("verify", &e.to_string()),
            }
        }
        let mut pqc_verdict = None;
        if pqc_declared && matches!(capability, tebako_signer::pqc::Capability::Enabled) {
            let sig = match read_dearmored(&pqc_asc) {
                Ok(s) => s,
                Err(e) => return fail("verify", &e),
            };
            match tebako_signer::verify_detached_full(&keyring, &data, &sig) {
                Ok(v) => pqc_verdict = Some(arm_verdict(v)),
                Err(e) => return fail("verify", &e.to_string()),
            }
        }
        let outcome = tebako_signer::pqc::adjudicate(
            &tebako_signer::pqc::DeclaredArms {
                classical: classical_declared,
                pqc: pqc_declared,
            },
            &(classical_verdict, pqc_verdict),
            capability,
        );
        use tebako_signer::pqc::HybridOutcome as H;
        match outcome {
            H::AuthenticatedClassical {
                pqc_arm_unverified: true,
                ..
            } => {
                println!(
                    "{artifact}: trusted (classical arm; the declared pqc arm is unverifiable with this build)"
                );
            }
            H::AuthenticatedClassical { .. } => {
                println!("{artifact}: trusted");
            }
            H::AuthenticatedHybrid { .. } => {
                println!("{artifact}: trusted (classical + pqc arms)");
            }
            H::AuthenticatedPqc { .. } => {
                println!("{artifact}: trusted (pqc arm)");
            }
            H::InvalidArm { arm, .. } => {
                all_trusted = false;
                println!("{artifact}: INVALID SIGNATURE ({} arm)", arm.name());
            }
            H::UntrustedSigner { keyid } => {
                all_trusted = false;
                println!("{artifact}: UNTRUSTED (signer {keyid} not in the keyring)");
            }
            H::UnverifiedPqcCapabilityMissing => {
                all_trusted = false;
                println!(
                    "{artifact}: UNVERIFIED (only the pqc arm is declared and this build cannot verify it)"
                );
            }
            H::UnsignedArtifact => unreachable!("at least one arm is declared"),
        }
    }

    if all_trusted {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Read + dearmor a detached-signature file.
fn read_dearmored(asc: &Path) -> Result<Vec<u8>, String> {
    let armored = std::fs::read(asc).map_err(|e| format!("cannot read {}: {e}", asc.display()))?;
    rnp::dearmor_bytes(&armored).map_err(|e| format!("cannot dearmor {}: {e}", asc.display()))
}

/// Project a [`tebako_signer::VerifyOutcome`] onto the per-arm verdict
/// of the hybrid adjudication rule.
fn arm_verdict(outcome: tebako_signer::VerifyOutcome) -> tebako_signer::pqc::ArmVerdict {
    match outcome {
        tebako_signer::VerifyOutcome::Trusted(k) => tebako_signer::pqc::ArmVerdict::Trusted(k),
        tebako_signer::VerifyOutcome::Untrusted(k) => tebako_signer::pqc::ArmVerdict::Untrusted(k),
        tebako_signer::VerifyOutcome::Invalid(k) => tebako_signer::pqc::ArmVerdict::Invalid(k),
    }
}

// ---------------------------------------------------------------------
// release-index: derive the monolithic manifest.json +
// SHA256SUMS.txt a release's shard cards stand in for, or --check the
// published monoliths against that derivation (read-only audit).
// ---------------------------------------------------------------------

fn cmd_release_index(rest: &[String]) -> ExitCode {
    let a = match Args::parse(rest) {
        Ok(a) => a,
        Err(e) => return fail("release-index", &e),
    };
    if let Err(e) = a.need_positional(
        1,
        "tebako-pkg release-index <release-ref> [--out <dir>] [--check]",
    ) {
        return fail("release-index", &e);
    }
    let space = match tebako_pkg::release_index::open_release(&a.positional[0]) {
        Ok(s) => s,
        Err(e) => return fail("release-index", &e),
    };
    let derived = match tebako_pkg::release_index::derive(space.as_ref()) {
        Ok(d) => d,
        Err(e) => return fail("release-index", &e),
    };
    if a.check {
        // Audit-only: --out is ignored; nothing is written.
        return match tebako_pkg::release_index::check(space.as_ref(), &derived) {
            Ok(Some(report)) => {
                print!("{report}");
                ExitCode::SUCCESS
            }
            Ok(None) => {
                println!("no monoliths to check against (post-85 line)");
                ExitCode::SUCCESS
            }
            Err(e) => fail("release-index", &e),
        };
    }
    if let Some(out) = &a.output {
        let dir = Path::new(out);
        if let Err(e) = std::fs::create_dir_all(dir) {
            return fail(
                "release-index",
                &format!("cannot create output directory {out}: {e}"),
            );
        }
        for (name, text) in [
            ("manifest.json", &derived.manifest_json),
            ("SHA256SUMS.txt", &derived.sha256sums_txt),
        ] {
            if let Err(e) = std::fs::write(dir.join(name), text) {
                return fail("release-index", &format!("cannot write {out}/{name}: {e}"));
            }
        }
        println!(
            "wrote manifest.json + SHA256SUMS.txt ({} entries) to {}",
            derived.entries,
            dir.display()
        );
        return ExitCode::SUCCESS;
    }
    print!(
        "# manifest.json\n{}# SHA256SUMS.txt\n{}",
        derived.manifest_json, derived.sha256sums_txt
    );
    ExitCode::SUCCESS
}

// Keep PathBuf import used (some signatures may evolve).
#[allow(unused)]
fn _unused(_: PathBuf) {}
