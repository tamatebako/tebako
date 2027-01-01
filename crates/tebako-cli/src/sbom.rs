//! `tebako sbom` — the evidence surface (spec 15 §8 + §8a): emit a
//! CycloneDX 1.6 SBOM for one payload image (or an installed payload
//! from the store), for one runtime env image (`--runtime`), or for one
//! runtime interpreter exe (`--runtime-exe --crates`).
//!
//! The payload lane's inputs: the image's own L1 manifest
//! (`/__tpkg__/manifest.yaml`, read through the tfs mount — nothing is
//! extracted) carries the payload's identity/kind; the feedstock
//! closure file, when passed, carries the complete per-artifact
//! inventory (`<artifact> <sha256>`, or the sha256sum-shaped
//! `<sha256> <artifact>` spelling — both parse through one grammar).
//! Without a closure the inventory degrades to the image's own gem
//! specifications (`specifications/*.gemspec` names + versions +
//! licenses — no hashes, completeness not claimed) and the document
//! says so (`tebako:closure:complete=false` plus an annotation).
//!
//! The runtime lanes (spec 15 §8a): the env image document carries the
//! manifest-declared interpreter build (engine, version, abi line,
//! platform, source pin, patch set) plus the image's FULL gem inventory
//! (the bundled `specifications/` class and the default-gem class —
//! never "complete" in the closure sense; the annotation names what
//! the inventory honestly is). The exe document re-subjects the
//! build-time crate capture (`crate-inventory.json`, tebako-sbom's
//! capture grammar) to the exe's bytes — the vendored crates are what
//! the build resolved, never a post-hoc guess at stripped bytes.
//!
//! The stack lane (spec 15 §8c.6, tebako#1476) composes the tebako
//! stack aggregate: `tebako sbom --stack` merges the release's per-asset
//! SBOMs (and/or build-time crate-inventory captures) into ONE document
//! whose subject is tebako version × triplet — the release's
//! `tebako-<ver>-stack-<triplet>.cdx.json`, reproducible offline, and the
//! default `--sbom-stack` source of `tebako press --sbom`.
//!
//! The emission rides the workspace's one CycloneDX owner (the
//! tebako-sbom crate): components sort by purl, the serial derives from
//! the document's identity content, and the timestamp reads
//! `SOURCE_DATE_EPOCH` when the operator pins it (the press's
//! reproducibility convention) — two runs on unchanged inputs are
//! byte-identical. `--random-serial` opts into a per-run v4 serial.

use std::path::{Path, PathBuf};

use tebako_sbom::{
    Annotation, Component, ComponentType, Dependency, DependencyGraph, Document, SbomError,
    SerialMode,
};

use crate::error::TebakoError;

const EX_USAGE: i32 = 64;
const EX_TEBAKO_MANIFEST: i32 = 65;
const EX_TEBAKO_IO: i32 = 74;

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message.into(), code)
}

fn sbom_err(e: SbomError) -> TebakoError {
    err(e.exit_code(), e.to_string())
}

/// The lowercase hex sha256 of a byte slice (the embedded SBOM document's
/// digest — the manifest's `identity.sbom.sha256` pin).
fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

const USAGE: &str = "usage: tebako sbom <image.tfs | name[@version]> [--closure <path>] [--ecosystem gem|pypi|npm|cargo|generic] [--triplet <triplet>] [--out <path>] [--random-serial] [--no-embedded]\n       tebako sbom --runtime <env-image.tfs> [--triplet <triplet>] [--out <path>] [--random-serial]\n       tebako sbom --runtime-exe <exe> --crates <crate-inventory.json> --version <ver> [--name <name>] [--engine <engine> --engine-version <ver>] [--triplet <triplet>] [--out <path>] [--random-serial]\n       tebako sbom --stack [<asset.cdx.json>]… [--crate-inventory <crate-inventory.json>]… [--triplet <triplet>] [--version <ver>] [--out <path>] [--random-serial] [--json]  (the tebako stack aggregate, spec 15 §8c.6)\n       tebako sbom <any subject above> --crypto [--pqc-profile hybrid|cnsa2] [--out <path>]  (the CycloneDX 1.6 CBOM)\n       tebako sbom <any SBOM subject> --format cyclonedx|spdx [--out <path>]  (SPDX 3.0 JSON-LD, spec 53 §3)\n       (a payload image carrying /__tpkg__/sbom.cdx.json — the press's composite, spec 15 §8c — emits that document verbatim; --no-embedded regenerates the payload-only one)\n       tebako sbom <image.tfs> --verify [--sidecar <artifact.cdx.json> --artifact <file>]  (validate the embedded composite against the image: manifest sbom.sha256 pin, tree hash, manifest ref, source digests; the sidecar against the artifact bytes and the embedded document)\n       tebako sbom <image.tfs> --summary  (one computed line per layer: payload, runtime, stack, total, composition aggregate)\n       tebako sbom <image.tfs> --layer payload|runtime|stack [--format cyclonedx|spdx] [--out <path>]  (the layer's components and edges only)\n       tebako sbom diff <a.cdx.json> <b.cdx.json> [--json] [--out <file>]  (added/removed/changed with digests, spec 53 §3.1)";

/// The ecosystem a closure's rows (or the degraded inventory) map to
/// purls under — spec 15 §8's mapping table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ecosystem {
    Gem,
    Pypi,
    Npm,
    Cargo,
    Generic,
}

impl Ecosystem {
    fn parse(value: &str) -> Result<Self, TebakoError> {
        match value {
            "gem" => Ok(Self::Gem),
            "pypi" => Ok(Self::Pypi),
            "npm" => Ok(Self::Npm),
            "cargo" => Ok(Self::Cargo),
            "generic" => Ok(Self::Generic),
            other => Err(err(
                EX_USAGE,
                format!("unknown ecosystem '{other}' (gem|pypi|npm|cargo|generic)\n{USAGE}"),
            )),
        }
    }

    /// The purl type token (registered purl types only).
    fn purl_type(self) -> &'static str {
        match self {
            Self::Gem => "gem",
            Self::Pypi => "pypi",
            Self::Npm => "npm",
            Self::Cargo => "cargo",
            Self::Generic => "generic",
        }
    }

    /// The CycloneDX component `type` for a dependency of this
    /// ecosystem: language packages are libraries; a generic-mapped row
    /// is a native tool or binary, which CycloneDX classifies as an
    /// application.
    fn component_type(self) -> ComponentType {
        match self {
            Self::Generic => ComponentType::Application,
            _ => ComponentType::Library,
        }
    }
}

/// One inventory row's identity after ecosystem parsing. `qualifier`
/// carries the artifact's ecosystem-specific suffix (the gem platform,
/// the wheel tag triplet) — evidence, never part of the purl.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ArtifactId {
    name: String,
    version: String,
    qualifier: Option<String>,
}

/// Split `<name>-<version>[<-suffix…>]` at the FIRST dash-segment that
/// starts with an ASCII digit (the ecosystem rule: versions begin with a
/// digit, name segments never do). Everything after the version segment
/// is the platform/tag suffix. Gem versions never contain a dash, so the
/// version is exactly one segment.
fn split_versioned(full: &str) -> Result<(String, String, Option<String>), TebakoError> {
    let segments: Vec<&str> = full.split('-').collect();
    let Some(index) = segments
        .iter()
        .position(|s| s.bytes().next().is_some_and(|b| b.is_ascii_digit()))
    else {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!("'{full}' carries no version segment (a dash-segment starting with a digit)"),
        ));
    };
    if index == 0 {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!("'{full}' has an empty name (the version starts at the first segment)"),
        ));
    }
    let name = segments[..index].join("-");
    let version = segments[index].to_string();
    let qualifier = if index + 1 < segments.len() {
        Some(segments[index + 1..].join("-"))
    } else {
        None
    };
    Ok((name, version, qualifier))
}

/// PEP 503's normalized project name (lowercase; any run of `-_.`
/// collapses to `-`) — the purl name rule for pypi.
fn pypi_normalize(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut was_sep = false;
    for c in name.chars() {
        if matches!(c, '-' | '_' | '.') {
            if !was_sep {
                out.push('-');
            }
            was_sep = true;
        } else {
            out.push(c.to_ascii_lowercase());
            was_sep = false;
        }
    }
    out
}

/// Parse one closure row's artifact token under `ecosystem`.
fn parse_artifact(full: &str, ecosystem: Ecosystem) -> Result<ArtifactId, TebakoError> {
    match ecosystem {
        Ecosystem::Gem | Ecosystem::Cargo | Ecosystem::Generic | Ecosystem::Npm => {
            // npm names may be scoped (@scope/name); the version split is
            // the same digit rule applied after any scope prefix.
            let (name, version, qualifier) = split_versioned(full)?;
            Ok(ArtifactId {
                name,
                version,
                qualifier,
            })
        }
        Ecosystem::Pypi => {
            // PEP 427's wheel filename: {distribution}-{version}(-{build})?
            // -{python tag}-{abi tag}-{platform tag}.whl. Distribution and
            // version never contain a dash; the tag triplet (when present)
            // is the qualifier. The bare `<name>-<version>` form parses too.
            let stem = full.strip_suffix(".whl").unwrap_or(full);
            let parts: Vec<&str> = stem.split('-').collect();
            if parts.len() < 2 {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!("'{full}' is not a wheel name (<name>-<version>[-<tags>])"),
                ));
            }
            let version = parts[1];
            if !version.bytes().next().is_some_and(|b| b.is_ascii_digit()) {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "'{full}' is not a wheel name (the version segment '{version}' starts with no digit)"
                    ),
                ));
            }
            let qualifier = if parts.len() > 2 {
                Some(parts[2..].join("-"))
            } else {
                None
            };
            Ok(ArtifactId {
                name: pypi_normalize(parts[0]),
                version: version.to_string(),
                qualifier,
            })
        }
    }
}

/// The purl for one artifact (spec 15 §8's mapping table): canonical
/// `pkg:<type>/<name>@<version>` — qualifiers stay OUT (vulnerability
/// consumers match on name+version; the gem platform / wheel tags ride
/// as component properties instead).
fn purl_of(ecosystem: Ecosystem, artifact: &ArtifactId) -> String {
    format!(
        "pkg:{}/{}@{}",
        ecosystem.purl_type(),
        purl_encode(&artifact.name),
        purl_encode(&artifact.version)
    )
}

/// purl's percent-encoding: the unreserved set plus the path-safe
/// punctuation the ecosystems use (`/` stays literal — the npm scope
/// separator). Everything else is UTF-8 percent-encoded uppercase-hex
/// (the npm scope's leading `@` encodes to `%40`).
fn purl_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// One parsed closure row.
#[derive(Debug, Clone)]
struct ClosureRow {
    artifact: String,
    sha256: String,
}

fn is_sha256_hex(token: &str) -> bool {
    token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Parse a closure file: `<artifact> <sha256>` (the gem-shape rows of
/// the ruby feedstocks) OR `<sha256> <artifact>` (the sha256sum-shaped
/// rows of the wheel feedstocks), `#` comments and blank lines skipped.
/// The hash column is recognized BY SHAPE (64 hex) — never by position,
/// so both spellings parse through one grammar.
fn parse_closure(text: &str) -> Result<Vec<ClosureRow>, TebakoError> {
    let mut rows = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let row = match tokens.as_slice() {
            [a, b] if is_sha256_hex(a) && !is_sha256_hex(b) => ClosureRow {
                artifact: b.to_string(),
                sha256: a.to_ascii_lowercase(),
            },
            [a, b] if is_sha256_hex(b) => ClosureRow {
                artifact: a.to_string(),
                sha256: b.to_ascii_lowercase(),
            },
            _ => {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "closure line {}: expected '<artifact> <sha256>' or '<sha256> <artifact>', got '{line}'",
                        number + 1
                    ),
                ))
            }
        };
        rows.push(row);
    }
    if rows.is_empty() {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            "the closure carries no inventory rows",
        ));
    }
    Ok(rows)
}

/// The payload's own identity for `metadata.component`, resolved from
/// the L1 manifest when the image carries one (the authoritative read),
/// else from the artifact's filename with the loud note the caller
/// journals.
#[derive(Clone)]
struct PayloadId {
    name: String,
    version: String,
    kind: Option<tpkg::PayloadKind>,
    /// The manifest's language engine, when declared (`requires:` edge)
    /// — the closure ecosystem's default mapping.
    language_engine: Option<String>,
    /// The manifest's single declared platform, when exactly one.
    triplet: Option<String>,
    /// The manifest's signing declaration (spec 09 — DESCRIBED, never
    /// verified here: the SBOM is evidence, not a trust anchor).
    signing: Option<tpkg::SigningState>,
    /// The store markers, when the target resolved through the cache:
    /// the `.origin` source URL and the `.registry` canonical
    /// reference (spec 37 §7's origin binding).
    origin: Option<String>,
    registry: Option<String>,
    /// The payload image's own sha256.
    image_sha256: String,
}

/// The CycloneDX component `type` for a payload kind (spec 15 §8's kind
/// table): app/toolkit are things you run, runtime/language the platform
/// they run on, data is data.
fn payload_component_type(kind: Option<tpkg::PayloadKind>) -> ComponentType {
    match kind {
        Some(tpkg::PayloadKind::App) | Some(tpkg::PayloadKind::Toolkit) | None => {
            ComponentType::Application
        }
        Some(tpkg::PayloadKind::Runtime) | Some(tpkg::PayloadKind::Language) => {
            ComponentType::Platform
        }
        Some(tpkg::PayloadKind::Data) => ComponentType::Data,
    }
}

fn payload_kind_label(kind: Option<tpkg::PayloadKind>) -> &'static str {
    match kind {
        Some(tpkg::PayloadKind::App) => "app",
        Some(tpkg::PayloadKind::Data) => "data",
        Some(tpkg::PayloadKind::Toolkit) => "toolkit",
        Some(tpkg::PayloadKind::Runtime) => "runtime",
        Some(tpkg::PayloadKind::Language) => "language",
        None => "unknown",
    }
}

fn signing_label(state: tpkg::SigningState) -> &'static str {
    match state {
        tpkg::SigningState::Unsigned => "unsigned",
        tpkg::SigningState::Signed => "signed",
    }
}

// ---------------------------------------------------------------------
// In-image reads (the tfs mount — never an extraction)
// ---------------------------------------------------------------------

/// Read one regular file out of the mounted backend (bounded), UTF-8.
fn read_backend_file(
    backend: &dyn tfs::Backend,
    path: &str,
    max: u64,
) -> Result<Option<String>, TebakoError> {
    let st = match backend.stat(path) {
        Ok(st) => st,
        Err(_) => return Ok(None),
    };
    if st.entry_type != tfs::EntryType::File {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!("{path} is not a regular file inside the image"),
        ));
    }
    let size = u64::try_from(st.size)
        .map_err(|_| err(EX_TEBAKO_MANIFEST, format!("{path} has a negative size")))?;
    if size > max {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!("{path} exceeds {max} bytes inside the image"),
        ));
    }
    let mut buf = vec![0u8; size as usize];
    let mut off = 0u64;
    while off < size {
        let n = backend
            .pread(path, &mut buf[off as usize..], off)
            .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read {path} (errno {e})")))?;
        if n == 0 {
            return Err(err(
                EX_TEBAKO_IO,
                format!("short read on {path} inside the image"),
            ));
        }
        off += n as u64;
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| err(EX_TEBAKO_MANIFEST, format!("{path} is not valid UTF-8")))
}

/// The mounted image view the verb consumes.
struct ImageView {
    manifest: Option<tpkg::PayloadManifest>,
    /// Why there is no manifest (reported, never silent).
    manifest_note: Option<String>,
    backend: Box<dyn tfs::Backend>,
}

fn mount_image(path: &Path) -> Result<ImageView, TebakoError> {
    let mount = tfs::mount::build_from_file(&path.to_string_lossy(), "/mnt").map_err(|errno| {
        let message = std::ffi::CStr::from_bytes_until_nul(tfs::errno::strerror(errno))
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "unknown error".to_string());
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{}: cannot mount the image (errno {errno}): {message}",
                path.display()
            ),
        )
    })?;
    let backend = mount.backend;
    let (manifest, manifest_note) =
        match read_backend_file(&*backend, "__tpkg__/manifest.yaml", 1 << 20)? {
            Some(text) => match tpkg::PayloadManifest::from_yaml(&text) {
                Ok(m) => (Some(m), None),
                Err(e) => (
                    None,
                    Some(format!("the in-image manifest does not parse: {e}")),
                ),
            },
            None => (
                None,
                Some("no /__tpkg__/manifest.yaml — a plain image".to_string()),
            ),
        };
    Ok(ImageView {
        manifest,
        manifest_note,
        backend,
    })
}

/// The platform coverage of a manifest, whichever kind-specialized
/// provides shape carries it (app/toolkit; runtime/language carry their
/// own grammar, data is universal by construction — never guessed here).
fn manifest_platforms(manifest: &tpkg::PayloadManifest) -> Option<String> {
    let platforms = match &manifest.provides {
        tpkg::Provides::App(p) => Some(&p.platforms),
        tpkg::Provides::Toolkit(p) => Some(&p.platforms),
        _ => None,
    }?;
    match platforms {
        tpkg::Platforms::Triplets(ts) if ts.len() == 1 => Some(ts[0].as_triplet().to_string()),
        _ => None,
    }
}

/// The manifest's language engine: the FIRST `kind: language` requires
/// edge (the payload's own interpreter — a spawned `kind: runtime` edge
/// is another payload's, never this payload's ecosystem).
fn manifest_language_engine(manifest: &tpkg::PayloadManifest) -> Option<String> {
    manifest.requires.iter().find_map(|r| match r {
        tpkg::Requirement::Language { engine, .. } => Some(engine.clone()),
        _ => None,
    })
}

/// Derive the payload identity. The manifest wins when present; the
/// filename fallback names the payload from `<name>-<version>-<platform>
/// .tfs` stems (kind unknown, ecosystem by flag-or-generic), loudly.
fn payload_identity(
    path: &Path,
    view: &ImageView,
    image_sha256: String,
    origin: Option<String>,
    registry: Option<String>,
) -> Result<PayloadId, TebakoError> {
    if let Some(m) = &view.manifest {
        return Ok(PayloadId {
            name: m.identity.name.clone(),
            version: m.identity.version.clone(),
            kind: Some(m.identity.kind),
            language_engine: manifest_language_engine(m),
            triplet: manifest_platforms(m),
            signing: Some(m.identity.signing.state),
            origin,
            registry,
            image_sha256,
        });
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .ok_or_else(|| {
            err(
                EX_USAGE,
                format!("cannot derive a name from {}", path.display()),
            )
        })?;
    let (name, version, _) = split_versioned(&stem).map_err(|_| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{} carries no readable manifest and its name is not '<name>-<version>…' — no identity to describe",
                path.display()
            ),
        )
    })?;
    Ok(PayloadId {
        name,
        version,
        kind: None,
        language_engine: None,
        triplet: None,
        signing: None,
        origin,
        registry,
        image_sha256,
    })
}

// ---------------------------------------------------------------------
// The degraded inventory: specifications/*.gemspec from the image itself
// ---------------------------------------------------------------------

/// The gemspec directory candidates, in precedence order: a bare
/// gem-home layout first, then the staged runtime layout's one-version
/// deep dir.
fn find_gemspec_dir(backend: &dyn tfs::Backend) -> Result<Option<String>, TebakoError> {
    if let Ok(st) = backend.stat("specifications") {
        if st.entry_type == tfs::EntryType::Directory {
            return Ok(Some("specifications".to_string()));
        }
    }
    if let Ok(st) = backend.stat("lib/ruby/gems") {
        if st.entry_type == tfs::EntryType::Directory {
            let entries = backend.read_dir("lib/ruby/gems").map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot list lib/ruby/gems inside the image (errno {e})"),
                )
            })?;
            for entry in entries {
                if !entry.is_dir {
                    continue;
                }
                let candidate = format!("lib/ruby/gems/{}/specifications", entry.name);
                if let Ok(st) = backend.stat(&candidate) {
                    if st.entry_type == tfs::EntryType::Directory {
                        return Ok(Some(candidate));
                    }
                }
            }
        }
    }
    Ok(None)
}

/// One installed gemspec's inventory row: name, version, and the
/// declared licenses (rubygems renders `s.licenses = ["MIT", …]` — the
/// singular `s.license = "MIT"` form parses too). Name and version must
/// both be present; a spec missing either is no inventory row.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GemspecRow {
    name: String,
    version: String,
    licenses: Vec<String>,
}

fn parse_gemspec(text: &str) -> Option<GemspecRow> {
    let mut name = None;
    let mut version = None;
    let mut licenses = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if name.is_none() {
            if let Some(value) = strip_assignment(line, "name") {
                name = Some(value.to_string());
            }
        }
        if version.is_none() {
            if let Some(value) = strip_assignment(line, "version") {
                version = Some(value.to_string());
            }
        }
        if licenses.is_empty() {
            if let Some(value) = strip_array_assignment(line, "licenses") {
                licenses = parse_string_array(value);
            } else if let Some(value) = strip_assignment(line, "license") {
                licenses = vec![value.to_string()];
            }
        }
    }
    Some(GemspecRow {
        name: name?,
        version: version?,
        licenses,
    })
}

/// `<anything>.name = "value"` (optionally `.freeze`-suffixed) →
/// `value`.
fn strip_assignment<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let marker = format!(".{key}");
    let at = line.find(&marker)?;
    let rest = line[at + marker.len()..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let rest = &rest[1..];
    let end = rest.find(quote)?;
    Some(&rest[..end])
}

/// `<anything>.licenses = […]` → the bracketed array literal through its
/// closing bracket (a trailing `.freeze` is rubygems' own spelling and
/// stays outside). No nesting exists inside a string array, so the first
/// `]` closes it.
fn strip_array_assignment<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let marker = format!(".{key}");
    let at = line.find(&marker)?;
    let rest = line[at + marker.len()..].trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    if !rest.starts_with('[') {
        return None;
    }
    let end = rest.find(']')?;
    Some(&rest[..=end])
}

/// `["MIT", "Apache-2.0"]` → the quoted strings. Rubygems renders each
/// element individually frozen (`["BSD-2-Clause".freeze]` — the real
/// installed-specification spelling), so a trailing `.freeze` drops off
/// each token first; the hand-written `["MIT", …].freeze` form (freeze
/// on the array, outside the bracket the caller captured) works too. A
/// token that is not a non-empty quoted string skips.
fn parse_string_array(value: &str) -> Vec<String> {
    let value = value.trim();
    let inner = value
        .strip_prefix('[')
        .and_then(|v| v.strip_suffix(']'))
        .unwrap_or(value);
    inner
        .split(',')
        .filter_map(|token| {
            let token = token.trim().trim_end_matches(".freeze").trim_end();
            let quote = token.chars().next()?;
            if quote != '"' && quote != '\'' {
                return None;
            }
            let body = token[1..].strip_suffix(quote)?;
            (!body.is_empty()).then(|| body.to_string())
        })
        .collect()
}

/// The degraded inventory: the image's own gem specifications, name +
/// version + licenses only (no hashes — the gemspec carries none).
/// Returns the rows and the names of any unparseable specs (reported in
/// the note).
struct GemspecInventory {
    rows: Vec<(ArtifactId, Vec<String>)>,
    skipped: Vec<String>,
}

/// Read every parseable `*.gemspec` directly inside `dir` (never
/// recursive — the default class lives in the `default/` child and gets
/// its own pass). Rows carry the spec's declared name/version (the
/// authoritative identity, never the filename's).
fn gemspec_dir_inventory(
    backend: &dyn tfs::Backend,
    dir: &str,
) -> Result<GemspecInventory, TebakoError> {
    let entries = backend.read_dir(dir).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot list {dir} inside the image (errno {e})"),
        )
    })?;
    let mut rows = Vec::new();
    let mut skipped = Vec::new();
    for entry in entries {
        if entry.is_dir || !entry.name.ends_with(".gemspec") {
            continue;
        }
        let path = format!("{dir}/{}", entry.name);
        let Some(text) = read_backend_file(backend, &path, 1 << 20)? else {
            continue;
        };
        match parse_gemspec(&text) {
            Some(row) => rows.push((
                ArtifactId {
                    name: row.name,
                    version: row.version,
                    qualifier: None,
                },
                row.licenses,
            )),
            None => skipped.push(entry.name),
        }
    }
    Ok(GemspecInventory { rows, skipped })
}

fn gemspec_inventory(
    backend: &dyn tfs::Backend,
    allow_empty: bool,
) -> Result<GemspecInventory, TebakoError> {
    let Some(dir) = find_gemspec_dir(backend)? else {
        if allow_empty {
            return Ok(GemspecInventory {
                rows: Vec::new(),
                skipped: Vec::new(),
            });
        }
        return Err(err(
            EX_TEBAKO_MANIFEST,
            "no closure given and the image carries no gem specifications (no specifications/ directory) — pass --closure <feedstock closure> for the complete, hashed inventory",
        ));
    };
    let mut inventory = gemspec_dir_inventory(backend, &dir)?;
    if inventory.rows.is_empty() && !allow_empty {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!("{dir} inside the image carries no parseable gemspecs"),
        ));
    }
    inventory
        .rows
        .sort_by(|a, b| a.0.name.cmp(&b.0.name).then(a.0.version.cmp(&b.0.version)));
    inventory
        .rows
        .dedup_by(|a, b| a.0.name == b.0.name && a.0.version == b.0.version);
    Ok(inventory)
}

// ---------------------------------------------------------------------
// The runtime env image inventory (spec 15 §8a): the declared
// interpreter build + the GEM_HOME's two specification classes
// ---------------------------------------------------------------------

/// The runtime facts the in-image manifest declares (kind: runtime —
/// the authoritative read): the provided engine entries plus the
/// build's source pin and patch set.
#[derive(Debug, Clone)]
struct RuntimeFacts {
    /// One per DISTINCT provided engine entry (a multi-platform image
    /// lists one entry per platform — each is a build facet of the same
    /// interpreter, evidence in its own right).
    engines: Vec<EngineFacts>,
    src_sha256: Option<String>,
    patch_set: Option<String>,
}

#[derive(Debug, Clone)]
struct EngineFacts {
    engine: String,
    version: String,
    abi_line: String,
    platform: String,
}

fn runtime_facts(manifest: &tpkg::PayloadManifest) -> Result<RuntimeFacts, TebakoError> {
    if manifest.identity.kind != tpkg::PayloadKind::Runtime {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "--runtime describes the runtime env image (kind: runtime); '{}' is kind: {} — the payload lane (`tebako sbom <image>`) covers it",
                manifest.identity.name,
                payload_kind_label(Some(manifest.identity.kind))
            ),
        ));
    }
    let tpkg::Provides::Runtime(provides) = &manifest.provides else {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "'{}' declares kind: runtime but carries no runtime provides block — the manifest is malformed",
                manifest.identity.name
            ),
        ));
    };
    if provides.provides.is_empty() {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "'{}' declares no provided engine — a runtime image without an interpreter is no runtime",
                manifest.identity.name
            ),
        ));
    }
    let engines = provides
        .provides
        .iter()
        .map(|e| EngineFacts {
            engine: e.engine.clone(),
            version: e.version.clone(),
            abi_line: e.abi_line.clone(),
            platform: e.platform.as_triplet().to_string(),
        })
        .collect();
    Ok(RuntimeFacts {
        engines,
        src_sha256: Some(provides.built_from.src_sha256.clone()),
        patch_set: Some(provides.built_from.patch_set.clone()),
    })
}

/// The runtime image's gem inventory: `<gemhome>/specifications/` (the
/// bundled class) plus its `default/` child (the interpreter's default
/// gems) — BOTH classes are the shipped inventory, and the class is
/// evidence (`tebako:gem:default`), never a purl facet. Rows:
/// (artifact, licenses, is_default).
struct RuntimeGems {
    rows: Vec<(ArtifactId, Vec<String>, bool)>,
    skipped: Vec<String>,
    bundled: usize,
    default: usize,
    /// The specifications dir the classes were read from (the note's
    /// evidence), when a gem layout was found at all.
    dir: Option<String>,
}

fn runtime_gem_inventory(backend: &dyn tfs::Backend) -> Result<RuntimeGems, TebakoError> {
    let Some(dir) = find_gemspec_dir(backend)? else {
        return Ok(RuntimeGems {
            rows: Vec::new(),
            skipped: Vec::new(),
            bundled: 0,
            default: 0,
            dir: None,
        });
    };
    let mut rows = Vec::new();
    let mut skipped = Vec::new();
    let bundled_inv = gemspec_dir_inventory(backend, &dir)?;
    let bundled = bundled_inv.rows.len();
    rows.extend(
        bundled_inv
            .rows
            .into_iter()
            .map(|(id, licenses)| (id, licenses, false)),
    );
    skipped.extend(bundled_inv.skipped);
    let mut default = 0;
    let default_dir = format!("{dir}/default");
    if let Ok(st) = backend.stat(&default_dir) {
        if st.entry_type == tfs::EntryType::Directory {
            let default_inv = gemspec_dir_inventory(backend, &default_dir)?;
            default = default_inv.rows.len();
            rows.extend(
                default_inv
                    .rows
                    .into_iter()
                    .map(|(id, licenses)| (id, licenses, true)),
            );
            skipped.extend(default_inv.skipped);
        }
    }
    rows.sort_by(|a, b| a.0.name.cmp(&b.0.name).then(a.0.version.cmp(&b.0.version)));
    rows.dedup_by(|a, b| a.0.name == b.0.name && a.0.version == b.0.version && a.2 == b.2);
    Ok(RuntimeGems {
        rows,
        skipped,
        bundled,
        default,
        dir: Some(dir),
    })
}

// ---------------------------------------------------------------------
// The store form: name[@version] resolves through the payload cache
// ---------------------------------------------------------------------

/// Resolve `name[@version]` against the machine store (read-only): the
/// exact version, else the name's newest installed. A miss is the named
/// error, never a guess.
pub(crate) struct StoreResolution {
    pub(crate) path: PathBuf,
    pub(crate) name: String,
    pub(crate) version: String,
    pub(crate) origin: Option<String>,
    pub(crate) registry: Option<String>,
}

pub(crate) fn resolve_store(home: &Path, target: &str) -> Result<StoreResolution, TebakoError> {
    let (name, version) = match target.split_once('@') {
        Some((n, v)) => (n.to_string(), Some(v.to_string())),
        None => (target.to_string(), None),
    };
    if name.is_empty() || version.as_deref() == Some("") {
        return Err(err(EX_USAGE, format!("invalid target '{target}'\n{USAGE}")));
    }
    let cache = tebako_resolve::PayloadCache::with_root(home);
    let version = match version {
        Some(version) => version,
        None => {
            let versions: Vec<String> = cache
                .list()
                .into_iter()
                .filter(|e| e.name == name)
                .map(|e| e.version)
                .collect();
            tpkg::versions::newest(versions.iter()).ok_or_else(|| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "no installed payload named '{name}' under {} — `tebako info payloads` lists the cache",
                        home.display()
                    ),
                )
            })?
        }
    };
    let entry = cache
        .get(&name, &version)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read the payload store: {e}")))?
        .ok_or_else(|| {
            err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "payload {name}@{version} is not installed under {} — `tebako info payloads` lists the cache",
                    home.display()
                ),
            )
        })?;
    Ok(StoreResolution {
        path: entry.path,
        name,
        version,
        origin: entry.origin,
        registry: entry.registry,
    })
}

// ---------------------------------------------------------------------
// The verb
// ---------------------------------------------------------------------

/// The verb's parsed options.
#[derive(Debug)]
pub struct SbomOptions {
    /// The payload image path (or store `name[@version]`), the runtime
    /// env image path (`--runtime`), or the runtime exe path
    /// (`--runtime-exe`).
    pub target: String,
    pub closure: Option<PathBuf>,
    pub ecosystem: Option<String>,
    pub triplet: Option<String>,
    pub out: Option<PathBuf>,
    pub random_serial: bool,
    /// The spec 15 §8a runtime env image mode: the target is the image,
    /// the inventory is the declared interpreter build + the image's own
    /// gem specifications (bundled + default).
    pub runtime: bool,
    /// The spec 15 §8a runtime exe mode: the target is the interpreter
    /// exe, the inventory is the build-time crate capture.
    pub runtime_exe: bool,
    /// `--crates <crate-inventory.json>` — the build-time capture the
    /// exe mode re-subjects (required there, forbidden elsewhere).
    pub crates: Option<PathBuf>,
    /// The exe subject's name (default: the exe's file stem).
    pub name: Option<String>,
    /// The exe subject's version — required in the exe mode (the bytes
    /// carry no recoverable version).
    pub version: Option<String>,
    /// The runtime's engine (evidence property in the exe mode).
    pub engine: Option<String>,
    /// The engine's version (evidence property in the exe mode).
    pub engine_version: Option<String>,
    /// `--crypto`: emit the CycloneDX 1.6 CBOM for the same subject
    /// instead of the SBOM (spec 15 §8b).
    pub crypto: bool,
    /// `--pqc-profile hybrid|cnsa2`: the PQC profile recorded in the
    /// CBOM (`hybrid` when absent).
    pub pqc_profile: Option<String>,
    /// `--format cyclonedx|spdx`: the SBOM serialization (default
    /// CycloneDX 1.6; SPDX 3.0.1 JSON-LD for the same inventory).
    pub format: SbomFormat,
    /// Read the composite SBOM embedded in the payload image
    /// (`/__tpkg__/sbom.cdx.json`, spec 15 §8c) when the image carries
    /// one — the verb's default lane. `false` regenerates the payload
    /// document from the image (the compliance bundle's per-subject
    /// document, the publish mirror's payload lane).
    pub prefer_embedded: bool,
}

/// The SBOM emission format (spec 53 §3): the CycloneDX 1.6 document
/// (the default) or the SPDX 3.0.1 JSON-LD document for the same
/// inventory. The CBOM mode is CycloneDX-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SbomFormat {
    /// CycloneDX 1.6 JSON (the default).
    #[default]
    CycloneDx,
    /// SPDX 3.0.1 JSON-LD.
    Spdx,
}

impl SbomFormat {
    fn parse(value: &str) -> Result<Self, TebakoError> {
        match value {
            "cyclonedx" => Ok(Self::CycloneDx),
            "spdx" => Ok(Self::Spdx),
            other => Err(err(
                EX_USAGE,
                format!("unknown --format '{other}' (expected cyclonedx or spdx)\n{USAGE}"),
            )),
        }
    }
}

/// The emission's outcome (counts for the progress line).
#[derive(Debug)]
pub struct SbomOutcome {
    pub components: usize,
    pub complete: bool,
    pub output: Option<PathBuf>,
}

/// The ecosystem the inventory maps under: the explicit flag first,
/// then the manifest's language engine, then generic (documented, never
/// a guess).
fn decide_ecosystem(flag: Option<&str>, payload: &PayloadId) -> Result<Ecosystem, TebakoError> {
    if let Some(value) = flag {
        return Ecosystem::parse(value);
    }
    match payload.language_engine.as_deref() {
        Some("ruby") => Ok(Ecosystem::Gem),
        Some("python") => Ok(Ecosystem::Pypi),
        Some("node") => Ok(Ecosystem::Npm),
        Some(other) => {
            eprintln!(
                "sbom: note: the payload's language engine '{other}' has no purl mapping — inventory rows map pkg:generic (override with --ecosystem)"
            );
            Ok(Ecosystem::Generic)
        }
        None => {
            eprintln!(
                "sbom: note: no --ecosystem and no language engine in the manifest — inventory rows map pkg:generic (gems? pass --ecosystem gem)"
            );
            Ok(Ecosystem::Generic)
        }
    }
}

/// The emission's shared tail: emit the document through the one
/// CycloneDX owner, write/print it, and report the counts.
fn finish(
    opts: &SbomOptions,
    document: Document,
    complete: bool,
    source: &str,
) -> Result<SbomOutcome, TebakoError> {
    let json = if opts.crypto {
        if opts.format == SbomFormat::Spdx {
            return Err(err(
                EX_USAGE,
                format!(
                    "--crypto emits the CycloneDX 1.6 CBOM; --format spdx applies to the SBOM only\n{USAGE}"
                ),
            ));
        }
        let profile = opts
            .pqc_profile
            .as_deref()
            .unwrap_or(tpkg::pqc_profile::HYBRID_PROFILE);
        let cbom = tebako_sbom::cbom::Cbom::for_subject(
            &document.metadata_component.name,
            &document.metadata_component.version,
            &document.metadata_component.purl,
            document.metadata_component.sha256.as_deref(),
            profile,
            if opts.random_serial {
                tebako_sbom::SerialMode::Random
            } else {
                tebako_sbom::SerialMode::ContentDerived
            },
            None,
        );
        cbom.emit().map_err(sbom_err)?
    } else {
        match opts.format {
            SbomFormat::CycloneDx => document.emit().map_err(sbom_err)?,
            SbomFormat::Spdx => document.emit_spdx().map_err(sbom_err)?,
        }
    };
    let output = match &opts.out {
        Some(path) => {
            std::fs::write(path, &json).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot write {}: {e}", path.display()),
                )
            })?;
            Some(path.clone())
        }
        None => {
            print!("{json}");
            None
        }
    };
    let count = if opts.crypto {
        tebako_sbom::cbom::tebako_crypto_assets().len()
    } else {
        document.components.len()
    };
    eprintln!(
        "{}: {} {}, inventory {} ({}){}",
        if opts.crypto {
            "cbom"
        } else {
            match opts.format {
                SbomFormat::CycloneDx => "sbom",
                SbomFormat::Spdx => "spdx",
            }
        },
        count,
        if opts.crypto {
            "cryptographic asset(s)"
        } else {
            "component(s)"
        },
        if complete { "complete" } else { "degraded" },
        source,
        output
            .as_ref()
            .map(|p| format!(" -> {}", p.display()))
            .unwrap_or_default()
    );
    Ok(SbomOutcome {
        components: count,
        complete,
        output,
    })
}

/// Build and emit the document. `tebako_home` is the store root the
/// `name[@version]` form resolves against (the file form never touches
/// the store — and the runtime modes take paths only).
pub fn sbom(opts: &SbomOptions, tebako_home: &Path) -> Result<SbomOutcome, TebakoError> {
    if opts.runtime_exe {
        return exe_document(opts);
    }
    if opts.runtime {
        return runtime_document(opts);
    }
    payload_document(opts, tebako_home)
}

/// The payload lane (spec 15 §8): one payload image — complete mode from
/// the feedstock closure, degraded mode from the image's own gemspecs.
fn payload_document(opts: &SbomOptions, tebako_home: &Path) -> Result<SbomOutcome, TebakoError> {
    // -- the embedded composite (spec 15 §8c): when the image carries
    //    /__tpkg__/sbom.cdx.json it IS the payload's SBOM — read it
    //    verbatim rather than re-deriving a payload-only document. An
    //    explicit --closure/--ecosystem (or --crypto) asks for a
    //    regenerated document instead: the request is honoured.
    if opts.prefer_embedded && opts.closure.is_none() && opts.ecosystem.is_none() && !opts.crypto {
        if let Some((image_path, text)) = embedded_document(opts, tebako_home)? {
            return finish_embedded(opts, &text, &image_path);
        }
    }
    let (document, complete, source) = build_payload_document(opts, tebako_home, false)?;
    finish(opts, document, complete, &source)
}

/// The composite SBOM embedded in the target image, when it carries one
/// (a file path, or a store `name[@version]` resolved read-only).
fn embedded_document(
    opts: &SbomOptions,
    tebako_home: &Path,
) -> Result<Option<(PathBuf, String)>, TebakoError> {
    let target_path = PathBuf::from(&opts.target);
    let image_path = if target_path.is_file() {
        target_path
    } else {
        resolve_store(tebako_home, &opts.target)?.path
    };
    let text =
        crate::image_manifest::read_embedded_file(&image_path, tebako_sbom::compose::EMBED_PATH)?;
    Ok(text.map(|t| (image_path, t)))
}

/// Emit the embedded composite: verbatim for CycloneDX (the embedded
/// bytes are the artifact of record), or the SPDX twin through the one
/// emitter (`--format spdx`, spec 53 §3). A document that does not parse
/// is a named refusal — an embedded SBOM that cannot be read is never
/// silently regenerated.
fn finish_embedded(
    opts: &SbomOptions,
    text: &str,
    image_path: &Path,
) -> Result<SbomOutcome, TebakoError> {
    let parsed = tebako_sbom::compose::parse_cyclonedx(
        text,
        &format!(
            "{} {}",
            image_path.display(),
            tebako_sbom::compose::EMBED_PATH
        ),
    )
    .map_err(composite_err)?;
    let output_text = match opts.format {
        SbomFormat::CycloneDx => {
            if opts.random_serial {
                eprintln!(
                    "sbom: note: the embedded composite is emitted verbatim — --random-serial does not rewrite it"
                );
            }
            text.to_string()
        }
        SbomFormat::Spdx => parsed
            .into_document(("tebako".to_string(), env!("CARGO_PKG_VERSION").to_string()))
            .emit_spdx()
            .map_err(sbom_err)?,
    };
    let output = match &opts.out {
        Some(path) => {
            std::fs::write(path, &output_text).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot write {}: {e}", path.display()),
                )
            })?;
            Some(path.clone())
        }
        None => {
            print!("{output_text}");
            None
        }
    };
    eprintln!(
        "sbom: embedded composite of {} — {} component(s), {} source(s){}",
        image_path.display(),
        parsed.components.len(),
        parsed
            .metadata_properties
            .iter()
            .filter(|(name, _)| name == tebako_sbom::compose::SOURCE_PROPERTY)
            .count(),
        output
            .as_ref()
            .map(|p| format!(" -> {}", p.display()))
            .unwrap_or_default()
    );
    Ok(SbomOutcome {
        components: parsed.components.len(),
        complete: parsed.complete.unwrap_or(false),
        output,
    })
}

/// `tebako sbom <image> --summary | --layer <layer>` (spec 15 §8c): the
/// end-user view of a payload image's embedded composite — no build
/// tools, no runtime download. The counts are computed from the document
/// (layer properties, group roots, `compositions[].aggregate`), never
/// hardcoded.
fn embedded_view(
    target: &str,
    home: &Path,
    summary: bool,
    layer: Option<&str>,
    out: Option<&Path>,
    format: SbomFormat,
) -> Result<(), TebakoError> {
    let target_path = PathBuf::from(target);
    let image_path = if target_path.is_file() {
        target_path
    } else {
        resolve_store(home, target)?.path
    };
    let text = read_embedded_sbom(&image_path)?.ok_or_else(|| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{} carries no embedded composite SBOM (/__tpkg__/sbom.cdx.json) — --summary/--layer read the composite a press embedded (press with --sbom)",
                image_path.display()
            ),
        )
    })?;
    let parsed = tebako_sbom::compose::parse_cyclonedx(
        &text,
        &format!(
            "{} {}",
            image_path.display(),
            tebako_sbom::compose::EMBED_PATH
        ),
    )
    .map_err(composite_err)?;
    let document =
        parsed.into_document(("tebako".to_string(), env!("CARGO_PKG_VERSION").to_string()));
    let document = match layer {
        Some(layer) => layer_view(&document, layer),
        None => document,
    };
    if summary {
        println!("{}", summary_line(&document));
        return Ok(());
    }
    // --layer: the filtered document (CycloneDX, or its SPDX twin)
    let output = match format {
        SbomFormat::CycloneDx => document.emit().map_err(sbom_err)?,
        SbomFormat::Spdx => document.emit_spdx().map_err(sbom_err)?,
    };
    match out {
        Some(path) => {
            std::fs::write(path, &output).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot write {}: {e}", path.display()),
                )
            })?;
            eprintln!(
                "sbom: layer '{}' of {} — {} component(s) -> {}",
                layer.unwrap_or("all"),
                image_path.display(),
                document.components.len(),
                path.display()
            );
        }
        None => print!("{output}"),
    }
    Ok(())
}

/// Restrict a parsed composite to one layer (`payload` | `runtime` |
/// `stack`): the components carrying that layer, the edges among them,
/// the subject's edge onto the layer's group roots and the assemblies the
/// aggregate names. The filtered document is marked
/// `tebako:sbom:layer-filter` (a derived view, not the record).
fn layer_view(document: &Document, layer: &str) -> Document {
    let layer_of = |c: &Component| -> Option<String> {
        c.properties
            .iter()
            .find(|(k, _)| k == tebako_sbom::compose::LAYER_PROPERTY)
            .map(|(_, v)| v.clone())
    };
    let components: Vec<Component> = document
        .components
        .iter()
        .filter(|c| layer_of(c).as_deref() == Some(layer))
        .cloned()
        .collect();
    let (kept, refs) = tebako_sbom::component_refs(&components);
    let kept_refs: std::collections::BTreeSet<String> = refs.iter().cloned().collect();
    let root_refs: Vec<String> = kept
        .iter()
        .zip(&refs)
        .filter(|(c, _)| {
            c.properties
                .iter()
                .any(|(k, v)| k == tebako_sbom::compose::ROOT_PROPERTY && v == "true")
        })
        .map(|(_, r)| r.clone())
        .collect();
    let mut edges: Vec<Dependency> = match &document.graph {
        DependencyGraph::Flat => kept
            .iter()
            .zip(&refs)
            .map(|(_, r)| Dependency {
                refr: r.clone(),
                depends_on: Vec::new(),
            })
            .collect(),
        DependencyGraph::Explicit(given) => given
            .iter()
            .filter(|e| e.refr == document.metadata_component.purl || kept_refs.contains(&e.refr))
            .map(|e| Dependency {
                refr: e.refr.clone(),
                depends_on: if e.refr == document.metadata_component.purl {
                    root_refs.clone()
                } else {
                    e.depends_on
                        .iter()
                        .filter(|d| kept_refs.contains(*d))
                        .cloned()
                        .collect()
                },
            })
            .collect(),
    };
    if !edges
        .iter()
        .any(|e| e.refr == document.metadata_component.purl)
    {
        edges.push(Dependency {
            refr: document.metadata_component.purl.clone(),
            depends_on: root_refs.clone(),
        });
    }
    let mut metadata_properties = document.metadata_properties.clone();
    metadata_properties.push(("tebako:sbom:layer-filter".to_string(), layer.to_string()));
    Document {
        metadata_component: document.metadata_component.clone(),
        metadata_properties,
        tool: document.tool.clone(),
        components: kept,
        graph: DependencyGraph::Explicit(edges),
        annotations: Vec::new(),
        compositions: Vec::new(),
        serial_mode: document.serial_mode,
        epoch_override: document.epoch_override,
    }
}

/// The computed ingredient sheet (spec 15 §8c): one segment per layer,
/// counts derived from the document's own layer properties and group
/// roots, ending in the composition aggregate.
fn summary_line(document: &Document) -> String {
    let prop = |c: &Component, name: &str| -> Option<String> {
        c.properties
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    let count_layer = |layer: &str| -> usize {
        document
            .components
            .iter()
            .filter(|c| prop(c, tebako_sbom::compose::LAYER_PROPERTY).as_deref() == Some(layer))
            .count()
    };
    let count_group = |group: &str| -> usize {
        document
            .components
            .iter()
            .filter(|c| prop(c, tebako_sbom::compose::GROUP_PROPERTY).as_deref() == Some(group))
            .count()
    };
    let is_root =
        |c: &Component| prop(c, tebako_sbom::compose::ROOT_PROPERTY).as_deref() == Some("true");
    let root_version = |layer: &str| -> Option<String> {
        document
            .components
            .iter()
            .find(|c| {
                is_root(c)
                    && prop(c, tebako_sbom::compose::LAYER_PROPERTY).as_deref() == Some(layer)
            })
            .map(|c| c.version.clone())
    };
    let subject = &document.metadata_component;
    let mut segments: Vec<String> = Vec::new();
    let payload = count_layer("payload");
    if payload > 0 {
        let closure = document
            .components
            .iter()
            .filter(|c| {
                prop(c, tebako_sbom::compose::LAYER_PROPERTY).as_deref() == Some("payload")
                    && !is_root(c)
            })
            .count();
        segments.push(format!("payload {payload} (closure {closure})"));
    }
    let runtime = count_layer("runtime");
    if runtime > 0 {
        let owner = document
            .components
            .iter()
            .find(|c| {
                is_root(c)
                    && prop(c, tebako_sbom::compose::LAYER_PROPERTY).as_deref() == Some("runtime")
            })
            .and_then(|c| prop(c, tebako_sbom::compose::OWNER_PROPERTY))
            .unwrap_or_else(|| "runtime".to_string());
        let exe = count_group("runtime-exe");
        let image = count_group("runtime-image");
        let mut breaks: Vec<String> = Vec::new();
        if exe > 0 {
            breaks.push(format!("exe {exe}"));
        }
        if image > 0 {
            breaks.push(format!("image {image}"));
        }
        segments.push(format!(
            "runtime {owner} {runtime}{}",
            if breaks.is_empty() {
                String::new()
            } else {
                format!(" ({})", breaks.join(", "))
            }
        ));
    }
    let stack = count_layer("stack");
    if stack > 0 {
        let version = root_version("stack").unwrap_or_default();
        segments.push(format!("stack {version} {stack}").trim().to_string());
    }
    let aggregate = document
        .compositions
        .first()
        .map(|c| c.aggregate.as_str().to_string())
        .unwrap_or_else(|| {
            document
                .metadata_properties
                .iter()
                .find(|(k, _)| k == "tebako:sbom:aggregate")
                .map(|(_, v)| v.clone())
                .unwrap_or_else(|| "unknown".to_string())
        });
    format!(
        "{} {} — {}; total {} — composition {}",
        subject.name,
        subject.version,
        if segments.is_empty() {
            "no components".to_string()
        } else {
            segments.join("; ")
        },
        document.components.len(),
        aggregate
    )
}

fn composite_err(e: tebako_sbom::compose::ComposeError) -> TebakoError {
    err(e.exit_code(), format!("composite SBOM: {e}"))
}

/// Render the payload SBOM to a string without writing a file — the
/// publish attachment mirror (spec 38 §3/§13) reuses the one SBOM owner.
pub fn render_payload_sbom(
    image_path: &Path,
    tebako_home: &Path,
    triplet: Option<String>,
) -> Result<String, TebakoError> {
    let opts = SbomOptions {
        target: image_path.display().to_string(),
        closure: None,
        ecosystem: None,
        triplet,
        out: None,
        random_serial: false,
        runtime: false,
        runtime_exe: false,
        crates: None,
        name: None,
        version: None,
        engine: None,
        engine_version: None,
        crypto: false,
        pqc_profile: None,
        format: SbomFormat::CycloneDx,
        prefer_embedded: false,
    };
    let (document, _, _) = build_payload_document(&opts, tebako_home, true)?;
    document.emit().map_err(sbom_err)
}

// ---------------------------------------------------------------------
// The composite SBOM (spec 15 §8c, tebako#1475): the pressed package's
// one document — payload closure + runtime pair + tebako build stack
// ---------------------------------------------------------------------

/// The artifacts a press resolved, whose SBOMs the composite merges (the
/// runtime exe + env image, the bootstrap the package rides).
#[derive(Debug, Clone, Copy)]
pub struct CompositeArtifacts<'a> {
    pub runtime_exe: Option<&'a Path>,
    pub runtime_image: Option<&'a Path>,
    pub bootstrap: Option<&'a Path>,
    /// The runtime pair's version (the synthesized root's version when no
    /// published SBOM is at hand).
    pub runtime_version: &'a str,
    /// The tebako build's version (the bootstrap root's version).
    pub tebako_version: &'a str,
}

/// The inputs of one composite composition.
pub struct CompositeInputs<'a> {
    /// The pressed payload image (the payload closure's source).
    pub image: &'a Path,
    /// The subject: the pressed payload's manifest identity.
    pub name: &'a str,
    pub version: &'a str,
    /// The payload's tree hash (spec 03 §7 fixed point) — the subject's
    /// digest, the one identity embedding the SBOM does not perturb.
    pub tree_hash: &'a str,
    /// Whether the composite is embedded in the image (records the
    /// embed location on the subject; the caller writes the file).
    pub embedded: bool,
    pub artifacts: CompositeArtifacts<'a>,
    /// `--sbom-runtime <cdx.json>`: supplied runtime-pair SBOMs.
    pub runtime_sboms: &'a [PathBuf],
    /// `--sbom-stack <cdx.json>`: supplied build-stack SBOMs.
    pub stack_sboms: &'a [PathBuf],
    /// The store root the payload lane resolves against (unused for a
    /// file target — kept so the caller passes one home).
    pub tebako_home: &'a Path,
}

/// One artifact the press chain resolved, and the identity a supplied
/// SBOM's subject must carry.
struct ExpectedArtifact {
    role: tebako_sbom::compose::SourceRole,
    label: &'static str,
    /// The subject names a document describing this artifact may carry
    /// (the file name, its stem, and for the env image the in-image
    /// manifest's identity name — the name `tebako sbom --runtime`
    /// writes).
    names: Vec<String>,
    digest: String,
    path: PathBuf,
    version: String,
}

fn file_names(path: &Path) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(name) = path.file_name() {
        names.push(name.to_string_lossy().into_owned());
    }
    if let Some(stem) = path.file_stem() {
        let stem = stem.to_string_lossy().into_owned();
        if !names.contains(&stem) {
            names.push(stem);
        }
    }
    names
}

fn expected_artifacts(inputs: &CompositeInputs<'_>) -> Result<Vec<ExpectedArtifact>, TebakoError> {
    use tebako_sbom::compose::SourceRole;
    let mut out = Vec::new();
    let artifacts = inputs.artifacts;
    for (path, role, label, version) in [
        (
            artifacts.runtime_exe,
            SourceRole::RuntimeExe,
            "runtime-exe",
            artifacts.runtime_version,
        ),
        (
            artifacts.runtime_image,
            SourceRole::RuntimeImage,
            "runtime-image",
            artifacts.runtime_version,
        ),
        (
            artifacts.bootstrap,
            SourceRole::Stack,
            "bootstrap",
            artifacts.tebako_version,
        ),
    ] {
        let Some(path) = path else { continue };
        if !path.is_file() {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "the composite SBOM names the {label} artifact {} but the file is not there — a declared artifact must be hashable",
                    path.display()
                ),
            ));
        }
        let digest = crate::resolve::sha256_file_hex(path)
            .ok_or_else(|| err(EX_TEBAKO_IO, format!("cannot hash {}", path.display())))?;
        let mut names = file_names(path);
        if role == SourceRole::RuntimeImage {
            if let Some(text) = crate::image_manifest::read_embedded_manifest(path)? {
                if let Ok(manifest) = tpkg::PayloadManifest::from_yaml(&text) {
                    if !names.contains(&manifest.identity.name) {
                        names.push(manifest.identity.name.clone());
                    }
                }
            }
        }
        out.push(ExpectedArtifact {
            role,
            label,
            names,
            digest,
            path: path.to_path_buf(),
            version: version.to_string(),
        });
    }
    Ok(out)
}

fn read_supplied_sbom(path: &Path) -> Result<String, TebakoError> {
    std::fs::read_to_string(path).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot read the supplied SBOM {}: {e}", path.display()),
        )
    })
}

/// A source document for an artifact with no published SBOM: a root-only
/// CycloneDX document emitted through the one emitter, carrying the
/// artifact's own sha256 and naming the absence loudly.
fn synthesized_root(artifact: &ExpectedArtifact, flag: &str) -> Result<String, TebakoError> {
    use tebako_sbom::compose::SourceRole;
    let file_name = artifact
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| artifact.label.to_string());
    let purl = format!(
        "pkg:generic/{}@{}",
        purl_encode(&file_name),
        purl_encode(&artifact.version)
    );
    let ctype = match artifact.role {
        SourceRole::RuntimeImage => ComponentType::Platform,
        _ => ComponentType::Application,
    };
    let mut root = Component::new(ctype, &file_name, &artifact.version, &purl);
    root.sha256 = Some(artifact.digest.clone());
    root.properties = vec![(
        "tebako:sbom:inventory-source".to_string(),
        "synthesized-root".to_string(),
    )];
    let text = format!(
        "No published SBOM was supplied or found beside the {} artifact ({file_name}): this source records the artifact's own sha256 as a root-only component (no nested inventory). Pass {flag} <cdx.json> for the full inventory.",
        artifact.label
    );
    let document = Document {
        metadata_component: root,
        metadata_properties: vec![
            ("tebako:closure:complete".to_string(), "false".to_string()),
            (
                "tebako:sbom:inventory-source".to_string(),
                "synthesized-root".to_string(),
            ),
        ],
        tool: ("tebako".to_string(), env!("CARGO_PKG_VERSION").to_string()),
        components: Vec::new(),
        graph: DependencyGraph::Flat,
        annotations: vec![Annotation {
            subjects: vec![purl],
            text,
        }],
        compositions: Vec::new(),
        serial_mode: SerialMode::ContentDerived,
        epoch_override: None,
    };
    document.emit().map_err(sbom_err)
}

/// The sibling SBOM a release publishes beside an artifact
/// (`<artifact>.cdx.json`, spec 15 §8a's naming rule).
fn adjacent_sbom_path(artifact: &Path) -> PathBuf {
    let mut name = artifact.as_os_str().to_os_string();
    name.push(".cdx.json");
    PathBuf::from(name)
}

/// The release's stack aggregate beside a bootstrap binary (spec 15
/// §8c.6, tebako#1476): `tebako-<ver>-stack-<platform>.cdx.json` in the
/// bootstrap's own directory, where `<platform>` is the token the
/// bootstrap's file name carries (`tebako-bootstrap-<ver>-<platform>
/// [.exe]`). `None` when the file is not there — callers keep the
/// pre-existing fallback.
fn stack_asset_beside(bootstrap: &Path, tebako_version: &str) -> Option<PathBuf> {
    let dir = bootstrap.parent()?;
    let file = bootstrap.file_name()?.to_string_lossy().into_owned();
    let stem = file.strip_suffix(".exe").unwrap_or(&file);
    let prefix = format!("tebako-bootstrap-{tebako_version}-");
    let platform = stem.strip_prefix(&prefix)?;
    if platform.is_empty() {
        return None;
    }
    let candidate = dir.join(format!("tebako-{tebako_version}-stack-{platform}.cdx.json"));
    candidate.is_file().then_some(candidate)
}

/// Compose the pressed package's composite SBOM (spec 15 §8c) through
/// the one composer ([`tebako_sbom::compose`]).
///
/// Sources: the payload closure (the payload image's own document), the
/// runtime pair (supplied `--sbom-runtime`, else the `<artifact>.cdx.json`
/// beside the store pair, else a root-only synthesized component), and
/// the build stack (supplied `--sbom-stack`, else beside the artifact,
/// else root-only). A supplied SBOM whose subject digest is not the
/// described artifact's digest is the named refusal
/// ([`tebako_sbom::compose::ComposeError::SubjectDigestMismatch`], exit
/// 70) — never a silent merge.
pub fn compose_sbom(inputs: &CompositeInputs<'_>) -> Result<String, TebakoError> {
    compose_sbom_document(inputs)?.emit().map_err(sbom_err)
}

/// [`compose_sbom`] returning the composed [`Document`] itself — the press
/// keeps it so the artifact-bound sidecar ([`tebako_sbom::compose::sidecar_of`])
/// is derived from the SAME composed components, never recomposed.
pub fn compose_sbom_document(inputs: &CompositeInputs<'_>) -> Result<Document, TebakoError> {
    use tebako_sbom::compose::{parse_cyclonedx, SourceBom, SourceRole, Subject};
    // -- the payload source: the payload image's own document
    let payload_opts = SbomOptions {
        target: inputs.image.display().to_string(),
        closure: None,
        ecosystem: None,
        triplet: None,
        out: None,
        random_serial: false,
        runtime: false,
        runtime_exe: false,
        crates: None,
        name: None,
        version: None,
        engine: None,
        engine_version: None,
        crypto: false,
        pqc_profile: None,
        format: SbomFormat::CycloneDx,
        prefer_embedded: false,
    };
    let (payload_document, _, _) = build_payload_document(&payload_opts, inputs.tebako_home, true)?;
    let payload_text = payload_document.emit().map_err(sbom_err)?;

    let artifacts = expected_artifacts(inputs)?;
    let mut sources: Vec<SourceBom> = vec![SourceBom {
        role: SourceRole::Payload,
        label: "payload".to_string(),
        text: payload_text,
        expected_subject_digest: None,
    }];
    let mut covered: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

    // -- supplied runtime-pair SBOMs: each must describe the resolved
    //    exe or its env image (matched by subject name), and its subject
    //    digest is checked against that artifact
    for path in inputs.runtime_sboms {
        let text = read_supplied_sbom(path)?;
        let label = path.display().to_string();
        let parsed = parse_cyclonedx(&text, &label).map_err(composite_err)?;
        let matched = artifacts.iter().find(|a| {
            matches!(a.role, SourceRole::RuntimeExe | SourceRole::RuntimeImage)
                && a.names.iter().any(|n| n == &parsed.subject.name)
        });
        let Some(artifact) = matched else {
            let exe = inputs
                .artifacts
                .runtime_exe
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "(none)".to_string());
            let image = inputs
                .artifacts
                .runtime_image
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "(none)".to_string());
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "--sbom-runtime {label} describes '{}@{}', which is neither the resolved runtime exe ({exe}) nor its env image ({image}) — a supplied SBOM must describe the artifact it is merged for",
                    parsed.subject.name, parsed.subject.version
                ),
            ));
        };
        covered.insert(artifact.label.to_string());
        sources.push(SourceBom {
            role: artifact.role,
            label: artifact.label.to_string(),
            text,
            expected_subject_digest: Some(artifact.digest.clone()),
        });
    }

    // -- supplied build-stack SBOMs: the bootstrap's is digest-checked;
    //    any other stack piece is recorded as declared (its artifact is
    //    not at hand at press)
    for path in inputs.stack_sboms {
        let text = read_supplied_sbom(path)?;
        let label = path.display().to_string();
        let parsed = parse_cyclonedx(&text, &label).map_err(composite_err)?;
        let matched = artifacts.iter().find(|a| {
            a.role == SourceRole::Stack && a.names.iter().any(|n| n == &parsed.subject.name)
        });
        match matched {
            Some(artifact) => {
                covered.insert(artifact.label.to_string());
                sources.push(SourceBom {
                    role: SourceRole::Stack,
                    label: artifact.label.to_string(),
                    text,
                    expected_subject_digest: Some(artifact.digest.clone()),
                });
            }
            None => sources.push(SourceBom {
                role: SourceRole::Stack,
                label: format!("{}@{}", parsed.subject.name, parsed.subject.version),
                text,
                expected_subject_digest: None,
            }),
        }
    }

    // -- the release's stack aggregate as the default stack source
    //    (spec 15 §8c.6, tebako#1476): with no --sbom-stack supplied, the
    //    `tebako-<ver>-stack-<triplet>.cdx.json` beside the bootstrap
    //    (fetched sha-pinned with it into the store entry) IS the stack
    //    source — it already carries the bootstrap and every other stack
    //    asset's root, so no root-only synthesized bootstrap source is
    //    emitted. Absent (an older release, an offline uncached press, an
    //    explicit --bootstrap elsewhere), the per-artifact fallback below
    //    applies unchanged.
    if inputs.stack_sboms.is_empty() {
        if let Some(bootstrap) = inputs.artifacts.bootstrap {
            if let Some(stack_path) = stack_asset_beside(bootstrap, inputs.artifacts.tebako_version)
            {
                let text = read_supplied_sbom(&stack_path)?;
                let label = stack_path.display().to_string();
                let parsed = parse_cyclonedx(&text, &label).map_err(composite_err)?;
                sources.push(SourceBom {
                    role: SourceRole::Stack,
                    label: format!("{}@{}", parsed.subject.name, parsed.subject.version),
                    text,
                    expected_subject_digest: None,
                });
                covered.insert("bootstrap".to_string());
            }
        }
    }

    // -- the remaining artifacts: the adjacent `<artifact>.cdx.json` when
    //    the release published one, else the root-only synthesized source
    for artifact in &artifacts {
        if covered.contains(artifact.label) {
            continue;
        }
        let adjacent = adjacent_sbom_path(&artifact.path);
        let text = if adjacent.is_file() {
            read_supplied_sbom(&adjacent)?
        } else {
            let flag = if artifact.role == SourceRole::Stack {
                "--sbom-stack"
            } else {
                "--sbom-runtime"
            };
            synthesized_root(artifact, flag)?
        };
        sources.push(SourceBom {
            role: artifact.role,
            label: artifact.label.to_string(),
            text,
            expected_subject_digest: Some(artifact.digest.clone()),
        });
    }

    let purl = format!(
        "pkg:generic/{}@{}",
        purl_encode(inputs.name),
        purl_encode(inputs.version)
    );
    let mut subject = Subject::with_tree_hash(inputs.name, inputs.version, &purl, inputs.tree_hash);
    subject
        .properties
        .push(("tebako:payload:kind".to_string(), "app".to_string()));
    subject.properties.push((
        "tebako:sbom:placement".to_string(),
        if inputs.embedded {
            "embedded".to_string()
        } else {
            "sidecar".to_string()
        },
    ));
    if inputs.embedded {
        subject.properties.push((
            "tebako:sbom:embedded".to_string(),
            tebako_sbom::compose::EMBED_PATH.to_string(),
        ));
    }
    tebako_sbom::compose::compose(&subject, &sources).map_err(composite_err)
}

// ---------------------------------------------------------------------
// The tebako stack aggregate (spec 15 §8c.6, tebako#1476): one document
// for "what is Tebako, version X, platform T?" — the release's per-asset
// SBOMs (and/or build-time crate-inventory captures) merged through the
// composite grammar with the subject = tebako version × triplet.
// ---------------------------------------------------------------------

/// The inputs of one stack composition (spec 15 §8c.6, tebako#1476).
#[derive(Debug, Clone, Default)]
pub struct StackOptions {
    /// The shipped triplet (a release platform id, e.g. `macos-arm64`);
    /// derived from the sources' `tebako:platform` when absent.
    pub triplet: Option<String>,
    /// The tebako version the stack is; default: the sources' declared
    /// version (they must agree), else this CLI's own version.
    pub version: Option<String>,
    /// The release's per-asset CycloneDX SBOM documents.
    pub sboms: Vec<PathBuf>,
    /// Build-time crate-inventory captures (`crate-inventory.json`,
    /// schema 1) for stack pieces with no published per-asset SBOM.
    pub crate_inventories: Vec<PathBuf>,
    pub out: Option<PathBuf>,
    pub format: SbomFormat,
    pub random_serial: bool,
    /// Print the machine-readable stack report object on stdout (after
    /// the document lands at `--out`; requires `--out`).
    pub json: bool,
}

/// The stack's subject name: the product, not a single asset.
pub const STACK_SUBJECT_NAME: &str = "tebako";

/// The stack subject's purl: `pkg:generic/tebako@<ver>?platform=<triplet>`
/// — the tebako version × triplet identity (spec 15 §8c.6).
pub fn stack_subject_purl(version: &str, triplet: &str) -> String {
    format!(
        "pkg:generic/{}@{}?platform={}",
        purl_encode(STACK_SUBJECT_NAME),
        purl_encode(version),
        purl_encode(triplet)
    )
}

/// One parsed stack source: the label the document records, the declared
/// platform/version (per-asset release SBOMs carry both) and the text.
struct LoadedStackSource {
    label: String,
    platform: Option<String>,
    version: Option<String>,
    text: String,
}

fn stack_source_label(subject: &Component, path: &Path) -> String {
    if let Some((_, tool)) = subject
        .properties
        .iter()
        .find(|(name, _)| name == "tebako:tool")
    {
        if !tool.is_empty() {
            return tool.clone();
        }
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    name.strip_suffix(".cdx.json")
        .map(str::to_string)
        .unwrap_or(name)
}

/// The CycloneDX source document for one build-time crate-inventory
/// capture: the capture document is the subject (its own sha256,
/// `tebako:sbom:inventory-source=cargo-resolution-capture`), its crates
/// and resolve edges are the components/graph — emitted through the one
/// emitter so the stack merge reads it like any other source.
fn stack_source_from_capture(
    capture_text: &str,
    capture: &tebako_sbom::capture::CrateCapture,
    version: &str,
) -> Result<String, TebakoError> {
    let capture_sha = sha256_hex(capture_text.as_bytes());
    let name = format!("crate-inventory-{}", capture.package);
    let purl = format!(
        "pkg:generic/{}@{}",
        purl_encode(&name),
        purl_encode(version)
    );
    let mut subject = Component::new(ComponentType::Application, &name, version, &purl);
    subject.sha256 = Some(capture_sha.clone());
    subject.properties = vec![
        ("tebako:tool".to_string(), capture.package.clone()),
        (
            "tebako:sbom:inventory-source".to_string(),
            "cargo-resolution-capture".to_string(),
        ),
        ("tebako:target".to_string(), capture.target.clone()),
        ("tebako:capture:tool".to_string(), capture.tool.0.clone()),
        (
            "tebako:capture:tool_version".to_string(),
            capture.tool.1.clone(),
        ),
    ];
    let mut components: Vec<Component> = Vec::with_capacity(capture.components.len());
    for c in &capture.components {
        let mut component = Component::new(ComponentType::Library, &c.name, &c.version, &c.purl);
        component.sha256 = c.sha256.clone();
        component.license_expression = c.license.clone();
        component.properties = tebako_sbom::capture::source_properties(&c.source)
            .map_err(|e| err(e.exit_code(), e.to_string()))?;
        components.push(component);
    }
    let mut edges: Vec<Dependency> = capture
        .edges
        .iter()
        .map(|e| Dependency {
            refr: e.refr.clone(),
            depends_on: e.depends_on.clone(),
        })
        .collect();
    edges.push(Dependency {
        refr: purl.clone(),
        depends_on: vec![capture.root.clone()],
    });
    let document = Document {
        metadata_component: subject,
        metadata_properties: vec![
            (
                "tebako:sbom:inventory-source".to_string(),
                "cargo-resolution-capture".to_string(),
            ),
            (
                "tebako:sbom:subject-digest".to_string(),
                format!("file_sha256:sha256:{capture_sha}"),
            ),
            ("tebako:closure:complete".to_string(), "true".to_string()),
            ("tebako:capture:tool".to_string(), capture.tool.0.clone()),
            (
                "tebako:capture:tool_version".to_string(),
                capture.tool.1.clone(),
            ),
        ],
        tool: ("tebako".to_string(), env!("CARGO_PKG_VERSION").to_string()),
        components,
        graph: DependencyGraph::Explicit(edges),
        annotations: Vec::new(),
        compositions: Vec::new(),
        serial_mode: SerialMode::ContentDerived,
        epoch_override: None,
    };
    document.emit().map_err(sbom_err)
}

/// Compose the tebako stack aggregate (spec 15 §8c.6, tebako#1476): ONE
/// deterministic CycloneDX 1.6 document whose subject is
/// `tebako <version>` on `<triplet>` and whose components are the
/// release's per-asset SBOMs (and/or crate-inventory captures) merged
/// through the composite grammar ([`tebako_sbom::compose::compose_stack`]).
///
/// The subject digest is the content-derived stack digest
/// ([`tebako_sbom::compose::stack_digest`]) — the same sources always
/// produce the same document, and `tebako sbom --stack` on the release's
/// per-asset SBOMs reproduces the published
/// `tebako-<ver>-stack-<triplet>.cdx.json` byte for byte.
pub fn stack_sbom_document(opts: &StackOptions) -> Result<(Document, String, String), TebakoError> {
    if opts.sboms.is_empty() && opts.crate_inventories.is_empty() {
        return Err(err(
            EX_USAGE,
            format!(
                "tebako sbom --stack needs at least one per-asset SBOM (<asset.cdx.json>) or --crate-inventory <crate-inventory.json>\n{USAGE}"
            ),
        ));
    }

    // -- the provided per-asset SBOM documents
    let mut per_asset: Vec<LoadedStackSource> = Vec::new();
    for path in &opts.sboms {
        let text = std::fs::read_to_string(path).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot read the stack source SBOM {}: {e}", path.display()),
            )
        })?;
        let parsed = tebako_sbom::compose::parse_cyclonedx(&text, &path.display().to_string())
            .map_err(composite_err)?;
        let platform = parsed
            .subject
            .properties
            .iter()
            .find(|(name, _)| name == "tebako:platform")
            .map(|(_, value)| value.clone());
        per_asset.push(LoadedStackSource {
            label: stack_source_label(&parsed.subject, path),
            platform,
            version: Some(parsed.subject.version.clone()),
            text,
        });
    }

    // -- one release: every per-asset source declares the same version
    //    and the same platform (never a silent cross-release merge)
    let common = |values: Vec<String>, what: &str| -> Result<Option<String>, TebakoError> {
        let mut unique: Vec<String> = Vec::new();
        for value in values {
            if !unique.contains(&value) {
                unique.push(value);
            }
        }
        match unique.len() {
            0 => Ok(None),
            1 => Ok(Some(unique.remove(0))),
            _ => {
                unique.sort();
                Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "the stack sources describe different tebako {what}: {} — a stack aggregate describes one release",
                        unique.join(", ")
                    ),
                ))
            }
        }
    };
    let declared_version = common(
        per_asset
            .iter()
            .filter_map(|s| s.version.clone().filter(|v| !v.is_empty()))
            .collect(),
        "versions",
    )?;
    let declared_platform = common(
        per_asset
            .iter()
            .filter_map(|s| s.platform.clone())
            .collect(),
        "platforms",
    )?;
    let version = match (&opts.version, &declared_version) {
        (Some(want), Some(declared)) if want != declared => {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "the stack declares tebako {want} but its sources describe tebako {declared} — the subject version must be the sources' release"
                ),
            ))
        }
        (Some(want), _) => want.clone(),
        (None, Some(declared)) => declared.clone(),
        (None, None) => env!("CARGO_PKG_VERSION").to_string(),
    };
    let triplet = match (&opts.triplet, &declared_platform) {
        (Some(want), Some(declared)) if want != declared => {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "the stack declares triplet {want} but its sources describe platform {declared} — the subject triplet must be the sources' platform"
                ),
            ))
        }
        (Some(want), _) => want.clone(),
        (None, Some(declared)) => declared.clone(),
        (None, None) => {
            return Err(err(
                EX_USAGE,
                format!(
                    "--stack needs --triplet <triplet> (the sources carry no single tebako:platform to derive it from)\n{USAGE}"
                ),
            ))
        }
    };

    // -- the crate-inventory captures: one synthesized source each
    let mut sources: Vec<tebako_sbom::compose::SourceBom> = Vec::new();
    let mut seen: std::collections::BTreeSet<(String, String)> = std::collections::BTreeSet::new();
    let mut push_source = |label: String, text: String, sources: &mut Vec<_>| {
        let key = (label.clone(), sha256_hex(text.as_bytes()));
        if seen.insert(key) {
            sources.push(tebako_sbom::compose::SourceBom {
                role: tebako_sbom::compose::SourceRole::Stack,
                label,
                text,
                expected_subject_digest: None,
            });
        }
    };
    for loaded in per_asset {
        push_source(loaded.label, loaded.text, &mut sources);
    }
    for path in &opts.crate_inventories {
        let text = std::fs::read_to_string(path).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot read the crate capture {}: {e}", path.display()),
            )
        })?;
        let capture = tebako_sbom::capture::CrateCapture::parse(&text)
            .map_err(|e| err(e.exit_code(), e.to_string()))?;
        let source_text = stack_source_from_capture(&text, &capture, &version)?;
        push_source(capture.package.clone(), source_text, &mut sources);
    }

    // -- the subject: tebako version × triplet, digest = the stack digest
    let digest = tebako_sbom::compose::stack_digest(&version, &triplet, &sources);
    let purl = stack_subject_purl(&version, &triplet);
    let mut subject = tebako_sbom::compose::Subject::with_stack_digest(
        STACK_SUBJECT_NAME,
        &version,
        &purl,
        &digest,
    );
    subject
        .properties
        .push(("tebako:platform".to_string(), triplet.clone()));
    subject.properties.push((
        "tebako:sbom:placement".to_string(),
        "release-asset".to_string(),
    ));
    let mut document =
        tebako_sbom::compose::compose_stack(&subject, &sources).map_err(composite_err)?;
    if opts.random_serial {
        document.serial_mode = SerialMode::Random;
    }
    Ok((document, version, triplet))
}

/// The `tebako sbom --stack` verb (spec 15 §8c.6, tebako#1476): compose
/// the stack document, emit it (CycloneDX or the SPDX twin through the
/// one emitter), write it to `--out` (else stdout), and report.
pub fn stack_sbom(opts: &StackOptions) -> Result<SbomOutcome, TebakoError> {
    if opts.json && opts.out.is_none() {
        return Err(err(
            EX_USAGE,
            format!(
                "--json prints the machine-readable stack report on stdout; pass --out <path> so the document has its own file (the document itself is already CycloneDX JSON)\n{USAGE}"
            ),
        ));
    }
    let (document, version, triplet) = stack_sbom_document(opts)?;
    let json_text = match opts.format {
        SbomFormat::CycloneDx => document.emit().map_err(sbom_err)?,
        SbomFormat::Spdx => document.emit_spdx().map_err(sbom_err)?,
    };
    let output = match &opts.out {
        Some(path) => {
            std::fs::write(path, &json_text).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot write {}: {e}", path.display()),
                )
            })?;
            Some(path.clone())
        }
        None => {
            print!("{json_text}");
            None
        }
    };
    let digest = document
        .metadata_component
        .sha256
        .clone()
        .unwrap_or_default();
    let aggregate = document
        .compositions
        .first()
        .map(|c| c.aggregate.as_str().to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let sources = document
        .metadata_properties
        .iter()
        .filter(|(name, _)| name == tebako_sbom::compose::SOURCE_PROPERTY)
        .count();
    if opts.json {
        let report = tebako_json::Value::Object(vec![
            (
                "name".to_string(),
                tebako_json::Value::String(STACK_SUBJECT_NAME.to_string()),
            ),
            (
                "version".to_string(),
                tebako_json::Value::String(version.clone()),
            ),
            (
                "triplet".to_string(),
                tebako_json::Value::String(triplet.clone()),
            ),
            (
                "purl".to_string(),
                tebako_json::Value::String(stack_subject_purl(&version, &triplet)),
            ),
            (
                "digest".to_string(),
                tebako_json::Value::String(digest.clone()),
            ),
            (
                "components".to_string(),
                tebako_json::Value::Number(document.components.len().to_string()),
            ),
            (
                "sources".to_string(),
                tebako_json::Value::Number(sources.to_string()),
            ),
            (
                "aggregate".to_string(),
                tebako_json::Value::String(aggregate.clone()),
            ),
            (
                "out".to_string(),
                tebako_json::Value::String(
                    output
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                ),
            ),
        ]);
        println!("{}", tebako_json::to_string(&report));
    }
    eprintln!(
        "sbom: stack of tebako {version} ({triplet}) — {} component(s) over {sources} source(s), composition {aggregate}, stack digest {digest}{}",
        document.components.len(),
        output
            .as_ref()
            .map(|p| format!(" -> {}", p.display()))
            .unwrap_or_default()
    );
    Ok(SbomOutcome {
        components: document.components.len(),
        complete: aggregate == "complete",
        output,
    })
}

/// The artifact-bound sidecar document for a pressed artifact
/// (`<output>.cdx.json`, spec 15 §8c §P2): derived from the embedded
/// composite's `Document` — the same components, graph, completeness and
/// annotations — with the subject re-pointed at the pressed artifact's
/// file sha256 and a `bom` external reference to the embedded document by
/// digest. `embedded` is `None` for a `--no-sbom-embed` press (no
/// embedded document exists to reference).
pub fn sidecar_document(
    embedded: &Document,
    artifact_sha256: &str,
    embedded_sha256: Option<&str>,
) -> Document {
    tebako_sbom::compose::sidecar_of(
        embedded,
        artifact_sha256,
        embedded_sha256.map(|sha| (tebako_sbom::compose::EMBED_PATH, sha)),
    )
}

/// The sidecar for a published payload artifact derived from its embedded
/// composite (the publish and compliance lanes): parses the embedded
/// document, re-subjects it at the artifact's file sha256 and emits it.
pub fn sidecar_from_embedded(
    embedded_text: &str,
    artifact_sha256: &str,
) -> Result<String, TebakoError> {
    let parsed = tebako_sbom::compose::parse_cyclonedx(embedded_text, "embedded composite")
        .map_err(composite_err)?;
    let embedded =
        parsed.into_document(("tebako".to_string(), env!("CARGO_PKG_VERSION").to_string()));
    let sha = sha256_hex(embedded_text.as_bytes());
    sidecar_document(&embedded, artifact_sha256, Some(&sha))
        .emit()
        .map_err(sbom_err)
}

/// Write the composite sidecar beside a pressed package:
/// `<package>.cdx.json` plus its `<package>.cdx.json.sha256` trust
/// anchor (the sha256sum grammar: `<hex>  <basename>`).
pub fn write_sidecar(package: &Path, text: &str) -> Result<PathBuf, TebakoError> {
    let mut name = package.as_os_str().to_os_string();
    name.push(".cdx.json");
    let path = PathBuf::from(name);
    std::fs::write(&path, text).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot write {}: {e}", path.display()),
        )
    })?;
    let sha = crate::resolve::sha256_file_hex(&path)
        .ok_or_else(|| err(EX_TEBAKO_IO, format!("cannot hash {}", path.display())))?;
    let base = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let sidecar = PathBuf::from(format!("{}.sha256", path.display()));
    std::fs::write(&sidecar, format!("{sha}  {base}\n")).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot write {}: {e}", sidecar.display()),
        )
    })?;
    Ok(path)
}

/// The composite SBOM embedded in an image, when it carries one.
pub fn read_embedded_sbom(image: &Path) -> Result<Option<String>, TebakoError> {
    crate::image_manifest::read_embedded_file(image, tebako_sbom::compose::EMBED_PATH)
}

/// Validate a payload image's embedded composite SBOM against the image
/// itself (spec 15 §8c, tebako#1475): the manifest's `identity.sbom.ref`
/// resolves to the embed location, the SBOM's subject digest is the
/// payload's tree hash — recomputed from the mounted image, never taken
/// on faith — the subject name+version are the manifest's identity, the
/// merged sources' digests each have a group root, and the subject's
/// dependency edge names the group roots. Every refusal is named.
pub fn verify_embedded(
    image: &Path,
) -> Result<tebako_verify::sbom::EmbeddedSbomReport, TebakoError> {
    let manifest = crate::image_manifest::read_embedded_manifest(image)?.ok_or_else(|| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{} carries no /__tpkg__/manifest.yaml — an embedded SBOM is verified against the payload's manifest identity",
                image.display()
            ),
        )
    })?;
    let sbom = read_embedded_sbom(image)?.ok_or_else(|| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{} carries no /__tpkg__/sbom.cdx.json — no embedded composite SBOM to verify (press with --sbom to embed one)",
                image.display()
            ),
        )
    })?;
    let parsed_manifest = tpkg::PayloadManifest::from_yaml(&manifest).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("the embedded payload manifest does not parse: {e}"),
        )
    })?;
    let declared = parsed_manifest.identity.digest.tree_hash.clone();
    let tree_hash = match tebako_info::verify::check_tree_hash(image, &declared) {
        tebako_info::verify::TreeHashCheck::Match => declared
            .trim()
            .strip_prefix("sha256:")
            .unwrap_or(declared.trim())
            .to_string(),
        tebako_info::verify::TreeHashCheck::Mismatch { actual, .. } => actual
            .trim()
            .strip_prefix("sha256:")
            .unwrap_or(actual.trim())
            .to_string(),
        tebako_info::verify::TreeHashCheck::Unavailable(reason) => {
            return Err(err(
                EX_TEBAKO_IO,
                format!(
                    "cannot recompute the tree hash of {}: {reason}",
                    image.display()
                ),
            ))
        }
    };
    tebako_verify::sbom::validate_embedded(&manifest, &sbom, &tree_hash)
        .map_err(|e| err(e.code, e.message))
}

/// The composite SBOM for a payload image handed to `tebako publish`: the
/// image's embedded composite when the press embedded one, else the
/// payload-only document (the pre-composite lane, loudly noted).
pub fn render_published_sbom(
    payload_path: &Path,
    tebako_home: &Path,
    triplet: Option<String>,
) -> Result<String, TebakoError> {
    if let Some(text) = read_embedded_sbom(payload_path)? {
        tebako_sbom::compose::parse_cyclonedx(
            &text,
            &format!(
                "{} {}",
                payload_path.display(),
                tebako_sbom::compose::EMBED_PATH
            ),
        )
        .map_err(composite_err)?;
        return Ok(text);
    }
    eprintln!(
        "publish: note: {} carries no embedded composite SBOM (/__tpkg__/sbom.cdx.json) — the published <artifact>.sbom.cdx.json is the payload-only document; press with --sbom to publish the composite",
        payload_path.display()
    );
    render_payload_sbom(payload_path, tebako_home, triplet)
}

fn build_payload_document(
    opts: &SbomOptions,
    tebako_home: &Path,
    allow_empty_components: bool,
) -> Result<(Document, bool, String), TebakoError> {
    // -- the payload image: a file path, or the store's name[@version]
    let target_path = PathBuf::from(&opts.target);
    let (image_path, store_label, origin, registry) = if target_path.is_file() {
        (target_path, None, None, None)
    } else {
        let resolved = resolve_store(tebako_home, &opts.target)?;
        (
            resolved.path,
            Some(format!("{}@{}", resolved.name, resolved.version)),
            resolved.origin,
            resolved.registry,
        )
    };
    if let Some(label) = &store_label {
        eprintln!("sbom: resolved {label} -> {}", image_path.display());
    }
    let image_sha256 = crate::resolve::sha256_file_hex(&image_path).ok_or_else(|| {
        err(
            EX_TEBAKO_IO,
            format!("cannot hash {}", image_path.display()),
        )
    })?;

    // -- the in-image reads: the manifest (authoritative identity)
    let view = mount_image(&image_path)?;
    if let Some(note) = &view.manifest_note {
        eprintln!(
            "sbom: note: {} — the payload identity falls back to the filename",
            note
        );
    }
    let payload = payload_identity(&image_path, &view, image_sha256, origin, registry)?;
    if payload.kind == Some(tpkg::PayloadKind::Runtime) {
        eprintln!(
            "sbom: note: the image is a runtime env image (kind: runtime) — `tebako sbom --runtime <image>` emits the runtime-artifact document (the declared interpreter build + the full gem inventory including the default-gem class); the payload lane stays on its degraded inventory below"
        );
    }

    // -- the ecosystem decision ONCE (closure mode: flag → manifest
    //    engine → generic-with-note; degraded mode is gem by
    //    construction — specifications/ is a rubygems layout)
    let ecosystem = if opts.closure.is_some() {
        decide_ecosystem(opts.ecosystem.as_deref(), &payload)?
    } else {
        Ecosystem::Gem
    };

    // -- the inventory
    let (artifacts, complete, source, skipped) = match &opts.closure {
        Some(path) => {
            let text = std::fs::read_to_string(path).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot read the closure {}: {e}", path.display()),
                )
            })?;
            let rows = parse_closure(&text)?;
            let mut out = Vec::with_capacity(rows.len());
            for row in &rows {
                let id = parse_artifact(&row.artifact, ecosystem)?;
                out.push((id, Some(row.sha256.clone()), Vec::new()));
            }
            (out, true, "closure", Vec::new())
        }
        None => {
            let GemspecInventory { rows, skipped } =
                gemspec_inventory(&*view.backend, allow_empty_components)?;
            let out = rows
                .into_iter()
                .map(|(id, licenses)| (id, None, licenses))
                .collect();
            (out, false, "image-gemspecs", skipped)
        }
    };

    // -- the components (dedup exact rows; purl collisions get distinct
    //    bom-refs downstream — the schema's uniqueness law)
    let mut components: Vec<Component> = artifacts
        .into_iter()
        .map(|(id, sha256, licenses)| {
            let mut properties = Vec::new();
            if let Some(q) = &id.qualifier {
                let key = match ecosystem {
                    Ecosystem::Gem => "tebako:gem:platform",
                    Ecosystem::Pypi => "tebako:pypi:tags",
                    _ => "tebako:artifact:suffix",
                };
                properties.push((key.to_string(), q.clone()));
            }
            let mut c = Component::new(
                ecosystem.component_type(),
                &id.name,
                &id.version,
                &purl_of(ecosystem, &id),
            );
            c.sha256 = sha256;
            c.license_expression = (!licenses.is_empty()).then(|| licenses.join(" AND "));
            c.properties = properties;
            c
        })
        .collect();
    components.sort_by(|a, b| a.purl.cmp(&b.purl).then(a.sha256.cmp(&b.sha256)));
    components.dedup_by(|a, b| {
        a.purl == b.purl && a.sha256 == b.sha256 && a.license_expression == b.license_expression
    });
    if components.is_empty() && !allow_empty_components {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            "the inventory is empty — nothing to describe",
        ));
    }

    let triplet = opts
        .triplet
        .clone()
        .or_else(|| payload.triplet.clone())
        .unwrap_or_else(|| "unknown".to_string());
    let payload_purl = format!(
        "pkg:generic/{}@{}",
        purl_encode(&payload.name),
        purl_encode(&payload.version)
    );

    // -- the document
    let mut subject = Component::new(
        payload_component_type(payload.kind),
        &payload.name,
        &payload.version,
        &payload_purl,
    );
    subject.sha256 = Some(payload.image_sha256.clone());
    subject.properties = {
        let mut p = vec![
            (
                "tebako:payload:kind".to_string(),
                payload_kind_label(payload.kind).to_string(),
            ),
            ("tebako:triplet".to_string(), triplet.clone()),
        ];
        if let Some(engine) = &payload.language_engine {
            p.push(("tebako:payload:engine".to_string(), engine.clone()));
        }
        if let Some(signing) = payload.signing {
            p.push((
                "tebako:payload:signing".to_string(),
                signing_label(signing).to_string(),
            ));
        }
        if let Some(registry) = &payload.registry {
            p.push(("tebako:payload:registry".to_string(), registry.clone()));
        }
        p
    };
    if let Some(origin) = &payload.origin {
        subject
            .external_references
            .push(("distribution".to_string(), origin.clone()));
    }

    let annotations = if complete {
        Vec::new()
    } else {
        let mut text = "Inventory derived from the image's own gem specifications (specifications/*.gemspec): \
             name+version+licenses only — no per-artifact hashes, completeness not claimed (tebako:closure:complete=false). \
             Pass --closure <feedstock closure> for the complete, hashed inventory.".to_string();
        if !skipped.is_empty() {
            text.push_str(&format!(
                " Unparseable specs skipped: {}.",
                skipped.join(", ")
            ));
        }
        vec![Annotation {
            subjects: vec![payload_purl.clone()],
            text,
        }]
    };

    let document = Document {
        metadata_component: subject,
        metadata_properties: vec![
            (
                "tebako:closure:complete".to_string(),
                if complete { "true" } else { "false" }.to_string(),
            ),
            (
                "tebako:sbom:inventory-source".to_string(),
                source.to_string(),
            ),
        ],
        tool: ("tebako".to_string(), env!("CARGO_PKG_VERSION").to_string()),
        components,
        graph: DependencyGraph::Flat,
        annotations,
        compositions: Vec::new(),
        serial_mode: if opts.random_serial {
            SerialMode::Random
        } else {
            SerialMode::ContentDerived
        },
        epoch_override: None,
    };
    Ok((document, complete, source.to_string()))
}

// ---------------------------------------------------------------------
// The runtime env image document (spec 15 §8a, --runtime)
// ---------------------------------------------------------------------

/// The runtime env image document: the declared interpreter build plus
/// the image's own gem specifications (bundled + default). Never
/// "complete" in the closure sense — no hashed closure exists for a
/// runtime image — so the annotation names what the inventory honestly
/// is, and `tebako:closure:complete` stays false by construction.
fn runtime_document(opts: &SbomOptions) -> Result<SbomOutcome, TebakoError> {
    let image_path = PathBuf::from(&opts.target);
    if !image_path.is_file() {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "--runtime names the runtime env image (a .tfs file); '{}' is not a file — the runtime modes take paths, never store references",
                opts.target
            ),
        ));
    }
    let image_sha256 = crate::resolve::sha256_file_hex(&image_path).ok_or_else(|| {
        err(
            EX_TEBAKO_IO,
            format!("cannot hash {}", image_path.display()),
        )
    })?;
    let view = mount_image(&image_path)?;
    let Some(manifest) = &view.manifest else {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{} carries no readable /__tpkg__/manifest.yaml — a runtime env image declares its interpreter in the manifest; the payload lane covers plain images",
                image_path.display()
            ),
        ));
    };
    let facts = runtime_facts(manifest)?;
    let gems = runtime_gem_inventory(&*view.backend)?;

    // -- the components: one interpreter build per declared engine
    //    entry, then the gem rows with their class evidence
    let mut components: Vec<Component> = Vec::new();
    for engine in &facts.engines {
        let mut c = Component::new(
            ComponentType::Platform,
            &engine.engine,
            &engine.version,
            &format!(
                "pkg:generic/{}@{}",
                purl_encode(&engine.engine),
                purl_encode(&engine.version)
            ),
        );
        c.properties = vec![
            (
                "tebako:runtime:abi_line".to_string(),
                engine.abi_line.clone(),
            ),
            (
                "tebako:runtime:platform".to_string(),
                engine.platform.clone(),
            ),
        ];
        if let Some(src) = &facts.src_sha256 {
            c.properties
                .push(("tebako:runtime:src_sha256".to_string(), src.clone()));
        }
        if let Some(patch) = &facts.patch_set {
            c.properties
                .push(("tebako:runtime:patch_set".to_string(), patch.clone()));
        }
        components.push(c);
    }
    for (id, licenses, is_default) in gems.rows {
        let mut c = Component::new(
            ComponentType::Library,
            &id.name,
            &id.version,
            &purl_of(Ecosystem::Gem, &id),
        );
        c.license_expression = (!licenses.is_empty()).then(|| licenses.join(" AND "));
        c.properties = vec![(
            "tebako:gem:default".to_string(),
            if is_default { "true" } else { "false" }.to_string(),
        )];
        components.push(c);
    }
    components.sort_by(|a, b| a.purl.cmp(&b.purl).then(a.sha256.cmp(&b.sha256)));
    // Two engine entries that differ only by platform are one
    // interpreter — dedup the identical rows; distinct platforms keep
    // their own entries (the property order is deterministic by
    // construction).
    components.dedup_by(|a, b| a.purl == b.purl && a.properties == b.properties);

    // -- the subject: the env image itself
    let platforms: Vec<&str> = facts
        .engines
        .iter()
        .map(|e| e.platform.as_str())
        .collect::<Vec<_>>();
    let mut platforms_dedup = platforms.clone();
    platforms_dedup.dedup();
    let triplet = opts
        .triplet
        .clone()
        .unwrap_or_else(|| platforms_dedup.join(","));
    let payload_purl = format!(
        "pkg:generic/{}@{}",
        purl_encode(&manifest.identity.name),
        purl_encode(&manifest.identity.version)
    );
    let mut subject = Component::new(
        ComponentType::Platform,
        &manifest.identity.name,
        &manifest.identity.version,
        &payload_purl,
    );
    subject.sha256 = Some(image_sha256);
    subject.properties = vec![
        ("tebako:payload:kind".to_string(), "runtime".to_string()),
        ("tebako:triplet".to_string(), triplet),
        (
            "tebako:runtime:engine".to_string(),
            facts.engines[0].engine.clone(),
        ),
        (
            "tebako:runtime:engine_version".to_string(),
            facts.engines[0].version.clone(),
        ),
    ];

    // -- the annotation: what the inventory honestly IS
    let engine_desc = facts
        .engines
        .iter()
        .map(|e| format!("{} {}", e.engine, e.version))
        .collect::<Vec<_>>()
        .join(" + ");
    let build_facts = [
        facts
            .src_sha256
            .as_ref()
            .map(|s| format!("source sha256 {s}")),
        facts.patch_set.as_ref().map(|p| format!("patch set {p}")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ");
    let build_desc = if build_facts.is_empty() {
        "no source pin declared".to_string()
    } else {
        build_facts
    };
    let gem_clause = match &gems.dir {
        Some(dir) => format!(
            "the image's own gem specifications under {dir} ({} bundled + {} default) — name+version+licenses only, no per-artifact hashes",
            gems.bundled, gems.default
        ),
        None => "no gem specifications (the image carries no gem layout)".to_string(),
    };
    let mut text = format!(
        "Runtime env image inventory: the manifest-declared interpreter build ({engine_desc}; {build_desc}) plus {gem_clause}. \
         No hashed closure exists for a runtime image, so completeness is not claimed in the closure sense (tebako:closure:complete=false); \
         the stdlib tree is the interpreter's own versioned content, represented by the interpreter component. \
         The interpreter's native objects and the runtime exe's vendored Rust crates are the sibling exe SBOM's inventory \
         (`tebako sbom --runtime-exe`, captured at build time)."
    );
    if !gems.skipped.is_empty() {
        text.push_str(&format!(
            " Unparseable specs skipped: {}.",
            gems.skipped.join(", ")
        ));
    }

    let document = Document {
        metadata_component: subject,
        metadata_properties: vec![
            (
                "tebako:sbom:inventory-source".to_string(),
                "runtime-image".to_string(),
            ),
            ("tebako:closure:complete".to_string(), "false".to_string()),
        ],
        tool: ("tebako".to_string(), env!("CARGO_PKG_VERSION").to_string()),
        components,
        graph: DependencyGraph::Flat,
        annotations: vec![Annotation {
            subjects: vec![payload_purl],
            text,
        }],
        compositions: Vec::new(),
        serial_mode: if opts.random_serial {
            SerialMode::Random
        } else {
            SerialMode::ContentDerived
        },
        epoch_override: None,
    };
    let count = document.components.len();
    let outcome = finish(opts, document, false, "runtime-image")?;
    debug_assert_eq!(count, outcome.components);
    Ok(outcome)
}

// ---------------------------------------------------------------------
// The runtime exe document (spec 15 §8a, --runtime-exe --crates)
// ---------------------------------------------------------------------

/// The runtime exe document: the interpreter exe as the subject, the
/// build-time crate capture as the inventory. The crate set is complete
/// by construction — the capture IS the build's full normal+build
/// resolve closure — so this document carries
/// `tebako:closure:complete=true` with no annotation.
fn exe_document(opts: &SbomOptions) -> Result<SbomOutcome, TebakoError> {
    let exe_path = PathBuf::from(&opts.target);
    if !exe_path.is_file() {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "--runtime-exe names the runtime interpreter exe; '{}' is not a file",
                opts.target
            ),
        ));
    }
    let crates = opts
        .crates
        .as_ref()
        .expect("run() validates --crates in the exe mode");
    let capture_text = std::fs::read_to_string(crates).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot read the crate capture {}: {e}", crates.display()),
        )
    })?;
    let capture = tebako_sbom::capture::CrateCapture::parse(&capture_text)
        .map_err(|e| err(e.exit_code(), e.to_string()))?;
    let exe_sha256 = crate::resolve::sha256_file_hex(&exe_path)
        .ok_or_else(|| err(EX_TEBAKO_IO, format!("cannot hash {}", exe_path.display())))?;

    // -- the subject identity: the bytes carry no recoverable version,
    //    so --version is required; the name defaults to the exe's file
    //    name minus a windows .exe suffix (a suffix strip, never the
    //    asset-name grammar — `file_stem` would eat the dotted version
    //    inside `tebako-runtime-<ver>-<lang>-<lv>-<triplet>`).
    let file_name = exe_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .ok_or_else(|| {
            err(
                EX_USAGE,
                format!("cannot derive a name from {}", exe_path.display()),
            )
        })?;
    let stem = file_name
        .strip_suffix(".exe")
        .map(str::to_string)
        .unwrap_or(file_name);
    let name = opts.name.clone().unwrap_or(stem);
    let version = opts
        .version
        .clone()
        .expect("run() validates --version in the exe mode");
    let subject_purl = format!(
        "pkg:generic/{}@{}",
        purl_encode(&name),
        purl_encode(&version)
    );
    let mut subject = Component::new(ComponentType::Platform, &name, &version, &subject_purl);
    subject.sha256 = Some(exe_sha256);
    subject.properties = {
        let mut p = vec![
            ("tebako:payload:kind".to_string(), "runtime".to_string()),
            (
                "tebako:capture:package".to_string(),
                capture.package.clone(),
            ),
            ("tebako:target".to_string(), capture.target.clone()),
        ];
        if let Some(triplet) = &opts.triplet {
            p.push(("tebako:platform".to_string(), triplet.clone()));
        }
        if let Some(engine) = &opts.engine {
            p.push(("tebako:runtime:engine".to_string(), engine.clone()));
        }
        if let Some(engine_version) = &opts.engine_version {
            p.push((
                "tebako:runtime:engine_version".to_string(),
                engine_version.clone(),
            ));
        }
        p
    };

    // -- the components + graph from the capture
    let mut components: Vec<Component> = Vec::with_capacity(capture.components.len());
    for c in &capture.components {
        let mut component = Component::new(ComponentType::Library, &c.name, &c.version, &c.purl);
        component.sha256 = c.sha256.clone();
        component.license_expression = c.license.clone();
        component.properties = tebako_sbom::capture::source_properties(&c.source)
            .map_err(|e| err(e.exit_code(), e.to_string()))?;
        components.push(component);
    }
    let mut edges: Vec<Dependency> = capture
        .edges
        .iter()
        .map(|e| Dependency {
            refr: e.refr.clone(),
            depends_on: e.depends_on.clone(),
        })
        .collect();
    edges.push(Dependency {
        refr: subject_purl.clone(),
        depends_on: vec![capture.root.clone()],
    });

    let document = Document {
        metadata_component: subject,
        metadata_properties: vec![
            (
                "tebako:sbom:inventory-source".to_string(),
                "cargo-resolution-capture".to_string(),
            ),
            ("tebako:closure:complete".to_string(), "true".to_string()),
            ("tebako:capture:tool".to_string(), capture.tool.0.clone()),
            (
                "tebako:capture:tool_version".to_string(),
                capture.tool.1.clone(),
            ),
        ],
        tool: ("tebako".to_string(), env!("CARGO_PKG_VERSION").to_string()),
        components,
        graph: DependencyGraph::Explicit(edges),
        annotations: Vec::new(),
        compositions: Vec::new(),
        serial_mode: if opts.random_serial {
            SerialMode::Random
        } else {
            SerialMode::ContentDerived
        },
        epoch_override: None,
    };
    finish(opts, document, true, "cargo-capture")
}

/// `tebako sbom diff <a.cdx.json> <b.cdx.json> [--json]` — the
/// release-to-release SBOM diff (spec 53 §3.1, tebako#1459). Differences
/// are data: the command exits 0 and names every added / removed /
/// changed component with its digest (the `tebako bundle diff`
/// convention); only a malformed document (65) or usage slip (64) fails.
fn run_diff(args: &[String]) -> Result<(), TebakoError> {
    const USAGE_DIFF: &str =
        "usage: tebako sbom diff <a.cdx.json> <b.cdx.json> [--json] [--out <file>]";
    let mut json = false;
    let mut out: Option<PathBuf> = None;
    let mut positionals: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => {
                json = true;
                i += 1;
            }
            "--out" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| err(EX_USAGE, format!("--out needs a path\n{USAGE_DIFF}")))?;
                out = Some(PathBuf::from(value));
                i += 2;
            }
            other if other.starts_with('-') => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown sbom diff option '{other}'\n{USAGE_DIFF}"),
                ))
            }
            value => {
                positionals.push(value);
                i += 1;
            }
        }
    }
    let (Some(a_path), Some(b_path)) = (positionals.first(), positionals.get(1)) else {
        return Err(err(EX_USAGE, USAGE_DIFF));
    };
    if positionals.len() != 2 {
        return Err(err(EX_USAGE, USAGE_DIFF));
    }
    let read = |path: &str| -> Result<String, TebakoError> {
        std::fs::read_to_string(path)
            .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read {path}: {e}")))
    };
    let a_text = read(a_path)?;
    let b_text = read(b_path)?;
    let diff = tebako_sbom::diff::diff_documents(&a_text, &b_text).map_err(sbom_err)?;
    let rendered = if json {
        diff.to_json()
    } else if diff.is_empty() {
        "no differences\n".to_string()
    } else {
        let mut text = format!("sbom diff: {a_path} -> {b_path}\n");
        for component in &diff.added {
            text.push_str(&format!(
                "  added {} sha256={}\n",
                component.purl,
                component.sha256.as_deref().unwrap_or("none")
            ));
        }
        for component in &diff.removed {
            text.push_str(&format!(
                "  removed {} sha256={}\n",
                component.purl,
                component.sha256.as_deref().unwrap_or("none")
            ));
        }
        for change in &diff.changed {
            text.push_str(&format!(
                "  changed {} sha256 {} -> {}\n",
                change.purl,
                change.before.as_deref().unwrap_or("none"),
                change.after.as_deref().unwrap_or("none")
            ));
        }
        text.push_str(&format!(
            "sbom diff: {} added, {} removed, {} changed\n",
            diff.added.len(),
            diff.removed.len(),
            diff.changed.len()
        ));
        text
    };
    match &out {
        Some(path) => std::fs::write(path, &rendered).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot write {}: {e}", path.display()),
            )
        })?,
        None => print!("{rendered}"),
    }
    Ok(())
}

/// `tebako sbom <target> [flags]` — the argv surface.
pub fn run(args: &[String]) -> Result<(), TebakoError> {
    if args.first().map(|a| a.as_str()) == Some("diff") {
        return run_diff(&args[1..]);
    }
    let mut closure: Option<PathBuf> = None;
    let mut ecosystem: Option<String> = None;
    let mut triplet: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut random_serial = false;
    let mut runtime = false;
    let mut runtime_exe = false;
    let mut crates: Option<PathBuf> = None;
    let mut name: Option<String> = None;
    let mut version: Option<String> = None;
    let mut engine: Option<String> = None;
    let mut engine_version: Option<String> = None;
    let mut crypto = false;
    let mut pqc_profile: Option<String> = None;
    let mut format = SbomFormat::CycloneDx;
    let mut no_embedded = false;
    let mut verify = false;
    let mut sidecar: Option<PathBuf> = None;
    let mut artifact: Option<PathBuf> = None;
    let mut summary = false;
    let mut layer: Option<String> = None;
    let mut stack = false;
    let mut crate_inventories: Vec<PathBuf> = Vec::new();
    let mut json = false;
    let mut positionals: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--closure" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| err(EX_USAGE, format!("--closure needs a path\n{USAGE}")))?;
                closure = Some(PathBuf::from(value));
                i += 2;
            }
            "--ecosystem" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| err(EX_USAGE, format!("--ecosystem needs a value\n{USAGE}")))?;
                ecosystem = Some(value.clone());
                i += 2;
            }
            "--triplet" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| err(EX_USAGE, format!("--triplet needs a value\n{USAGE}")))?;
                triplet = Some(value.clone());
                i += 2;
            }
            "--out" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| err(EX_USAGE, format!("--out needs a path\n{USAGE}")))?;
                out = Some(PathBuf::from(value));
                i += 2;
            }
            "--random-serial" => {
                random_serial = true;
                i += 1;
            }
            "--no-embedded" => {
                no_embedded = true;
                i += 1;
            }
            "--verify" => {
                verify = true;
                i += 1;
            }
            "--summary" => {
                summary = true;
                i += 1;
            }
            "--sidecar" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| err(EX_USAGE, format!("--sidecar needs a path\n{USAGE}")))?;
                sidecar = Some(PathBuf::from(value));
                i += 2;
            }
            "--artifact" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| err(EX_USAGE, format!("--artifact needs a path\n{USAGE}")))?;
                artifact = Some(PathBuf::from(value));
                i += 2;
            }
            "--layer" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| err(EX_USAGE, format!("--layer needs a value\n{USAGE}")))?;
                if !matches!(value.as_str(), "payload" | "runtime" | "stack") {
                    return Err(err(
                        EX_USAGE,
                        format!(
                            "--layer '{value}' is not a layer (expected payload, runtime or stack)\n{USAGE}"
                        ),
                    ));
                }
                layer = Some(value.clone());
                i += 2;
            }
            "--crypto" => {
                crypto = true;
                i += 1;
            }
            "--format" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| err(EX_USAGE, format!("--format needs a value\n{USAGE}")))?;
                format = SbomFormat::parse(value)?;
                i += 2;
            }
            "--pqc-profile" => {
                let value = args.get(i + 1).ok_or_else(|| {
                    err(EX_USAGE, format!("--pqc-profile needs a value\n{USAGE}"))
                })?;
                let profile = tpkg::pqc_profile::PqcProfile::parse(value)
                    .map_err(|m| err(EX_USAGE, format!("{m}\n{USAGE}")))?;
                pqc_profile = Some(profile.name().to_string());
                i += 2;
            }
            "--runtime" => {
                runtime = true;
                i += 1;
            }
            "--runtime-exe" => {
                runtime_exe = true;
                i += 1;
            }
            "--crates" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| err(EX_USAGE, format!("--crates needs a path\n{USAGE}")))?;
                crates = Some(PathBuf::from(value));
                i += 2;
            }
            "--name" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| err(EX_USAGE, format!("--name needs a value\n{USAGE}")))?;
                name = Some(value.clone());
                i += 2;
            }
            "--version" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| err(EX_USAGE, format!("--version needs a value\n{USAGE}")))?;
                version = Some(value.clone());
                i += 2;
            }
            "--engine" => {
                let value = args
                    .get(i + 1)
                    .ok_or_else(|| err(EX_USAGE, format!("--engine needs a value\n{USAGE}")))?;
                engine = Some(value.clone());
                i += 2;
            }
            "--engine-version" => {
                let value = args.get(i + 1).ok_or_else(|| {
                    err(EX_USAGE, format!("--engine-version needs a value\n{USAGE}"))
                })?;
                engine_version = Some(value.clone());
                i += 2;
            }
            "--stack" => {
                stack = true;
                i += 1;
            }
            "--crate-inventory" => {
                let value = args.get(i + 1).ok_or_else(|| {
                    err(EX_USAGE, format!("--crate-inventory needs a path\n{USAGE}"))
                })?;
                crate_inventories.push(PathBuf::from(value));
                i += 2;
            }
            "--json" => {
                json = true;
                i += 1;
            }
            flag if flag.starts_with('-') => {
                return Err(err(EX_USAGE, format!("unknown option '{flag}'\n{USAGE}")));
            }
            value => {
                positionals.push(value.to_string());
                i += 1;
            }
        }
    }
    // -- the stack aggregate mode (spec 15 §8c.6, tebako#1476): its own
    //    MECE grammar — the positionals are the per-asset SBOM documents
    if stack {
        let mixed = runtime
            || runtime_exe
            || crypto
            || verify
            || summary
            || layer.is_some()
            || closure.is_some()
            || ecosystem.is_some()
            || crates.is_some()
            || name.is_some()
            || engine.is_some()
            || engine_version.is_some()
            || pqc_profile.is_some()
            || sidecar.is_some()
            || artifact.is_some()
            || no_embedded;
        if mixed {
            return Err(err(
                EX_USAGE,
                format!(
                    "--stack is the tebako stack aggregate mode; it takes no payload/runtime/crypto/verify/summary/layer flags\n{USAGE}"
                ),
            ));
        }
        stack_sbom(&StackOptions {
            triplet,
            version,
            sboms: positionals.into_iter().map(PathBuf::from).collect(),
            crate_inventories,
            out,
            format,
            random_serial,
            json,
        })?;
        return Ok(());
    }
    if !crate_inventories.is_empty() {
        return Err(err(
            EX_USAGE,
            format!("--crate-inventory belongs to --stack\n{USAGE}"),
        ));
    }
    if json {
        return Err(err(
            EX_USAGE,
            format!("--json belongs to --stack and `sbom diff`\n{USAGE}"),
        ));
    }
    let target = match positionals.len() {
        0 => None,
        1 => positionals.pop(),
        _ => {
            return Err(err(
                EX_USAGE,
                format!("tebako sbom takes exactly one target\n{USAGE}"),
            ))
        }
    };
    let Some(target) = target else {
        return Err(err(EX_USAGE, USAGE));
    };
    // -- the mode grammar (spec 15 §8a): the modes are MECE, their
    //    flags never mix, and the exe mode's required identity is
    //    explicit (the exe's bytes carry no recoverable version).
    if runtime && runtime_exe {
        return Err(err(
            EX_USAGE,
            format!("--runtime and --runtime-exe are mutually exclusive\n{USAGE}"),
        ));
    }
    if runtime_exe {
        let mut missing = Vec::new();
        if crates.is_none() {
            missing.push("--crates <crate-inventory.json>");
        }
        if version.is_none() {
            missing.push("--version <ver>");
        }
        if !missing.is_empty() {
            return Err(err(
                EX_USAGE,
                format!(
                    "--runtime-exe requires {} (the exe's bytes carry no recoverable version; the crate set is the build-time capture)\n{USAGE}",
                    missing.join(" and ")
                ),
            ));
        }
    }
    if crates.is_some() && !runtime_exe {
        return Err(err(
            EX_USAGE,
            format!("--crates belongs to --runtime-exe\n{USAGE}"),
        ));
    }
    if (name.is_some() || engine.is_some() || engine_version.is_some()) && !runtime_exe {
        return Err(err(
            EX_USAGE,
            format!("--name/--engine/--engine-version belong to --runtime-exe\n{USAGE}"),
        ));
    }
    if closure.is_some() && (runtime || runtime_exe) {
        return Err(err(
            EX_USAGE,
            format!("--closure belongs to the payload lane\n{USAGE}"),
        ));
    }
    if ecosystem.is_some() && (runtime || runtime_exe) {
        return Err(err(
            EX_USAGE,
            format!("--ecosystem belongs to the payload lane\n{USAGE}"),
        ));
    }
    if pqc_profile.is_some() && !crypto {
        return Err(err(
            EX_USAGE,
            format!("--pqc-profile belongs to --crypto (the CBOM records the profile)\n{USAGE}"),
        ));
    }
    if crypto && format == SbomFormat::Spdx {
        return Err(err(
            EX_USAGE,
            format!(
                "--crypto emits the CycloneDX 1.6 CBOM; --format spdx applies to the SBOM only\n{USAGE}"
            ),
        ));
    }
    if verify {
        if runtime || runtime_exe || crypto {
            return Err(err(
                EX_USAGE,
                format!(
                    "--verify validates a payload image's embedded composite SBOM; it belongs to the payload lane only\n{USAGE}"
                ),
            ));
        }
        let path = PathBuf::from(&target);
        if !path.is_file() {
            return Err(err(
                EX_USAGE,
                format!(
                    "--verify reads the embedded SBOM from a payload image file; '{target}' is not a file\n{USAGE}"
                ),
            ));
        }
        let report = verify_embedded(&path)?;
        eprintln!(
            "sbom: embedded composite of {} verified — subject {}@{} sha256 {}, {} component(s), {} merged source(s), {} group root(s), composition {}",
            path.display(),
            report.subject_name,
            report.subject_version,
            report.subject_sha256,
            report.components,
            report.sources,
            report.roots,
            report.aggregate.as_deref().unwrap_or("unknown")
        );
        if let Some(sidecar_path) = &sidecar {
            let artifact_path = artifact.as_ref().ok_or_else(|| {
                err(
                    EX_USAGE,
                    format!("--sidecar needs --artifact <file> (the pressed artifact whose sha256 the sidecar's subject must be)\n{USAGE}"),
                )
            })?;
            let sidecar_text = std::fs::read_to_string(sidecar_path).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot read {}: {e}", sidecar_path.display()),
                )
            })?;
            let artifact_sha = crate::resolve::sha256_file_hex(artifact_path).ok_or_else(|| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot hash {}", artifact_path.display()),
                )
            })?;
            let embedded = read_embedded_sbom(&path)?.unwrap_or_default();
            let sidecar_report =
                tebako_verify::sbom::validate_sidecar(&sidecar_text, &embedded, &artifact_sha)
                    .map_err(|e| err(e.code, e.message))?;
            eprintln!(
                "sbom: sidecar {} verified — subject sha256 {} (artifact {}), {} component(s), references embedded sha256 {}",
                sidecar_path.display(),
                sidecar_report.subject_sha256,
                artifact_path.display(),
                sidecar_report.components,
                sidecar_report.embedded_sha256
            );
        } else if artifact.is_some() {
            return Err(err(
                EX_USAGE,
                format!("--artifact belongs to --sidecar (the artifact the sidecar's subject digest describes)\n{USAGE}"),
            ));
        }
        return Ok(());
    }
    let env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
    let home = tebako_shim::tebako_home(&env).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot resolve $TEBAKO_HOME: {}", e.message),
        )
    })?;
    if summary || layer.is_some() {
        if runtime || runtime_exe || crypto {
            return Err(err(
                EX_USAGE,
                format!(
                    "--summary/--layer read the embedded composite of a payload image; they belong to the payload lane only\n{USAGE}"
                ),
            ));
        }
        return embedded_view(
            &target,
            &home,
            summary,
            layer.as_deref(),
            out.as_deref(),
            format,
        );
    }
    sbom(
        &SbomOptions {
            target,
            closure,
            ecosystem,
            triplet,
            out,
            random_serial,
            runtime,
            runtime_exe,
            crates,
            name,
            version,
            engine,
            engine_version,
            crypto,
            pqc_profile,
            format,
            prefer_embedded: !no_embedded,
        },
        &home,
    )?;
    Ok(())
}

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_versioned_opens_the_version_at_the_first_digit_segment() {
        let (name, version, qualifier) = split_versioned("activesupport-8.1.4.1").unwrap();
        assert_eq!(
            (name.as_str(), version.as_str(), qualifier),
            ("activesupport", "8.1.4.1", None)
        );
        let (name, version, qualifier) = split_versioned("nokogiri-1.18.9-arm64-darwin").unwrap();
        assert_eq!(
            (name.as_str(), version.as_str(), qualifier.as_deref()),
            ("nokogiri", "1.18.9", Some("arm64-darwin"))
        );
        // A name with dashes and no version segment is the named error.
        assert!(split_versioned("no-version-here").is_err());
        // A leading version segment means an empty name.
        assert!(split_versioned("1.2.3").is_err());
    }

    #[test]
    fn closure_rows_parse_both_spellings_by_hash_shape() {
        let gem_shape =
            "rack-3.1.0 1111111111111111111111111111111111111111111111111111111111111111";
        let sum_shape =
            "2222222222222222222222222222222222222222222222222222222222222222  rake-13.2.1";
        let rows = parse_closure(&format!("# comment\n\n{gem_shape}\n{sum_shape}\n")).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].artifact, "rack-3.1.0");
        assert_eq!(
            rows[0].sha256,
            "1111111111111111111111111111111111111111111111111111111111111111"
        );
        assert_eq!(rows[1].artifact, "rake-13.2.1");
        // Uppercase hex normalizes to lowercase.
        let rows = parse_closure(
            "AA11111111111111111111111111111111111111111111111111111111111111  rack-3.1.0",
        )
        .unwrap();
        assert_eq!(
            rows[0].sha256,
            "aa11111111111111111111111111111111111111111111111111111111111111"
        );
        // A row with no hash-shaped token refuses named.
        assert!(parse_closure("rack-3.1.0 rack-3.1.0").is_err());
        // An empty closure refuses named.
        assert!(parse_closure("# nothing\n").is_err());
    }

    #[test]
    fn pypi_wheel_names_normalize_and_carry_tags_as_qualifiers() {
        let id = parse_artifact(
            "charset_normalizer-3.4.0-cp310-cp310-macosx_11_0_arm64.whl",
            Ecosystem::Pypi,
        )
        .unwrap();
        assert_eq!(id.name, "charset-normalizer");
        assert_eq!(id.version, "3.4.0");
        assert_eq!(
            id.qualifier.as_deref(),
            Some("cp310-cp310-macosx_11_0_arm64")
        );
        assert_eq!(
            purl_of(Ecosystem::Pypi, &id),
            "pkg:pypi/charset-normalizer@3.4.0"
        );
        // The bare form parses too.
        let id = parse_artifact("idna-3.10", Ecosystem::Pypi).unwrap();
        assert_eq!((id.name.as_str(), id.version.as_str()), ("idna", "3.10"));
        // A non-version second segment refuses named.
        assert!(parse_artifact("idna-latest", Ecosystem::Pypi).is_err());
    }

    #[test]
    fn npm_scoped_names_encode_the_scope_marker() {
        let id = parse_artifact("@scope/pkg-1.0.0", Ecosystem::Npm).unwrap();
        assert_eq!(id.name, "@scope/pkg");
        assert_eq!(purl_of(Ecosystem::Npm, &id), "pkg:npm/%40scope/pkg@1.0.0");
    }

    #[test]
    fn gemspecs_parse_name_version_and_licenses() {
        let spec = r#"Gem::Specification.new do |s|
  s.name = "rack"
  s.version = "3.1.0"
  s.licenses = ["MIT", "Apache-2.0"].freeze
end
"#;
        let row = parse_gemspec(spec).unwrap();
        assert_eq!(row.name, "rack");
        assert_eq!(row.version, "3.1.0");
        assert_eq!(
            row.licenses,
            vec!["MIT".to_string(), "Apache-2.0".to_string()]
        );
        // The installed-specification rendering: rubygems freezes each
        // scalar and each array ELEMENT individually.
        let installed = r#"Gem::Specification.new do |s|
  s.name = "rubyzip".freeze
  s.version = "3.4.1".freeze
  s.licenses = ["BSD-2-Clause".freeze]
end
"#;
        let row = parse_gemspec(installed).unwrap();
        assert_eq!(row.name, "rubyzip");
        assert_eq!(row.version, "3.4.1");
        assert_eq!(row.licenses, vec!["BSD-2-Clause".to_string()]);
        // The singular form parses too.
        let row = parse_gemspec("s.name = 'x'\ns.version = '1'\ns.license = 'MIT'\n").unwrap();
        assert_eq!(row.licenses, vec!["MIT".to_string()]);
        // A spec missing the version is no inventory row.
        assert!(parse_gemspec("s.name = 'x'\n").is_none());
    }

    #[test]
    fn string_array_parsing_skips_non_quoted_tokens() {
        assert_eq!(
            parse_string_array("[\"MIT\", 'Apache-2.0']"),
            vec!["MIT".to_string(), "Apache-2.0".to_string()]
        );
        assert!(parse_string_array("[MIT]").is_empty());
    }

    #[test]
    fn ecosystem_decision_prefers_flag_then_engine_then_generic() {
        let payload = PayloadId {
            name: "p".to_string(),
            version: "1".to_string(),
            kind: None,
            language_engine: Some("ruby".to_string()),
            triplet: None,
            signing: None,
            origin: None,
            registry: None,
            image_sha256: "00".repeat(32),
        };
        assert!(matches!(
            decide_ecosystem(Some("cargo"), &payload),
            Ok(Ecosystem::Cargo)
        ));
        assert!(matches!(
            decide_ecosystem(None, &payload),
            Ok(Ecosystem::Gem)
        ));
        let mut python = payload.clone();
        python.language_engine = Some("python".to_string());
        assert!(matches!(
            decide_ecosystem(None, &python),
            Ok(Ecosystem::Pypi)
        ));
        let mut unknown = payload;
        unknown.language_engine = None;
        assert!(matches!(
            decide_ecosystem(None, &unknown),
            Ok(Ecosystem::Generic)
        ));
    }

    fn runtime_manifest() -> String {
        format!(
            "identity:\n  schema_version: 1\n  kind: runtime\n  name: tebako-runtime-ruby\n  version: \"0.0.7\"\n  producer: {{tool: tebako-runtime-ruby, tool_version: \"0.0.7\"}}\n  created: \"2026-11-27T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  provides:\n    engine: ruby\n    version: \"4.0.9\"\n    abi_line: \"4.0\"\n    platform: aarch64-macos\n  built_from:\n    src_sha256: \"{}\"\n    patch_set: test-chain\n  capabilities: {{exec: true, read: true, runtime: true}}\n",
            "0".repeat(64),
            "0".repeat(64),
            "c".repeat(64)
        )
    }

    #[test]
    fn runtime_facts_read_the_declared_interpreter_build() {
        let manifest = tpkg::PayloadManifest::from_yaml(&runtime_manifest()).unwrap();
        let facts = runtime_facts(&manifest).unwrap();
        assert_eq!(facts.engines.len(), 1);
        let engine = &facts.engines[0];
        assert_eq!(
            (
                engine.engine.as_str(),
                engine.version.as_str(),
                engine.abi_line.as_str(),
                engine.platform.as_str()
            ),
            ("ruby", "4.0.9", "4.0", "aarch64-macos")
        );
        assert_eq!(facts.src_sha256.as_deref(), Some("c".repeat(64).as_str()));
        assert_eq!(facts.patch_set.as_deref(), Some("test-chain"));
    }

    #[test]
    fn runtime_facts_refuse_a_non_runtime_kind_named() {
        let app = format!(
            "identity:\n  schema_version: 1\n  kind: app\n  name: probe\n  version: \"1.0.0\"\n  producer: {{tool: probe, tool_version: \"1\"}}\n  created: \"2026-11-27T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  entrypoints:\n    - name: probe\n      path: /bin/probe\n  platforms: universal\n  capabilities: {{exec: true, read: true}}\n",
            "0".repeat(64),
            "0".repeat(64)
        );
        let manifest = tpkg::PayloadManifest::from_yaml(&app).unwrap();
        let error = runtime_facts(&manifest).unwrap_err();
        assert_eq!(error.code, EX_TEBAKO_MANIFEST);
        assert!(error.message.contains("kind: app"));
        assert!(error.message.contains("payload lane"));
    }

    #[test]
    fn mode_grammar_validates_before_any_io() {
        // The modes are mutually exclusive.
        let error = run(&[
            "--runtime".to_string(),
            "--runtime-exe".to_string(),
            "x".to_string(),
        ])
        .unwrap_err();
        assert_eq!(error.code, EX_USAGE);
        assert!(error.message.contains("mutually exclusive"));
        // The exe mode requires the capture AND the version — both
        // named in one refusal (the exe's bytes carry no recoverable
        // version).
        let error = run(&["--runtime-exe".to_string(), "x".to_string()]).unwrap_err();
        assert_eq!(error.code, EX_USAGE);
        assert!(error.message.contains("--crates"));
        assert!(error.message.contains("--version"));
        // --crates without the exe mode.
        let error = run(&[
            "--crates".to_string(),
            "c.json".to_string(),
            "x".to_string(),
        ])
        .unwrap_err();
        assert_eq!(error.code, EX_USAGE);
        assert!(error.message.contains("--runtime-exe"));
        // The payload-lane flags never mix into the runtime modes.
        let error = run(&[
            "--runtime".to_string(),
            "--closure".to_string(),
            "c.txt".to_string(),
            "x".to_string(),
        ])
        .unwrap_err();
        assert_eq!(error.code, EX_USAGE);
        assert!(error.message.contains("payload lane"));
        let error = run(&[
            "--runtime-exe".to_string(),
            "--ecosystem".to_string(),
            "gem".to_string(),
            "--crates".to_string(),
            "c.json".to_string(),
            "--version".to_string(),
            "1".to_string(),
            "x".to_string(),
        ])
        .unwrap_err();
        assert_eq!(error.code, EX_USAGE);
        assert!(error.message.contains("payload lane"));
        // The exe identity flags belong to the exe mode only.
        let error = run(&["--name".to_string(), "n".to_string(), "x".to_string()]).unwrap_err();
        assert_eq!(error.code, EX_USAGE);
    }

    // -----------------------------------------------------------------
    // The composite SBOM round trip (spec 15 §8c, tebako#1475)
    // -----------------------------------------------------------------

    fn payload_tree(tag: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join(format!("src-{tag}"));
        std::fs::create_dir_all(src.join("local")).unwrap();
        std::fs::write(src.join("local").join("hello.txt"), b"hi").unwrap();
        std::fs::create_dir_all(src.join("__tpkg__")).unwrap();
        let zeros = "0".repeat(64);
        let manifest = format!(
            "identity:\n  schema_version: 1\n  kind: app\n  name: probe\n  version: \"1.0.0\"\n  \
             producer: {{tool: tebako-press, tool_version: \"{v}\"}}\n  \
             created: \"2026-01-01T00:00:00Z\"\n  \
             digest: {{tree_hash: sha256:{zeros}, blob_sha256: {zeros}}}\n  \
             signing: {{state: unsigned}}\n  encryption: {{state: none}}\n\
             provides:\n  entrypoints: [{{name: probe, path: /local/hello.txt}}]\n  \
             platforms: universal\n  capabilities: {{exec: true, read: true}}\n",
            v = env!("CARGO_PKG_VERSION")
        );
        std::fs::write(src.join("__tpkg__").join("manifest.yaml"), manifest).unwrap();
        (dir, src)
    }

    fn composite_inputs<'a>(
        image: &'a Path,
        tree_hash: &'a str,
        artifacts: CompositeArtifacts<'a>,
        runtime_sboms: &'a [PathBuf],
    ) -> CompositeInputs<'a> {
        CompositeInputs {
            image,
            name: "probe",
            version: "1.0.0",
            tree_hash,
            embedded: true,
            artifacts,
            runtime_sboms,
            stack_sboms: &[],
            tebako_home: Path::new("."),
        }
    }

    fn no_artifacts() -> CompositeArtifacts<'static> {
        CompositeArtifacts {
            runtime_exe: None,
            runtime_image: None,
            bootstrap: None,
            runtime_version: "2.8.114",
            tebako_version: "2.8.114",
        }
    }

    #[test]
    fn the_embedded_composite_round_trips_reads_back_and_verifies() {
        let (_dir, src) = payload_tree("roundtrip");
        let image = _dir.path().join("probe.tfs");
        let excludes = Default::default();
        crate::image::build_image(
            &image,
            &src,
            crate::options::PressImageFormat::Limnifs,
            &excludes,
        )
        .unwrap();
        // the stamped tree hash of the payload
        let manifest = crate::image_manifest::read_embedded_manifest(&image)
            .unwrap()
            .unwrap();
        let parsed_manifest = tpkg::PayloadManifest::from_yaml(&manifest).unwrap();
        let tree_hash = parsed_manifest
            .identity
            .digest
            .tree_hash
            .strip_prefix("sha256:")
            .unwrap()
            .to_string();

        // compose → embed → re-image (the press flow)
        let composite =
            compose_sbom(&composite_inputs(&image, &tree_hash, no_artifacts(), &[])).unwrap();
        std::fs::write(src.join("__tpkg__").join("sbom.cdx.json"), &composite).unwrap();
        let mut patched = parsed_manifest.clone();
        patched.identity.sbom = Some(tpkg::Sbom {
            r#ref: tebako_sbom::compose::EMBED_PATH.to_string(),
            sha256: Some(sha256_hex(composite.as_bytes())),
        });
        std::fs::write(
            src.join("__tpkg__").join("manifest.yaml"),
            patched.to_yaml().unwrap(),
        )
        .unwrap();
        crate::image::build_image(
            &image,
            &src,
            crate::options::PressImageFormat::Limnifs,
            &excludes,
        )
        .unwrap();

        // the tree hash is a fixed point: the embed did not move it
        let reembedded = crate::image_manifest::read_embedded_manifest(&image)
            .unwrap()
            .unwrap();
        let reembedded = tpkg::PayloadManifest::from_yaml(&reembedded).unwrap();
        assert_eq!(
            reembedded.identity.digest.tree_hash,
            format!("sha256:{tree_hash}")
        );

        // 1. the verb reads the embedded composite verbatim
        let out = _dir.path().join("read.cdx.json");
        let env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
        let home = tebako_shim::tebako_home(&env).unwrap_or_else(|_| PathBuf::from("."));
        sbom(
            &SbomOptions {
                target: image.display().to_string(),
                closure: None,
                ecosystem: None,
                triplet: None,
                out: Some(out.clone()),
                random_serial: false,
                runtime: false,
                runtime_exe: false,
                crates: None,
                name: None,
                version: None,
                engine: None,
                engine_version: None,
                crypto: false,
                pqc_profile: None,
                format: SbomFormat::CycloneDx,
                prefer_embedded: true,
            },
            &home,
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), composite);

        // 2. --format spdx re-renders the embedded composite through the
        //    one emitter (spec 53 §3)
        let spdx_out = _dir.path().join("read.spdx.json");
        let parsed = tebako_sbom::compose::parse_cyclonedx(&composite, "embedded").unwrap();
        let spdx = parsed
            .into_document(("tebako".to_string(), env!("CARGO_PKG_VERSION").to_string()))
            .emit_spdx()
            .unwrap();
        std::fs::write(&spdx_out, &spdx).unwrap();
        let spdx = std::fs::read_to_string(&spdx_out).unwrap();
        assert!(spdx.contains("software_Sbom"));
        assert!(spdx.contains("\"name\": \"probe\""));

        // 3. --verify validates the embedded composite against the image
        let report = verify_embedded(&image).unwrap();
        assert_eq!(report.subject_name, "probe");
        assert_eq!(report.subject_sha256, tree_hash);
        assert_eq!(report.sources, 1);
        assert_eq!(report.roots, 1);
        // the composite's dependency edge names the payload group root
        let doc = tebako_json::parse(&composite).unwrap();
        let deps = doc.find("dependencies").unwrap();
        let text = tebako_json::to_string(deps);
        assert!(
            text.contains("pkg:generic/probe@1.0.0?tebako_group=payload"),
            "{text}"
        );
    }

    #[test]
    fn a_tampered_payload_fails_the_embedded_verification_by_name() {
        let (_dir, src) = payload_tree("tamper");
        let image = _dir.path().join("probe.tfs");
        let excludes = Default::default();
        crate::image::build_image(
            &image,
            &src,
            crate::options::PressImageFormat::Limnifs,
            &excludes,
        )
        .unwrap();
        let manifest = crate::image_manifest::read_embedded_manifest(&image)
            .unwrap()
            .unwrap();
        let parsed_manifest = tpkg::PayloadManifest::from_yaml(&manifest).unwrap();
        let tree_hash = parsed_manifest
            .identity
            .digest
            .tree_hash
            .strip_prefix("sha256:")
            .unwrap()
            .to_string();
        let composite =
            compose_sbom(&composite_inputs(&image, &tree_hash, no_artifacts(), &[])).unwrap();
        std::fs::write(src.join("__tpkg__").join("sbom.cdx.json"), &composite).unwrap();
        let mut patched = parsed_manifest;
        patched.identity.sbom = Some(tpkg::Sbom {
            r#ref: tebako_sbom::compose::EMBED_PATH.to_string(),
            sha256: Some(sha256_hex(composite.as_bytes())),
        });
        std::fs::write(
            src.join("__tpkg__").join("manifest.yaml"),
            patched.to_yaml().unwrap(),
        )
        .unwrap();
        crate::image::build_image(
            &image,
            &src,
            crate::options::PressImageFormat::Limnifs,
            &excludes,
        )
        .unwrap();
        verify_embedded(&image).unwrap();

        // the payload content changes under the embedded SBOM: the image's
        // merkle root moves, the SBOM's subject digest no longer matches
        std::fs::write(src.join("local").join("hello.txt"), b"tampered").unwrap();
        crate::image::build_image(
            &image,
            &src,
            crate::options::PressImageFormat::Limnifs,
            &excludes,
        )
        .unwrap();
        let err = verify_embedded(&image).unwrap_err();
        assert_eq!(err.code, 83, "{}", err.message);
        assert!(
            err.message.contains("does not describe itself") || err.message.contains("tree hash"),
            "{}",
            err.message
        );

        // the manifest's sbom.ref is dropped: the embed is unreferenced
        let manifest_now = crate::image_manifest::read_embedded_manifest(&image)
            .unwrap()
            .unwrap();
        let mut unref = tpkg::PayloadManifest::from_yaml(&manifest_now).unwrap();
        unref.identity.sbom = None;
        std::fs::write(
            src.join("__tpkg__").join("manifest.yaml"),
            unref.to_yaml().unwrap(),
        )
        .unwrap();
        crate::image::build_image(
            &image,
            &src,
            crate::options::PressImageFormat::Limnifs,
            &excludes,
        )
        .unwrap();
        let err = verify_embedded(&image).unwrap_err();
        assert!(err.message.contains("identity.sbom.ref"), "{}", err.message);
    }

    #[test]
    fn a_supplied_runtime_sbom_with_a_wrong_subject_digest_is_refused_by_name() {
        let dir = tempfile::tempdir().unwrap();
        // a stand-in runtime exe and a supplied SBOM describing it
        let exe = dir
            .path()
            .join("tebako-runtime-2.8.114-ruby-4.0.9-macos-arm64");
        std::fs::write(&exe, b"interpreter bytes").unwrap();
        let exe_sha = crate::resolve::sha256_file_hex(&exe).unwrap();
        let (_tree_dir, src) = payload_tree("runtime");
        let image = dir.path().join("probe.tfs");
        crate::image::build_image(
            &image,
            &src,
            crate::options::PressImageFormat::Limnifs,
            &Default::default(),
        )
        .unwrap();
        let manifest = crate::image_manifest::read_embedded_manifest(&image)
            .unwrap()
            .unwrap();
        let tree_hash = tpkg::PayloadManifest::from_yaml(&manifest)
            .unwrap()
            .identity
            .digest
            .tree_hash
            .strip_prefix("sha256:")
            .unwrap()
            .to_string();

        let emit_runtime_doc = |digest: &str| -> String {
            let mut subject = Component::new(
                ComponentType::Application,
                "tebako-runtime-2.8.114-ruby-4.0.9-macos-arm64",
                "2.8.114",
                "pkg:generic/tebako-runtime-ruby@2.8.114",
            );
            subject.sha256 = Some(digest.to_string());
            Document {
                metadata_component: subject,
                metadata_properties: vec![(
                    "tebako:closure:complete".to_string(),
                    "true".to_string(),
                )],
                tool: ("tebako".to_string(), "2.8.114".to_string()),
                components: Vec::new(),
                graph: DependencyGraph::Flat,
                annotations: Vec::new(),
                compositions: Vec::new(),
                serial_mode: SerialMode::ContentDerived,
                epoch_override: Some(1_700_000_000),
            }
            .emit()
            .unwrap()
        };

        // 1. the right digest: the runtime exe merges as a source, with a
        //    group root and an edge from the subject
        let good = dir.path().join("runtime-exe.cdx.json");
        std::fs::write(&good, emit_runtime_doc(&exe_sha)).unwrap();
        let artifacts = CompositeArtifacts {
            runtime_exe: Some(&exe),
            runtime_image: None,
            bootstrap: None,
            runtime_version: "2.8.114",
            tebako_version: "2.8.114",
        };
        let composite = compose_sbom(&composite_inputs(
            &image,
            &tree_hash,
            artifacts,
            std::slice::from_ref(&good),
        ))
        .unwrap();
        let doc = tebako_json::parse(&composite).unwrap();
        let deps = tebako_json::to_string(doc.find("dependencies").unwrap());
        assert!(
            deps.contains("pkg:generic/tebako-runtime-ruby@2.8.114"),
            "{deps}"
        );
        assert!(composite.contains("runtime-exe:runtime-exe:sha256:"));

        // 2. a wrong digest: the named refusal (exit 70)
        let bad = dir.path().join("runtime-exe-wrong.cdx.json");
        std::fs::write(&bad, emit_runtime_doc(&"ff".repeat(32))).unwrap();
        let err = compose_sbom(&composite_inputs(
            &image,
            &tree_hash,
            artifacts,
            std::slice::from_ref(&bad),
        ))
        .unwrap_err();
        assert_eq!(err.code, 70);
        assert!(
            err.message.contains("runtime-exe") && err.message.contains(&exe_sha),
            "{}",
            err.message
        );

        // 3. a document describing neither the exe nor its env image: named
        let stranger = dir.path().join("stranger.cdx.json");
        let mut other = Component::new(
            ComponentType::Application,
            "some-other-tool",
            "1.0.0",
            "pkg:generic/some-other-tool@1.0.0",
        );
        other.sha256 = Some("aa".repeat(32));
        let text = Document {
            metadata_component: other,
            metadata_properties: Vec::new(),
            tool: ("tebako".to_string(), "2.8.114".to_string()),
            components: Vec::new(),
            graph: DependencyGraph::Flat,
            annotations: Vec::new(),
            compositions: Vec::new(),
            serial_mode: SerialMode::ContentDerived,
            epoch_override: Some(1_700_000_000),
        }
        .emit()
        .unwrap();
        std::fs::write(&stranger, text).unwrap();
        let err = compose_sbom(&composite_inputs(
            &image,
            &tree_hash,
            artifacts,
            std::slice::from_ref(&stranger),
        ))
        .unwrap_err();
        assert_eq!(err.code, 65);
        assert!(err.message.contains("some-other-tool"), "{}", err.message);
    }

    // -----------------------------------------------------------------
    // The end-user view: --summary and --layer (spec 15 §8c)
    // -----------------------------------------------------------------

    fn layer_fixture() -> Document {
        use tebako_sbom::compose::{compose_at, SourceBom, SourceRole, Subject};
        use tebako_sbom::{DependencyGraph, SerialMode};
        let source = |name: &str,
                      version: &str,
                      purl: &str,
                      sha: &str,
                      dep: Option<(&str, &str, &str, &str)>| {
            let mut root = Component::new(ComponentType::Application, name, version, purl);
            root.sha256 = Some(sha.to_string());
            let mut components = Vec::new();
            if let Some((dn, dv, dp, dsha)) = dep {
                let mut c = Component::new(ComponentType::Library, dn, dv, dp);
                c.sha256 = Some(dsha.to_string());
                components.push(c);
            }
            let mut doc = Document {
                metadata_component: root,
                metadata_properties: vec![(
                    "tebako:closure:complete".to_string(),
                    "true".to_string(),
                )],
                tool: ("tebako".to_string(), "2.8.114".to_string()),
                components,
                graph: DependencyGraph::Flat,
                annotations: Vec::new(),
                compositions: Vec::new(),
                serial_mode: SerialMode::ContentDerived,
                epoch_override: Some(1_700_000_000),
            };
            doc.epoch_override = Some(1_700_000_000);
            doc.emit().unwrap()
        };
        let sources = vec![
            SourceBom {
                role: SourceRole::Payload,
                label: "payload".to_string(),
                text: source(
                    "probe",
                    "1.2.3",
                    "pkg:generic/probe@1.2.3",
                    &"aa".repeat(32),
                    Some(("rack", "3.1.0", "pkg:gem/rack@3.1.0", &"11".repeat(32))),
                ),
                expected_subject_digest: None,
            },
            SourceBom {
                role: SourceRole::RuntimeExe,
                label: "runtime-exe".to_string(),
                text: source(
                    "tebako-runtime-2.8.114-ruby-4.0.9-macos-arm64",
                    "2.8.114",
                    "pkg:generic/tebako-runtime-ruby@2.8.114",
                    &"bb".repeat(32),
                    Some(("ureq", "3.0.0", "pkg:cargo/ureq@3.0.0", &"33".repeat(32))),
                ),
                expected_subject_digest: Some("bb".repeat(32)),
            },
            SourceBom {
                role: SourceRole::RuntimeImage,
                label: "runtime-image".to_string(),
                text: source(
                    "tebako-runtime-ruby",
                    "0.0.7",
                    "pkg:generic/tebako-runtime-ruby@0.0.7",
                    &"cc".repeat(32),
                    Some(("json", "2.7.2", "pkg:gem/json@2.7.2", &"44".repeat(32))),
                ),
                expected_subject_digest: Some("cc".repeat(32)),
            },
            SourceBom {
                role: SourceRole::Stack,
                label: "bootstrap".to_string(),
                text: source(
                    "tebako-bootstrap",
                    "2.8.114",
                    "pkg:generic/tebako-bootstrap@2.8.114",
                    &"dd".repeat(32),
                    None,
                ),
                expected_subject_digest: Some("dd".repeat(32)),
            },
        ];
        let subject = Subject::with_tree_hash(
            "probe",
            "1.2.3",
            "pkg:generic/probe@1.2.3",
            &"99".repeat(32),
        );
        compose_at(&subject, &sources, Some(1_700_000_000)).unwrap()
    }

    #[test]
    fn the_summary_line_is_computed_from_the_document() {
        let document = layer_fixture();
        let line = summary_line(&document);
        // payload: root + rack = 2 (closure 1); runtime: exe root+ureq + image root+json = 4
        // (exe 2, image 2); stack: bootstrap root = 1; total 7; every source complete
        assert!(line.starts_with("probe 1.2.3 — "), "{line}");
        assert!(line.contains("payload 2 (closure 1)"), "{line}");
        assert!(
            line.contains("runtime tebako-runtime-ruby 4 (exe 2, image 2)"),
            "{line}"
        );
        assert!(line.contains("stack 2.8.114 1"), "{line}");
        assert!(line.contains("total 7"), "{line}");
        assert!(line.ends_with("composition complete"), "{line}");
        // a degraded payload changes the computed counts and the aggregate
        let mut degraded = document.clone();
        degraded.compositions.clear();
        degraded.compositions.push(tebako_sbom::Composition {
            bom_ref: None,
            aggregate: tebako_sbom::Aggregate::IncompleteThirdPartyOnly,
            assemblies: Vec::new(),
        });
        let line = summary_line(&degraded);
        assert!(
            line.ends_with("composition incomplete_third_party_only"),
            "{line}"
        );
    }

    #[test]
    fn the_layer_filter_keeps_only_the_layers_components_and_edges() {
        let document = layer_fixture();
        let runtime = layer_view(&document, "runtime");
        assert_eq!(runtime.components.len(), 4);
        for component in &runtime.components {
            let layer = component
                .properties
                .iter()
                .find(|(k, _)| k == tebako_sbom::compose::LAYER_PROPERTY)
                .map(|(_, v)| v.as_str());
            assert_eq!(layer, Some("runtime"));
        }
        assert!(runtime
            .metadata_properties
            .iter()
            .any(|(k, v)| k == "tebako:sbom:layer-filter" && v == "runtime"));
        // the subject's edge names only the runtime group roots
        let json = runtime.emit().unwrap();
        let doc = tebako_json::parse(&json).unwrap();
        let deps = tebako_json::to_string(doc.find("dependencies").unwrap());
        assert!(
            deps.contains("pkg:generic/tebako-runtime-ruby@2.8.114"),
            "{deps}"
        );
        assert!(
            deps.contains("pkg:generic/tebako-runtime-ruby@0.0.7"),
            "{deps}"
        );
        assert!(!deps.contains("pkg:gem/rack@3.1.0"), "{deps}");
        assert!(
            !deps.contains("pkg:generic/tebako-bootstrap@2.8.114"),
            "{deps}"
        );
        // the SPDX twin renders for the filtered layer too
        let spdx = runtime.emit_spdx().unwrap();
        assert!(spdx.contains("software_Sbom"));
        assert!(!spdx.contains("bootstrap"));
        // the payload and stack layers
        assert_eq!(layer_view(&document, "payload").components.len(), 2);
        assert_eq!(layer_view(&document, "stack").components.len(), 1);
    }
}
