//! `tebako oci …` — the OCI verbs (spec 38).
//!
//! - `attachments <tfs+oci://…>` (§3/§13): list — and optionally collect
//!   — the additive SBOM/provenance/VEX attachment mirrors of a published
//!   payload or runtime manifest digest.
//! - `export <tfs+oci://…|artifact|layout>… --layout <dir>` (§14, the
//!   air-gap carrier): write a standards-conformant OCI Image Layout
//!   (`oci-layout`, `index.json`, `blobs/sha256/…`) carrying the §3
//!   artifacts verbatim, a deterministic `tar.gz` when `--archive` is
//!   given, and the layout manifest sidecar (`tebako-layout.yaml`,
//!   signed `.asc` + `.pqc.asc` when `--sign`). A registry source pulls
//!   the artifact and its signature / blksum / attachment siblings; a
//!   local artifact is rendered into its §3 manifest; an existing layout
//!   is copied verbatim — no network is touched for the latter two.
//! - `import --layout <dir|archive>` (§14.5): verify the layout fail
//!   closed (digests, shapes, subject links — before the first PUT), then
//!   push every entry verbatim into a registry (`--to`) or materialize a
//!   store-shaped directory (`--offline-store`, a TEBAKO_HOME tree).
//! - `verify --layout <dir|archive>` (§14.4): strictly offline digest +
//!   signature verification — the layout manifest sidecar, every blob's
//!   digest, every manifest's shape, and the signature artifacts' arms.
//!
//! No shell-outs (no ORAS dependency); `--json` documents carry the
//! `oci_layout_schema: 1` key.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tebako_oci::layout::{self, LayoutEntry, LayoutError};
use tebako_oci::ShapeExpectation;
use tebako_resolve::{Annotations, ArtifactClass, Reference};

use crate::error::TebakoError;

const EX_USAGE: i32 = 64;
const EX_TEBAKO_MANIFEST: i32 = 65;
const EX_TEBAKO_UNAVAILABLE: i32 = 69;
const EX_TEBAKO_SHA: i32 = 70;
const EX_TEBAKO_SIGNATURE: i32 = 71;
const EX_TEBAKO_TRUST: i32 = 72;
const EX_TEBAKO_IO: i32 = 74;

/// The versioned `--json` document key of the air-gap verbs.
pub const OCI_LAYOUT_SCHEMA: u32 = 1;
/// The layout manifest sidecar's file name (the OCI image-layout spec
/// lets a layout carry additional files; this one is tebako's).
const SIDECAR_FILE: &str = "tebako-layout.yaml";
/// The layout manifest sidecar's `kind:` spelling.
const SIDECAR_KIND: &str = "tebako-oci-layout-manifest";
/// The layout manifest sidecar's schema MAJOR.
const SIDECAR_SCHEMA: u32 = 1;

const USAGE_EXPORT: &str = "usage: tebako oci export <tfs+oci://<host>/<repo>[:tag|@digest] | <artifact> | <layout-dir|archive>>... \
--layout <dir> [--archive <file.tar.gz>] [--tag <tag>] [--class payload|runtime-bundle|registry|signature|blksum|sbom|provenance|vex] \
[--triplet <triplet>] [--subject-sha256 <hex>] [--keyid <keyid>] [--shard <file>] \
[--sign [--key <keyid> | --key-file <path>] [--pqc-key <keyid> | --pqc-key-file <path>]] \
[--referrers] [--json]";
const USAGE_IMPORT: &str = "usage: tebako oci import --layout <dir|archive> \
(--to tfs+oci://<host>/<repo> | --offline-store <dir>) [--json]\n\
       tebako oci import --image <oci-layout dir|archive|tfs+oci://ref> --out <slice.tfs> [--name <n>] [--version <v>] [--entry <in-image path>] [--json]\n\
       tebako oci import --from-pyinstaller <one-file executable> --out <slice.tfs> [--name <n>] [--version <v>] [--json]\n\
       tebako oci import --from-appimage <file> --out <slice.tfs> [--json]";
const USAGE_VERIFY: &str =
    "usage: tebako oci verify --layout <dir|archive> [--require-signed] [--json]";
const USAGE_ATTACHMENTS: &str =
    "usage: tebako oci attachments <tfs+oci://<host>/<repo>[:tag|@digest]> [--out <dir>] [--json]";

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message.into(), code)
}

/// Map a layout failure to the CLI exit-code table (spec 06 §4 / spec 38
/// §9/§14.4): malformed/unknown-media-type are the manifest class (65),
/// missing blob / artifact shape the unavailable class (69), a digest
/// mismatch the integrity class (70).
pub(crate) fn map_layout(e: LayoutError) -> TebakoError {
    let code = match &e {
        LayoutError::Malformed { .. } | LayoutError::UnknownMediaType { .. } => EX_TEBAKO_MANIFEST,
        LayoutError::BlobMissing { .. } | LayoutError::ArtifactMalformed { .. } => {
            EX_TEBAKO_UNAVAILABLE
        }
        LayoutError::DigestMismatch { .. } => EX_TEBAKO_SHA,
    };
    TebakoError::new(e.to_string(), code)
}

fn home_dir() -> Result<PathBuf, TebakoError> {
    let env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
    tebako_shim::tebako_home(&env).map_err(|e| TebakoError::new(e.message, i32::from(e.code)))
}

pub fn run(args: &[String]) -> Result<(), TebakoError> {
    match args.first().map(|a| a.as_str()) {
        Some("attachments") => run_attachments(&args[1..]),
        Some("export") => run_export(&args[1..]),
        Some("import") => run_import(&args[1..]),
        Some("verify") => run_verify(&args[1..]),
        Some(other) => Err(err(
            EX_USAGE,
            format!(
                "unknown oci subcommand '{other}' (expected attachments, export, import, verify)\n{USAGE_ATTACHMENTS}\n{USAGE_EXPORT}\n{USAGE_IMPORT}\n{USAGE_VERIFY}"
            ),
        )),
        None => Err(err(
            EX_USAGE,
            format!(
                "{USAGE_ATTACHMENTS}\n{USAGE_EXPORT}\n{USAGE_IMPORT}\n{USAGE_VERIFY}"
            ),
        )),
    }
}

// ---------------------------------------------------------------------
// shared helpers
// ---------------------------------------------------------------------

/// The class spelling used in the sidecar / JSON documents.
fn class_name(class: ArtifactClass) -> &'static str {
    match class {
        ArtifactClass::Payload => "payload",
        ArtifactClass::RuntimeBundle => "runtime-bundle",
        ArtifactClass::RegistryIndex => "registry",
        ArtifactClass::Signature => "signature",
        ArtifactClass::Blksum => "blksum",
        ArtifactClass::Sbom => "sbom",
        ArtifactClass::Provenance => "provenance",
        ArtifactClass::Vex => "vex",
    }
}

fn class_from_name(name: &str) -> Option<ArtifactClass> {
    Some(match name {
        "payload" => ArtifactClass::Payload,
        "runtime-bundle" => ArtifactClass::RuntimeBundle,
        "registry" => ArtifactClass::RegistryIndex,
        "signature" => ArtifactClass::Signature,
        "blksum" => ArtifactClass::Blksum,
        "sbom" => ArtifactClass::Sbom,
        "provenance" => ArtifactClass::Provenance,
        "vex" => ArtifactClass::Vex,
        _ => return None,
    })
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn jstr(v: &str) -> tebako_json::Value {
    tebako_json::Value::String(v.to_string())
}

fn jnum(n: impl ToString) -> tebako_json::Value {
    tebako_json::Value::Number(n.to_string())
}

fn jopt(v: Option<&str>) -> tebako_json::Value {
    v.map(jstr).unwrap_or(tebako_json::Value::Null)
}

fn jobj(items: Vec<(&str, tebako_json::Value)>) -> tebako_json::Value {
    tebako_json::Value::Object(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// Materialize a layout given its path: a directory is the layout itself;
/// an archive (plain `.tar` or gzip-wrapped `.tar.gz` — sniffed by its
/// magic bytes, never by its name) is extracted in-process (omnizip gzip
/// + tar, no shell-outs) into a temp dir, then the layout root is located.
pub(crate) fn materialize_layout(
    path: &Path,
) -> Result<(PathBuf, Option<tempfile::TempDir>), TebakoError> {
    if path.is_dir() {
        return Ok((path.to_path_buf(), None));
    }
    if !path.is_file() {
        return Err(err(
            EX_TEBAKO_IO,
            format!(
                "{} does not exist — name an OCI image layout directory or a layout archive (.tar|.tar.gz)",
                path.display()
            ),
        ));
    }
    let temp = tempfile::Builder::new()
        .prefix("tebako-oci-layout-")
        .tempdir()
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot create a temp dir: {e}")))?;
    extract_layout_archive(path, temp.path())?;
    let root = locate_layout_root(temp.path())?;
    Ok((root, Some(temp)))
}

fn extract_layout_archive(archive: &Path, dest: &Path) -> Result<(), TebakoError> {
    use std::io::{Read as _, Seek as _, SeekFrom};
    let mut file = std::fs::File::open(archive).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot open {}: {e}", archive.display()),
        )
    })?;
    // Sniff the gzip magic (0x1f 0x8b): a gzipped tar rides omnizip's
    // reader, a plain tar the file itself.
    let mut magic = [0u8; 2];
    let gzipped = file.read(&mut magic).map(|n| n == 2).unwrap_or(false) && magic == [0x1f, 0x8b];
    file.seek(SeekFrom::Start(0)).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot rewind {}: {e}", archive.display()),
        )
    })?;
    let reader: Box<dyn std::io::Read> = if gzipped {
        Box::new(omnizip::archive_core::formats::gzip::gzip_reader(file))
    } else {
        Box::new(file)
    };
    let mut tar = tar::Archive::new(reader);
    let entries = tar.entries().map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "OciLayoutMalformed: cannot read the layout archive {}: {e}",
                archive.display()
            ),
        )
    })?;
    for entry in entries {
        let mut entry = entry.map_err(|e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "OciLayoutMalformed: cannot read the layout archive {}: {e}",
                    archive.display()
                ),
            )
        })?;
        let entry_type = entry.header().entry_type();
        if !(entry_type.is_file() || entry_type.is_dir()) {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "OciLayoutMalformed: {}: an archive entry is not a regular file or directory",
                    archive.display()
                ),
            ));
        }
        let unpacked = entry.unpack_in(dest).map_err(|e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "OciLayoutMalformed: cannot extract {}: {e}",
                    archive.display()
                ),
            )
        })?;
        if !unpacked {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "OciLayoutMalformed: {}: an archive entry escapes the layout root",
                    archive.display()
                ),
            ));
        }
    }
    Ok(())
}

fn locate_layout_root(dir: &Path) -> Result<PathBuf, TebakoError> {
    if dir.join(layout::LAYOUT_FILE).is_file() && dir.join(layout::INDEX_FILE).is_file() {
        return Ok(dir.to_path_buf());
    }
    let entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display())))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display())))?;
    let mut candidates = Vec::new();
    for entry in entries {
        let path = entry.path();
        if path.is_dir()
            && path.join(layout::LAYOUT_FILE).is_file()
            && path.join(layout::INDEX_FILE).is_file()
        {
            candidates.push(path);
        }
    }
    match candidates.len() {
        1 => Ok(candidates.remove(0)),
        _ => Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "OciLayoutMalformed: {} does not contain an OCI image layout (no oci-layout + index.json at the root or inside a single top-level directory)",
                dir.display()
            ),
        )),
    }
}

fn source_date_epoch() -> u64 {
    std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

fn collect_pack_entries(
    dir: &Path,
    base: &str,
    out: &mut Vec<(String, PathBuf, bool)>,
) -> Result<(), TebakoError> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display())))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display())))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = format!("{base}/{name}");
        let file_type = entry
            .file_type()
            .map_err(|e| err(EX_TEBAKO_IO, format!("cannot stat {}: {e}", path.display())))?;
        if file_type.is_dir() {
            out.push((rel.clone(), path.clone(), true));
            collect_pack_entries(&path, &rel, out)?;
        } else if file_type.is_file() {
            out.push((rel, path, false));
        } else {
            return Err(err(
                EX_TEBAKO_IO,
                format!(
                    "cannot pack {}: only regular files and directories are allowed",
                    path.display()
                ),
            ));
        }
    }
    Ok(())
}

/// Pack the layout directory into a deterministic `tar.gz` (sorted
/// entries, mtime = SOURCE_DATE_EPOCH or 0, uid/gid 0, fixed modes, gzip
/// mtime 0 — two packs of unchanged bytes are byte-identical).
fn pack_layout_deterministic(dir: &Path, archive: &Path) -> Result<(), TebakoError> {
    if let Some(parent) = archive.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot create {}: {e}", parent.display()),
                )
            })?;
        }
    }
    let file = std::fs::File::create(archive).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", archive.display()),
        )
    })?;
    let enc = omnizip::archive_core::formats::gzip::GzipWriter::new(
        file,
        &omnizip::archive_core::formats::gzip::GzipOptions::default(),
    );
    let mut builder = tar::Builder::new(enc);
    let base = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "oci-layout".to_string());
    let mut entries: Vec<(String, PathBuf, bool)> = vec![(base.clone(), dir.to_path_buf(), true)];
    collect_pack_entries(dir, &base, &mut entries)?;
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let epoch = source_date_epoch();
    for (name, path, is_dir) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_mtime(epoch);
        header.set_uid(0);
        header.set_gid(0);
        if is_dir {
            header.set_entry_type(tar::EntryType::Directory);
            header.set_size(0);
            header.set_mode(0o755);
            let dir_name = format!("{name}/");
            builder
                .append_data(&mut header, &dir_name, std::io::empty())
                .map_err(|e| err(EX_TEBAKO_IO, format!("cannot pack {dir_name}: {e}")))?;
        } else {
            let bytes = std::fs::read(&path)
                .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read {}: {e}", path.display())))?;
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            builder
                .append_data(&mut header, &name, bytes.as_slice())
                .map_err(|e| err(EX_TEBAKO_IO, format!("cannot pack {name}: {e}")))?;
        }
    }
    let enc = builder.into_inner().map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot finish {}: {e}", archive.display()),
        )
    })?;
    enc.finish().map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot finish {}: {e}", archive.display()),
        )
    })?;
    Ok(())
}

// ---------------------------------------------------------------------
// the layout manifest sidecar (tebako-layout.yaml)
// ---------------------------------------------------------------------

/// The layout manifest sidecar's document (spec 38 §14.3): the signed
/// enumeration of the layout's entries — every tag, its class, the
/// §3 media types and the manifest/layer digest pairs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LayoutManifest {
    schema_version: u32,
    kind: String,
    layout_version: String,
    artifacts: Vec<LayoutManifestArtifact>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LayoutManifestArtifact {
    tag: String,
    class: String,
    title: String,
    artifact_type: String,
    manifest: String,
    manifest_size: u64,
    layer: String,
    layer_size: u64,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    subject: Option<String>,
}

fn manifest_of_entry(entry: &LayoutEntry) -> LayoutManifestArtifact {
    LayoutManifestArtifact {
        tag: entry.tag.clone(),
        class: class_name(entry.class).to_string(),
        title: entry.annotations.title.clone().unwrap_or_default(),
        artifact_type: entry.class.artifact_type().to_string(),
        manifest: format!("sha256:{}", entry.manifest_digest),
        manifest_size: entry.manifest_size,
        layer: entry.layer.digest.clone(),
        layer_size: entry.layer.size,
        subject: entry.subject.as_ref().map(|s| s.digest.clone()),
    }
}

fn render_sidecar(entries: &[LayoutEntry]) -> Result<String, TebakoError> {
    let mut artifacts: Vec<LayoutManifestArtifact> =
        entries.iter().map(manifest_of_entry).collect();
    artifacts.sort_by(|a, b| a.tag.cmp(&b.tag));
    let doc = LayoutManifest {
        schema_version: SIDECAR_SCHEMA,
        kind: SIDECAR_KIND.to_string(),
        layout_version: layout::LAYOUT_VERSION.to_string(),
        artifacts,
    };
    let mut text = serde_norway::to_string(&doc)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot render {SIDECAR_FILE}: {e}")))?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

fn parse_sidecar(bytes: &[u8], path: &Path) -> Result<LayoutManifest, TebakoError> {
    let text = std::str::from_utf8(bytes).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("OciLayoutMalformed: {}: not UTF-8: {e}", path.display()),
        )
    })?;
    let doc: LayoutManifest = serde_norway::from_str(text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "OciLayoutMalformed: {} is not a tebako layout manifest: {e}",
                path.display()
            ),
        )
    })?;
    if doc.schema_version != SIDECAR_SCHEMA {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "OciLayoutMalformed: {} declares schema_version {} — this toolchain speaks {SIDECAR_SCHEMA} (upgrade tebako)",
                path.display(),
                doc.schema_version
            ),
        ));
    }
    if doc.kind != SIDECAR_KIND {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "OciLayoutMalformed: {} declares kind '{}' — expected {SIDECAR_KIND}",
                path.display(),
                doc.kind
            ),
        ));
    }
    Ok(doc)
}

/// The signer key(s) that signed the sidecar: the classical arm's keyid
/// and the optional PQC arm's keyid.
struct SidecarSigner {
    classical: Option<String>,
    pqc: Option<String>,
}

fn verify_signature_arm(
    keyring: &[u8],
    data: &[u8],
    sig: &[u8],
    class_prefix: &str,
    what: &str,
    arm: &str,
) -> Result<String, TebakoError> {
    let class = format!("{class_prefix}SignatureInvalid");
    let outcome = tebako_signer::verify_detached_full(keyring, data, sig).map_err(|e| {
        err(
            EX_TEBAKO_SIGNATURE,
            format!("{class}: {what}: the {arm} signature cannot be verified: {e}"),
        )
    })?;
    match outcome {
        tebako_signer::VerifyOutcome::Trusted(keyid) => Ok(keyid),
        tebako_signer::VerifyOutcome::Untrusted(keyid) => Err(err(
            EX_TEBAKO_TRUST,
            format!(
                "{}SignerUntrusted: {what}: the {arm} signature is from {keyid}, which is not in the trust store — import the signer's public key (`tebako keys import`) or remove the layout",
                class_prefix
            ),
        )),
        tebako_signer::VerifyOutcome::Invalid(keyid) => {
            let issuer = keyid.map_or_else(String::new, |k| format!(" (issuer {k})"));
            Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "{class}: {what}: the {arm} signature does not validate{issuer} — the bytes were tampered or the signature is forged"
                ),
            ))
        }
    }
}

/// Verify the layout manifest sidecar against the layout's verified
/// entries and its signature arms. Returns the signer key ids and notes.
fn verify_sidecar(
    root: &Path,
    entries: &[LayoutEntry],
    keyring: &[u8],
    require_signed: bool,
) -> Result<(Option<SidecarSigner>, Vec<String>), TebakoError> {
    let path = root.join(SIDECAR_FILE);
    let mut notes = Vec::new();
    if !path.is_file() {
        if require_signed {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "OciLayoutManifestMissing: {} carries no layout manifest sidecar {SIDECAR_FILE} — the signed enumeration is required under --require-signed (re-export with --sign)",
                    root.display()
                ),
            ));
        }
        notes.push(format!(
            "no layout manifest sidecar ({SIDECAR_FILE}) — the layout's digests verify, but no signed enumeration covers it"
        ));
        return Ok((None, notes));
    }
    let bytes = std::fs::read(&path)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read {}: {e}", path.display())))?;
    let doc = parse_sidecar(&bytes, &path)?;
    let mut expected: Vec<LayoutManifestArtifact> = entries.iter().map(manifest_of_entry).collect();
    expected.sort_by(|a, b| a.tag.cmp(&b.tag));
    let mut declared = doc.artifacts.clone();
    declared.sort_by(|a, b| a.tag.cmp(&b.tag));
    if declared != expected {
        let declared_tags: Vec<&str> = declared.iter().map(|a| a.tag.as_str()).collect();
        let actual_tags: Vec<&str> = expected.iter().map(|a| a.tag.as_str()).collect();
        return Err(err(
            EX_TEBAKO_SHA,
            format!(
                "OciLayoutManifestMismatch: {SIDECAR_FILE} disagrees with the layout's entries — declared tags {:?}, layout tags {:?} (an entry's manifest/layer digest, size, class or title also differs) — the sidecar was edited or the layout was tampered",
                declared_tags, actual_tags
            ),
        ));
    }
    let asc_path = PathBuf::from(format!("{}.asc", path.display()));
    let pqc_path = PathBuf::from(format!("{}.pqc.asc", path.display()));
    let mut signer = SidecarSigner {
        classical: None,
        pqc: None,
    };
    if asc_path.is_file() {
        let asc = std::fs::read(&asc_path).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot read {}: {e}", asc_path.display()),
            )
        })?;
        signer.classical = Some(verify_signature_arm(
            keyring,
            &bytes,
            &asc,
            "OciLayout",
            SIDECAR_FILE,
            "classical",
        )?);
    }
    if pqc_path.is_file() {
        let pqc = std::fs::read(&pqc_path).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot read {}: {e}", pqc_path.display()),
            )
        })?;
        if tebako_signer::pqc::supports_pqc() {
            signer.pqc = Some(verify_signature_arm(
                keyring,
                &bytes,
                &pqc,
                "OciLayout",
                SIDECAR_FILE,
                "PQC",
            )?);
        } else if require_signed {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "OciLayoutPqcUnverified: {SIDECAR_FILE}: the PQC signature arm is present but this build cannot verify it ({}) — refusing under --require-signed",
                    tebako_signer::pqc::compiled_out_reason()
                ),
            ));
        } else {
            notes.push(format!(
                "{SIDECAR_FILE}: the PQC signature arm is present but this build cannot verify it ({}) — the classical arm carries the verdict",
                tebako_signer::pqc::compiled_out_reason()
            ));
        }
    }
    if signer.classical.is_none() && signer.pqc.is_none() {
        if require_signed {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "OciLayoutSignatureMissing: {SIDECAR_FILE} carries no signature arm (.asc / .pqc.asc) — the layout manifest must be signed under --require-signed"
                ),
            ));
        }
        notes.push(format!(
            "{SIDECAR_FILE} is unsigned (no .asc / .pqc.asc beside it — re-export with --sign)"
        ));
        return Ok((None, notes));
    }
    Ok((Some(signer), notes))
}

// ---------------------------------------------------------------------
// the signature artifacts inside the layout
// ---------------------------------------------------------------------

/// One verified signature artifact (a `sha256-<hex>.asc` sibling).
struct SignatureVerdict {
    tag: String,
    subject: String,
    arm: &'static str,
    keyid: String,
    asc_sha256: String,
}

/// The layout's signature coverage: the verified signature artifacts and
/// the subjects they cover.
struct SignatureSummary {
    verdicts: Vec<SignatureVerdict>,
    /// subject digest (`sha256:<hex>`) → signer keyid(s).
    signed_subjects: BTreeMap<String, Vec<String>>,
    notes: Vec<String>,
}

/// Verify every signature artifact in the layout over its subject blob,
/// and check the primary artifacts' coverage. Strictly offline: the
/// trust keyring comes from `$TEBAKO_HOME` only.
fn verify_layout_signatures(
    root: &Path,
    entries: &[LayoutEntry],
    keyring: &[u8],
    require_signed: bool,
) -> Result<SignatureSummary, TebakoError> {
    let mut summary = SignatureSummary {
        verdicts: Vec::new(),
        signed_subjects: BTreeMap::new(),
        notes: Vec::new(),
    };
    for entry in entries
        .iter()
        .filter(|e| e.class == ArtifactClass::Signature)
    {
        let subject = entry
            .annotations
            .signature_subject
            .clone()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                err(
                    EX_TEBAKO_UNAVAILABLE,
                    format!(
                        "OciArtifactMalformed: layout entry '{}': the signature artifact carries no org.tebako.signature.subject annotation — it names no signed blob",
                        entry.tag
                    ),
                )
            })?;
        let subject_entry = entries
            .iter()
            .find(|e| e.layer.digest.eq_ignore_ascii_case(&subject))
            .ok_or_else(|| {
                err(
                    EX_TEBAKO_UNAVAILABLE,
                    format!(
                        "OciArtifactMalformed: layout entry '{}': the signature names subject {subject}, which no layout entry's layer hashes to — a signature without its subject is not self-contained",
                        entry.tag
                    ),
                )
            })?;
        let asc_bytes = layout::read_blob(
            root,
            &entry.layer.digest,
            entry.layer.size,
            &format!("layout entry '{}'", entry.tag),
        )
        .map_err(map_layout)?;
        let subject_bytes = layout::read_blob(
            root,
            &subject_entry.layer.digest,
            subject_entry.layer.size,
            &format!("layout entry '{}' subject", subject_entry.tag),
        )
        .map_err(map_layout)?;
        let title = entry.annotations.title.clone().unwrap_or_default();
        let arm = if entry.tag.ends_with(".pqc.asc") || title.ends_with(".pqc.asc") {
            "pqc"
        } else {
            "classical"
        };
        let keyid = verify_signature_arm(
            keyring,
            &subject_bytes,
            &asc_bytes,
            "OciLayout",
            &format!("signature '{}' over {subject}", entry.tag),
            arm,
        )?;
        summary
            .signed_subjects
            .entry(subject.clone())
            .or_default()
            .push(keyid.clone());
        summary.verdicts.push(SignatureVerdict {
            tag: entry.tag.clone(),
            subject,
            arm,
            keyid,
            asc_sha256: entry.layer.digest.clone(),
        });
    }
    for entry in entries {
        if !matches!(
            entry.class,
            ArtifactClass::Payload | ArtifactClass::RuntimeBundle | ArtifactClass::RegistryIndex
        ) {
            continue;
        }
        if !summary.signed_subjects.contains_key(&entry.layer.digest) {
            if require_signed {
                return Err(err(
                    EX_TEBAKO_SIGNATURE,
                    format!(
                        "OciLayoutSignatureMissing: layout entry '{}' ({}) carries no signature sibling — no sha256-<blob hex>.asc signature artifact is in the layout (signed layouts need the exported signature siblings)",
                        entry.tag,
                        class_name(entry.class)
                    ),
                ));
            }
            summary.notes.push(format!(
                "unsigned: layout entry '{}' ({}) carries no signature sibling in the layout",
                entry.tag,
                class_name(entry.class)
            ));
        }
    }
    Ok(summary)
}

// ---------------------------------------------------------------------
// JSON helpers for the three air-gap verbs
// ---------------------------------------------------------------------

fn artifact_json(entry: &LayoutEntry, signature: &str, signer: Option<&str>) -> tebako_json::Value {
    jobj(vec![
        ("tag", jstr(&entry.tag)),
        ("class", jstr(class_name(entry.class))),
        ("title", jopt(entry.annotations.title.as_deref())),
        ("artifactType", jstr(entry.class.artifact_type())),
        (
            "manifestDigest",
            jstr(&format!("sha256:{}", entry.manifest_digest)),
        ),
        ("manifestSize", jnum(entry.manifest_size)),
        ("layerDigest", jstr(&entry.layer.digest)),
        ("layerSize", jnum(entry.layer.size)),
        (
            "subject",
            jopt(entry.subject.as_ref().map(|s| s.digest.as_str())),
        ),
        ("signature", jstr(signature)),
        ("signer", jopt(signer)),
    ])
}

fn signature_state(
    entry: &LayoutEntry,
    summary: &SignatureSummary,
) -> (&'static str, Option<String>) {
    if !matches!(
        entry.class,
        ArtifactClass::Payload | ArtifactClass::RuntimeBundle | ArtifactClass::RegistryIndex
    ) {
        return ("n/a", None);
    }
    match summary.signed_subjects.get(&entry.layer.digest) {
        Some(signers) => ("verified", signers.first().cloned()),
        None => ("unsigned", None),
    }
}

// ---------------------------------------------------------------------
// attachments (spec 38 §3/§13) — unchanged
// ---------------------------------------------------------------------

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
                let value = args.get(i).ok_or_else(|| {
                    err(
                        EX_USAGE,
                        format!("--out needs a directory\n{USAGE_ATTACHMENTS}"),
                    )
                })?;
                out = Some(PathBuf::from(value));
            }
            other if other.starts_with('-') => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown oci attachments option '{other}'\n{USAGE_ATTACHMENTS}"),
                ))
            }
            other if reference.is_none() => reference = Some(other.to_string()),
            other => {
                return Err(err(
                    EX_USAGE,
                    format!(
                    "oci attachments takes one reference (extra '{other}')\n{USAGE_ATTACHMENTS}"
                ),
                ))
            }
        }
        i += 1;
    }
    let reference = reference.ok_or_else(|| err(EX_USAGE, USAGE_ATTACHMENTS))?;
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

// ---------------------------------------------------------------------
// export (spec 38 §14.2)
// ---------------------------------------------------------------------

#[derive(Debug, Default)]
struct ExportOptions {
    sources: Vec<String>,
    layout: Option<PathBuf>,
    archive: Option<PathBuf>,
    tag: Option<String>,
    class: Option<ArtifactClass>,
    triplet: Option<String>,
    subject_sha256: Option<String>,
    keyid: Option<String>,
    shard: Option<PathBuf>,
    sign: bool,
    key: Option<String>,
    key_file: Option<PathBuf>,
    pqc_key: Option<String>,
    pqc_key_file: Option<PathBuf>,
    /// `--referrers`: attach the payload's SBOM as an OCI v1.1 referrer
    /// artifact (`subject` = the payload manifest, the sibling
    /// digest-tag `<sha256-<manifest hex>.sbom.cdx.json>`).
    referrers: bool,
    json: bool,
}

fn take_value<'a>(
    args: &'a [String],
    i: usize,
    flag: &str,
    usage: &str,
) -> Result<&'a str, TebakoError> {
    args.get(i + 1)
        .map(String::as_str)
        .ok_or_else(|| err(EX_USAGE, format!("{flag} needs a value\n{usage}")))
}

fn parse_export(args: &[String]) -> Result<ExportOptions, TebakoError> {
    let mut opts = ExportOptions::default();
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let mut valued = false;
        match flag {
            "--json" => opts.json = true,
            "--sign" => opts.sign = true,
            "--referrers" => opts.referrers = true,
            "--layout" => {
                opts.layout = Some(PathBuf::from(take_value(args, i, flag, USAGE_EXPORT)?));
                valued = true;
            }
            "--archive" => {
                opts.archive = Some(PathBuf::from(take_value(args, i, flag, USAGE_EXPORT)?));
                valued = true;
            }
            "--tag" => {
                opts.tag = Some(take_value(args, i, flag, USAGE_EXPORT)?.to_string());
                valued = true;
            }
            "--class" => {
                let value = take_value(args, i, flag, USAGE_EXPORT)?;
                opts.class = Some(class_from_name(value).ok_or_else(|| {
                    err(
                        EX_USAGE,
                        format!(
                            "unknown --class '{value}' — expected payload|runtime-bundle|registry|signature|blksum|sbom|provenance|vex\n{USAGE_EXPORT}"
                        ),
                    )
                })?);
                valued = true;
            }
            "--triplet" => {
                opts.triplet = Some(take_value(args, i, flag, USAGE_EXPORT)?.to_string());
                valued = true;
            }
            "--subject-sha256" => {
                let value = take_value(args, i, flag, USAGE_EXPORT)?;
                if !is_sha256_hex(value) {
                    return Err(err(
                        EX_USAGE,
                        format!(
                            "--subject-sha256 '{value}' is not 64 hex characters\n{USAGE_EXPORT}"
                        ),
                    ));
                }
                opts.subject_sha256 = Some(value.to_ascii_lowercase());
                valued = true;
            }
            "--keyid" => {
                opts.keyid = Some(take_value(args, i, flag, USAGE_EXPORT)?.to_string());
                valued = true;
            }
            "--shard" => {
                opts.shard = Some(PathBuf::from(take_value(args, i, flag, USAGE_EXPORT)?));
                valued = true;
            }
            "--key" => {
                opts.key = Some(take_value(args, i, flag, USAGE_EXPORT)?.to_string());
                valued = true;
            }
            "--key-file" => {
                opts.key_file = Some(PathBuf::from(take_value(args, i, flag, USAGE_EXPORT)?));
                valued = true;
            }
            "--pqc-key" => {
                opts.pqc_key = Some(take_value(args, i, flag, USAGE_EXPORT)?.to_string());
                valued = true;
            }
            "--pqc-key-file" => {
                opts.pqc_key_file = Some(PathBuf::from(take_value(args, i, flag, USAGE_EXPORT)?));
                valued = true;
            }
            other if other.starts_with("--") => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown oci export option '{other}'\n{USAGE_EXPORT}"),
                ))
            }
            other => opts.sources.push(other.to_string()),
        }
        i += if valued { 2 } else { 1 };
    }
    if opts.sources.is_empty() {
        return Err(err(
            EX_USAGE,
            format!("oci export needs at least one source (a tfs+oci:// reference, an artifact file, or a layout)\n{USAGE_EXPORT}"),
        ));
    }
    if opts.layout.is_none() {
        return Err(err(
            EX_USAGE,
            format!("oci export needs --layout <dir>\n{USAGE_EXPORT}"),
        ));
    }
    if (opts.pqc_key.is_some() || opts.pqc_key_file.is_some()) && !opts.sign {
        return Err(err(
            EX_USAGE,
            format!("--pqc-key/--pqc-key-file require --sign — the PQC arm rides a signed layout manifest\n{USAGE_EXPORT}"),
        ));
    }
    if (opts.key.is_some() || opts.key_file.is_some()) && !opts.sign {
        return Err(err(
            EX_USAGE,
            format!("--key/--key-file require --sign\n{USAGE_EXPORT}"),
        ));
    }
    if opts.sources.len() > 1
        && (opts.tag.is_some()
            || opts.class.is_some()
            || opts.subject_sha256.is_some()
            || opts.shard.is_some()
            || opts.triplet.is_some())
    {
        return Err(err(
            EX_USAGE,
            format!("--tag/--class/--triplet/--subject-sha256/--keyid/--shard name ONE local artifact — export one source per invocation when they are set\n{USAGE_EXPORT}"),
        ));
    }
    Ok(opts)
}

/// Infer the artifact class of a local file from its name.
fn infer_class(path: &Path) -> Option<ArtifactClass> {
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    if name.ends_with(".tfs") {
        Some(ArtifactClass::Payload)
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        Some(ArtifactClass::RuntimeBundle)
    } else if name.ends_with(".yaml") || name.ends_with(".yml") {
        Some(ArtifactClass::RegistryIndex)
    } else if name.ends_with(".asc") {
        Some(ArtifactClass::Signature)
    } else if name.ends_with(".blksum.json") {
        Some(ArtifactClass::Blksum)
    } else if name.ends_with(".cdx.json") {
        Some(ArtifactClass::Sbom)
    } else if name.ends_with(".intoto.json") {
        Some(ArtifactClass::Provenance)
    } else if name.ends_with(".vex.json") {
        Some(ArtifactClass::Vex)
    } else {
        None
    }
}

#[derive(Debug, Default)]
struct ExportReport {
    notes: Vec<String>,
}

fn run_export(args: &[String]) -> Result<(), TebakoError> {
    let opts = parse_export(args)?;
    let layout_dir = opts.layout.clone().expect("checked in parse_export");
    // Refuse an in-place copy: the source layout IS the destination.
    for source in &opts.sources {
        let source_path = Path::new(source);
        if !source.starts_with("tfs+oci://")
            && source_path.is_dir()
            && same_dir(source_path, &layout_dir)
        {
            return Err(err(
                EX_USAGE,
                format!(
                    "the source layout {} and --layout are the same directory — name a different destination\n{USAGE_EXPORT}",
                    source_path.display()
                ),
            ));
        }
    }
    let mut writer = layout::LayoutWriter::create(&layout_dir).map_err(map_layout)?;
    let mut report = ExportReport::default();
    let home = home_dir()?;
    for source in &opts.sources {
        if let Some(rest) = source.strip_prefix("tfs+oci://") {
            let reference = Reference::parse(source)
                .map_err(|e| err(EX_USAGE, format!("invalid reference tfs+oci://{rest}: {e}")))?;
            export_from_registry(&reference, opts.tag.as_deref(), &mut writer, &mut report)?;
        } else {
            let path = Path::new(source);
            if !path.exists() {
                return Err(err(
                    EX_TEBAKO_IO,
                    format!("{} does not exist — name a tfs+oci:// reference, an artifact file, or a layout directory\n{USAGE_EXPORT}", path.display()),
                ));
            }
            if path.is_dir() || (opts.class.is_none() && is_layout_archive_source(path)?) {
                export_from_layout(path, &mut writer)?;
            } else {
                export_local_file(path, &opts, &mut writer, &mut report, &home)?;
            }
        }
    }
    writer.finish().map_err(map_layout)?;
    // The layout manifest sidecar: rendered over the complete (verified)
    // layout and signed with the classical + PQC arms when --sign.
    let entries = layout::verify(&layout_dir).map_err(map_layout)?;
    let sidecar_text = render_sidecar(&entries)?;
    let sidecar_path = layout_dir.join(SIDECAR_FILE);
    std::fs::write(&sidecar_path, sidecar_text.as_bytes()).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot write {}: {e}", sidecar_path.display()),
        )
    })?;
    let sign_outcome: Option<(String, Option<String>)> = if opts.sign {
        let outcome = tebako_pkg::sign::sign_files(
            &home,
            &tebako_pkg::sign::SignSpec {
                keyid: opts.key.as_deref(),
                key_file: opts.key_file.as_deref(),
                pqc_keyid: opts.pqc_key.as_deref(),
                pqc_key_file: opts.pqc_key_file.as_deref(),
                no_sums: true,
                sums_dir: None,
                passphrase: None,
                artifacts: std::slice::from_ref(&sidecar_path),
                pqc_profile: None,
                require_pqc_only: false,
            },
        )
        .map_err(|e| {
            err(
                EX_TEBAKO_SIGNATURE,
                format!("cannot sign {SIDECAR_FILE}: {e}"),
            )
        })?;
        if (opts.pqc_key.is_some() || opts.pqc_key_file.is_some()) && outcome.pqc_keyid.is_none() {
            report.notes.push(format!(
                "a PQC key was given but this build cannot serve the PQC arm ({}) — the layout manifest is signed classical-only",
                tebako_signer::pqc::compiled_out_reason()
            ));
        }
        Some((outcome.keyid.clone(), outcome.pqc_keyid.clone()))
    } else {
        None
    };
    let sidecar_sha = layout::sha256_hex(sidecar_text.as_bytes());
    if let Some(archive) = &opts.archive {
        pack_layout_deterministic(&layout_dir, archive)?;
    }
    if opts.json {
        let doc = jobj(vec![
            ("oci_layout_schema", jnum(OCI_LAYOUT_SCHEMA)),
            ("command", jstr("export")),
            ("layout", jstr(&layout_dir.display().to_string())),
            (
                "archive",
                jopt(
                    opts.archive
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .as_deref(),
                ),
            ),
            (
                "layoutManifest",
                jobj(vec![
                    ("file", jstr(SIDECAR_FILE)),
                    ("sha256", jstr(&sidecar_sha)),
                    ("signed", tebako_json::Value::Bool(sign_outcome.is_some())),
                    (
                        "keyid",
                        jopt(sign_outcome.as_ref().map(|(k, _)| k.as_str())),
                    ),
                    (
                        "pqcKeyid",
                        jopt(sign_outcome.as_ref().and_then(|(_, p)| p.as_deref())),
                    ),
                ]),
            ),
            (
                "artifacts",
                tebako_json::Value::Array(
                    entries
                        .iter()
                        .map(|e| artifact_json(e, "n/a", None))
                        .collect(),
                ),
            ),
            (
                "notes",
                tebako_json::Value::Array(report.notes.iter().map(|n| jstr(n)).collect()),
            ),
        ]);
        println!("{}", tebako_json::to_string(&doc));
    } else {
        println!(
            "oci export: {} — {} artifact(s)",
            layout_dir.display(),
            entries.len()
        );
        for entry in &entries {
            println!(
                "  {} {} sha256:{} ({}, layer sha256:{})",
                class_name(entry.class),
                entry.tag,
                entry.manifest_digest,
                entry.annotations.title.as_deref().unwrap_or(""),
                entry
                    .layer
                    .digest
                    .strip_prefix("sha256:")
                    .unwrap_or(&entry.layer.digest)
            );
        }
        if let Some((keyid, pqc)) = &sign_outcome {
            match pqc {
                Some(pqc) => println!(
                    "  layout manifest {SIDECAR_FILE} signed with {keyid} (classical) + {pqc} (PQC) — sha256 {sidecar_sha}"
                ),
                None => println!(
                    "  layout manifest {SIDECAR_FILE} signed with {keyid} — sha256 {sidecar_sha}"
                ),
            }
        } else {
            println!("  layout manifest {SIDECAR_FILE} written unsigned — sha256 {sidecar_sha}");
        }
        if let Some(archive) = &opts.archive {
            println!("  archive {}", archive.display());
        }
        for note in &report.notes {
            println!("  note: {note}");
        }
    }
    Ok(())
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// Whether the file is a packed OCI layout archive: a gzip stream whose
/// contents carry `oci-layout` + `index.json` at the root (or inside a
/// single top-level directory). A gzipped artifact that is not a layout
/// archive — a runtime bundle — is a local artifact source, not a layout.
fn is_layout_archive_source(path: &Path) -> Result<bool, TebakoError> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot open {}: {e}", path.display())))?;
    let mut magic = [0u8; 2];
    let n = file
        .read(&mut magic)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read {}: {e}", path.display())))?;
    if !(n == 2 && magic == [0x1f, 0x8b]) {
        return Ok(false);
    }
    let Ok(temp) = tempfile::Builder::new()
        .prefix("tebako-oci-probe-")
        .tempdir()
    else {
        return Ok(false);
    };
    if extract_layout_archive(path, temp.path()).is_err() {
        return Ok(false);
    }
    Ok(locate_layout_root(temp.path()).is_ok())
}

/// Export from a remote OCI reference: the artifact's manifest bytes and
/// layer verbatim, plus its signature / blksum / attachment siblings for
/// a primary-class artifact.
fn export_from_registry(
    reference: &Reference,
    tag_override: Option<&str>,
    writer: &mut layout::LayoutWriter,
    report: &mut ExportReport,
) -> Result<(), TebakoError> {
    let Reference::Oci {
        host,
        repo,
        tag,
        digest,
        ..
    } = reference
    else {
        return Err(err(
            EX_USAGE,
            "oci export accepts tfs+oci:// references only for registry sources",
        ));
    };
    let fetched = tebako_resolve::oci::fetch_artifact_full(
        &tebako_resolve::HttpTransport,
        reference,
        None,
        ShapeExpectation::AnyTebako,
    )
    .map_err(crate::install::map_resolve)?;
    let main_tag = match (tag_override, tag) {
        (Some(over), _) => over.to_string(),
        (None, Some(t)) => t.clone(),
        (None, None) => derived_tag(
            fetched.class,
            &fetched.annotations,
            &fetched.manifest_digest,
        )?,
    };
    if digest.is_some() && tag.is_none() && tag_override.is_none() {
        report.notes.push(format!(
            "the digest-selected source exported under the derived tag '{main_tag}'"
        ));
    }
    writer
        .add_manifest(&main_tag, &fetched.manifest, &fetched.layer_bytes)
        .map_err(map_layout)?;
    if !matches!(
        fetched.class,
        ArtifactClass::Payload | ArtifactClass::RuntimeBundle | ArtifactClass::RegistryIndex
    ) {
        return Ok(());
    }
    let layer_hex = fetched
        .layer
        .digest_hex()
        .ok_or_else(|| {
            err(
                EX_TEBAKO_UNAVAILABLE,
                "the fetched layer digest is not sha256",
            )
        })?
        .to_string();
    // Signature siblings (the derived digest-tags, spec 38 §3).
    for (sibling_tag, _arm) in [
        (tebako_resolve::signature_tag(&layer_hex), "classical"),
        (tebako_resolve::pqc_signature_tag(&layer_hex), "pqc"),
    ] {
        let sibling_ref = Reference::Oci {
            host: host.clone(),
            repo: repo.clone(),
            tag: Some(sibling_tag.clone()),
            digest: None,
            sha256: None,
        };
        if let Some(sibling) = fetch_optional_artifact(
            &sibling_ref,
            ShapeExpectation::Class(ArtifactClass::Signature),
        )? {
            writer
                .add_manifest(&sibling_tag, &sibling.manifest, &sibling.layer_bytes)
                .map_err(map_layout)?;
        }
    }
    // The blksum sidecar sibling (spec 39 §8).
    let blksum_tag = tebako_resolve::blksum_tag(&layer_hex);
    let blksum_ref = Reference::Oci {
        host: host.clone(),
        repo: repo.clone(),
        tag: Some(blksum_tag.clone()),
        digest: None,
        sha256: None,
    };
    if let Some(sibling) =
        fetch_optional_artifact(&blksum_ref, ShapeExpectation::Class(ArtifactClass::Blksum))?
    {
        writer
            .add_manifest(&blksum_tag, &sibling.manifest, &sibling.layer_bytes)
            .map_err(map_layout)?;
    }
    // The additive attachment mirrors (spec 38 §13), each fetched by its
    // manifest digest and placed under its deterministic sibling tag.
    let attachments =
        tebako_resolve::oci::list_attachments(&tebako_resolve::HttpTransport, reference, None)
            .map_err(crate::install::map_resolve)?;
    for attachment in &attachments {
        let by_digest = Reference::Oci {
            host: host.clone(),
            repo: repo.clone(),
            tag: None,
            digest: Some(attachment.manifest_digest.clone()),
            sha256: None,
        };
        let sibling = tebako_resolve::oci::fetch_artifact_full(
            &tebako_resolve::HttpTransport,
            &by_digest,
            None,
            ShapeExpectation::Class(attachment.kind.class()),
        )
        .map_err(crate::install::map_resolve)?;
        let attachment_tag =
            tebako_resolve::attachment_tag(&fetched.manifest_digest, attachment.kind);
        writer
            .add_manifest(&attachment_tag, &sibling.manifest, &sibling.layer_bytes)
            .map_err(map_layout)?;
    }
    Ok(())
}

fn fetch_optional_artifact(
    reference: &Reference,
    expect: ShapeExpectation,
) -> Result<Option<tebako_resolve::oci::FetchedArtifact>, TebakoError> {
    match tebako_resolve::oci::fetch_artifact_full(
        &tebako_resolve::HttpTransport,
        reference,
        None,
        expect,
    ) {
        Ok(fetched) => Ok(Some(fetched)),
        Err(tebako_resolve::ResolveError::OciManifestNotFound { .. }) => Ok(None),
        Err(e) => Err(crate::install::map_resolve(e)),
    }
}

/// The tag a digest-selected (or local) artifact derives from its §3
/// annotations (spec 38 §3's tag rules — this CLI derives ONLY what the
/// annotations already say; anything else asks for --tag).
fn derived_tag(
    class: ArtifactClass,
    annotations: &Annotations,
    _manifest_digest: &str,
) -> Result<String, TebakoError> {
    let need = |what: &str| -> TebakoError {
        err(
            EX_USAGE,
            format!(
                "cannot derive the {} tag from the metadata ({what} missing) — name the tag with :tag or pass --tag",
                class_name(class)
            ),
        )
    };
    match class {
        ArtifactClass::Payload => {
            let version = annotations
                .version
                .as_deref()
                .ok_or_else(|| need("org.tebako.version"))?;
            let triplet = annotations
                .triplet
                .as_deref()
                .filter(|t| !t.is_empty() && *t != "universal");
            Ok(tebako_resolve::payload_tag(version, triplet))
        }
        ArtifactClass::RuntimeBundle => {
            let title = annotations
                .title
                .as_deref()
                .ok_or_else(|| need("org.opencontainers.image.title"))?;
            let stem = title
                .strip_suffix(".tar.gz")
                .or_else(|| title.strip_suffix(".tgz"))
                .ok_or_else(|| {
                    err(
                        EX_USAGE,
                        format!(
                            "cannot derive the runtime-bundle tag from the title '{title}' (expected <stem>.tar.gz) — pass --tag"
                        ),
                    )
                })?;
            Ok(stem.to_string())
        }
        ArtifactClass::RegistryIndex => Ok("latest".to_string()),
        ArtifactClass::Signature => {
            let subject = annotations
                .signature_subject
                .as_deref()
                .and_then(|s| s.strip_prefix("sha256:"))
                .ok_or_else(|| need("org.tebako.signature.subject"))?;
            let title = annotations.title.clone().unwrap_or_default();
            if title.ends_with(".pqc.asc") {
                Ok(tebako_resolve::pqc_signature_tag(subject))
            } else {
                Ok(tebako_resolve::signature_tag(subject))
            }
        }
        ArtifactClass::Blksum => {
            let subject = annotations
                .blksum_subject
                .as_deref()
                .and_then(|s| s.strip_prefix("sha256:"))
                .ok_or_else(|| need("org.tebako.blksum.subject"))?;
            Ok(tebako_resolve::blksum_tag(subject))
        }
        ArtifactClass::Sbom | ArtifactClass::Provenance | ArtifactClass::Vex => {
            use tebako_resolve::AttachmentKind;
            let kind = AttachmentKind::from_class(class).expect("attachment class");
            let subject = kind
                .subject_of(annotations)
                .and_then(|s| s.strip_prefix("sha256:"))
                .ok_or_else(|| need(kind.annotation_key()))?;
            Ok(tebako_resolve::attachment_tag(subject, kind))
        }
    }
}

/// Export an existing layout (directory or archive) verbatim: verify it,
/// then copy every entry's manifest + layer into the destination layout.
fn export_from_layout(source: &Path, writer: &mut layout::LayoutWriter) -> Result<(), TebakoError> {
    let (root, _temp) = materialize_layout(source)?;
    let entries = layout::verify(&root).map_err(map_layout)?;
    for entry in &entries {
        let layer_bytes = layout::read_blob(
            &root,
            &entry.layer.digest,
            entry.layer.size,
            &format!("layout entry '{}'", entry.tag),
        )
        .map_err(map_layout)?;
        writer
            .add_manifest(&entry.tag, &entry.manifest, &layer_bytes)
            .map_err(map_layout)?;
    }
    Ok(())
}

/// Export one local artifact file: the §3 manifest is rendered from the
/// file's own metadata (a payload's embedded manifest, a runtime bundle's
/// shard, the class's annotations), and — with `--sign` — a payload or
/// runtime bundle's signature siblings are produced beside it.
fn export_local_file(
    path: &Path,
    opts: &ExportOptions,
    writer: &mut layout::LayoutWriter,
    report: &mut ExportReport,
    home: &Path,
) -> Result<(), TebakoError> {
    let title = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| {
            err(
                EX_USAGE,
                format!(
                    "{} has no file name — name an artifact file",
                    path.display()
                ),
            )
        })?;
    let class = match opts.class {
        Some(class) => class,
        None => infer_class(path).ok_or_else(|| {
            err(
                EX_USAGE,
                format!(
                    "cannot infer the artifact class of {} — pass --class payload|runtime-bundle|registry|signature|blksum|sbom|provenance|vex\n{USAGE_EXPORT}",
                    path.display()
                ),
            )
        })?,
    };
    let bytes = std::fs::read(path)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read {}: {e}", path.display())))?;
    let triplet = match &opts.triplet {
        Some(value) => Some(tpkg::Platform::from_triplet(value).ok_or_else(|| {
            err(
                EX_USAGE,
                format!("--triplet '{value}' is not a tebako platform triplet\n{USAGE_EXPORT}"),
            )
        })?),
        None => None,
    };
    let subject_hex = |flag: &str| -> Result<String, TebakoError> {
        opts.subject_sha256.clone().ok_or_else(|| {
            err(
                EX_USAGE,
                format!(
                    "a {} artifact needs --subject-sha256 <64 hex> ({flag} — the digest of the artifact it belongs to)\n{USAGE_EXPORT}",
                    class_name(class)
                ),
            )
        })
    };
    let annotations = match class {
        ArtifactClass::Payload => {
            let text = crate::image_manifest::read_embedded_manifest(path)?
                .ok_or_else(|| {
                    err(
                        EX_TEBAKO_MANIFEST,
                        format!(
                            "{} carries no embedded manifest (/__tpkg__/manifest.yaml) — the §3 annotation mirror comes from it; press/mkimage embeds one\n{USAGE_EXPORT}",
                            path.display()
                        ),
                    )
                })?;
            let embedded = tpkg::PayloadManifest::from_yaml_authoring(&text).map_err(|e| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "the embedded manifest of {} does not parse: {e}",
                        path.display()
                    ),
                )
            })?;
            let (entrypoints, runtime_requirement): (Vec<String>, _) = match &embedded.provides {
                tpkg::Provides::App(app) => {
                    let (req, truncated) = crate::publish::mirrored_requirement(&embedded.provides);
                    if truncated {
                        report.notes.push(format!(
                            "{}: the runtime_requirement any_of list mirrors its first entry in the OCI annotations; the full set rides the embedded manifest",
                            embedded.identity.name
                        ));
                    }
                    (
                        app.entrypoints.iter().map(|e| e.name.clone()).collect(),
                        req,
                    )
                }
                _ => (Vec::new(), None),
            };
            crate::publish::payload_annotations(
                &title,
                &embedded.identity.name,
                &embedded.identity.version,
                embedded.identity.kind,
                triplet,
                &entrypoints,
                runtime_requirement.as_ref(),
            )
        }
        ArtifactClass::RuntimeBundle => {
            let shard_path = opts.shard.as_ref().ok_or_else(|| {
                err(
                    EX_USAGE,
                    format!(
                        "a runtime-bundle artifact needs --shard <file> (the spec 36 §3 per-package shard JSON — the org.tebako.runtime.shard annotation's verbatim payload)\n{USAGE_EXPORT}"
                    ),
                )
            })?;
            let shard = std::fs::read_to_string(shard_path).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot read {}: {e}", shard_path.display()),
                )
            })?;
            if tebako_json::parse(&shard).is_err() {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "{} is not valid JSON — the runtime shard is a JSON object",
                        shard_path.display()
                    ),
                ));
            }
            Annotations {
                title: Some(title.clone()),
                triplet: Some(
                    triplet
                        .map(|p| p.as_triplet().to_string())
                        .unwrap_or_else(|| "universal".to_string()),
                ),
                runtime_shard: Some(shard),
                ..Annotations::default()
            }
        }
        ArtifactClass::RegistryIndex => Annotations {
            title: Some(title.clone()),
            ..Annotations::default()
        },
        ArtifactClass::Signature => Annotations {
            title: Some(title.clone()),
            signature_keyid: opts.keyid.clone(),
            signature_subject: Some(format!(
                "sha256:{}",
                subject_hex("the signed blob's digest")?
            )),
            ..Annotations::default()
        },
        ArtifactClass::Blksum => Annotations {
            title: Some(title.clone()),
            blksum_subject: Some(format!(
                "sha256:{}",
                subject_hex("the image blob's digest")?
            )),
            ..Annotations::default()
        },
        ArtifactClass::Sbom | ArtifactClass::Provenance | ArtifactClass::Vex => {
            use tebako_resolve::AttachmentKind;
            let kind = AttachmentKind::from_class(class).expect("attachment class");
            let subject = format!("sha256:{}", subject_hex("the subject manifest's digest")?);
            let mut annotations = Annotations {
                title: Some(title.clone()),
                ..Annotations::default()
            };
            match kind {
                AttachmentKind::Sbom => annotations.sbom_subject = Some(subject.clone()),
                AttachmentKind::Provenance => {
                    annotations.provenance_subject = Some(subject.clone())
                }
                AttachmentKind::Vex => annotations.vex_subject = Some(subject.clone()),
            }
            annotations
        }
    };
    let tag = match &opts.tag {
        Some(tag) => tag.clone(),
        None => derived_tag(class, &annotations, "")?,
    };
    let entry = writer
        .add_artifact(&tag, class, &annotations, &bytes, None)
        .map_err(map_layout)?;
    if opts.sign && matches!(class, ArtifactClass::Payload | ArtifactClass::RuntimeBundle) {
        sign_local_artifact(writer, &tag, &title, &bytes, opts, home, report)?;
    }
    if opts.referrers {
        match class {
            ArtifactClass::Payload => {
                attach_payload_sbom(writer, path, &entry, opts, home, report)?;
            }
            other => report.notes.push(format!(
                "--referrers attaches the payload SBOM only; a {} artifact carries none",
                class_name(other)
            )),
        }
    }
    Ok(())
}

/// The in-image SBOM's path (spec 38 §15: the payload's embedded
/// CycloneDX document is the referrer's bytes when it is present).
const IN_IMAGE_SBOM_PATH: &str = "/__tpkg__/sbom.cdx.json";

/// Attach a payload artifact's SBOM as an OCI v1.1 referrer mirror
/// (spec 38 §3/§13/§15): the subject is the payload manifest descriptor,
/// the tag its sibling digest-tag, the annotations the subject's mirror
/// plus the `org.tebako.sbom.subject` binding. The bytes are the
/// embedded `/__tpkg__/sbom.cdx.json` when the image carries one, else
/// the payload SBOM `tebako sbom <image>` generates (the one SBOM owner
/// — `crate::sbom::render_payload_sbom`).
fn attach_payload_sbom(
    writer: &mut layout::LayoutWriter,
    path: &Path,
    payload_entry: &LayoutEntry,
    opts: &ExportOptions,
    home: &Path,
    report: &mut ExportReport,
) -> Result<(), TebakoError> {
    use tebako_oci::{Descriptor, MANIFEST_MT};
    let subject = Descriptor {
        media_type: MANIFEST_MT.to_string(),
        digest: format!("sha256:{}", payload_entry.manifest_digest),
        size: payload_entry.manifest_size,
    };
    let (sbom_text, origin) =
        match crate::image_manifest::read_embedded_file(path, IN_IMAGE_SBOM_PATH)? {
            Some(text) => (text, "the embedded /__tpkg__/sbom.cdx.json"),
            None => {
                let triplet = opts
                    .triplet
                    .clone()
                    .or_else(|| payload_entry.annotations.triplet.clone());
                let text = crate::sbom::render_payload_sbom(path, home, triplet)?;
                (text, "the payload SBOM tebako sbom generates")
            }
        };
    let kind = tebako_resolve::AttachmentKind::Sbom;
    let art = &payload_entry.annotations;
    let annotations = Annotations {
        title: Some(format!(
            "{}.sbom.cdx.json",
            art.title.clone().unwrap_or_else(|| "payload".to_string())
        )),
        name: art.name.clone(),
        version: art.version.clone(),
        kind: art.kind.clone(),
        triplet: art.triplet.clone(),
        entrypoints: art.entrypoints.clone(),
        runtime_requirement: art.runtime_requirement.clone(),
        sbom_subject: Some(subject.digest.clone()),
        ..Annotations::default()
    };
    let tag = tebako_resolve::attachment_tag(&payload_entry.manifest_digest, kind);
    writer
        .add_artifact(
            &tag,
            kind.class(),
            &annotations,
            sbom_text.as_bytes(),
            Some(&subject),
        )
        .map_err(map_layout)?;
    report
        .notes
        .push(format!("sbom referrer {tag} attached from {origin}"));
    Ok(())
}

/// Sign a local payload/runtime-bundle's bytes and place the sibling
/// signature artifacts (classical + the PQC arm when the key carries one)
/// into the layout — the same `sha256-<blob hex>.asc` / `.pqc.asc` tags
/// the publish lane places.
fn sign_local_artifact(
    writer: &mut layout::LayoutWriter,
    artifact_tag: &str,
    title: &str,
    bytes: &[u8],
    opts: &ExportOptions,
    home: &Path,
    report: &mut ExportReport,
) -> Result<(), TebakoError> {
    let temp = tempfile::Builder::new()
        .prefix("tebako-oci-sign-")
        .tempdir()
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot create a temp dir: {e}")))?;
    let staged = temp.path().join(title);
    std::fs::write(&staged, bytes).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot write {}: {e}", staged.display()),
        )
    })?;
    let outcome = tebako_pkg::sign::sign_files(
        home,
        &tebako_pkg::sign::SignSpec {
            keyid: opts.key.as_deref(),
            key_file: opts.key_file.as_deref(),
            pqc_keyid: opts.pqc_key.as_deref(),
            pqc_key_file: opts.pqc_key_file.as_deref(),
            no_sums: true,
            sums_dir: None,
            passphrase: None,
            artifacts: std::slice::from_ref(&staged),
            pqc_profile: None,
            require_pqc_only: false,
        },
    )
    .map_err(|e| {
        err(
            EX_TEBAKO_SIGNATURE,
            format!("cannot sign {artifact_tag} ({title}): {e}"),
        )
    })?;
    let blob_hex = layout::sha256_hex(bytes);
    let arms = [
        (
            format!("{title}.asc"),
            tebako_resolve::signature_tag(&blob_hex),
        ),
        (
            format!("{title}.pqc.asc"),
            tebako_resolve::pqc_signature_tag(&blob_hex),
        ),
    ];
    let mut placed = 0usize;
    for (asc_name, tag) in arms {
        let asc_path = temp.path().join(&asc_name);
        let Ok(asc_bytes) = std::fs::read(&asc_path) else {
            continue;
        };
        let annotations = Annotations {
            title: Some(asc_name.clone()),
            signature_keyid: Some(outcome.keyid.clone()),
            signature_subject: Some(format!("sha256:{blob_hex}")),
            ..Annotations::default()
        };
        writer
            .add_artifact(
                &tag,
                ArtifactClass::Signature,
                &annotations,
                &asc_bytes,
                None,
            )
            .map_err(map_layout)?;
        placed += 1;
    }
    if placed == 0 {
        return Err(err(
            EX_TEBAKO_SIGNATURE,
            format!("signing {title} produced no .asc signature file"),
        ));
    }
    if let Some(pqc) = &outcome.pqc_keyid {
        report.notes.push(format!(
            "the signature siblings of {artifact_tag} carry the classical arm ({}) and the PQC arm ({pqc})",
            outcome.keyid
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------
// verify (spec 38 §14.4)
// ---------------------------------------------------------------------

#[derive(Debug, Default)]
struct VerifyOptions {
    layout: Option<PathBuf>,
    require_signed: bool,
    json: bool,
}

fn parse_verify(args: &[String]) -> Result<VerifyOptions, TebakoError> {
    let mut opts = VerifyOptions::default();
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let mut valued = false;
        match flag {
            "--json" => opts.json = true,
            "--require-signed" => opts.require_signed = true,
            "--layout" => {
                opts.layout = Some(PathBuf::from(take_value(args, i, flag, USAGE_VERIFY)?));
                valued = true;
            }
            other => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown oci verify argument '{other}'\n{USAGE_VERIFY}"),
                ))
            }
        }
        i += if valued { 2 } else { 1 };
    }
    if opts.layout.is_none() {
        return Err(err(
            EX_USAGE,
            format!("oci verify needs --layout <dir|archive>\n{USAGE_VERIFY}"),
        ));
    }
    Ok(opts)
}

fn run_verify(args: &[String]) -> Result<(), TebakoError> {
    let opts = parse_verify(args)?;
    let layout_path = opts.layout.clone().expect("checked in parse_verify");
    let require_signed = opts.require_signed || crate::install::require_signed();
    let home = home_dir()?;
    let keyring = tebako_signer::verification_keyring(&home).unwrap_or_default();
    let (root, _temp) = materialize_layout(&layout_path)?;
    let entries = layout::verify(&root).map_err(map_layout)?;
    let signatures = verify_layout_signatures(&root, &entries, &keyring, require_signed)?;
    let (sidecar_signer, mut notes) = verify_sidecar(&root, &entries, &keyring, require_signed)?;
    notes.extend(signatures.notes.iter().cloned());
    let signed_artifacts = entries
        .iter()
        .filter(|e| {
            matches!(
                e.class,
                ArtifactClass::Payload
                    | ArtifactClass::RuntimeBundle
                    | ArtifactClass::RegistryIndex
            )
        })
        .all(|e| signatures.signed_subjects.contains_key(&e.layer.digest));
    let sidecar_verified = sidecar_signer.is_some();
    let status = if signed_artifacts && sidecar_verified {
        "verified"
    } else {
        "unsigned"
    };
    if opts.json {
        let doc = jobj(vec![
            ("oci_layout_schema", jnum(OCI_LAYOUT_SCHEMA)),
            ("command", jstr("verify")),
            ("layout", jstr(&layout_path.display().to_string())),
            ("status", jstr(status)),
            (
                "artifacts",
                tebako_json::Value::Array(
                    entries
                        .iter()
                        .map(|e| {
                            let (state, signer) = signature_state(e, &signatures);
                            artifact_json(e, state, signer.as_deref())
                        })
                        .collect(),
                ),
            ),
            (
                "signatures",
                tebako_json::Value::Array(
                    signatures
                        .verdicts
                        .iter()
                        .map(|v| {
                            jobj(vec![
                                ("tag", jstr(&v.tag)),
                                ("subject", jstr(&v.subject)),
                                ("arm", jstr(v.arm)),
                                ("keyid", jstr(&v.keyid)),
                                ("digest", jstr(&v.asc_sha256)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "layoutManifest",
                jobj(vec![
                    (
                        "state",
                        jstr(match (&sidecar_signer, sidecar_verified) {
                            (None, _) => {
                                if root.join(SIDECAR_FILE).is_file() {
                                    "unsigned"
                                } else {
                                    "absent"
                                }
                            }
                            (Some(_), _) => "verified",
                        }),
                    ),
                    (
                        "keyid",
                        jopt(sidecar_signer.as_ref().and_then(|s| s.classical.as_deref())),
                    ),
                    (
                        "pqcKeyid",
                        jopt(sidecar_signer.as_ref().and_then(|s| s.pqc.as_deref())),
                    ),
                ]),
            ),
            (
                "notes",
                tebako_json::Value::Array(notes.iter().map(|n| jstr(n)).collect()),
            ),
        ]);
        println!("{}", tebako_json::to_string(&doc));
    } else {
        println!(
            "oci verify: {} — {status} ({} artifact(s))",
            layout_path.display(),
            entries.len()
        );
        for entry in &entries {
            let (state, signer) = signature_state(entry, &signatures);
            match signer {
                Some(signer) => println!(
                    "  {} {} sha256:{} — {state} by {signer}",
                    class_name(entry.class),
                    entry.tag,
                    entry.manifest_digest
                ),
                None => println!(
                    "  {} {} sha256:{} — {state}",
                    class_name(entry.class),
                    entry.tag,
                    entry.manifest_digest
                ),
            }
        }
        for verdict in &signatures.verdicts {
            println!(
                "  signature {} over {} — {} arm trusted ({})",
                verdict.tag, verdict.subject, verdict.arm, verdict.keyid
            );
        }
        match &sidecar_signer {
            Some(signer) => {
                let classical = signer.classical.as_deref().unwrap_or("-");
                let pqc = signer.pqc.as_deref().unwrap_or("-");
                println!(
                    "  layout manifest {SIDECAR_FILE} — verified (classical {classical}, pqc {pqc})"
                );
            }
            None => println!("  layout manifest {SIDECAR_FILE} — not verified"),
        }
        for note in &notes {
            println!("  note: {note}");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------
// import (spec 38 §14.5)
// ---------------------------------------------------------------------

#[derive(Debug, Default)]
struct ImportOptions {
    layout: Option<PathBuf>,
    to: Option<String>,
    offline_store: Option<PathBuf>,
    /// `--image <layout dir|archive|tfs+oci://ref>`: the migration
    /// import lane (spec 38 §15) — a foreign OCI image into a `.tfs`
    /// slice.
    image: Option<String>,
    /// `--from-pyinstaller <one-file executable>`.
    from_pyinstaller: Option<PathBuf>,
    /// `--from-appimage <file>`.
    from_appimage: Option<PathBuf>,
    /// The slice's output path of the migration import lane.
    out: Option<PathBuf>,
    name: Option<String>,
    version: Option<String>,
    entry: Option<String>,
    json: bool,
}

impl ImportOptions {
    /// The migration source (spec 38 §15), when one was named.
    fn interop_source(&self) -> Option<(crate::oci_interop::ImportSourceKind, String)> {
        if let Some(image) = &self.image {
            return Some((crate::oci_interop::ImportSourceKind::Oci, image.clone()));
        }
        if let Some(path) = &self.from_pyinstaller {
            return Some((
                crate::oci_interop::ImportSourceKind::PyInstaller,
                path.display().to_string(),
            ));
        }
        if let Some(path) = &self.from_appimage {
            return Some((
                crate::oci_interop::ImportSourceKind::AppImage,
                path.display().to_string(),
            ));
        }
        None
    }
}

fn parse_import(args: &[String]) -> Result<ImportOptions, TebakoError> {
    let mut opts = ImportOptions::default();
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let mut valued = false;
        match flag {
            "--json" => opts.json = true,
            "--layout" => {
                opts.layout = Some(PathBuf::from(take_value(args, i, flag, USAGE_IMPORT)?));
                valued = true;
            }
            "--to" => {
                opts.to = Some(take_value(args, i, flag, USAGE_IMPORT)?.to_string());
                valued = true;
            }
            "--offline-store" => {
                opts.offline_store = Some(PathBuf::from(take_value(args, i, flag, USAGE_IMPORT)?));
                valued = true;
            }
            "--image" => {
                opts.image = Some(take_value(args, i, flag, USAGE_IMPORT)?.to_string());
                valued = true;
            }
            "--from-pyinstaller" => {
                opts.from_pyinstaller =
                    Some(PathBuf::from(take_value(args, i, flag, USAGE_IMPORT)?));
                valued = true;
            }
            "--from-appimage" => {
                opts.from_appimage = Some(PathBuf::from(take_value(args, i, flag, USAGE_IMPORT)?));
                valued = true;
            }
            "--out" => {
                opts.out = Some(PathBuf::from(take_value(args, i, flag, USAGE_IMPORT)?));
                valued = true;
            }
            "--name" => {
                opts.name = Some(take_value(args, i, flag, USAGE_IMPORT)?.to_string());
                valued = true;
            }
            "--version" => {
                opts.version = Some(take_value(args, i, flag, USAGE_IMPORT)?.to_string());
                valued = true;
            }
            "--entry" => {
                opts.entry = Some(take_value(args, i, flag, USAGE_IMPORT)?.to_string());
                valued = true;
            }
            other => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown oci import argument '{other}'\n{USAGE_IMPORT}"),
                ))
            }
        }
        i += if valued { 2 } else { 1 };
    }
    let interop_sources = [
        opts.image.is_some(),
        opts.from_pyinstaller.is_some(),
        opts.from_appimage.is_some(),
    ]
    .into_iter()
    .filter(|set| *set)
    .count();
    if interop_sources > 1 {
        return Err(err(
            EX_USAGE,
            format!("name ONE migration source: --image, --from-pyinstaller or --from-appimage\n{USAGE_IMPORT}"),
        ));
    }
    if interop_sources == 1 {
        // The migration lane (spec 38 §15): one source, one slice --out.
        if opts.layout.is_some() || opts.to.is_some() || opts.offline_store.is_some() {
            return Err(err(
                EX_USAGE,
                format!("--image/--from-pyinstaller/--from-appimage produce a payload slice and compose with --out only (not --layout/--to/--offline-store)\n{USAGE_IMPORT}"),
            ));
        }
        if opts.out.is_none() {
            return Err(err(
                EX_USAGE,
                format!("the migration import lane needs --out <slice.tfs>\n{USAGE_IMPORT}"),
            ));
        }
        return Ok(opts);
    }
    if opts.out.is_some() || opts.name.is_some() || opts.version.is_some() || opts.entry.is_some() {
        return Err(err(
            EX_USAGE,
            format!("--out/--name/--version/--entry belong to the migration import lane (--image/--from-pyinstaller/--from-appimage)\n{USAGE_IMPORT}"),
        ));
    }
    if opts.layout.is_none() {
        return Err(err(
            EX_USAGE,
            format!("oci import needs --layout <dir|archive>\n{USAGE_IMPORT}"),
        ));
    }
    match (&opts.to, &opts.offline_store) {
        (Some(_), Some(_)) => {
            return Err(err(
                EX_USAGE,
                format!("name ONE destination: --to <tfs+oci://host/repo> or --offline-store <dir>\n{USAGE_IMPORT}"),
            ))
        }
        (None, None) => {
            return Err(err(
                EX_USAGE,
                format!("oci import needs a destination: --to <tfs+oci://host/repo> or --offline-store <dir>\n{USAGE_IMPORT}"),
            ))
        }
        _ => {}
    }
    Ok(opts)
}

/// One imported artifact's outcome.
struct ImportedArtifact {
    tag: String,
    class: ArtifactClass,
    manifest_digest: String,
    origin: Option<String>,
    skipped: bool,
}

/// Order the entries for import: the subject-bearing artifacts first
/// (a registry validates an attachment's `subject` manifest exists before
/// accepting the attachment), then the attachments, tag-sorted within.
fn import_order(entries: &[LayoutEntry]) -> Vec<&LayoutEntry> {
    let is_attachment = |class: ArtifactClass| {
        matches!(
            class,
            ArtifactClass::Sbom | ArtifactClass::Provenance | ArtifactClass::Vex
        )
    };
    let mut ordered: Vec<&LayoutEntry> = entries.iter().collect();
    ordered.sort_by(|a, b| (is_attachment(a.class), &a.tag).cmp(&(is_attachment(b.class), &b.tag)));
    ordered
}

fn run_import(args: &[String]) -> Result<(), TebakoError> {
    let opts = parse_import(args)?;
    if let Some((kind, source)) = opts.interop_source() {
        return run_import_slice(&opts, kind, &source);
    }
    let layout_path = opts.layout.clone().expect("checked in parse_import");
    let (root, _temp) = materialize_layout(&layout_path)?;
    // Verify the WHOLE layout before the first write: a missing blob, a
    // digest mismatch, an unknown media type or a malformed manifest
    // imports nothing (fail-closed, never partially).
    let entries = layout::verify(&root).map_err(map_layout)?;
    if let Some(to) = &opts.to {
        let reference = Reference::parse(to).map_err(|e| {
            err(
                EX_USAGE,
                format!("invalid --to '{to}': {e}\n{USAGE_IMPORT}"),
            )
        })?;
        let Reference::Oci {
            host,
            repo,
            tag: None,
            digest: None,
            sha256: None,
        } = reference
        else {
            return Err(err(
                EX_USAGE,
                format!("--to '{to}' names the destination REPOSITORY only (tfs+oci://<host>/<repo>); every layout entry keeps its own tag\n{USAGE_IMPORT}"),
            ));
        };
        let mut imported: Vec<ImportedArtifact> = Vec::new();
        for entry in import_order(&entries) {
            let layer_bytes = layout::read_blob(
                &root,
                &entry.layer.digest,
                entry.layer.size,
                &format!("layout entry '{}'", entry.tag),
            )
            .map_err(map_layout)?;
            let outcome = tebako_resolve::oci::push_verbatim(
                &tebako_resolve::HttpTransport,
                &host,
                &repo,
                &entry.tag,
                entry.class,
                &entry.manifest,
                &entry.layer,
                &layer_bytes,
            )
            .map_err(crate::install::map_resolve)?;
            imported.push(ImportedArtifact {
                tag: entry.tag.clone(),
                class: entry.class,
                manifest_digest: entry.manifest_digest.clone(),
                origin: Some(outcome.origin),
                skipped: outcome.skipped,
            });
        }
        if opts.json {
            let doc = jobj(vec![
                ("oci_layout_schema", jnum(OCI_LAYOUT_SCHEMA)),
                ("command", jstr("import")),
                ("layout", jstr(&layout_path.display().to_string())),
                (
                    "destination",
                    jobj(vec![("to", jstr(&format!("tfs+oci://{host}/{repo}")))]),
                ),
                (
                    "imported",
                    tebako_json::Value::Array(
                        imported
                            .iter()
                            .map(|i| {
                                jobj(vec![
                                    ("tag", jstr(&i.tag)),
                                    ("class", jstr(class_name(i.class))),
                                    (
                                        "manifestDigest",
                                        jstr(&format!("sha256:{}", i.manifest_digest)),
                                    ),
                                    ("origin", jopt(i.origin.as_deref())),
                                    ("skipped", tebako_json::Value::Bool(i.skipped)),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ]);
            println!("{}", tebako_json::to_string(&doc));
        } else {
            println!(
                "oci import: {} -> tfs+oci://{host}/{repo} — {} artifact(s)",
                layout_path.display(),
                imported.len()
            );
            for item in &imported {
                let state = if item.skipped {
                    "idempotent skip"
                } else {
                    "pushed"
                };
                println!(
                    "  {} {} -> {} ({state})",
                    class_name(item.class),
                    item.tag,
                    item.origin.as_deref().unwrap_or("-")
                );
            }
        }
        return Ok(());
    }
    // --offline-store <dir>: materialize a TEBAKO_HOME-shaped store tree.
    let store = opts.offline_store.clone().expect("checked in parse_import");
    let outcome = materialize_offline_store(&root, &entries, &store)?;
    if opts.json {
        let doc = jobj(vec![
            ("oci_layout_schema", jnum(OCI_LAYOUT_SCHEMA)),
            ("command", jstr("import")),
            ("layout", jstr(&layout_path.display().to_string())),
            (
                "destination",
                jobj(vec![("offlineStore", jstr(&store.display().to_string()))]),
            ),
            (
                "materialized",
                tebako_json::Value::Array(
                    outcome
                        .materialized
                        .iter()
                        .map(|m| {
                            jobj(vec![
                                ("class", jstr(m.class)),
                                ("name", jstr(&m.name)),
                                ("version", jstr(&m.version)),
                                ("path", jstr(&m.path.display().to_string())),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "skipped",
                tebako_json::Value::Array(
                    outcome
                        .skipped
                        .iter()
                        .map(|s| {
                            jobj(vec![
                                ("tag", jstr(&s.tag)),
                                ("class", jstr(s.class)),
                                ("reason", jstr(&s.reason)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ]);
        println!("{}", tebako_json::to_string(&doc));
    } else {
        println!(
            "oci import: {} -> offline store {} — {} materialized, {} not store artifacts",
            layout_path.display(),
            store.display(),
            outcome.materialized.len(),
            outcome.skipped.len()
        );
        for item in &outcome.materialized {
            println!(
                "  {} {} {} -> {}",
                item.class,
                item.name,
                item.version,
                item.path.display()
            );
        }
        for item in &outcome.skipped {
            println!("  note: {} {} — {}", item.class, item.tag, item.reason);
        }
    }
    Ok(())
}

/// The migration import lane (spec 38 §15): a foreign OCI image or a
/// PyInstaller one-file archive becomes a payload `.tfs` slice with a
/// generated in-image manifest.
fn run_import_slice(
    opts: &ImportOptions,
    kind: crate::oci_interop::ImportSourceKind,
    source: &str,
) -> Result<(), TebakoError> {
    let out = opts.out.clone().expect("checked in parse_import");
    let report = crate::oci_interop::import_slice(
        kind,
        source,
        &out,
        opts.name.as_deref(),
        opts.version.as_deref(),
        opts.entry.as_deref(),
    )?;
    if opts.json {
        let doc = jobj(vec![
            ("oci_layout_schema", jnum(OCI_LAYOUT_SCHEMA)),
            ("command", jstr("import")),
            ("lane", jstr(report.lane)),
            ("source", jstr(&report.source)),
            (
                "sourceKind",
                jstr(match report.kind {
                    crate::oci_interop::ImportSourceKind::Oci => "oci",
                    crate::oci_interop::ImportSourceKind::PyInstaller => "pyinstaller",
                    crate::oci_interop::ImportSourceKind::AppImage => "appimage",
                }),
            ),
            ("out", jstr(&report.out.display().to_string())),
            ("name", jstr(&report.name)),
            ("version", jstr(&report.version)),
            (
                "sliceSha256",
                jstr(&format!("sha256:{}", report.slice_sha256)),
            ),
            ("treeHash", jstr(&report.tree_hash)),
            (
                "entrypoint",
                jobj(vec![
                    ("name", jstr(&report.entrypoint_name)),
                    ("path", jstr(&report.entrypoint_path)),
                ]),
            ),
            (
                "notes",
                tebako_json::Value::Array(report.notes.iter().map(|n| jstr(n)).collect()),
            ),
        ]);
        println!("{}", tebako_json::to_string(&doc));
    } else {
        println!(
            "oci import: {} -> {} ({} lane) — {} {}",
            report.source,
            report.out.display(),
            report.lane,
            report.name,
            report.version
        );
        println!("  slice sha256:{}", report.slice_sha256);
        println!(
            "  entrypoint {} -> {}",
            report.entrypoint_name, report.entrypoint_path
        );
        if !report.tree_hash.is_empty() {
            println!("  tree hash {}", report.tree_hash);
        }
        for note in &report.notes {
            println!("  note: {note}");
        }
    }
    Ok(())
}

struct MaterializedEntry {
    class: &'static str,
    name: String,
    version: String,
    path: PathBuf,
}

struct SkippedEntry {
    tag: String,
    class: &'static str,
    reason: String,
}

#[derive(Default)]
struct OfflineStoreOutcome {
    materialized: Vec<MaterializedEntry>,
    skipped: Vec<SkippedEntry>,
}

fn materialize_offline_store(
    root: &Path,
    entries: &[LayoutEntry],
    store: &Path,
) -> Result<OfflineStoreOutcome, TebakoError> {
    let mut outcome = OfflineStoreOutcome::default();
    for entry in entries {
        match entry.class {
            ArtifactClass::Payload => {
                let name = entry.annotations.name.clone().filter(|s| !s.is_empty());
                let version = entry.annotations.version.clone().filter(|s| !s.is_empty());
                let (Some(name), Some(version)) = (name, version) else {
                    return Err(err(
                        EX_TEBAKO_UNAVAILABLE,
                        format!(
                            "OciArtifactMalformed: layout entry '{}': a payload artifact materialized into an offline store needs the org.tebako.name and org.tebako.version annotations (the store's payloads/<name>/<version>.tfs key)",
                            entry.tag
                        ),
                    ));
                };
                let dir = store.join("payloads").join(&name);
                std::fs::create_dir_all(&dir).map_err(|e| {
                    err(
                        EX_TEBAKO_IO,
                        format!("cannot create {}: {e}", dir.display()),
                    )
                })?;
                let bytes = layout::read_blob(
                    root,
                    &entry.layer.digest,
                    entry.layer.size,
                    &format!("layout entry '{}'", entry.tag),
                )
                .map_err(map_layout)?;
                let path = dir.join(format!("{version}.tfs"));
                crate::publish::write_atomic(&path, &bytes)?;
                let sha_hex = entry
                    .layer
                    .digest_hex()
                    .ok_or_else(|| err(EX_TEBAKO_UNAVAILABLE, "the layer digest is not sha256"))?
                    .to_string();
                std::fs::write(
                    dir.join(format!("{version}.tfs.sha256")),
                    format!("{sha_hex}\n"),
                )
                .map_err(|e| {
                    err(
                        EX_TEBAKO_IO,
                        format!(
                            "cannot write the sha256 marker under {}: {e}",
                            dir.display()
                        ),
                    )
                })?;
                std::fs::write(
                    dir.join(format!("{version}.tfs.origin")),
                    format!("oci-layout@sha256:{}\n", entry.manifest_digest),
                )
                .map_err(|e| {
                    err(
                        EX_TEBAKO_IO,
                        format!(
                            "cannot write the origin marker under {}: {e}",
                            dir.display()
                        ),
                    )
                })?;
                if let Ok(Some(manifest_text)) =
                    crate::image_manifest::read_embedded_manifest(&path)
                {
                    std::fs::write(dir.join(format!("{version}.manifest.yaml")), manifest_text)
                        .map_err(|e| {
                            err(
                                EX_TEBAKO_IO,
                                format!(
                                    "cannot write the manifest mirror under {}: {e}",
                                    dir.display()
                                ),
                            )
                        })?;
                }
                outcome.materialized.push(MaterializedEntry {
                    class: "payload",
                    name,
                    version,
                    path,
                });
            }
            ArtifactClass::RuntimeBundle => {
                let shard = entry
                    .annotations
                    .runtime_shard
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| {
                        err(
                            EX_TEBAKO_UNAVAILABLE,
                            format!(
                                "OciArtifactMalformed: layout entry '{}': the runtime-bundle manifest carries no org.tebako.runtime.shard annotation — the offline store unpacks the bundle against its shard",
                                entry.tag
                            ),
                        )
                    })?;
                let (name, version, path) = materialize_runtime_bundle(root, entry, &shard, store)?;
                outcome.materialized.push(MaterializedEntry {
                    class: "runtime-bundle",
                    name,
                    version,
                    path,
                });
            }
            ArtifactClass::Signature => {
                // Signature siblings are verified by `tebako oci verify`
                // and consumed at fetch/install time; the store grammar
                // (spec 05 §3) has no signature artifact slot.
                outcome.skipped.push(SkippedEntry {
                    tag: entry.tag.clone(),
                    class: "signature",
                    reason: "the store's trust anchors are its .sha256 markers — signature siblings are verified at install time, not stored".to_string(),
                });
            }
            other => {
                outcome.skipped.push(SkippedEntry {
                    tag: entry.tag.clone(),
                    class: class_name(other),
                    reason: "registry-only artifact — the offline store materializes payloads and runtime bundles".to_string(),
                });
            }
        }
    }
    Ok(outcome)
}

/// Unpack one runtime-bundle artifact into the store's runtime entry
/// (spec 36 §4 / spec 05 §3 grammar): `runtimes/ruby-<lv>-<ver>-<triplet>/`
/// carrying the unpacked exe + env image + the trusted markers and the
/// `manifest.json` card (the shard normalized to the one-entry array).
fn materialize_runtime_bundle(
    root: &Path,
    entry: &LayoutEntry,
    shard_text: &str,
    store: &Path,
) -> Result<(String, String, PathBuf), TebakoError> {
    let shard = tebako_json::parse(shard_text).map_err(|e| {
        err(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "OciArtifactMalformed: layout entry '{}': the runtime shard is not valid JSON: {e}",
                entry.tag
            ),
        )
    })?;
    let field = |key: &str| -> Result<String, TebakoError> {
        shard
            .find(key)
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                err(
                    EX_TEBAKO_UNAVAILABLE,
                    format!(
                        "OciArtifactMalformed: layout entry '{}': the runtime shard carries no {key}",
                        entry.tag
                    ),
                )
            })
    };
    let lang_version = field("ruby_version")?;
    let tebako_version = field("tebako_version")?;
    let platform = field("platform")?;
    let exe_name = field("filename")?;
    let exe_sha = field("sha256")?.to_ascii_lowercase();
    let mut members = vec![crate::runtime_bundle::ExpectedMember {
        name: exe_name.clone(),
        sha256: exe_sha.clone(),
    }];
    let image_name = shard
        .find("image")
        .and_then(|i| i.find("filename"))
        .and_then(|v| v.as_string())
        .filter(|s| !s.is_empty());
    let image_sha = shard
        .find("image")
        .and_then(|i| i.find("sha256"))
        .and_then(|v| v.as_string())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());
    if let (Some(name), Some(sha)) = (&image_name, &image_sha) {
        members.push(crate::runtime_bundle::ExpectedMember {
            name: name.clone(),
            sha256: sha.clone(),
        });
    }
    let dll = shard.find("dll").and_then(|d| {
        let filename = d.find("filename").and_then(|v| v.as_string())?;
        let sha256 = d.find("sha256").and_then(|v| v.as_string())?;
        let install_as = d
            .find("install_as")
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| filename.clone());
        Some((filename, sha256.to_ascii_lowercase(), install_as))
    });
    if let Some((dll_name, dll_sha, _)) = &dll {
        members.push(crate::runtime_bundle::ExpectedMember {
            name: dll_name.clone(),
            sha256: dll_sha.clone(),
        });
    }
    let bundle_bytes = layout::read_blob(
        root,
        &entry.layer.digest,
        entry.layer.size,
        &format!("layout entry '{}'", entry.tag),
    )
    .map_err(map_layout)?;
    let bundle_hex = entry
        .layer
        .digest_hex()
        .ok_or_else(|| {
            err(
                EX_TEBAKO_UNAVAILABLE,
                "the bundle layer digest is not sha256",
            )
        })?
        .to_string();
    let dir = store
        .join("runtimes")
        .join(format!("ruby-{lang_version}-{tebako_version}-{platform}"));
    std::fs::create_dir_all(&dir).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", dir.display()),
        )
    })?;
    let scratch = tempfile::Builder::new()
        .prefix("tebako-oci-bundle-")
        .tempdir()
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot create a temp dir: {e}")))?;
    let bundle_path = scratch.path().join(format!("{bundle_hex}.tar.gz"));
    std::fs::write(&bundle_path, &bundle_bytes).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot stage the bundle {}: {e}", bundle_path.display()),
        )
    })?;
    let unpacked = crate::runtime_bundle::unpack_bundle(
        &bundle_path,
        entry.annotations.title.as_deref().unwrap_or(&entry.tag),
        &members,
        scratch.path(),
    )?;
    let origin = format!("oci-layout@sha256:{}#{}", entry.manifest_digest, entry.tag);
    for member in &unpacked {
        if member.name == exe_name {
            let dest = dir.join(&exe_name);
            place_store_file(&member.path, &dest, true)?;
            std::fs::write(dir.join("sha256"), format!("{exe_sha}\n"))
                .map_err(|e| err(EX_TEBAKO_IO, format!("cannot write the sha256 marker: {e}")))?;
            std::fs::write(dir.join("origin"), format!("{origin}\n"))
                .map_err(|e| err(EX_TEBAKO_IO, format!("cannot write the origin marker: {e}")))?;
        } else if image_name.as_deref() == Some(member.name.as_str()) {
            let dest = dir.join(&member.name);
            place_store_file(&member.path, &dest, false)?;
            let sha = image_sha.clone().unwrap_or_else(|| member.sha256.clone());
            std::fs::write(
                dir.join(format!("{}.sha256", member.name)),
                format!("{sha}  {}\n", member.name),
            )
            .map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot write the image sha256 marker: {e}"),
                )
            })?;
            std::fs::write(
                dir.join(format!("{}.origin", member.name)),
                format!("{origin}\n"),
            )
            .map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot write the image origin marker: {e}"),
                )
            })?;
        } else if let Some((dll_name, dll_sha, install_as)) = &dll {
            if member.name == *dll_name {
                let dest = dir.join(install_as);
                place_store_file(&member.path, &dest, false)?;
                std::fs::write(
                    dir.join(format!("{install_as}.sha256")),
                    format!("{dll_sha}  {install_as}\n"),
                )
                .map_err(|e| {
                    err(
                        EX_TEBAKO_IO,
                        format!("cannot write the dll sha256 marker: {e}"),
                    )
                })?;
                std::fs::write(
                    dir.join(format!("{install_as}.origin")),
                    format!("{origin}\n"),
                )
                .map_err(|e| {
                    err(
                        EX_TEBAKO_IO,
                        format!("cannot write the dll origin marker: {e}"),
                    )
                })?;
            }
        }
    }
    // The shard card rides into the entry exactly as a fetched one does
    // (the manifest.json one-entry array shape).
    std::fs::write(
        dir.join("manifest.json"),
        format!("[{}]\n", shard_text.trim()),
    )
    .map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot write the manifest.json card: {e}"),
        )
    })?;
    Ok((
        format!("ruby-{lang_version}-{tebako_version}-{platform}"),
        tebako_version,
        dir,
    ))
}

fn place_store_file(staged: &Path, dest: &Path, executable: bool) -> Result<(), TebakoError> {
    let bytes = std::fs::read(staged).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot read {}: {e}", staged.display()),
        )
    })?;
    crate::publish::write_atomic(dest, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = if executable { 0o755 } else { 0o444 };
        std::fs::set_permissions(dest, std::fs::Permissions::from_mode(mode)).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot chmod {}: {e}", dest.display()),
            )
        })?;
    }
    Ok(())
}
