//! The registry surface: clause-mapped checks over a candidate
//! `tpkg-registry.yaml` document.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use tebako_resolve::registry::{PlatformArtifact, Registry, RegistryPlatforms, RegistryVersion};
use tebako_resolve::{Reference, RegistryRef};
use tpkg::PayloadKind;

use crate::clause_map::ClauseMap;
use crate::error::ConformanceError;
use crate::report::{assemble, Report, ReportTarget, SingleResult};

/// Run the embedded clause map's registry checks against a candidate
/// registry path or reference.
pub fn run(input: &str) -> Result<Report, ConformanceError> {
    let map = ClauseMap::embedded()?;
    run_with(&map, input)
}

pub fn run_with(map: &ClauseMap, input: &str) -> Result<Report, ConformanceError> {
    let bytes = read_registry_input(input)?;
    let sha256 = tebako_resolve::sha256_hex(&bytes);
    let text = String::from_utf8(bytes).map_err(|e| {
        ConformanceError::malformed(format!("{input}: {e} decoding the registry file"))
    })?;
    let results = registry_results(&text);
    Ok(assemble(
        map,
        ReportTarget {
            kind: "registry".to_string(),
            input: input.to_string(),
            sha256: Some(sha256),
        },
        &["registry"],
        results,
    ))
}

/// Run the registry checks directly against registry YAML text (tests and
/// programmatic callers).
pub fn check_text(text: &str) -> BTreeMap<String, SingleResult> {
    registry_results(text)
}

fn read_registry_input(input: &str) -> Result<Vec<u8>, ConformanceError> {
    let path = Path::new(input);
    if path.is_file() {
        return std::fs::read(path)
            .map_err(|e| ConformanceError::io(format!("cannot read {input}: {e}")));
    }
    if path.is_dir() {
        let document = path.join("tpkg-registry.yaml");
        if document.is_file() {
            return std::fs::read(&document).map_err(|e| {
                ConformanceError::io(format!("cannot read {}: {e}", document.display()))
            });
        }
        return Err(ConformanceError::malformed(format!(
            "{input} is a directory without tpkg-registry.yaml"
        )));
    }
    let normalized = if let Some(rest) = input.strip_prefix("https://") {
        format!("tfs+https://{rest}")
    } else {
        input.to_string()
    };
    let reference = RegistryRef::parse(&normalized).map_err(|e| {
        ConformanceError::malformed(format!(
            "'{input}' is not an existing file and does not parse as a registry reference: {e}"
        ))
    })?;
    tebako_resolve::Fetcher::new()
        .fetch_registry(&reference)
        .map_err(|e| ConformanceError::io(format!("cannot fetch registry {input}: {e}")))
}

fn registry_results(text: &str) -> BTreeMap<String, SingleResult> {
    let parsed = Registry::from_yaml(text);
    let mut out = BTreeMap::new();
    out.insert("REG-18-C8-SCHEMA".to_string(), check_schema(&parsed));
    out.insert(
        "REG-04-2-PAYLOAD-IDENTITY".to_string(),
        or_parse_fail(&parsed, check_payload_identity),
    );
    out.insert(
        "REG-04-2-CONCRETE-ROWS".to_string(),
        or_parse_fail(&parsed, check_concrete_rows),
    );
    out.insert(
        "REG-04-2-ROW-ANCHORS".to_string(),
        or_parse_fail(&parsed, check_row_anchors),
    );
    out.insert(
        "REG-04-2A-CATALOG".to_string(),
        or_parse_fail(&parsed, check_catalog),
    );
    out.insert(
        "REG-28-3-VARIANTS".to_string(),
        or_parse_fail(&parsed, check_variants),
    );
    out.insert(
        "REG-04-2-ENGINE-GRAMMAR".to_string(),
        check_engine_grammar(text, &parsed),
    );
    out.insert(
        "REG-05-5-REQUIREMENTS".to_string(),
        or_parse_fail(&parsed, check_requirements),
    );
    out.insert(
        "REG-09-9-SIGNING-BLOCK".to_string(),
        or_parse_fail(&parsed, check_signing_block),
    );
    out
}

fn registry_error_label_and_code(e: &tebako_resolve::RegistryError) -> (&'static str, i32) {
    use tebako_resolve::RegistryError as R;
    match e {
        R::PreEra => ("PreEra", 65),
        R::BadRef { .. } => ("BadRef", 65),
        R::Yaml { .. } => ("Yaml", 65),
        R::Withdrawn { .. } => ("WithdrawnPayload", 69),
        R::Yanked { .. } => ("YankedPayload", 69),
        R::Quarantined { .. } => ("QuarantinedPayload", 69),
        R::UnsignedStatus { .. } => ("UnsignedStatusRow", 70),
        R::InvalidStatusSignature { .. } => ("StatusSignatureInvalid", 71),
        R::UntrustedStatusSignature { .. } => ("StatusSignatureUntrusted", 72),
        R::RegistryKeyMismatch { .. } => ("RegistryKeyMismatch", 72),
        R::InvalidOverride { .. } => ("InvalidOverride", 64),
        R::Invalid { reason } => {
            if reason.contains("newer than this tebako speaks") {
                ("UpgradeRequired", 65)
            } else {
                ("Invalid", 65)
            }
        }
    }
}

fn parse_fail(e: &tebako_resolve::RegistryError) -> SingleResult {
    let (label, code) = registry_error_label_and_code(e);
    SingleResult::fail(format!("error:{label}"), e.to_string()).with_exit_code(code)
}

fn or_parse_fail(
    parsed: &Result<Registry, tebako_resolve::RegistryError>,
    check: fn(&Registry) -> SingleResult,
) -> SingleResult {
    match parsed {
        Ok(registry) => check(registry),
        Err(e) => parse_fail(e),
    }
}

fn check_schema(parsed: &Result<Registry, tebako_resolve::RegistryError>) -> SingleResult {
    match parsed {
        Ok(registry) => SingleResult::pass(
            format!("schema_version {}", registry.schema_version.unwrap_or(0)),
            format!(
                "{} payload(s), {} packages row(s)",
                registry.payloads.len(),
                registry.packages.len()
            ),
        ),
        Err(e) => parse_fail(e),
    }
}

fn path_safe(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && !value
            .chars()
            .any(|c| c == '/' || c == '\\' || c.is_control() || c.is_whitespace())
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

fn verdict(violations: &[String], ok_detail: impl Into<String>) -> SingleResult {
    if violations.is_empty() {
        SingleResult::pass("ok", ok_detail)
    } else {
        SingleResult::fail(
            format!("{} violation(s)", violations.len()),
            violations.join("; "),
        )
    }
}

fn check_payload_identity(registry: &Registry) -> SingleResult {
    let mut violations = Vec::new();
    let mut names: BTreeSet<&str> = BTreeSet::new();
    for payload in &registry.payloads {
        if !path_safe(&payload.name) {
            violations.push(format!(
                "payload name '{}' is not a single non-empty path component",
                payload.name
            ));
        }
        if !names.insert(payload.name.as_str()) {
            violations.push(format!("duplicate payload name '{}'", payload.name));
        }
        if payload.versions.is_empty() {
            violations.push(format!("payload '{}' lists no versions", payload.name));
        }
        let mut versions: BTreeSet<&str> = BTreeSet::new();
        for version in &payload.versions {
            if !path_safe(&version.version) {
                violations.push(format!(
                    "payload '{}' version '{}' is not a single non-empty path component",
                    payload.name, version.version
                ));
            }
            if !versions.insert(version.version.as_str()) {
                violations.push(format!(
                    "payload '{}' lists version '{}' twice",
                    payload.name, version.version
                ));
            }
            match payload.kind {
                PayloadKind::App if version.entrypoints.is_empty() => violations.push(format!(
                    "payload '{}' {} is an app but declares no entrypoints",
                    payload.name, version.version
                )),
                PayloadKind::App | PayloadKind::Toolkit => {}
                kind if !version.entrypoints.is_empty() => violations.push(format!(
                    "payload '{}' {} is kind {kind:?} — only apps and toolkits declare entrypoints",
                    payload.name, version.version
                )),
                _ => {}
            }
            for entrypoint in &version.entrypoints {
                if !path_safe(entrypoint) {
                    violations.push(format!(
                        "payload '{}' {} entrypoint '{}' is not a single path component",
                        payload.name, version.version, entrypoint
                    ));
                }
            }
        }
        if let Some(default) = &payload.default {
            if payload.version(default).is_none() {
                violations.push(format!(
                    "payload '{}' default '{}' names no listed version",
                    payload.name, default
                ));
            }
        }
    }
    verdict(
        &violations,
        format!(
            "{} payload(s), {} version row(s) carry safe unique identities",
            registry.payloads.len(),
            registry
                .payloads
                .iter()
                .map(|p| p.versions.len())
                .sum::<usize>()
        ),
    )
}

fn check_platforms(
    platforms: &RegistryPlatforms,
    release_ref: &str,
    loc: &str,
    violations: &mut Vec<String>,
) {
    let release = match Reference::parse(release_ref) {
        Ok(r) => r,
        Err(e) => {
            violations.push(format!(
                "{loc} release.ref '{release_ref}' does not parse: {e}"
            ));
            return;
        }
    };
    match (&release, platforms) {
        (Reference::Service { artifact: Some(_), .. }, _) => violations.push(format!(
            "{loc} release.ref carries an #artifact — artifact selection belongs to the platforms map"
        )),
        (Reference::Service { sha256: Some(_), .. }, RegistryPlatforms::PerTriplet(_)) => {
            violations.push(format!(
                "{loc} release.ref carries a ?sha256= pin while platforms is per-triplet"
            ));
        }
        (Reference::Oci { tag, digest, .. }, RegistryPlatforms::PerTriplet(_)) => {
            if tag.is_some() || digest.is_some() {
                violations.push(format!(
                    "{loc} release.ref is per-triplet OCI with a selector — the tag derives per artifact"
                ));
            }
        }
        (
            Reference::Https { .. } | Reference::File { .. } | Reference::Git { .. },
            RegistryPlatforms::PerTriplet(_),
        ) => violations.push(format!(
            "{loc} has per-triplet platforms but release.ref is not a service release — artifact names only exist on service releases"
        )),
        _ => {}
    }
    if let RegistryPlatforms::PerTriplet(map) = platforms {
        if map.is_empty() {
            violations.push(format!("{loc} platforms map is empty (use \"universal\")"));
        }
        for (platform, entry) in map {
            if entry.artifact.trim().is_empty() {
                violations.push(format!(
                    "{loc}[{}].artifact must not be empty",
                    platform.as_triplet()
                ));
            }
            if !is_sha256(&entry.sha256) {
                violations.push(format!(
                    "{loc}[{}].sha256 '{}' is not 64 lowercase hex",
                    platform.as_triplet(),
                    entry.sha256
                ));
            }
        }
    }
}

fn check_concrete_rows(registry: &Registry) -> SingleResult {
    let mut violations = Vec::new();
    let mut rows = 0usize;
    for payload in &registry.payloads {
        for version in &payload.versions {
            match (&version.platforms, &version.variants) {
                (Some(platforms), None) => {
                    rows += 1;
                    check_platforms(
                        platforms,
                        &version.release.r#ref,
                        &format!("payload '{}' {}", payload.name, version.version),
                        &mut violations,
                    );
                }
                (None, Some(variants)) => {
                    if variants.is_empty() {
                        violations.push(format!(
                            "payload '{}' {} variants lists no arms",
                            payload.name, version.version
                        ));
                    }
                    for (i, arm) in variants.iter().enumerate() {
                        rows += 1;
                        check_platforms(
                            &arm.platforms,
                            &version.release.r#ref,
                            &format!(
                                "payload '{}' {} variants[{i}].platforms",
                                payload.name, version.version
                            ),
                            &mut violations,
                        );
                    }
                }
                (Some(_), Some(_)) => violations.push(format!(
                    "payload '{}' {} carries both platforms: and variants:",
                    payload.name, version.version
                )),
                (None, None) => violations.push(format!(
                    "payload '{}' {} carries neither platforms: nor variants:",
                    payload.name, version.version
                )),
            }
        }
    }
    verdict(&violations, format!("{rows} concrete platform row(s)"))
}

fn check_platform_entry_anchors(entry: &PlatformArtifact, loc: &str, violations: &mut Vec<String>) {
    if let Some(oci) = &entry.oci {
        match Reference::parse(oci) {
            Ok(Reference::Oci { .. }) => {}
            Ok(_) => violations.push(format!("{loc}.oci is not a tfs+oci: reference")),
            Err(e) => violations.push(format!("{loc}.oci does not parse: {e}")),
        }
    }
    if let Some(blksum) = &entry.blksum {
        if blksum.filename.trim().is_empty() {
            violations.push(format!("{loc}.blksum.filename must not be empty"));
        }
        if !is_sha256(&blksum.sha256) {
            violations.push(format!(
                "{loc}.blksum.sha256 '{}' is not 64 lowercase hex",
                blksum.sha256
            ));
        }
    }
    if let Some(mirrors) = &entry.mirrors {
        check_mirrors(mirrors, &format!("{loc}.mirrors"), violations);
    }
    if let Some(row_release) = &entry.release {
        match Reference::parse(&row_release.r#ref) {
            Ok(Reference::Service {
                artifact: None,
                sha256: None,
                ..
            }) => {}
            Ok(_) => violations.push(format!(
                "{loc}.release.ref '{}' is not a bare service release (no #artifact, no ?sha256= pin)",
                row_release.r#ref
            )),
            Err(e) => violations.push(format!(
                "{loc}.release.ref '{}' does not parse: {e}",
                row_release.r#ref
            )),
        }
    }
    if let Some(abi) = &entry.abi {
        if abi.trim().is_empty() {
            violations.push(format!("{loc}.abi must not be empty"));
        }
    }
}

fn check_mirrors(mirrors: &[String], loc: &str, violations: &mut Vec<String>) {
    if mirrors.is_empty() {
        violations.push(format!("{loc} lists no mirrors"));
        return;
    }
    for (i, mirror) in mirrors.iter().enumerate() {
        if mirror.trim().is_empty() {
            violations.push(format!("{loc}[{i}] must not be empty"));
            continue;
        }
        if let Err(e) = Reference::parse(mirror) {
            violations.push(format!("{loc}[{i}] '{mirror}' does not parse: {e}"));
        }
    }
}

fn check_version_anchors(
    version: &RegistryVersion,
    payload_name: &str,
    violations: &mut Vec<String>,
) {
    let loc = format!("payload '{payload_name}' {}", version.version);
    let release = Reference::parse(&version.release.r#ref);
    let is_oci = matches!(release, Ok(Reference::Oci { .. }));
    for (pin_name, pin) in [
        ("signature", &version.signature),
        ("pqc_signature", &version.pqc_signature),
    ] {
        let Some(pin) = pin else { continue };
        if !keyid_ok(&pin.keyid) {
            violations.push(format!(
                "{loc} {pin_name}.keyid '{}' is not 16 lowercase hex",
                pin.keyid
            ));
        }
        match (&pin.asc, is_oci) {
            (Some(asc), false) if asc.trim().is_empty() => {
                violations.push(format!("{loc} {pin_name}.asc must not be empty"))
            }
            (None, false) => violations.push(format!(
                "{loc} {pin_name}.asc is required outside tfs+oci: release refs"
            )),
            (Some(_), true) => violations.push(format!(
                "{loc} {pin_name}.asc is authored on a tfs+oci: release ref — the locator derives from the blob digest"
            )),
            _ => {}
        }
    }
    if let Some(blksum) = &version.blksum {
        if blksum.filename.trim().is_empty() {
            violations.push(format!("{loc}.blksum.filename must not be empty"));
        }
        if !is_sha256(&blksum.sha256) {
            violations.push(format!(
                "{loc}.blksum.sha256 '{}' is not 64 lowercase hex",
                blksum.sha256
            ));
        }
        if version.variants.is_some()
            || !matches!(version.platforms, Some(RegistryPlatforms::Universal))
        {
            violations.push(format!(
                "{loc}.blksum belongs at the version level only for a universal shorthand row"
            ));
        }
    }
    if let Some(mirrors) = &version.mirrors {
        if version.variants.is_some()
            || !matches!(version.platforms, Some(RegistryPlatforms::Universal))
        {
            violations.push(format!(
                "{loc}.mirrors belongs at the version level only for a universal shorthand row"
            ));
        }
        check_mirrors(mirrors, &format!("{loc}.mirrors"), violations);
        let pinned = matches!(release, Ok(ref r) if r.sha256().is_some());
        if !pinned {
            violations.push(format!(
                "{loc}.mirrors is declared on a universal row whose release.ref carries no ?sha256= pin"
            ));
        }
    }
    if let Some(RegistryPlatforms::PerTriplet(map)) = &version.platforms {
        for (platform, entry) in map {
            check_platform_entry_anchors(
                entry,
                &format!("{loc}.platforms[{}]", platform.as_triplet()),
                violations,
            );
        }
    }
    for (arm_index, arm) in version.variants.iter().flatten().enumerate() {
        if let Some(blksum) = &arm.blksum {
            if blksum.filename.trim().is_empty() {
                violations.push(format!(
                    "{loc}.variants[{arm_index}].blksum.filename must not be empty"
                ));
            }
            if !is_sha256(&blksum.sha256) {
                violations.push(format!(
                    "{loc}.variants[{arm_index}].blksum.sha256 '{}' is not 64 lowercase hex",
                    blksum.sha256
                ));
            }
            if !matches!(arm.platforms, RegistryPlatforms::Universal) {
                violations.push(format!(
                    "{loc}.variants[{arm_index}].blksum is valid only on a universal arm"
                ));
            }
        }
        if let RegistryPlatforms::PerTriplet(map) = &arm.platforms {
            for (platform, entry) in map {
                check_platform_entry_anchors(
                    entry,
                    &format!(
                        "{loc}.variants[{arm_index}].platforms[{}]",
                        platform.as_triplet()
                    ),
                    violations,
                );
            }
        }
    }
}

fn check_row_anchors(registry: &Registry) -> SingleResult {
    let mut violations = Vec::new();
    for payload in &registry.payloads {
        for version in &payload.versions {
            check_version_anchors(version, &payload.name, &mut violations);
        }
    }
    verdict(
        &violations,
        format!(
            "{} version row(s) carry valid additive anchors",
            registry
                .payloads
                .iter()
                .map(|p| p.versions.len())
                .sum::<usize>()
        ),
    )
}

fn check_catalog(registry: &Registry) -> SingleResult {
    let mut violations = Vec::new();
    let mut names: BTreeSet<&str> = BTreeSet::new();
    for row in &registry.packages {
        if !path_safe(&row.name) {
            violations.push(format!(
                "packages row name '{}' is not a single non-empty path component",
                row.name
            ));
        }
        if !names.insert(row.name.as_str()) {
            violations.push(format!("duplicate packages row name '{}'", row.name));
        }
        if let Err(e) = RegistryRef::parse(&row.registry) {
            violations.push(format!(
                "packages row '{}' registry ref '{}' does not parse: {e}",
                row.name, row.registry
            ));
        }
    }
    verdict(
        &violations,
        format!("{} packages row(s)", registry.packages.len()),
    )
}

fn check_variants(registry: &Registry) -> SingleResult {
    let mut violations = Vec::new();
    let mut variant_rows = 0usize;
    for payload in &registry.payloads {
        if let Some(default_variant) = &payload.default_variant {
            match &payload.default {
                None => violations.push(format!(
                    "payload '{}' default_variant '{default_variant}' is declared but the payload pins no default version",
                    payload.name
                )),
                Some(default) => match payload.version(default) {
                    None => violations.push(format!(
                        "payload '{}' default_variant '{default_variant}' points at a missing default version {default}",
                        payload.name
                    )),
                    Some(version) => {
                        let Some(arms) = &version.variants else {
                            violations.push(format!(
                                "payload '{}' default_variant '{default_variant}' is declared but the default version {default} carries no variants:",
                                payload.name
                            ));
                            continue;
                        };
                        let mut ids = Vec::new();
                        for arm in arms {
                            match tebako_resolve::registry::variant_id(
                                arm.runtime_requirement.as_ref(),
                            ) {
                                Ok(id) => ids.push(id),
                                Err(e) => violations.push(format!(
                                    "payload '{}' {default} variant: {e}",
                                    payload.name
                                )),
                            }
                        }
                        if !ids.iter().any(|id| id == default_variant) {
                            violations.push(format!(
                                "payload '{}' default_variant '{default_variant}' names no variant of {default} (variants: {})",
                                payload.name,
                                ids.join(", ")
                            ));
                        }
                    }
                },
            }
        }
        for version in &payload.versions {
            let Some(arms) = &version.variants else {
                continue;
            };
            variant_rows += arms.len();
            if arms.is_empty() {
                violations.push(format!(
                    "payload '{}' {} variants lists no arms",
                    payload.name, version.version
                ));
            }
            if version.runtime_requirement.is_some() {
                violations.push(format!(
                    "payload '{}' {} carries a version-level runtime_requirement beside variants:",
                    payload.name, version.version
                ));
            }
            if version.blksum.is_some() {
                violations.push(format!(
                    "payload '{}' {} carries a version-level blksum beside variants:",
                    payload.name, version.version
                ));
            }
            if version.mirrors.is_some() {
                violations.push(format!(
                    "payload '{}' {} carries version-level mirrors beside variants:",
                    payload.name, version.version
                ));
            }
            let mut ids: BTreeSet<String> = BTreeSet::new();
            let mut implementations: BTreeSet<String> = BTreeSet::new();
            for arm in arms {
                if let Some(req) = &arm.runtime_requirement {
                    if req.engine.trim().is_empty() || req.constraint.trim().is_empty() {
                        violations.push(format!(
                            "payload '{}' {} variant runtime_requirement needs engine and constraint",
                            payload.name, version.version
                        ));
                    }
                    if let Some(implementation) = &req.implementation {
                        implementations.insert(implementation.clone());
                    }
                }
                match tebako_resolve::registry::variant_id(arm.runtime_requirement.as_ref()) {
                    Ok(id) => {
                        if !ids.insert(id.clone()) {
                            violations.push(format!(
                                "payload '{}' {} lists variant '{id}' twice",
                                payload.name, version.version
                            ));
                        }
                    }
                    Err(e) => violations.push(format!(
                        "payload '{}' {} variant: {e}",
                        payload.name, version.version
                    )),
                }
            }
            if implementations.len() > 1 && payload.default_variant.is_none() {
                violations.push(format!(
                    "payload '{}' {} variants span implementations ({}) with no default_variant",
                    payload.name,
                    version.version,
                    implementations.into_iter().collect::<Vec<_>>().join(", ")
                ));
            }
        }
    }
    verdict(
        &violations,
        format!("{variant_rows} variant arm(s) carry unique derived ids"),
    )
}

fn yaml_key<'a>(value: &'a serde_norway::Value, key: &str) -> Option<&'a serde_norway::Value> {
    value.get(serde_norway::Value::String(key.to_string()))
}

fn check_engine_grammar(
    text: &str,
    parsed: &Result<Registry, tebako_resolve::RegistryError>,
) -> SingleResult {
    if let Err(e) = parsed {
        // A model parse failure is reported by the schema check; still
        // scan the raw document when it is valid YAML so a misplaced key
        // is named instead of hidden.
        if serde_norway::from_str::<serde_norway::Value>(text).is_err() {
            return parse_fail(e);
        }
    }
    let raw: serde_norway::Value = match serde_norway::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            return SingleResult::fail(
                "error:Yaml",
                format!("cannot scan the raw registry YAML: {e}"),
            )
        }
    };
    let mut violations = Vec::new();
    let payloads = yaml_key(&raw, "payloads").and_then(|v| v.as_sequence());
    for payload in payloads.into_iter().flatten() {
        let name = yaml_key(payload, "name")
            .and_then(|v| v.as_str())
            .unwrap_or("?");
        let payload_impl = yaml_key(payload, "implementation").is_some();
        let versions = yaml_key(payload, "versions").and_then(|v| v.as_sequence());
        for version in versions.into_iter().flatten() {
            let ver = yaml_key(version, "version")
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            if yaml_key(version, "engine").is_some() {
                violations.push(format!(
                    "payload '{name}' {ver} carries a version-level engine: key — the grammar reads engine only at the payload level (it is dropped on parse)"
                ));
            }
            if yaml_key(version, "implementation").is_some() {
                if payload_impl {
                    violations.push(format!(
                        "payload '{name}' {ver} spells implementation at BOTH payload and version levels — the payload-level key is the one grammar"
                    ));
                } else {
                    violations.push(format!(
                        "payload '{name}' {ver} spells implementation at the version level — the one grammar carries it at the payload level beside engine:"
                    ));
                }
            }
        }
    }
    verdict(
        &violations,
        "engine/implementation appear only at the payload level",
    )
}

fn check_requirements(registry: &Registry) -> SingleResult {
    let mut violations = Vec::new();
    let mut requirements = 0usize;
    for payload in &registry.payloads {
        for version in &payload.versions {
            for (requirement, platform_rows) in version.requirement_rows() {
                requirements += 1;
                if let Err(e) = tpkg::versions::parse_constraint(&requirement.constraint) {
                    violations.push(format!(
                        "payload '{}' {} runtime_requirement.constraint '{}' does not parse: {e}",
                        payload.name, version.version, requirement.constraint
                    ));
                }
                if requirement.abi.is_some()
                    && requirement.implementation.is_none()
                    && payload.implementation().is_none()
                {
                    violations.push(format!(
                        "payload '{}' {} runtime_requirement.abi is spelled with no implementation axis anywhere",
                        payload.name, version.version
                    ));
                }
                if requirement.abi.is_some() && platform_rows > 1 {
                    violations.push(format!(
                        "payload '{}' {} runtime_requirement.abi sits on a {platform_rows}-platform per-triplet row — the mirror omits it there",
                        payload.name, version.version
                    ));
                }
            }
        }
    }
    verdict(
        &violations,
        format!("{requirements} runtime requirement mirror(s) validated"),
    )
}

fn check_signing_block(registry: &Registry) -> SingleResult {
    let Some(signing) = &registry.signing else {
        return SingleResult::pass(
            "absent",
            "no head signing block (additive; pre-MINOR-7 registries omit it)",
        );
    };
    let mut violations = Vec::new();
    let fp = &signing.fingerprint;
    if !matches!(fp.len(), 40 | 64) || !fp.bytes().all(|b| b.is_ascii_hexdigit()) {
        violations.push(format!(
            "signing.fingerprint '{fp}' is not 40-hex (v4) or 64-hex (v6)"
        ));
    }
    if !signing.key.contains("-----BEGIN PGP PUBLIC KEY BLOCK-----")
        || !signing.key.contains("-----END PGP PUBLIC KEY BLOCK-----")
    {
        violations.push("signing.key is not an armored PGP public key block".to_string());
    }
    if let Some(url) = &signing.url {
        if !url.starts_with("https://") {
            violations.push(format!("signing.url '{url}' is not an https URL"));
        }
    }
    match crate::signing::key_fingerprint(signing.key.as_bytes()) {
        Ok(actual) => {
            if !actual.eq_ignore_ascii_case(fp) {
                violations.push(format!(
                    "signing.fingerprint {fp} is not the block key's own fingerprint {actual}"
                ));
            } else {
                return verdict(
                    &violations,
                    format!("head signing key fingerprint {actual} matches"),
                );
            }
        }
        Err(e) => violations.push(format!(
            "signing.key is not a readable OpenPGP public key: {e}"
        )),
    }
    verdict(&violations, String::new())
}
