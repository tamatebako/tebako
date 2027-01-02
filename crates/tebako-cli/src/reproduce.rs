//! `tebako verify-reproduce` — the one-command third-party reproduction
//! check (spec 52).
//!
//! Takes a published reproducibility verdict (spec 47) — a local file,
//! an https:// URL, a `file://` mirror path, or a release reference
//! (`tfs:github:owner/repo:tag#<verdict>.json`) — verifies the record
//! itself (shape, evidence digests, signature arms: the same machinery
//! `tebako audit evidence verify` runs), reads its `reproducibility`
//! block (the rebuild pins: `SOURCE_DATE_EPOCH`, the source pin(s), the
//! toolchain pin(s), the rebuild recipe and the per-artifact digests),
//! and compares the rebuilt artifact bytes against those digests.
//!
//! The rebuild has two forms:
//!
//! - `--source <dir>`: a checkout of the verdict's pinned source commit;
//!   the block's `rebuild` recipe (`limnifs-image`: image
//!   `<source>/<tree>` with the in-process LimniFS writer) runs HERE,
//!   pinned to the block's `SOURCE_DATE_EPOCH` — never the ambient
//!   environment's.
//! - `--artifacts <dir>`: the outputs of the documented external rebuild
//!   (spec 52 §3), named exactly as the block's `artifacts[].name`.
//!
//! The report is the `reproducibility_report_schema: 1` document
//! (`--json`) or the human diff summary naming the FIRST differing byte
//! on a mismatch. Exit 0 = reproduced; 83 (`EX_TEBAKO_EVIDENCE`) = a
//! digest disagreement; 65 = the verdict carries no usable block; 64 =
//! usage; 74 = a file the comparison needs is unreadable.

use std::path::{Path, PathBuf};

use tebako_json::Value;

use crate::error::TebakoError;
use crate::evidence::{load_keyring, verify_target, EX_EVIDENCE};
use crate::options::PressImageFormat;
use tebako_reproduce::{parse_block, ReproBlock};
use tebako_verify::reproduce::{reproduce_verified, ReproduceResult};

const EX_USAGE: i32 = 64;
const EX_MANIFEST: i32 = 65;
const EX_IO: i32 = 74;

const USAGE: &str = "usage: tebako verify-reproduce <verdict-file | tfs:github:<owner>/<repo>:<tag>#<asset> | https://… | file://…> [--source <dir>] [--artifacts <dir>] [--source-tarball <file>]... [--json]";

/// A named refusal in the CLI's error form: `<target>: <finding>: <detail>`.
fn named(target: &str, finding: &str, detail: impl AsRef<str>, code: i32) -> TebakoError {
    TebakoError::new(format!("{target}: {finding}: {}", detail.as_ref()), code)
}

fn repro_error(target: &str, e: tebako_reproduce::ReproError) -> TebakoError {
    named(target, &e.finding, e.detail, e.code)
}

struct Options {
    target: String,
    source: Option<PathBuf>,
    artifacts: Option<PathBuf>,
    source_tarballs: Vec<PathBuf>,
    json: bool,
}

fn parse_args(args: &[String]) -> Result<Options, TebakoError> {
    let mut target: Option<String> = None;
    let mut source = None;
    let mut artifacts = None;
    let mut source_tarballs = Vec::new();
    let mut json = false;
    let mut i = 0usize;
    let value = |args: &[String], i: &mut usize, flag: &str| -> Result<String, TebakoError> {
        *i += 1;
        args.get(*i)
            .cloned()
            .ok_or_else(|| TebakoError::new(format!("{flag} needs a value ({USAGE})"), EX_USAGE))
    };
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "--source" => source = Some(PathBuf::from(value(args, &mut i, "--source")?)),
            "--artifacts" => artifacts = Some(PathBuf::from(value(args, &mut i, "--artifacts")?)),
            "--source-tarball" => {
                source_tarballs.push(PathBuf::from(value(args, &mut i, "--source-tarball")?))
            }
            other if other.starts_with("--") => {
                return Err(TebakoError::new(
                    format!("unknown verify-reproduce option '{other}' ({USAGE})"),
                    EX_USAGE,
                ))
            }
            other => {
                if target.is_some() {
                    return Err(TebakoError::new(
                        format!("verify-reproduce takes one verdict target ({USAGE})"),
                        EX_USAGE,
                    ));
                }
                target = Some(other.to_string());
            }
        }
        i += 1;
    }
    let Some(target) = target else {
        return Err(TebakoError::new(
            format!("verify-reproduce needs a verdict file, URL or release reference ({USAGE})"),
            EX_USAGE,
        ));
    };
    Ok(Options {
        target,
        source,
        artifacts,
        source_tarballs,
        json,
    })
}

/// Rebuild the block's recipe artifact into `staging` (the pinned
/// `SOURCE_DATE_EPOCH`), and stage the other artifact pins from
/// `--artifacts` beside it so one comparison directory covers them all.
fn rebuild_into(
    block: &ReproBlock,
    source: &Path,
    artifacts: Option<&Path>,
    staging: &Path,
    target_label: &str,
) -> Result<String, TebakoError> {
    let recipe = block.rebuild.as_ref().ok_or_else(|| {
        named(
            target_label,
            "rebuild-recipe-missing",
            "the verdict's reproducibility block declares no rebuild recipe (spec 52 §2) — pass --artifacts <dir> with the outputs of the documented rebuild (spec 52 §3) instead",
            EX_MANIFEST,
        )
    })?;
    let rebuilt_name = recipe
        .artifact
        .clone()
        .unwrap_or_else(|| block.artifacts[0].name.clone());
    let tree = source.join(&recipe.tree);
    if !tree.is_dir() {
        return Err(named(
            target_label,
            "rebuild-tree-missing",
            format!(
                "the rebuild recipe's tree `{}` is not a directory beneath --source {} — check out the verdict's source commit first (spec 52 §3)",
                recipe.tree,
                source.display()
            ),
            EX_IO,
        ));
    }
    let out = staging.join(&rebuilt_name);
    crate::image::build_image_for_runtime(
        &out,
        &tree,
        PressImageFormat::Limnifs,
        &tpkg::exclude::ExcludeSet::default(),
        Some(block.source_date_epoch),
        false,
        crate::DEFAULT_TEBAKO_VERSION,
    )?;
    if let Some(dir) = artifacts {
        for pin in &block.artifacts {
            if pin.name == rebuilt_name {
                continue;
            }
            let from = dir.join(&pin.name);
            if from.is_file() {
                std::fs::copy(&from, staging.join(&pin.name)).map_err(|e| {
                    named(
                        target_label,
                        "io-error",
                        format!("cannot stage `{}`: {e}", from.display()),
                        EX_IO,
                    )
                })?;
            }
        }
    }
    Ok(rebuilt_name)
}

/// `tebako verify-reproduce <verdict|release> [--source <dir>]
/// [--artifacts <dir>] [--source-tarball <file>]... [--json]` (spec 52 §3).
pub fn run(args: &[String]) -> Result<(), TebakoError> {
    let opts = parse_args(args)?;
    if opts.source.is_none() && opts.artifacts.is_none() {
        return Err(TebakoError::new(
            format!(
                "verify-reproduce needs --source <dir> (rebuild in-process from a checkout of the pinned source commit) or --artifacts <dir> (the rebuild outputs made by the documented command) ({USAGE})"
            ),
            EX_USAGE,
        ));
    }

    let keyring = load_keyring(&opts.target)?;
    let verified = verify_target(&opts.target, &keyring)?;
    if verified.len() != 1 {
        return Err(TebakoError::new(
            format!(
                "verify-reproduce takes one verdict — `{}` holds {} (pass a verdict file, URL or release reference) ({USAGE})",
                opts.target,
                verified.len()
            ),
            EX_USAGE,
        ));
    }
    let verdict = &verified[0];
    if verdict.verdict.kind != "reproducibility" {
        return Err(named(
            &opts.target,
            "verdict-kind-mismatch",
            format!(
                "verdict `{}` is kind `{}`; verify-reproduce reads reproducibility verdicts (kind `reproducibility`)",
                verdict.verdict.id, verdict.verdict.kind
            ),
            EX_MANIFEST,
        ));
    }
    let Some(block) = parse_block(&verdict.raw).map_err(|e| repro_error(&opts.target, e))? else {
        return Err(named(
            &opts.target,
            "reproducibility-block-missing",
            format!(
                "verdict `{}` carries no `reproducibility` block (spec 52 §2) — there are no rebuild pins or artifact digests to reproduce against",
                verdict.verdict.id
            ),
            EX_MANIFEST,
        ));
    };

    // The comparison directory: a staging dir when the rebuild runs here,
    // else the caller's --artifacts directory.
    let staging;
    let artifacts_dir: &Path = match &opts.source {
        Some(source) => {
            staging = tempfile::tempdir().map_err(|e| {
                named(
                    &opts.target,
                    "io-error",
                    format!("cannot create a staging dir: {e}"),
                    EX_IO,
                )
            })?;
            rebuild_into(
                &block,
                source,
                opts.artifacts.as_deref(),
                staging.path(),
                &opts.target,
            )?;
            staging.path()
        }
        None => opts.artifacts.as_deref().unwrap_or(Path::new(".")),
    };

    let target_path = Path::new(&opts.target);
    let result: ReproduceResult = reproduce_verified(
        &verified,
        target_path,
        &opts.target,
        Some(artifacts_dir),
        &opts.source_tarballs,
    )?;

    if opts.json {
        let report = result
            .reports
            .first()
            .map(|r| r.to_json())
            .unwrap_or(Value::Null);
        println!("{}", tebako_json::to_string(&report));
    } else {
        for report in &result.reports {
            print!("{}", report.render_human());
        }
    }

    if result.status() == "pass" {
        return Ok(());
    }
    let detail = result
        .findings
        .iter()
        .map(|f| f.message.clone())
        .collect::<Vec<_>>()
        .join("\n");
    Err(TebakoError::new(
        if detail.is_empty() {
            format!(
                "{}: reproducibility-not-reproduced: the report is not `pass` (spec 52 §4)",
                opts.target
            )
        } else {
            detail
        },
        EX_EVIDENCE,
    ))
}
