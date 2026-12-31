//! `reproduce` — the one-command third-party reproduction check (spec 51).
//!
//! Takes a verified reproducibility verdict (spec 47), reads its
//! `reproducibility` block (the rebuild pins: `SOURCE_DATE_EPOCH`, the
//! source pin(s), the toolchain pin(s), the rebuild recipe and the
//! per-artifact digests), compares the rebuilt artifacts handed to it
//! against those digests, and renders the `reproducibility_report_schema:
//! 1` report (JSON + the human diff summary naming the first differing
//! byte).
//!
//! The rebuild itself is not run here — this crate is the standalone
//! offline verifier (no writer, no store, no network). The documented
//! rebuild (spec 51 §3) produces the artifact bytes; this module is what
//! compares them. `tebako verify-reproduce --source` is the CLI form
//! that rebuilds in-process before comparing through this same code.

use std::path::{Path, PathBuf};

use tebako_json::Value;
use tebako_reproduce::{
    check_source, check_toolchain, compare_artifact, parse_block, Report, ReportVerdict,
    SourceOutcome,
};

use crate::error::{VerifyError, EX_EVIDENCE, EX_IO, EX_MANIFEST, EX_USAGE};
use crate::evidence::{finding, verify_local, VerifiedVerdict};
use crate::sig::SignatureVerifier;

/// The result of one reproduction check: one report per verified
/// verdict, plus the findings of every disagreement (empty = reproduced).
pub struct ReproduceResult {
    pub reports: Vec<Report>,
    pub findings: Vec<VerifyError>,
}

impl ReproduceResult {
    pub fn status(&self) -> &'static str {
        if self.findings.is_empty()
            && !self.reports.is_empty()
            && self.reports.iter().all(|r| r.status() == "pass")
        {
            "pass"
        } else {
            "fail"
        }
    }

    /// The command-specific `result` object of the `verify_schema: 1`
    /// document: `{"status": …, "reports": [<reproducibility_report_schema: 1>…]}`.
    pub fn to_json(&self) -> Value {
        Value::Object(vec![
            (
                "status".to_string(),
                Value::String(self.status().to_string()),
            ),
            (
                "reports".to_string(),
                Value::Array(self.reports.iter().map(|r| r.to_json()).collect()),
            ),
        ])
    }
}

fn repro_error(label: &str, e: tebako_reproduce::ReproError) -> VerifyError {
    VerifyError::finding(e.code, label, &e.finding, e.detail)
}

/// The artifacts' reference (published) bytes: the verdict's own
/// directory when the target is an existing local file or directory;
/// `None` for a remote (URL / release reference) target, whose sibling
/// bytes are not on disk.
fn reference_dir(target: &Path) -> Option<PathBuf> {
    if target.is_dir() {
        return Some(target.to_path_buf());
    }
    if target.is_file() {
        return target
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .or_else(|| Some(PathBuf::from(".")));
    }
    None
}

fn read_optional(path: &Path, label: &str) -> Result<Option<Vec<u8>>, VerifyError> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(finding(
            EX_IO,
            label,
            "io-error",
            format!("cannot read `{}`: {e}", path.display()),
        )),
    }
}

/// The local tool identity the toolchain pins are reported against: the
/// running verifier's own version, under both names a tebako release
/// pins (the `tebako` CLI and its `tfs` writer ship one version).
fn local_toolchain() -> [(&'static str, &'static str); 2] {
    [
        ("tfs", env!("CARGO_PKG_VERSION")),
        ("tebako", env!("CARGO_PKG_VERSION")),
    ]
}

/// Verify the verdict(s) at `target` and compare the rebuilt artifacts
/// in `artifacts_dir` against the reproducibility block's pins.
///
/// - `--source-tarball <file>` (repeatable): a source archive supplied
///   for a `sources[]` pin — its basename selects the pin by name, and a
///   digest disagreement is a `source-pin-mismatch` finding (83).
/// - `artifacts_dir`: the rebuild outputs, named exactly as the block's
///   `artifacts[].name`; a missing output is `rebuilt-artifact-missing`
///   (74), never a silent skip.
pub fn reproduce_local(
    target: &Path,
    label: &str,
    artifacts_dir: Option<&Path>,
    source_tarballs: &[PathBuf],
    keyring: &[u8],
    verifier: &dyn SignatureVerifier,
) -> Result<ReproduceResult, VerifyError> {
    let verified = verify_local(target, label, None, keyring, verifier)?;
    reproduce_verified(&verified, target, label, artifacts_dir, source_tarballs)
}

/// The comparison half: everything after the verdict record verified.
pub fn reproduce_verified(
    verified: &[VerifiedVerdict],
    target: &Path,
    label: &str,
    artifacts_dir: Option<&Path>,
    source_tarballs: &[PathBuf],
) -> Result<ReproduceResult, VerifyError> {
    let base = reference_dir(target);
    let local = local_toolchain();
    let mut reports = Vec::new();
    let mut findings = Vec::new();

    for v in verified {
        if v.verdict.kind != "reproducibility" {
            return Err(finding(
                EX_MANIFEST,
                label,
                "verdict-kind-mismatch",
                format!(
                    "verdict `{}` is kind `{}`; `reproduce` reads reproducibility verdicts (kind `reproducibility`)",
                    v.verdict.id, v.verdict.kind
                ),
            ));
        }
        let Some(block) = parse_block(&v.raw).map_err(|e| repro_error(label, e))? else {
            return Err(finding(
                EX_MANIFEST,
                label,
                "reproducibility-block-missing",
                format!(
                    "verdict `{}` carries no `reproducibility` block (spec 51 §2) — the rebuild pins and per-artifact digests are what a third party reproduces against; a reproducibility verification run must emit the block",
                    v.verdict.id
                ),
            ));
        };

        let Some(dir) = artifacts_dir else {
            return Err(VerifyError::new(
                "reproduce needs --artifacts <dir>: the rebuilt artifact bytes a comparison runs against (spec 51 §3 — rebuild first, then reproduce)",
                EX_USAGE,
            ));
        };

        // Sources: every supplied archive must name a pin of this
        // verdict; pins without a supplied archive stay `unchecked`.
        let mut supplied: Vec<(&str, Vec<u8>)> = Vec::new();
        for path in source_tarballs {
            let name = path.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
                finding(
                    EX_USAGE,
                    label,
                    "source-tarball-invalid",
                    format!(
                        "--source-tarball `{}` has no UTF-8 file name",
                        path.display()
                    ),
                )
            })?;
            let bytes = read_optional(path, label)?.ok_or_else(|| {
                finding(
                    EX_IO,
                    label,
                    "source-tarball-missing",
                    format!("source archive `{}` is not readable", path.display()),
                )
            })?;
            if !block.sources.iter().any(|p| p.name == name) {
                // A supplied archive the verdict does not pin proves
                // nothing: name the refusal, never silently ignore it.
                check_source(&block.sources, name, &bytes).map_err(|e| repro_error(label, e))?;
            }
            supplied.push((name, bytes));
        }
        let mut sources: Vec<SourceOutcome> = Vec::new();
        for pin in &block.sources {
            match supplied.iter().find(|(name, _)| *name == pin.name) {
                None => sources.push(SourceOutcome {
                    name: pin.name.clone(),
                    expected_sha256: pin.sha256.clone(),
                    actual_sha256: None,
                    status: tebako_reproduce::PinStatus::Unchecked,
                }),
                Some((_, bytes)) => {
                    let outcome = check_source(&block.sources, &pin.name, bytes)
                        .map_err(|e| repro_error(label, e))?;
                    if outcome.status == tebako_reproduce::PinStatus::Mismatch {
                        findings.push(finding(
                            EX_EVIDENCE,
                            &pin.name,
                            "source-pin-mismatch",
                            format!(
                                "source archive `{}` hashes to {} but the verdict pins {} — the rebuild input is not the pinned source",
                                pin.name,
                                outcome.actual_sha256.as_deref().unwrap_or("?"),
                                pin.sha256
                            ),
                        ));
                    }
                    sources.push(outcome);
                }
            }
        }

        let toolchain = check_toolchain(&block.toolchain, &local);

        let mut artifacts = Vec::new();
        for pin in &block.artifacts {
            let actual_path = dir.join(&pin.name);
            let actual = read_optional(&actual_path, label)?.ok_or_else(|| {
                finding(
                    EX_IO,
                    label,
                    "rebuilt-artifact-missing",
                    format!(
                        "the rebuild output `{}` is not in `{}` — rebuild the artifact at SOURCE_DATE_EPOCH={} (spec 51 §3), then re-run reproduce",
                        pin.name,
                        dir.display(),
                        block.source_date_epoch
                    ),
                )
            })?;
            let reference = match &base {
                Some(dir) => read_optional(&dir.join(&pin.name), label)?,
                None => None,
            };
            let outcome = compare_artifact(pin, &actual, reference.as_deref());
            if outcome.status == tebako_reproduce::ArtifactStatus::Mismatch {
                let diff = match &outcome.first_diff {
                    Some(d) => format!(
                        "; first differing byte at offset {}: declared {}, rebuilt {}",
                        d.offset,
                        match d.expected_byte {
                            Some(b) => format!("0x{b:02x}"),
                            None => "(end of file)".to_string(),
                        },
                        match d.actual_byte {
                            Some(b) => format!("0x{b:02x}"),
                            None => "(end of file)".to_string(),
                        }
                    ),
                    None => String::new(),
                };
                findings.push(finding(
                    EX_EVIDENCE,
                    &pin.name,
                    "artifact-digest-mismatch",
                    format!(
                        "`{}` rebuilt to sha256 {} ({} B) but the verdict pins {} ({} B){diff}",
                        pin.name,
                        outcome.actual_sha256,
                        outcome.actual_size,
                        pin.sha256,
                        match pin.size {
                            Some(n) => n.to_string(),
                            None => "?".to_string(),
                        }
                    ),
                ));
            }
            artifacts.push(outcome);
        }

        reports.push(Report {
            verdict: ReportVerdict {
                id: v.verdict.id.clone(),
                kind: v.verdict.kind.clone(),
                result: v.verdict.result.status.clone(),
                path: v.path.clone(),
                signature: v.signature_state.to_string(),
            },
            source_date_epoch: block.source_date_epoch,
            rebuild_tree: block.rebuild.as_ref().map(|r| r.tree.clone()),
            sources,
            toolchain,
            artifacts,
        });
    }

    Ok(ReproduceResult { reports, findings })
}
