//! `tebako oci attachments <tfs+oci://<host>/<repo>[:tag|@digest]>`
//! (spec 38 §3/§13): list — and optionally collect — the additive
//! SBOM/provenance/VEX attachment mirrors of a published payload or
//! runtime manifest digest. Discovery uses the OCI v1.1 Referrers API
//! when the registry answers 200 and the sibling digest-tag fallback
//! (`sha256-<subject manifest hex>.<suffix>`) otherwise. No shell-outs
//! (no ORAS dependency); never a trust input.

use std::path::PathBuf;

use crate::error::TebakoError;

const EX_USAGE: i32 = 64;
const EX_TEBAKO_IO: i32 = 74;

const USAGE: &str =
    "usage: tebako oci attachments <tfs+oci://<host>/<repo>[:tag|@digest]> [--out <dir>] [--json]";

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message.into(), code)
}

pub fn run(args: &[String]) -> Result<(), TebakoError> {
    match args.first().map(|a| a.as_str()) {
        Some("attachments") => run_attachments(&args[1..]),
        Some(other) => Err(err(
            EX_USAGE,
            format!("unknown oci subcommand '{other}' (expected attachments)\n{USAGE}"),
        )),
        None => Err(err(EX_USAGE, USAGE)),
    }
}

fn safe_title(title: &str) -> String {
    if !title.is_empty()
        && !title.contains('/')
        && !title.contains('\\')
        && title != "."
        && title != ".."
    {
        title.to_string()
    } else {
        "attachment.bin".to_string()
    }
}

fn run_attachments(args: &[String]) -> Result<(), TebakoError> {
    let mut reference: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut json = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        match arg.as_str() {
            "--json" => json = true,
            "--out" => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| err(EX_USAGE, format!("--out needs a directory\n{USAGE}")))?;
                out = Some(PathBuf::from(value));
            }
            other if other.starts_with('-') => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown oci attachments option '{other}'\n{USAGE}"),
                ))
            }
            other if reference.is_none() => reference = Some(other.to_string()),
            other => {
                return Err(err(
                    EX_USAGE,
                    format!("oci attachments takes one reference (extra '{other}')\n{USAGE}"),
                ))
            }
        }
        i += 1;
    }
    let reference = reference.ok_or_else(|| err(EX_USAGE, USAGE))?;
    let parsed = tebako_resolve::Reference::parse(&reference)
        .map_err(|e| err(EX_USAGE, format!("invalid reference '{reference}': {e}")))?;
    if !matches!(parsed, tebako_resolve::Reference::Oci { .. }) {
        return Err(err(
            EX_USAGE,
            format!("oci attachments needs a tfs+oci:// reference, got '{reference}'"),
        ));
    }
    let attachments =
        tebako_resolve::oci::list_attachments(&tebako_resolve::HttpTransport, &parsed, None)
            .map_err(crate::install::map_resolve)?;
    let mut collected: Vec<(String, PathBuf)> = Vec::new();
    if let Some(dir) = &out {
        std::fs::create_dir_all(dir).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot create {}: {e}", dir.display()),
            )
        })?;
        for attachment in &attachments {
            let bytes = tebako_resolve::oci::fetch_attachment(
                &tebako_resolve::HttpTransport,
                &parsed,
                None,
                attachment,
                &attachment.layer,
            )
            .map_err(crate::install::map_resolve)?;
            let path = dir.join(safe_title(&attachment.title));
            std::fs::write(&path, &bytes).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot write {}: {e}", path.display()),
                )
            })?;
            collected.push((safe_title(&attachment.title), path));
        }
    }
    if json {
        let items: Vec<tebako_json::Value> = attachments
            .iter()
            .map(|a| {
                tebako_json::Value::Object(vec![
                    (
                        "kind".to_string(),
                        tebako_json::Value::String(a.kind.tag_suffix().to_string()),
                    ),
                    (
                        "artifactType".to_string(),
                        tebako_json::Value::String(a.artifact_type.clone()),
                    ),
                    (
                        "title".to_string(),
                        tebako_json::Value::String(a.title.clone()),
                    ),
                    (
                        "manifestDigest".to_string(),
                        tebako_json::Value::String(format!("sha256:{}", a.manifest_digest)),
                    ),
                    (
                        "layerDigest".to_string(),
                        tebako_json::Value::String(a.layer.digest.clone()),
                    ),
                    (
                        "size".to_string(),
                        tebako_json::Value::Number(a.layer.size.to_string()),
                    ),
                    (
                        "discovery".to_string(),
                        tebako_json::Value::String(a.discovery.as_str().to_string()),
                    ),
                ])
            })
            .collect();
        let doc = tebako_json::Value::Object(vec![(
            "attachments".to_string(),
            tebako_json::Value::Array(items),
        )]);
        println!("{}", tebako_json::to_string(&doc));
    } else {
        if attachments.is_empty() {
            println!("oci attachments: none for {reference}");
        }
        for attachment in &attachments {
            println!(
                "  {} {} sha256:{} ({}, {})",
                attachment.kind.tag_suffix(),
                attachment.title,
                attachment.layer.digest,
                attachment.discovery.as_str(),
                attachment.artifact_type
            );
        }
        for (name, path) in &collected {
            println!("  collected {name} -> {}", path.display());
        }
    }
    Ok(())
}
