//! `tebako self-update` — signed, explicit update of the installed CLI
//! tool set (`tebako`, `tebako-shim`, `tfs`, `tebako-pkg`) from a
//! release (issue #1351). Every asset is checked against its per-asset
//! `.sha256` sidecar and its signature arms (`.asc`, `.pqc.asc`) when
//! present; `TEBAKO_REQUIRE_SIGNED=1` fails closed. Staged under the
//! install prefix, swapped in atomically with a backup kept until every
//! new binary passes `--version`; a failure rolls back. Never runs
//! implicitly, and refuses under `TEBAKO_OFFLINE=1`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::TebakoError;

const EX_USAGE: i32 = 64;
const EX_TEBAKO_UNAVAILABLE: i32 = 69;
const EX_TEBAKO_SHA: i32 = 70;
const EX_TEBAKO_SIGNATURE: i32 = 71;
const EX_TEBAKO_TRUST: i32 = 72;
const EX_TEBAKO_IO: i32 = 74;

/// The GitHub repository whose releases carry the product tool set.
pub const RELEASE_REPO: &str = "tamatebako/tebako";

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, code)
}

pub(crate) fn offline_env(env: &BTreeMap<String, String>) -> bool {
    env.get("TEBAKO_OFFLINE")
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

pub(crate) fn require_signed_env(env: &BTreeMap<String, String>) -> bool {
    env.get("TEBAKO_REQUIRE_SIGNED")
        .is_some_and(|v| !v.is_empty() && v != "0")
}

/// The release asset spelling (`finalize.sh`'s grammar):
/// `<tool>-<version>-<platform>[.exe]` (the windows suffix rides the
/// platform id, not the host compiler).
pub fn asset_name(tool: &str, version: &str, platform: &str) -> String {
    let ext = if platform.starts_with("windows-") {
        ".exe"
    } else {
        ""
    };
    format!("{tool}-{version}-{platform}{ext}")
}

fn installed_name(tool: &str) -> String {
    format!("{tool}{}", tpkg::runtime_store::exe_suffix())
}

fn normalize_version(version: &str) -> String {
    version
        .trim()
        .strip_prefix('v')
        .unwrap_or(version.trim())
        .to_string()
}

/// What one `self-update` run did.
#[derive(Debug)]
pub struct UpdateOutcome {
    pub version: String,
    pub prefix: PathBuf,
    pub tools: Vec<PathBuf>,
    pub signer: Option<String>,
    pub source: String,
}

/// The inputs of one `self-update` run.
pub struct UpdateOptions<'a> {
    pub home: &'a Path,
    pub version: Option<&'a str>,
    pub from: Option<&'a str>,
    pub prefix: Option<&'a Path>,
    pub env: &'a BTreeMap<String, String>,
}

enum Origin {
    Dir(PathBuf),
    HttpBase(String),
    GithubAssets(BTreeMap<String, String>),
}

impl Origin {
    fn describe(&self) -> String {
        match self {
            Origin::Dir(path) => format!("file://{}", path.display()),
            Origin::HttpBase(base) => base.clone(),
            Origin::GithubAssets(_) => format!("github:{RELEASE_REPO}"),
        }
    }

    fn fetch_optional(&self, name: &str) -> Result<Option<Vec<u8>>, TebakoError> {
        match self {
            Origin::Dir(dir) => {
                let path = dir.join(name);
                match std::fs::read(&path) {
                    Ok(bytes) => Ok(Some(bytes)),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(err(
                        EX_TEBAKO_IO,
                        format!("self-update: cannot read {}: {e}", path.display()),
                    )),
                }
            }
            Origin::HttpBase(base) => {
                let url = format!("{base}/{name}");
                match tebako_http::get(&url) {
                    Ok(bytes) => Ok(Some(bytes)),
                    Err(tebako_http::FetchError::IndexUnavailable(_)) => Ok(None),
                    Err(e) => Err(err(
                        EX_TEBAKO_UNAVAILABLE,
                        format!("self-update: cannot fetch {url}: {e}"),
                    )),
                }
            }
            Origin::GithubAssets(assets) => {
                let Some(url) = assets.get(name) else {
                    return Ok(None);
                };
                match tebako_http::get(url) {
                    Ok(bytes) => Ok(Some(bytes)),
                    Err(tebako_http::FetchError::IndexUnavailable(_)) => Ok(None),
                    Err(e) => Err(err(
                        EX_TEBAKO_UNAVAILABLE,
                        format!("self-update: cannot fetch {url}: {e}"),
                    )),
                }
            }
        }
    }

    fn fetch_required(&self, name: &str, what: &str) -> Result<Vec<u8>, TebakoError> {
        self.fetch_optional(name)?.ok_or_else(|| {
            err(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "self-update: release source {} has no {what} \"{name}\"",
                    self.describe()
                ),
            )
        })
    }
}

pub(crate) fn parse_sidecar(bytes: &[u8], asset: &str) -> Result<String, TebakoError> {
    let text = String::from_utf8(bytes.to_vec()).map_err(|_| {
        err(
            EX_TEBAKO_SHA,
            format!("self-update: {asset}.sha256 is not UTF-8 — refusing the unreadable sidecar"),
        )
    })?;
    let first = text.lines().next().unwrap_or("").trim();
    let hex = first.split_whitespace().next().unwrap_or("");
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(err(
            EX_TEBAKO_SHA,
            format!("self-update: {asset}.sha256 is not a sha256 sidecar — refusing the update"),
        ));
    }
    Ok(hex.to_ascii_lowercase())
}

fn parse_github_release(
    body: &str,
    version: Option<&str>,
) -> Result<(String, BTreeMap<String, String>), TebakoError> {
    let doc = tebako_json::parse(body).map_err(|e| {
        err(
            EX_TEBAKO_UNAVAILABLE,
            format!("self-update: cannot parse release metadata: {e}"),
        )
    })?;
    let version = match version {
        Some(v) => normalize_version(v),
        None => {
            let tag = doc
                .find("tag_name")
                .and_then(|v| v.as_string())
                .ok_or_else(|| {
                    err(
                        EX_TEBAKO_UNAVAILABLE,
                        "self-update: release metadata carries no tag_name",
                    )
                })?;
            normalize_version(&tag)
        }
    };
    let mut assets = BTreeMap::new();
    let Some(tebako_json::Value::Array(items)) = doc.find("assets") else {
        return Err(err(
            EX_TEBAKO_UNAVAILABLE,
            "self-update: release metadata carries no assets list",
        ));
    };
    for item in items {
        let Some(name) = item.find("name").and_then(|v| v.as_string()) else {
            continue;
        };
        let url = item
            .find("browser_download_url")
            .and_then(|v| v.as_string())
            .or_else(|| item.find("url").and_then(|v| v.as_string()));
        if let Some(url) = url {
            assets.insert(name, url);
        }
    }
    Ok((version, assets))
}

fn infer_version_from_dir(dir: &Path, platform: &str) -> Result<String, TebakoError> {
    let suffix = if platform.starts_with("windows-") {
        format!("-{platform}.exe")
    } else {
        format!("-{platform}")
    };
    let mut versions: Vec<String> = Vec::new();
    let rd = std::fs::read_dir(dir).map_err(|e| {
        err(
            EX_TEBAKO_UNAVAILABLE,
            format!("self-update: cannot read mirror {}: {e}", dir.display()),
        )
    })?;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix("tebako-") else {
            continue;
        };
        if !rest.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let Some(ver) = rest.strip_suffix(&suffix) else {
            continue;
        };
        if !ver.is_empty() && !versions.iter().any(|v| v == ver) {
            versions.push(ver.to_string());
        }
    }
    versions.sort();
    match versions.len() {
        0 => Err(err(
            EX_USAGE,
            format!(
                "self-update: cannot infer a release version from {} — pass --version <ver>",
                dir.display()
            ),
        )),
        1 => Ok(versions.remove(0)),
        _ => Err(err(
            EX_USAGE,
            format!(
                "self-update: {} carries several release versions ({}) — pass --version <ver>",
                dir.display(),
                versions.join(", ")
            ),
        )),
    }
}

fn resolve_origin(opts: &UpdateOptions, platform: &str) -> Result<(String, Origin), TebakoError> {
    if let Some(from) = opts.from {
        if let Some(rest) = from.strip_prefix("file://") {
            let path = PathBuf::from(tebako_http::file_path_from_url(rest));
            let dir = if path.is_file() {
                path.parent().unwrap_or(Path::new(".")).to_path_buf()
            } else {
                path
            };
            if !dir.is_dir() {
                return Err(err(
                    EX_TEBAKO_UNAVAILABLE,
                    format!("self-update: mirror {} is not a directory", dir.display()),
                ));
            }
            let version = match opts.version {
                Some(v) => normalize_version(v),
                None => infer_version_from_dir(&dir, platform)?,
            };
            return Ok((version, Origin::Dir(dir)));
        }
        if from.starts_with("https://") {
            let base = from.trim_end_matches('/').to_string();
            let version = match opts.version {
                Some(v) => normalize_version(v),
                None => {
                    let last = base.rsplit('/').next().unwrap_or("");
                    if last.starts_with('v')
                        && last.len() > 1
                        && last[1..].starts_with(|c: char| c.is_ascii_digit())
                    {
                        normalize_version(last)
                    } else {
                        return Err(err(
                            EX_USAGE,
                            format!(
                                "self-update: --from {from} needs --version <ver> (or a release URL ending in /v<ver>)"
                            ),
                        ));
                    }
                }
            };
            return Ok((version, Origin::HttpBase(base)));
        }
        let path = PathBuf::from(from);
        if path.is_dir() {
            let version = match opts.version {
                Some(v) => normalize_version(v),
                None => infer_version_from_dir(&path, platform)?,
            };
            return Ok((version, Origin::Dir(path)));
        }
        return Err(err(
            EX_USAGE,
            format!(
                "self-update: --from expects a file:// directory, a local directory, or an https:// release base URL (got \"{from}\")"
            ),
        ));
    }

    let (url, tag_version) = match opts.version {
        Some(v) => {
            let v = normalize_version(v);
            (
                format!("https://api.github.com/repos/{RELEASE_REPO}/releases/tags/v{v}"),
                Some(v),
            )
        }
        None => (
            format!("https://api.github.com/repos/{RELEASE_REPO}/releases/latest"),
            None,
        ),
    };
    let body = tebako_http::get_text(&url).map_err(|e| {
        err(
            EX_TEBAKO_UNAVAILABLE,
            format!("self-update: cannot read {url}: {e}"),
        )
    })?;
    let (version, assets) = parse_github_release(&body, tag_version.as_deref())?;
    Ok((version, Origin::GithubAssets(assets)))
}

fn verification_keyring(home: &Path) -> Result<Vec<u8>, TebakoError> {
    tebako_signer::verification_keyring(home).map_err(|e| {
        err(
            EX_TEBAKO_TRUST,
            format!("self-update: cannot build the verification keyring: {e}"),
        )
    })
}

fn verify_one_arm(
    keyring: &[u8],
    data: &[u8],
    sig: &[u8],
    label: &str,
    arm: tebako_signer::pqc::Arm,
) -> Result<tebako_signer::pqc::ArmVerdict, TebakoError> {
    match tebako_signer::verify_detached_full(keyring, data, sig) {
        Ok(tebako_signer::VerifyOutcome::Trusted(k)) => {
            Ok(tebako_signer::pqc::ArmVerdict::Trusted(k))
        }
        Ok(tebako_signer::VerifyOutcome::Untrusted(k)) => {
            Ok(tebako_signer::pqc::ArmVerdict::Untrusted(k))
        }
        Ok(tebako_signer::VerifyOutcome::Invalid(k)) => {
            Ok(tebako_signer::pqc::ArmVerdict::Invalid(k))
        }
        Err(e) => Err(err(
            EX_TEBAKO_SIGNATURE,
            format!(
                "self-update: cannot verify the {} signature of {label}: {e}",
                arm.name()
            ),
        )),
    }
}

/// Verify the signature arms present for one file. Returns the verifying
/// signer keyid (`None` when unsigned and not required), or the named
/// refusal (71/72).
pub(crate) fn verify_arms(
    home: &Path,
    label: &str,
    data: &[u8],
    classical: Option<&[u8]>,
    pqc: Option<&[u8]>,
    require_signed: bool,
) -> Result<Option<String>, TebakoError> {
    use tebako_signer::pqc::{self, Capability, DeclaredArms, HybridOutcome};
    let declared = DeclaredArms {
        classical: classical.is_some(),
        pqc: pqc.is_some(),
    };
    if !declared.classical && !declared.pqc {
        if require_signed {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "self-update: {label} is unsigned and TEBAKO_REQUIRE_SIGNED=1 is set — refusing an unsigned update; nothing installed"
                ),
            ));
        }
        eprintln!(
            "tebako: WARNING: self-update: {label} is unsigned — accepted for compatibility (TEBAKO_REQUIRE_SIGNED is unset); ask the publisher to sign the release"
        );
        crate::install::journal(
            home,
            &format!("event=self-update-unsigned-accepted asset={label}"),
        );
        return Ok(None);
    }
    let keyring = verification_keyring(home)?;
    let capability = pqc::capability();
    let classical_verdict = if declared.classical {
        Some(verify_one_arm(
            &keyring,
            data,
            classical.expect("declared classical arm carries bytes"),
            label,
            pqc::Arm::Classical,
        )?)
    } else {
        None
    };
    let pqc_verdict = if declared.pqc && matches!(capability, Capability::Enabled) {
        Some(verify_one_arm(
            &keyring,
            data,
            pqc.expect("declared pqc arm carries bytes"),
            label,
            pqc::Arm::Pqc,
        )?)
    } else {
        None
    };
    match pqc::adjudicate(&declared, &(classical_verdict, pqc_verdict), capability) {
        HybridOutcome::AuthenticatedClassical {
            keyid,
            pqc_arm_unverified,
        } => {
            if pqc_arm_unverified {
                eprintln!(
                    "tebako: WARNING: self-update: {label} declares a pqc signature but this build cannot verify it (pqc capability missing) — the classical arm authenticated it"
                );
                crate::install::journal(
                    home,
                    &format!("event=self-update-pqc-arm-unverified asset={label}"),
                );
            }
            Ok(Some(keyid))
        }
        HybridOutcome::AuthenticatedHybrid { keyid }
        | HybridOutcome::AuthenticatedPqc { keyid } => Ok(Some(keyid)),
        HybridOutcome::InvalidArm { arm, keyid } => Err(err(
            EX_TEBAKO_SIGNATURE,
            format!(
                "self-update: {label} {} arm signature does not verify (signer {}) — refusing a tampered update; nothing installed",
                arm.name(),
                keyid.unwrap_or_else(|| "unknown".to_string())
            ),
        )),
        HybridOutcome::UntrustedSigner { keyid } => Err(err(
            EX_TEBAKO_TRUST,
            format!(
                "self-update: {label} is signed by {keyid}, which is not in the trusted keyring — run `tebako keys import <key.pub>` or `tebako keys list`; nothing installed"
            ),
        )),
        HybridOutcome::UnverifiedPqcCapabilityMissing => {
            if require_signed {
                return Err(err(
                    EX_TEBAKO_SIGNATURE,
                    format!(
                        "self-update: {label} declares only a pqc signature and this build cannot verify it — refusing under TEBAKO_REQUIRE_SIGNED=1; nothing installed"
                    ),
                ));
            }
            eprintln!(
                "tebako: WARNING: self-update: {label} declares only a pqc signature, which this build cannot verify (pqc capability missing) — accepted on sha256 integrity alone"
            );
            crate::install::journal(
                home,
                &format!("event=self-update-pqc-unverified asset={label}"),
            );
            Ok(None)
        }
        HybridOutcome::UnsignedArtifact => unreachable!("at least one arm is declared"),
    }
}

fn chmod_executable(path: &Path) -> Result<(), TebakoError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = std::fs::metadata(path)
            .map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("self-update: stat {}: {e}", path.display()),
                )
            })?
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(path, perms).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("self-update: chmod {}: {e}", path.display()),
            )
        })?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn resolve_prefix(opts: &UpdateOptions) -> Result<PathBuf, TebakoError> {
    if let Some(prefix) = opts.prefix {
        return Ok(prefix.to_path_buf());
    }
    if let Some(prefix) = opts
        .env
        .get("TEBAKO_SELF_UPDATE_PREFIX")
        .filter(|v| !v.is_empty())
    {
        return Ok(PathBuf::from(prefix));
    }
    let exe = std::env::current_exe().map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("self-update: cannot locate the running exe: {e}"),
        )
    })?;
    exe.parent().map(Path::to_path_buf).ok_or_else(|| {
        err(
            EX_TEBAKO_IO,
            "self-update: the running exe has no parent directory",
        )
    })
}

struct StagingGuard {
    path: PathBuf,
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn rollback(moved: &[(PathBuf, PathBuf)]) {
    for (target, backup) in moved.iter().rev() {
        let _ = std::fs::remove_file(target);
        if backup.exists() {
            let _ = std::fs::rename(backup, target);
        }
    }
}

/// Run one explicit self-update.
pub fn self_update(opts: &UpdateOptions) -> Result<UpdateOutcome, TebakoError> {
    if offline_env(opts.env) {
        return Err(err(
            EX_TEBAKO_UNAVAILABLE,
            "self-update: refused — TEBAKO_OFFLINE is set; unset TEBAKO_OFFLINE (or install from your offline bundle) to update",
        ));
    }
    let require_signed = require_signed_env(opts.env);
    let platform = tpkg::runtime_store::platform_string();
    let (version, origin) = resolve_origin(opts, platform)?;
    if version.is_empty() || version.contains(['/', '\\', ' ']) {
        return Err(err(
            EX_USAGE,
            format!("self-update: invalid release version \"{version}\""),
        ));
    }
    let prefix = resolve_prefix(opts)?;
    std::fs::create_dir_all(&prefix).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!(
                "self-update: cannot create prefix {}: {e}",
                prefix.display()
            ),
        )
    })?;
    let staging = prefix.join(format!(".tebako-self-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    let staged_dir = staging.join("new");
    let backup_dir = staging.join("backup");
    std::fs::create_dir_all(&staged_dir).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!(
                "self-update: cannot create staging dir {}: {e}",
                staged_dir.display()
            ),
        )
    })?;
    std::fs::create_dir_all(&backup_dir).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!(
                "self-update: cannot create backup dir {}: {e}",
                backup_dir.display()
            ),
        )
    })?;

    let _staging_guard = StagingGuard {
        path: staging.clone(),
    };

    let mut signer: Option<String> = None;
    for tool in crate::bundle::TOOLS {
        let asset = asset_name(tool, &version, platform);
        let bytes = origin.fetch_required(&asset, "asset")?;
        let sidecar_bytes = match origin.fetch_optional(&format!("{asset}.sha256"))? {
            Some(b) => b,
            None => {
                return Err(err(
                    EX_TEBAKO_SHA,
                    format!(
                        "self-update: {asset} has no .sha256 sidecar — refusing an unanchored update; nothing installed"
                    ),
                ));
            }
        };
        let expected = parse_sidecar(&sidecar_bytes, &asset)?;
        let actual = tebako_resolve::sha256_hex(&bytes);
        if actual != expected {
            return Err(err(
                EX_TEBAKO_SHA,
                format!(
                    "self-update: {asset} sha256 mismatch — sidecar pins {expected}, served bytes hash to {actual}; refusing a tampered update; nothing installed"
                ),
            ));
        }

        let sidecar_asc = origin.fetch_optional(&format!("{asset}.sha256.asc"))?;
        let sidecar_pqc = origin.fetch_optional(&format!("{asset}.sha256.pqc.asc"))?;
        if sidecar_asc.is_some() || sidecar_pqc.is_some() {
            verify_arms(
                opts.home,
                &format!("{asset}.sha256"),
                &sidecar_bytes,
                sidecar_asc.as_deref(),
                sidecar_pqc.as_deref(),
                false,
            )?;
        }

        let asset_asc = origin.fetch_optional(&format!("{asset}.asc"))?;
        let asset_pqc = origin.fetch_optional(&format!("{asset}.pqc.asc"))?;
        let asset_signer = verify_arms(
            opts.home,
            &asset,
            &bytes,
            asset_asc.as_deref(),
            asset_pqc.as_deref(),
            require_signed,
        )?;
        if signer.is_none() {
            signer = asset_signer;
        }
        let staged = staged_dir.join(installed_name(tool));
        std::fs::write(&staged, &bytes).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("self-update: cannot stage {}: {e}", staged.display()),
            )
        })?;
        chmod_executable(&staged)?;
    }

    // Atomic swap: move existing targets to the backup, move staged
    // binaries into place. Any failure restores the backup.
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for tool in crate::bundle::TOOLS {
        let name = installed_name(tool);
        let target = prefix.join(&name);
        let staged = staged_dir.join(&name);
        let backup = backup_dir.join(&name);
        if target.exists() {
            if let Err(e) = std::fs::rename(&target, &backup) {
                rollback(&moved);
                return Err(err(
                    EX_TEBAKO_IO,
                    format!(
                        "self-update: cannot move {} aside for the update: {e} — rolled back; nothing changed",
                        target.display()
                    ),
                ));
            }
        }
        if let Err(e) = std::fs::rename(&staged, &target) {
            if backup.exists() {
                let _ = std::fs::rename(&backup, &target);
            }
            rollback(&moved);
            return Err(err(
                EX_TEBAKO_IO,
                format!(
                    "self-update: cannot install {}: {e} — rolled back; nothing changed",
                    target.display()
                ),
            ));
        }
        moved.push((target, backup));
    }

    // Validate every swapped binary with `--version` before discarding
    // the backup.
    for (target, _) in &moved {
        let ok = match Command::new(target).arg("--version").output() {
            Ok(out) => out.status.success() && (!out.stdout.is_empty() || !out.stderr.is_empty()),
            Err(_) => false,
        };
        if !ok {
            rollback(&moved);
            return Err(err(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "self-update: new {} failed `--version` validation — rolled back to the previous binaries; nothing changed",
                    target.display()
                ),
            ));
        }
    }

    // Success: the staging guard drops the backup + staging dirs.
    let tools: Vec<PathBuf> = moved.into_iter().map(|(target, _)| target).collect();
    let source = origin.describe();
    crate::install::journal(
        opts.home,
        &format!(
            "event=self-update version={version} prefix={} tools=tebako,tebako-shim,tfs,tebako-pkg signer={} source={source}",
            prefix.display(),
            signer.as_deref().unwrap_or("unsigned")
        ),
    );
    Ok(UpdateOutcome {
        version,
        prefix,
        tools,
        signer,
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_names_follow_the_release_grammar() {
        assert_eq!(
            asset_name("tebako", "2.8.1", "macos-arm64"),
            "tebako-2.8.1-macos-arm64"
        );
        assert_eq!(
            asset_name("tebako-pkg", "2.8.1", "windows-ucrt64"),
            "tebako-pkg-2.8.1-windows-ucrt64.exe"
        );
        assert_eq!(normalize_version("v2.8.1"), "2.8.1");
        assert_eq!(normalize_version(" 2.8.1 "), "2.8.1");
    }

    #[test]
    fn offline_is_a_named_refusal() {
        let dir = std::env::temp_dir().join(format!(
            "tebako-cli-self-update-offline-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut env = BTreeMap::new();
        env.insert("TEBAKO_OFFLINE".to_string(), "1".to_string());
        let opts = UpdateOptions {
            home: &dir.join("home"),
            version: Some("2.8.1"),
            from: Some("file:///nonexistent"),
            prefix: Some(&dir.join("prefix")),
            env: &env,
        };
        let e = self_update(&opts).unwrap_err();
        assert_eq!(e.code, 69);
        assert!(e.message.contains("TEBAKO_OFFLINE"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
