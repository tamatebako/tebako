//! `tebako sign` — the detached-signature lane over plain files, in the
//! one CLI's spelling (the engine is `tebako_pkg::sign`; `tebako-pkg
//! sign` is the same lane). For release sidecars a feedstock publishes
//! beside its payloads — SBOMs, notes, any file the release ships: a
//! `<file>.asc` per input, a `<file>.pqc.asc` beside it, and optionally
//! a signed `SHA256SUMS` over the set.
//!
//! The arms and their keys (spec 09 §5b): `--key` signs the `.asc`;
//! `--pqc-key` names the key that signs the `.pqc.asc` — the
//! dual-signature transition's second key — and without it the signing
//! key's own composite arm serves when it carries one. In-process (rnp):
//! the lane feedstock workflows used to hand to GnuPG, which cannot
//! read a v6 key.
//!
//! The CNSA 2.0 / federal PQC profile (spec 09 §5c): `--pqc-profile cnsa2`
//! selects the ML-DSA-87+Ed448 arm (`<artifact>.ml-dsa87.asc`, signed
//! over SHA-512); `--require-pqc-only` (or `TEBAKO_REQUIRE_PQC_ONLY=1`)
//! forbids the classical `.asc` arm and refuses a lane that cannot produce
//! a PQC arm, and refuses at verification time a classical-only bundle.
//!
//! ```text
//! tebako sign [--key <keyid> | --key-file <path>]
//!             [--pqc-key <keyid> | --pqc-key-file <path>]
//!             [--pqc-profile hybrid|cnsa2] [--require-pqc-only]
//!             [--no-sums] <artifact...>
//! ```

use std::path::{Path, PathBuf};

use crate::error::TebakoError;

const EX_USAGE: i32 = 64;
/// The signature-failure class (the publish lane's own code).
const EX_TEBAKO_SIGNATURE: i32 = 71;

const USAGE: &str = "usage: tebako sign [--key <keyid> | --key-file <path>] \
[--pqc-key <keyid> | --pqc-key-file <path>] [--pqc-profile hybrid|cnsa2] \
[--require-pqc-only] [--no-sums] <artifact...>";

pub fn run(args: &[String]) -> Result<(), TebakoError> {
    let mut keyid: Option<String> = None;
    let mut key_file: Option<String> = None;
    let mut pqc_keyid: Option<String> = None;
    let mut pqc_key_file: Option<String> = None;
    let mut pqc_profile: Option<tpkg::pqc_profile::PqcProfile> = None;
    let mut require_pqc_only = false;
    let mut no_sums = false;
    let mut artifacts: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let value = |i: usize, flag: &str| -> Result<&str, TebakoError> {
            args.get(i + 1)
                .map(String::as_str)
                .ok_or_else(|| TebakoError::new(format!("{flag} needs a value"), EX_USAGE))
        };
        let flag = args[i].as_str();
        // A valued flag consumes its value: the loop advances past it.
        // (The first cut did not, and collected the VALUE as an artifact
        // to sign — "cannot read artifact: <keyid>"; the feedstock's
        // SBOM-lane rehearsal caught it, the suite did not: its
        // unknown-keyid case fails before any artifact is read.)
        let mut valued = false;
        match flag {
            "--key" => {
                keyid = Some(value(i, flag)?.to_string());
                valued = true;
            }
            "--key-file" => {
                key_file = Some(value(i, flag)?.to_string());
                valued = true;
            }
            "--pqc-key" => {
                pqc_keyid = Some(value(i, flag)?.to_string());
                valued = true;
            }
            "--pqc-key-file" => {
                pqc_key_file = Some(value(i, flag)?.to_string());
                valued = true;
            }
            "--pqc-profile" => {
                let value = value(i, flag)?;
                pqc_profile = Some(
                    tpkg::pqc_profile::PqcProfile::parse(value)
                        .map_err(|m| TebakoError::new(format!("{m}\n{USAGE}"), EX_USAGE))?,
                );
                valued = true;
            }
            "--require-pqc-only" => require_pqc_only = true,
            "--no-sums" => no_sums = true,
            other if other.starts_with("--") => {
                return Err(TebakoError::new(
                    format!("unknown sign option '{other}'"),
                    EX_USAGE,
                ));
            }
            other => artifacts.push(PathBuf::from(other)),
        }
        i += if valued { 2 } else { 1 };
    }
    if artifacts.is_empty() {
        return Err(TebakoError::new(USAGE, EX_USAGE));
    }
    let env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
    // The PQC-only policy (spec 09 §5c): the flag or TEBAKO_REQUIRE_PQC_ONLY=1.
    let require_pqc_only = require_pqc_only
        || tpkg::pqc_profile::require_pqc_only_from_env(&|k| env.get(k).cloned())
            .map_err(|m| TebakoError::new(m, EX_USAGE))?;
    let home = tebako_shim::tebako_home(&env)
        .map_err(|e| TebakoError::new(e.message, i32::from(e.code)))?;
    let out = tebako_pkg::sign::sign_files(
        &home,
        &tebako_pkg::sign::SignSpec {
            keyid: keyid.as_deref(),
            key_file: key_file.as_deref().map(Path::new),
            pqc_keyid: pqc_keyid.as_deref(),
            pqc_key_file: pqc_key_file.as_deref().map(Path::new),
            pqc_profile,
            require_pqc_only,
            no_sums,
            sums_dir: None,
            passphrase: None,
            artifacts: &artifacts,
        },
    )
    .map_err(|e| TebakoError::new(e, EX_TEBAKO_SIGNATURE))?;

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
    if let Some(pqc) = out.pqc_keyid {
        let arm = out.pqc_arm.map(|a| a.name()).unwrap_or("pqc");
        println!(
            "pqc arm signed ({arm}, the {} signature pin names the primary {pqc})",
            if arm == "ml-dsa87" { "cnsa2" } else { "pqc" }
        );
    }
    if require_pqc_only {
        println!("pqc-only policy: the classical arm was not emitted (spec 09 §5c)");
    }
    Ok(())
}
