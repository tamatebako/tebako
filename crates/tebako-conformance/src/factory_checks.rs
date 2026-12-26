//! The factory surface: clause-mapped checks over a candidate factory
//! release (a local mirror directory or a service release reference) or a
//! standalone release index / shard document.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::Value as Json;
use tebako_resolve::adapters::{adapter_for_host, Asset};
use tebako_resolve::{HttpTransport, Reference, Transport};
use tpkg::Platform;

use crate::clause_map::ClauseMap;
use crate::error::ConformanceError;
use crate::report::{assemble, Report, ReportTarget, SingleResult};

pub fn run(input: &str, full: bool, trust_keys: &[PathBuf]) -> Result<Report, ConformanceError> {
    let map = ClauseMap::embedded()?;
    run_with(&map, input, full, trust_keys)
}

pub fn run_with(
    map: &ClauseMap,
    input: &str,
    full: bool,
    trust_keys: &[PathBuf],
) -> Result<Report, ConformanceError> {
    let path = Path::new(input);
    if path.is_file() {
        let bytes = std::fs::read(path)
            .map_err(|e| ConformanceError::io(format!("cannot read {input}: {e}")))?;
        let (shards, errors) = parse_index_bytes(&bytes, path.file_name().and_then(|n| n.to_str()));
        let results = index_results(&shards, &errors);
        return Ok(assemble(
            map,
            ReportTarget {
                kind: "factory-index".to_string(),
                input: input.to_string(),
                sha256: Some(tebako_resolve::sha256_hex(&bytes)),
            },
            &["factory-index"],
            results,
        ));
    }
    let (space, label) = open_release(input)?;
    let names: Vec<String> = space.names();
    let name_set: BTreeSet<String> = names.iter().cloned().collect();
    let (shards, shard_errors) = load_release_shards(space.as_ref(), &names)?;
    let keyring = crate::signing::build_keyring(trust_keys)?;
    let mut results = index_results(&shards, &shard_errors);
    results.extend(release_results(
        &shards,
        &shard_errors,
        space.as_ref(),
        &name_set,
        full,
        &keyring,
    ));
    Ok(assemble(
        map,
        ReportTarget {
            kind: "factory-release".to_string(),
            input: format!("{input} ({label})"),
            sha256: None,
        },
        &["factory-index", "factory-release"],
        results,
    ))
}

// ---------------------------------------------------------------------
// Release spaces
// ---------------------------------------------------------------------

trait ReleaseSpace {
    fn names(&self) -> Vec<String>;
    fn read(&self, name: &str) -> Result<Option<Vec<u8>>, String>;
    fn is_local(&self) -> bool;
}

struct DirSpace {
    dir: PathBuf,
}

impl ReleaseSpace for DirSpace {
    fn names(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
                if is_file {
                    out.push(entry.file_name().to_string_lossy().into_owned());
                }
            }
        }
        out.sort();
        out
    }

    fn read(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        if name.is_empty()
            || name.contains('/')
            || name.contains('\\')
            || name == "."
            || name == ".."
        {
            return Err(format!(
                "asset name {name:?} is not a single path component"
            ));
        }
        let path = self.dir.join(name);
        match std::fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        }
    }

    fn is_local(&self) -> bool {
        true
    }
}

struct ServiceSpace {
    assets: Vec<Asset>,
    transport: HttpTransport,
}

impl ReleaseSpace for ServiceSpace {
    fn names(&self) -> Vec<String> {
        let mut out: Vec<String> = self.assets.iter().map(|a| a.name.clone()).collect();
        out.sort();
        out
    }

    fn read(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        let Some(asset) = self.assets.iter().find(|a| a.name == name) else {
            return Ok(None);
        };
        self.transport
            .get_asset(&asset.url, asset.accept.as_deref(), asset.authenticate)
            .map(Some)
            .map_err(|e| format!("cannot fetch {name}: {e}"))
    }

    fn is_local(&self) -> bool {
        false
    }
}

fn open_release(input: &str) -> Result<(Box<dyn ReleaseSpace>, String), ConformanceError> {
    let path = Path::new(input);
    if path.is_dir() {
        return Ok((
            Box::new(DirSpace {
                dir: path.to_path_buf(),
            }),
            "local mirror".to_string(),
        ));
    }
    let reference = Reference::parse(input).map_err(|e| {
        ConformanceError::malformed(format!(
            "'{input}' is not a release directory and does not parse as a release reference: {e}"
        ))
    })?;
    match reference {
        Reference::Service {
            service,
            host,
            owner,
            repo,
            version,
            artifact: None,
            ..
        } => {
            let adapter = adapter_for_host(service, host.as_deref()).map_err(|e| {
                ConformanceError::malformed(format!("no service adapter for {input}: {e}"))
            })?;
            let assets = adapter
                .assets(&HttpTransport, &owner, &repo, &version)
                .map_err(|e| {
                    ConformanceError::io(format!("cannot list the release {input}: {e}"))
                })?;
            Ok((
                Box::new(ServiceSpace {
                    assets,
                    transport: HttpTransport,
                }),
                format!("{} {owner}/{repo}:{version}", service.name()),
            ))
        }
        Reference::Service {
            artifact: Some(artifact),
            ..
        } => Err(ConformanceError::malformed(format!(
            "factory reads a whole release — drop the #{artifact} selector from {input}"
        ))),
        Reference::File { path, .. } => {
            let p = PathBuf::from(path);
            if p.is_dir() {
                Ok((Box::new(DirSpace { dir: p }), "local mirror".to_string()))
            } else {
                Err(ConformanceError::malformed(format!(
                    "{input} does not name a release directory"
                )))
            }
        }
        other => Err(ConformanceError::malformed(format!(
            "factory needs a local release directory or a service release reference (tfs:github:/tfs:gitlab:/tfs:bb:), not {other}"
        ))),
    }
}

// ---------------------------------------------------------------------
// Shards
// ---------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Shard {
    /// The shard asset name (`<stem>.manifest.json`).
    name: String,
    /// The `<stem>` (the exe asset's flowed spelling).
    stem: String,
    /// The raw shard bytes as text (signed as-is).
    raw: String,
    json: Json,
}

fn parse_index_bytes(bytes: &[u8], file_name: Option<&str>) -> (Vec<Shard>, Vec<String>) {
    let parsed: Json = match serde_json::from_slice(bytes) {
        Ok(v) => v,
        Err(e) => {
            return (
                Vec::new(),
                vec![format!("the index is not valid JSON: {e}")],
            )
        }
    };
    let mut shards = Vec::new();
    let mut errors = Vec::new();
    match parsed {
        Json::Object(map) => match shard_from_map(map, file_name) {
            Ok(shard) => shards.push(shard),
            Err(e) => errors.push(e),
        },
        Json::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                match item {
                    Json::Object(map) => match shard_from_map(map.clone(), None) {
                        Ok(shard) => shards.push(shard),
                        Err(e) => errors.push(format!("index entry {i}: {e}")),
                    },
                    _ => errors.push(format!("index entry {i} is not a JSON object")),
                }
            }
        }
        _ => errors.push("the release index is not a JSON object or array".to_string()),
    }
    (shards, errors)
}

fn shard_from_map(
    map: serde_json::Map<String, Json>,
    source_name: Option<&str>,
) -> Result<Shard, String> {
    let json = Json::Object(map);
    let filename = field_str(&json, "filename").map(str::to_string);
    let name = match source_name {
        Some(name) if name.ends_with(".manifest.json") && name != "manifest.json" => {
            name.to_string()
        }
        _ => match &filename {
            Some(filename) => format!("{filename}.manifest.json"),
            None => source_name
                .map(str::to_string)
                .unwrap_or_else(|| "shard.manifest.json".to_string()),
        },
    };
    let stem = name
        .strip_suffix(".manifest.json")
        .unwrap_or(&name)
        .to_string();
    let raw = serde_json::to_string_pretty(&json)
        .map_err(|e| format!("cannot re-render the index entry: {e}"))?;
    Ok(Shard {
        name,
        stem,
        raw,
        json,
    })
}

fn load_release_shards(
    space: &dyn ReleaseSpace,
    names: &[String],
) -> Result<(Vec<Shard>, Vec<String>), ConformanceError> {
    let mut shard_names: Vec<String> = names
        .iter()
        .filter(|n| n.ends_with(".manifest.json") && n.as_str() != "manifest.json")
        .cloned()
        .collect();
    shard_names.sort();
    if shard_names.is_empty() {
        return Ok((
            Vec::new(),
            vec!["the release carries no <stem>.manifest.json shard".to_string()],
        ));
    }
    let mut shards = Vec::new();
    let mut errors = Vec::new();
    for name in shard_names {
        let bytes = space
            .read(&name)
            .map_err(|e| ConformanceError::io(format!("cannot read {name}: {e}")))?;
        let Some(bytes) = bytes else {
            errors.push(format!(
                "the release listing names {name} but reading it answered nothing"
            ));
            continue;
        };
        let raw = String::from_utf8(bytes)
            .map_err(|e| ConformanceError::io(format!("{name}: {e} decoding UTF-8")))?;
        match serde_json::from_str::<Json>(&raw) {
            Ok(Json::Object(map)) => {
                let stem = name
                    .strip_suffix(".manifest.json")
                    .unwrap_or(&name)
                    .to_string();
                shards.push(Shard {
                    name,
                    stem,
                    raw,
                    json: Json::Object(map),
                });
            }
            Ok(_) => errors.push(format!(
                "{name} is not a single JSON object (a shard is one manifest entry)"
            )),
            Err(e) => errors.push(format!("{name} is not valid JSON: {e}")),
        }
    }
    Ok((shards, errors))
}

// ---------------------------------------------------------------------
// JSON field helpers
// ---------------------------------------------------------------------

fn field_str<'a>(value: &'a Json, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
}

fn field_obj<'a>(value: &'a Json, key: &str) -> Option<&'a Json> {
    value.get(key).filter(|v| v.is_object())
}

fn field_positive(value: &Json, key: &str) -> bool {
    value
        .get(key)
        .and_then(|v| v.as_u64())
        .is_some_and(|n| n > 0)
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn keyid_ok(value: &str) -> bool {
    value.len() == 16
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

// ---------------------------------------------------------------------
// Shard facts
// ---------------------------------------------------------------------

#[derive(Debug, Clone)]
struct NamedAsset {
    name: String,
    sha256: String,
    label: &'static str,
}

fn named_assets(shard: &Shard) -> Vec<NamedAsset> {
    let mut out: Vec<NamedAsset> = Vec::new();
    let mut push = |name: Option<&str>, sha: Option<&str>, label: &'static str| {
        if let (Some(name), Some(sha)) = (name, sha) {
            if !out.iter().any(|a| a.name == name) {
                out.push(NamedAsset {
                    name: name.to_string(),
                    sha256: sha.to_string(),
                    label,
                });
            }
        }
    };
    push(
        field_str(&shard.json, "filename"),
        field_str(&shard.json, "sha256"),
        "exe",
    );
    if let Some(image) = field_obj(&shard.json, "image") {
        push(
            field_str(image, "filename"),
            field_str(image, "sha256"),
            "image",
        );
        if let Some(blksum) = field_obj(image, "blksum") {
            push(
                field_str(blksum, "filename"),
                field_str(blksum, "sha256"),
                "blksum",
            );
        }
    }
    if let Some(dll) = field_obj(&shard.json, "dll") {
        push(field_str(dll, "filename"), field_str(dll, "sha256"), "dll");
    }
    if let Some(bundle) = field_obj(&shard.json, "bundle") {
        push(
            field_str(bundle, "filename"),
            field_str(bundle, "sha256"),
            "bundle",
        );
    }
    if let Some(sbom) = field_obj(&shard.json, "sbom") {
        for key in ["exe", "image"] {
            if let Some(facet) = field_obj(sbom, key) {
                push(
                    field_str(facet, "filename"),
                    field_str(facet, "sha256"),
                    if key == "exe" {
                        "sbom-exe"
                    } else {
                        "sbom-image"
                    },
                );
            }
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArmKind {
    Classical,
    Pqc,
}

impl ArmKind {
    fn name(self) -> &'static str {
        match self {
            ArmKind::Classical => "classical",
            ArmKind::Pqc => "pqc",
        }
    }

    fn asc_name(self, artifact: &str) -> String {
        match self {
            ArmKind::Classical => format!("{artifact}.asc"),
            ArmKind::Pqc => format!("{artifact}.pqc.asc"),
        }
    }
}

#[derive(Debug, Clone)]
struct DeclaredArm {
    artifact: String,
    kind: ArmKind,
    asc: String,
}

fn record_pin(
    artifact: &str,
    kind: ArmKind,
    pin: &Json,
    loc: &str,
    arms: &mut Vec<DeclaredArm>,
    violations: &mut Vec<String>,
) {
    let Some(obj) = pin.as_object() else {
        violations.push(format!("{loc} is not an object"));
        return;
    };
    let keyid = obj
        .get("keyid")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let asc = obj
        .get("asc")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    if !keyid_ok(&keyid) {
        violations.push(format!("{loc}.keyid '{keyid}' is not 16 lowercase hex"));
    }
    if asc.trim().is_empty() {
        violations.push(format!("{loc}.asc must not be empty"));
    } else {
        let expected = kind.asc_name(artifact);
        if asc != expected {
            violations.push(format!(
                "{loc}.asc '{asc}' is not the spec 09 §5b spelling '{expected}' for {artifact}"
            ));
        }
    }
    arms.push(DeclaredArm {
        artifact: artifact.to_string(),
        kind,
        asc,
    });
}

fn visit_facet_pins(
    value: &Json,
    artifact: &str,
    loc: &str,
    arms: &mut Vec<DeclaredArm>,
    violations: &mut Vec<String>,
) {
    if let Some(pin) = value.get("signature") {
        record_pin(
            artifact,
            ArmKind::Classical,
            pin,
            &format!("{loc}.signature"),
            arms,
            violations,
        );
    }
    if let Some(pin) = value.get("pqc_signature") {
        record_pin(
            artifact,
            ArmKind::Pqc,
            pin,
            &format!("{loc}.pqc_signature"),
            arms,
            violations,
        );
    }
}

fn collect_arms(shard: &Shard) -> (Vec<DeclaredArm>, Vec<String>) {
    let mut arms = Vec::new();
    let mut violations = Vec::new();
    let Some(root_artifact) = field_str(&shard.json, "filename") else {
        return (arms, violations);
    };
    if let Some(pin) = shard.json.get("signature") {
        record_pin(
            root_artifact,
            ArmKind::Classical,
            pin,
            "signature",
            &mut arms,
            &mut violations,
        );
    }
    if let Some(pin) = shard.json.get("pqc_signature") {
        record_pin(
            root_artifact,
            ArmKind::Pqc,
            pin,
            "pqc_signature",
            &mut arms,
            &mut violations,
        );
    }
    for facet in ["image", "dll", "bundle"] {
        if let Some(obj) = field_obj(&shard.json, facet) {
            if let Some(artifact) = field_str(obj, "filename") {
                visit_facet_pins(obj, artifact, facet, &mut arms, &mut violations);
            }
        }
    }
    if let Some(sbom) = field_obj(&shard.json, "sbom") {
        for facet in ["exe", "image"] {
            if let Some(obj) = field_obj(sbom, facet) {
                if let Some(artifact) = field_str(obj, "filename") {
                    visit_facet_pins(
                        obj,
                        artifact,
                        &format!("sbom.{facet}"),
                        &mut arms,
                        &mut violations,
                    );
                }
            }
        }
    }
    (arms, violations)
}

fn served_names(shard: &Shard) -> Vec<String> {
    let mut names = vec![shard.name.clone()];
    for asset in named_assets(shard) {
        names.push(asset.name.clone());
        names.push(format!("{}.sha256", asset.name));
    }
    let mut seen = BTreeSet::new();
    names.retain(|n| seen.insert(n.clone()));
    names
}

fn signing_enabled(shard: &Shard, names: &BTreeSet<String>, arms: &[DeclaredArm]) -> bool {
    !arms.is_empty()
        || served_names(shard)
            .iter()
            .any(|n| names.contains(&format!("{n}.asc")))
}

fn hybrid_line(shard: &Shard, names: &BTreeSet<String>, arms: &[DeclaredArm]) -> bool {
    arms.iter().any(|a| a.kind == ArmKind::Pqc)
        || served_names(shard)
            .iter()
            .any(|n| names.contains(&format!("{n}.pqc.asc")))
}

// ---------------------------------------------------------------------
// Index-level checks
// ---------------------------------------------------------------------

fn validate_shard_shape(shard: &Shard) -> Vec<String> {
    let mut violations = Vec::new();
    if !shard.json.is_object() {
        violations.push(format!("{} is not a JSON object", shard.name));
        return violations;
    }
    match field_str(&shard.json, "filename") {
        Some(filename) => {
            if filename != shard.stem {
                violations.push(format!(
                    "{}: filename '{filename}' does not equal the shard stem '{}'",
                    shard.name, shard.stem
                ));
            }
        }
        None => violations.push(format!("{}: missing non-empty filename", shard.name)),
    }
    match field_str(&shard.json, "sha256") {
        Some(sha) if is_sha256(sha) => {}
        Some(sha) => violations.push(format!(
            "{}: sha256 '{sha}' is not 64 lowercase hex",
            shard.name
        )),
        None => violations.push(format!("{}: missing sha256", shard.name)),
    }
    if !field_positive(&shard.json, "size_bytes") {
        violations.push(format!(
            "{}: size_bytes must be a positive integer",
            shard.name
        ));
    }
    if field_str(&shard.json, "tebako_version").is_none() {
        violations.push(format!("{}: missing tebako_version", shard.name));
    }
    let has_language_version = shard
        .json
        .as_object()
        .map(|obj| {
            obj.iter().any(|(k, v)| {
                k.ends_with("_version")
                    && k != "tebako_version"
                    && k != "contract_version"
                    && v.as_str().is_some_and(|s| !s.trim().is_empty())
            })
        })
        .unwrap_or(false);
    if !has_language_version {
        violations.push(format!(
            "{}: no <language>_version identity key (e.g. ruby_version)",
            shard.name
        ));
    }
    match field_str(&shard.json, "platform") {
        Some(platform) if Platform::from_release_asset_name(platform).is_some() => {}
        Some(platform) => violations.push(format!(
            "{}: platform '{platform}' is not a tebako release platform name",
            shard.name
        )),
        None => violations.push(format!("{}: missing platform", shard.name)),
    }
    match field_obj(&shard.json, "image") {
        Some(image) => {
            match field_str(image, "filename") {
                Some(name) if name.ends_with(".tfs") => {}
                Some(name) => violations.push(format!(
                    "{}: image.filename '{name}' is not a .tfs asset",
                    shard.name
                )),
                None => violations.push(format!("{}: missing image.filename", shard.name)),
            }
            match field_str(image, "sha256") {
                Some(sha) if is_sha256(sha) => {}
                Some(sha) => violations.push(format!(
                    "{}: image.sha256 '{sha}' is not 64 lowercase hex",
                    shard.name
                )),
                None => violations.push(format!("{}: missing image.sha256", shard.name)),
            }
            if !field_positive(image, "size_bytes") {
                violations.push(format!(
                    "{}: image.size_bytes must be a positive integer",
                    shard.name
                ));
            }
            if let Some(blksum) = field_obj(image, "blksum") {
                match field_str(blksum, "filename") {
                    Some(name) if !name.trim().is_empty() => {}
                    _ => violations.push(format!(
                        "{}: image.blksum.filename must not be empty",
                        shard.name
                    )),
                }
                match field_str(blksum, "sha256") {
                    Some(sha) if is_sha256(sha) => {}
                    Some(sha) => violations.push(format!(
                        "{}: image.blksum.sha256 '{sha}' is not 64 lowercase hex",
                        shard.name
                    )),
                    None => {
                        violations.push(format!("{}: image.blksum.sha256 is missing", shard.name))
                    }
                }
            }
        }
        None => violations.push(format!("{}: missing image facet", shard.name)),
    }
    for facet in ["dll", "bundle"] {
        let Some(obj) = field_obj(&shard.json, facet) else {
            continue;
        };
        match field_str(obj, "filename") {
            Some(_) => {}
            None => violations.push(format!(
                "{}: {facet}.filename must not be empty",
                shard.name
            )),
        }
        match field_str(obj, "sha256") {
            Some(sha) if is_sha256(sha) => {}
            Some(sha) => violations.push(format!(
                "{}: {facet}.sha256 '{sha}' is not 64 lowercase hex",
                shard.name
            )),
            None => violations.push(format!("{}: {facet}.sha256 is missing", shard.name)),
        }
        if !field_positive(obj, "size_bytes") {
            violations.push(format!(
                "{}: {facet}.size_bytes must be a positive integer",
                shard.name
            ));
        }
    }
    if let Some(sbom) = field_obj(&shard.json, "sbom") {
        for facet in ["exe", "image"] {
            let Some(obj) = field_obj(sbom, facet) else {
                continue;
            };
            match field_str(obj, "filename") {
                Some(_) => {}
                None => violations.push(format!(
                    "{}: sbom.{facet}.filename must not be empty",
                    shard.name
                )),
            }
            match field_str(obj, "sha256") {
                Some(sha) if is_sha256(sha) => {}
                Some(sha) => violations.push(format!(
                    "{}: sbom.{facet}.sha256 '{sha}' is not 64 lowercase hex",
                    shard.name
                )),
                None => violations.push(format!("{}: sbom.{facet}.sha256 is missing", shard.name)),
            }
        }
    }
    violations
}

fn validate_shard_contract(shard: &Shard) -> Vec<String> {
    let mut violations = Vec::new();
    let Some(filename) = field_str(&shard.json, "filename") else {
        return vec![format!(
            "{}: cannot run the contract gate without a filename",
            shard.name
        )];
    };
    let array = Json::Array(vec![shard.json.clone()]);
    let text = match serde_json::to_string(&array) {
        Ok(t) => t,
        Err(e) => return vec![format!("{}: cannot encode card: {e}", shard.name)],
    };
    match tebako_resolve::contract::gate(&text, filename) {
        Ok(Some(set)) => {
            if set.era != 2 {
                violations.push(format!(
                    "{}: contract_era {} is not the era-2 release card",
                    shard.name, set.era
                ));
            }
            if set.contract_version != 2 {
                violations.push(format!(
                    "{}: contract_version {} is not the spec 17 contract (2)",
                    shard.name, set.contract_version
                ));
            }
            if set.mount_root.trim().is_empty() {
                violations.push(format!("{}: mount_root is empty", shard.name));
            }
        }
        Ok(None) => violations.push(format!(
            "{}: the card carries no entry for {filename}",
            shard.name
        )),
        Err(e) => violations.push(format!("{}: {e}", shard.name)),
    }
    match shard.json.get("image_layout").and_then(|v| v.as_i64()) {
        Some(n) if n >= 1 => {}
        Some(n) => violations.push(format!(
            "{}: image_layout {n} is not a positive layout generation",
            shard.name
        )),
        None => violations.push(format!("{}: missing image_layout", shard.name)),
    }
    if let Some(abi) = shard.json.get("abi") {
        match abi.as_str() {
            Some(s) if !s.trim().is_empty() => {}
            _ => violations.push(format!(
                "{}: abi is present but not a non-empty string",
                shard.name
            )),
        }
    }
    violations
}

fn index_results(shards: &[Shard], errors: &[String]) -> BTreeMap<String, SingleResult> {
    let mut out = BTreeMap::new();
    let failure = |errors: &[String]| -> Option<SingleResult> {
        if !errors.is_empty() {
            Some(SingleResult::fail(
                format!("{} error(s)", errors.len()),
                errors.join("; "),
            ))
        } else if shards.is_empty() {
            Some(SingleResult::fail(
                "no shards",
                "no manifest shard was read",
            ))
        } else {
            None
        }
    };
    out.insert(
        "FAC-13-2A-SHARD-SHAPE".to_string(),
        match failure(errors) {
            Some(f) => f,
            None => {
                let mut violations = Vec::new();
                for shard in shards {
                    violations.extend(validate_shard_shape(shard));
                }
                if violations.is_empty() {
                    SingleResult::pass(
                        format!("{} shard(s)", shards.len()),
                        format!("{} shard(s) carry a valid shape", shards.len()),
                    )
                } else {
                    SingleResult::fail(
                        format!("{} violation(s)", violations.len()),
                        violations.join("; "),
                    )
                }
            }
        },
    );
    out.insert(
        "FAC-18-C2-CONTRACT".to_string(),
        match failure(errors) {
            Some(f) => f,
            None => {
                let mut violations = Vec::new();
                for shard in shards {
                    violations.extend(validate_shard_contract(shard));
                }
                if violations.is_empty() {
                    SingleResult::pass(
                        format!("contract_version 2 × {}", shards.len()),
                        format!("{} shard(s) pass the contract gate", shards.len()),
                    )
                } else {
                    SingleResult::fail(
                        format!("{} violation(s)", violations.len()),
                        violations.join("; "),
                    )
                }
            }
        },
    );
    out.insert(
        "FAC-09-5-DECLARED-ARMS-NAMED".to_string(),
        match failure(errors) {
            Some(f) => f,
            None => {
                let mut violations = Vec::new();
                let mut arm_count = 0usize;
                for shard in shards {
                    let (arms, v) = collect_arms(shard);
                    arm_count += arms.len();
                    violations.extend(v);
                }
                if !violations.is_empty() {
                    SingleResult::fail(
                        format!("{} violation(s)", violations.len()),
                        violations.join("; "),
                    )
                } else if arm_count == 0 {
                    SingleResult::pass(
                        "no declarations",
                        "unsigned line: no signature declarations",
                    )
                } else {
                    SingleResult::pass(
                        format!("{arm_count} declared arm(s)"),
                        format!("{arm_count} declared arm(s) carry valid keyids and asc spellings"),
                    )
                }
            }
        },
    );
    out
}

// ---------------------------------------------------------------------
// Release-level checks
// ---------------------------------------------------------------------

type VerifyError = (String, i32, String);

fn verify_bytes(keyring: &[u8], data: &[u8], asc: &[u8]) -> Result<String, VerifyError> {
    crate::signing::verify_detached(keyring, data, asc).map_err(|f| (f.class, f.code, f.detail))
}

#[derive(Default)]
struct ArmTally {
    violations: Vec<String>,
    worst_code: Option<i32>,
    worst_class: Option<String>,
    verified: usize,
    skipped_no_full: usize,
    skipped_capability: usize,
}

impl ArmTally {
    fn record_err(&mut self, class: &str, code: i32, detail: String) {
        self.violations.push(format!("{class}: {detail}"));
        if self.worst_code.is_none() || code > self.worst_code.unwrap_or(0) {
            self.worst_code = Some(code);
            self.worst_class = Some(class.to_string());
        }
    }

    fn into_result(self, ok_observed: String, ok_detail: String) -> SingleResult {
        if self.violations.is_empty() {
            SingleResult::pass(ok_observed, ok_detail)
        } else {
            let class = self.worst_class.unwrap_or_else(|| "ArmFailure".to_string());
            let code = self.worst_code.unwrap_or(71);
            SingleResult::fail(format!("error:{class}@{code}"), self.violations.join("; "))
                .with_exit_code(code)
        }
    }
}

fn release_results(
    shards: &[Shard],
    shard_errors: &[String],
    space: &dyn ReleaseSpace,
    names: &BTreeSet<String>,
    full: bool,
    keyring: &[u8],
) -> BTreeMap<String, SingleResult> {
    let mut out = BTreeMap::new();
    let index_failure = if !shard_errors.is_empty() {
        Some(SingleResult::fail(
            format!("{} error(s)", shard_errors.len()),
            shard_errors.join("; "),
        ))
    } else if shards.is_empty() {
        Some(SingleResult::fail(
            "no shards",
            "no manifest shard was readable",
        ))
    } else {
        None
    };
    let with_shards = |build: &dyn Fn() -> SingleResult| -> SingleResult {
        match &index_failure {
            Some(f) => f.clone(),
            None => build(),
        }
    };

    // FAC-13-2A-NO-MONOLITH
    out.insert(
        "FAC-13-2A-NO-MONOLITH".to_string(),
        with_shards(&|| {
            let mut found = Vec::new();
            for monolith in ["manifest.json", "SHA256SUMS.txt", "SHA256SUMS"] {
                if names.contains(monolith) {
                    found.push(monolith);
                }
            }
            if found.is_empty() {
                SingleResult::pass(
                    "no monolith assets",
                    "the release carries no manifest.json or SHA256SUMS(.txt) asset",
                )
            } else {
                SingleResult::fail(
                    format!("monolith(s): {}", found.join(", ")),
                    format!(
                        "the release serves {} — the monoliths are derived consumer-side, never release assets",
                        found.join(", ")
                    ),
                )
            }
        }),
    );

    // FAC-13-2A-ASSETS-LISTED
    out.insert(
        "FAC-13-2A-ASSETS-LISTED".to_string(),
        with_shards(&|| {
            let mut missing = Vec::new();
            for shard in shards {
                let arms = collect_arms(shard).0;
                let signing = signing_enabled(shard, names, &arms);
                let hybrid = hybrid_line(shard, names, &arms);
                let mut required: BTreeSet<String> = BTreeSet::new();
                required.insert(shard.name.clone());
                for asset in named_assets(shard) {
                    required.insert(asset.name.clone());
                    required.insert(format!("{}.sha256", asset.name));
                }
                for arm in &arms {
                    required.insert(arm.asc.clone());
                }
                if signing {
                    for served in served_names(shard) {
                        required.insert(format!("{served}.asc"));
                        if hybrid {
                            required.insert(format!("{served}.pqc.asc"));
                        }
                    }
                }
                for name in required {
                    if !names.contains(&name) {
                        missing.push(format!("{} names {name}", shard.name));
                    }
                }
            }
            if missing.is_empty() {
                SingleResult::pass(
                    format!("{} shard(s) complete", shards.len()),
                    format!(
                        "every asset named by {} shard(s) is listed in the release",
                        shards.len()
                    ),
                )
            } else {
                SingleResult::fail(
                    format!("{} missing asset(s)", missing.len()),
                    missing.join("; "),
                )
            }
        }),
    );

    // FAC-13-2A-SIDECARS
    out.insert(
        "FAC-13-2A-SIDECARS".to_string(),
        with_shards(&|| {
            let mut violations = Vec::new();
            let mut checked = 0usize;
            for shard in shards {
                for asset in named_assets(shard) {
                    checked += 1;
                    let sidecar_name = format!("{}.sha256", asset.name);
                    let sidecar = match space.read(&sidecar_name) {
                        Ok(Some(bytes)) => bytes,
                        Ok(None) => {
                            violations
                                .push(format!("{}: missing sidecar {sidecar_name}", asset.label));
                            continue;
                        }
                        Err(e) => {
                            violations.push(format!("{sidecar_name}: {e}"));
                            continue;
                        }
                    };
                    let text = String::from_utf8_lossy(&sidecar);
                    let mut tokens = text.split_whitespace();
                    let first = tokens.next().unwrap_or("");
                    if !is_sha256(first) {
                        violations.push(format!(
                            "{sidecar_name}: first token '{first}' is not 64 lowercase hex"
                        ));
                        continue;
                    }
                    if let Some(second) = tokens.next() {
                        if second != asset.name {
                            violations.push(format!(
                                "{sidecar_name}: names '{second}', expected '{}'",
                                asset.name
                            ));
                        }
                    }
                    if !first.eq_ignore_ascii_case(&asset.sha256) {
                        violations.push(format!(
                            "{sidecar_name}: pins {first} but the shard pins {} for {}",
                            asset.sha256, asset.label
                        ));
                    }
                }
            }
            if violations.is_empty() {
                SingleResult::pass(
                    format!("{checked} sidecar(s)"),
                    format!("{checked} sidecar(s) match the shard pins"),
                )
            } else {
                SingleResult::fail(
                    format!("{} violation(s)", violations.len()),
                    violations.join("; "),
                )
            }
        }),
    );

    // FAC-09-5-EVERY-SERVED-NAME-SIGNED
    out.insert(
        "FAC-09-5-EVERY-SERVED-NAME-SIGNED".to_string(),
        with_shards(&|| {
            let mut violations = Vec::new();
            let mut signed_shards = 0usize;
            let mut unsigned_shards = 0usize;
            for shard in shards {
                let arms = collect_arms(shard).0;
                if !signing_enabled(shard, names, &arms) {
                    unsigned_shards += 1;
                    continue;
                }
                signed_shards += 1;
                let hybrid = hybrid_line(shard, names, &arms);
                for served in served_names(shard) {
                    let classical = format!("{served}.asc");
                    if !names.contains(&classical) {
                        violations.push(format!(
                            "{}: {served} carries no {classical}",
                            shard.name
                        ));
                    }
                    if hybrid {
                        let pqc = format!("{served}.pqc.asc");
                        if !names.contains(&pqc) {
                            violations.push(format!(
                                "{}: hybrid line — {served} carries no {pqc}",
                                shard.name
                            ));
                        }
                    }
                }
            }
            if !violations.is_empty() {
                SingleResult::fail(
                    format!("{} missing signature asset(s)", violations.len()),
                    violations.join("; "),
                )
            } else if signed_shards == 0 {
                SingleResult::pass(
                    "unsigned line",
                    "no .asc assets and no declared arms — the pre-signing rule allows this",
                )
            } else {
                SingleResult::pass(
                    format!("{signed_shards} signed shard(s)"),
                    format!(
                        "every served name of {signed_shards} signing-enabled shard(s) carries its own .asc ({unsigned_shards} unsigned shard(s))"
                    ),
                )
            }
        }),
    );

    // FAC-09-5B-ARMS-VERIFY
    out.insert(
        "FAC-09-5B-ARMS-VERIFY".to_string(),
        with_shards(&|| {
            let mut tally = ArmTally::default();
            let mut verified_shards = 0usize;
            let mut unsigned_shards = 0usize;
            let pqc_capable = crate::signing::pqc_capability_enabled();
            for shard in shards {
                let (arms, arm_violations) = collect_arms(shard);
                for v in arm_violations {
                    tally.record_err("DeclaredArmInvalid", 71, v);
                }
                if !signing_enabled(shard, names, &arms) {
                    unsigned_shards += 1;
                    continue;
                }
                verified_shards += 1;
                // The shard's own index signature: spec 09 §5.
                let shard_asc = format!("{}.asc", shard.name);
                match space.read(&shard_asc) {
                    Ok(Some(asc)) => match verify_bytes(keyring, shard.raw.as_bytes(), &asc) {
                        Ok(_) => tally.verified += 1,
                        Err((class, code, detail)) => tally.record_err(
                            &class,
                            code,
                            format!("{shard_asc} over {}: {detail}", shard.name),
                        ),
                    },
                    Ok(None) => tally.record_err(
                        "DeclaredArmInvalid",
                        71,
                        format!(
                            "the signing-enabled shard {} declares its own signature asset {shard_asc}, which the release does not serve",
                            shard.name
                        ),
                    ),
                    Err(e) => tally.record_err("DeclaredArmInvalid", 71, e),
                }
                let shard_pqc = format!("{}.pqc.asc", shard.name);
                match space.read(&shard_pqc) {
                    Ok(Some(asc)) => {
                        if pqc_capable {
                            match verify_bytes(keyring, shard.raw.as_bytes(), &asc) {
                                Ok(_) => tally.verified += 1,
                                Err((class, code, detail)) => tally.record_err(
                                    &class,
                                    code,
                                    format!("{shard_pqc} over {}: {detail}", shard.name),
                                ),
                            }
                        } else {
                            tally.skipped_capability += 1;
                        }
                    }
                    Ok(None) => {}
                    Err(e) => tally.record_err("DeclaredArmInvalid", 71, e),
                }
                // Every declared artifact arm: present, and verified when
                // its bytes are reachable (local mirrors always; service
                // releases under --full).
                for arm in &arms {
                    let asc_bytes = match space.read(&arm.asc) {
                        Ok(Some(bytes)) => bytes,
                        Ok(None) => {
                            tally.record_err(
                                "DeclaredArmInvalid",
                                71,
                                format!(
                                    "{} declares the {} arm for {} as {}, which the release does not serve",
                                    shard.name,
                                    arm.kind.name(),
                                    arm.artifact,
                                    arm.asc
                                ),
                            );
                            continue;
                        }
                        Err(e) => {
                            tally.record_err("DeclaredArmInvalid", 71, e);
                            continue;
                        }
                    };
                    if arm.kind == ArmKind::Pqc && !pqc_capable {
                        tally.skipped_capability += 1;
                        continue;
                    }
                    if !full && !space.is_local() {
                        // The asset is listed and its asc fetched; byte
                        // verification is the --full pass for remote
                        // releases. A local mirror verifies unconditionally.
                        tally.skipped_no_full += 1;
                        continue;
                    }
                    let data_bytes = match space.read(&arm.artifact) {
                        Ok(Some(bytes)) => bytes,
                        Ok(None) => {
                            tally.record_err(
                                "DeclaredArmInvalid",
                                71,
                                format!(
                                    "{} declares the {} arm for {}, which the release does not serve",
                                    shard.name,
                                    arm.kind.name(),
                                    arm.artifact
                                ),
                            );
                            continue;
                        }
                        Err(e) => {
                            tally.record_err("DeclaredArmInvalid", 71, e);
                            continue;
                        }
                    };
                    match verify_bytes(keyring, &data_bytes, &asc_bytes) {
                        Ok(_) => tally.verified += 1,
                        Err((class, code, detail)) => tally.record_err(
                            &class,
                            code,
                            format!(
                                "{} {} arm for {} ({}): {detail}",
                                shard.name,
                                arm.kind.name(),
                                arm.artifact,
                                arm.asc
                            ),
                        ),
                    }
                }
            }
            let verified = tally.verified;
            let skipped_no_full = tally.skipped_no_full;
            let skipped_capability = tally.skipped_capability;
            let mut skipped_notes = Vec::new();
            if skipped_no_full > 0 {
                skipped_notes.push(format!(
                    "{skipped_no_full} arm(s) structurally present; byte verification requires --full"
                ));
            }
            if skipped_capability > 0 {
                skipped_notes.push(format!(
                    "{skipped_capability} pqc arm(s) skipped: this build lacks the PQC capability (UNVERIFIED class)"
                ));
            }
            let skipped_note = if skipped_notes.is_empty() {
                String::new()
            } else {
                format!("; {}", skipped_notes.join("; "))
            };
            let observed = if tally.violations.is_empty() {
                format!("{verified_shards} shard(s), {verified} arm(s) verified")
            } else {
                format!("{} violation(s)", tally.violations.len())
            };
            tally.into_result(
                observed,
                format!(
                    "{verified_shards} signed shard(s), {verified} arm(s) verified{skipped_note} ({unsigned_shards} unsigned shard(s))"
                ),
            )
        }),
    );

    out
}
