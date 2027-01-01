//! `tebako oci import --image|--from-pyinstaller|--from-appimage`
//! (spec 38 §15, tebako#1460): the migration path INTO tebako —
//! a foreign OCI image, a PyInstaller one-file archive or an AppImage
//! becomes a payload `.tfs` slice (LimniFS, the spec 20 default) with a
//! generated in-image manifest at `/__tpkg__/manifest.yaml`.
//!
//! The importer never extracts on import: the slice is one image, read
//! through the tfs backends like any pressed payload. What it does is
//! apply the OCI layers (in order, with whiteouts) into a staging tree,
//! author the manifest from the image config (`Entrypoint`/`Cmd` → the
//! entrypoint, `Env`/`WorkingDir` → `identity.annotations` — the model
//! has no env field, and annotations are its lossless k/v slot), and
//! press the tree through the ONE image recipe ([`crate::image`]) —
//! `tfs mkimage`'s exact writer configuration, never a second one.
//!
//! Deliberate refusals, each a named error with its own exit class:
//! a non-tar layer (`OciImportUnsupportedLayer`), a foreign image
//! config (`OciImportUnsupportedConfig`), an image with no usable
//! entrypoint (`OciImportNoEntrypoint`), an index member that is not an
//! OCI image manifest (`OciImportUnsupportedImage`), a layer path that
//! escapes the tree (`OciImportUnsafePath`), a PyInstaller file without
//! its MEI cookie (`PyInstallerCookieMissing`) or with a malformed
//! archive (`PyInstallerArchiveMalformed`), an AppImage — type 1
//! (`AppImageType1Unsupported`) or type 2, whose payload is a SquashFS
//! filesystem no in-process reader of this toolchain serves
//! (`AppImageSquashfsUnsupported`).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use tebako_json::Value as JsonValue;
use tebako_oci::layout;
use tebako_oci::model::{Manifest, ShapeExpectation};

use crate::error::{plain_error, TebakoError};
use crate::options::PressImageFormat;

const EX_USAGE: i32 = 64;
const EX_TEBAKO_MANIFEST: i32 = 65;
const EX_TEBAKO_IO: i32 = 74;

/// The `--json` document key of the interop import (alias of the
/// air-gap verbs' schema: the same `oci_layout_schema: 1` family).
pub const OCI_INTEROP_SCHEMA: u32 = 1;

/// The standard OCI image manifest media type (`Manifest::parse`'s own
/// — named here for the refusal message).
const OCI_IMAGE_MANIFEST_MT: &str = "application/vnd.oci.image.manifest.v1+json";
/// The OCI image config media type (the `config` descriptor's).
const OCI_IMAGE_CONFIG_MT: &str = "application/vnd.oci.image.config.v1+json";
/// The two layer media types this toolchain applies: a plain tar and a
/// gzip-wrapped tar — both in-process (omnizip gzip + the tar crate).
const OCI_LAYER_TAR_MT: &str = "application/vnd.oci.image.layer.v1.tar";
const OCI_LAYER_TAR_GZIP_MT: &str = "application/vnd.oci.image.layer.v1.tar+gzip";

/// The PyInstaller archive cookie's magic (8 bytes, `MEI\014\013\012\013\016`).
const PYI_MAGIC: &[u8; 8] = b"MEI\x0c\x0b\x0a\x0b\x0e";
/// The cookie's fixed size (magic 8 + four u32 + 64-byte pylib name).
const PYI_COOKIE_LEN: usize = 88;

/// The whiteout prefix of the OCI layer spec.
const WHITEOUT_PREFIX: &str = ".wh.";
/// The opaque-directory whiteout name.
const WHITEOUT_OPAQUE: &str = ".wh..wh..opq";

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message.into(), code)
}

/// Which foreign shape the image source is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportSourceKind {
    /// An OCI image layout (directory or archive) or a `tfs+oci://`
    /// reference to a published tebako payload artifact.
    Oci,
    /// A PyInstaller one-file archive (the executable itself).
    PyInstaller,
    /// An AppImage (refused by name — see the module doc).
    AppImage,
}

/// What an import produced (the `--json` document and the banner both
/// render from this one record).
#[derive(Debug, Clone)]
pub struct SliceImport {
    pub kind: ImportSourceKind,
    pub source: String,
    pub out: PathBuf,
    pub name: String,
    pub version: String,
    /// The slice's sha256 (the transport identity),
    pub slice_sha256: String,
    /// The manifest's `identity.digest.tree_hash`.
    pub tree_hash: String,
    /// The entrypoint path inside the slice (absolute in-image path).
    pub entrypoint_path: String,
    /// The shim-registered entrypoint name.
    pub entrypoint_name: String,
    /// Which lane produced the slice: `payload-artifact` (a tebako
    /// payload artifact copied verbatim — the export round trip),
    /// `oci-image` (layers applied into a generated manifest) or
    /// `pyinstaller` (a one-file archive).
    pub lane: &'static str,
    pub notes: Vec<String>,
}

// ---------------------------------------------------------------------
// The entry point
// ---------------------------------------------------------------------

/// Import `source` into the payload slice at `out`. `name`/`version`
/// override the derived identity; `entry` overrides the entrypoint's
/// in-image path.
pub fn import_slice(
    kind: ImportSourceKind,
    source: &str,
    out: &Path,
    name: Option<&str>,
    version: Option<&str>,
    entry: Option<&str>,
) -> Result<SliceImport, TebakoError> {
    let mut notes = Vec::new();
    let report = match kind {
        ImportSourceKind::Oci => {
            if source.starts_with("tfs+oci://") {
                import_from_registry(source, out, name, version)?
            } else {
                let path = Path::new(source);
                if !path.exists() {
                    return Err(err(
                        EX_TEBAKO_IO,
                        format!(
                            "{} does not exist — name an OCI image layout directory, a layout archive (.tar|.tar.gz) or a tfs+oci:// reference",
                            path.display()
                        ),
                    ));
                }
                let (root, _temp) = crate::oci::materialize_layout(path)?;
                import_from_layout(&root, path, out, name, version, entry, &mut notes)?
            }
        }
        ImportSourceKind::PyInstaller => {
            let path = Path::new(source);
            if !path.is_file() {
                return Err(err(
                    EX_TEBAKO_IO,
                    format!(
                        "{} is not a file — name the PyInstaller one-file executable",
                        path.display()
                    ),
                ));
            }
            import_pyinstaller(path, out, name, version, &mut notes)?
        }
        ImportSourceKind::AppImage => {
            let path = Path::new(source);
            if !path.is_file() {
                return Err(err(
                    EX_TEBAKO_IO,
                    format!("{} is not a file — name the AppImage", path.display()),
                ));
            }
            return Err(import_appimage(path));
        }
    };
    let mut report = report;
    report.notes.append(&mut notes);
    Ok(report)
}

// ---------------------------------------------------------------------
// The registry lane: a published tebako payload artifact
// ---------------------------------------------------------------------

/// `tfs+oci://<host>/<repo>[:tag|@digest]` naming a tebako payload
/// artifact (§3's shape law: one layer, whose bytes ARE the `.tfs`).
/// A foreign container image on a registry fails the shape law by name
/// (`OciArtifactMalformed`) — the registry lane carries tebako
/// artifacts; container images travel as layouts.
fn import_from_registry(
    source: &str,
    out: &Path,
    name: Option<&str>,
    version: Option<&str>,
) -> Result<SliceImport, TebakoError> {
    let reference = tebako_resolve::Reference::parse(source)
        .map_err(|e| err(EX_USAGE, format!("invalid reference {source}: {e}")))?;
    let fetched = tebako_resolve::oci::fetch_artifact_full(
        &tebako_resolve::HttpTransport,
        &reference,
        None,
        ShapeExpectation::Class(tebako_resolve::ArtifactClass::Payload),
    )
    .map_err(crate::install::map_resolve)?;
    let sha = layout::sha256_hex(&fetched.layer_bytes);
    write_slice(out, &fetched.layer_bytes)?;
    let annotations = &fetched.annotations;
    let derived_name = annotations
        .name
        .clone()
        .unwrap_or_else(|| file_stem_or(out, "payload"));
    let derived_version = annotations
        .version
        .clone()
        .unwrap_or_else(|| "0.0.0".to_string());
    let embedded = crate::image_manifest::read_embedded_manifest(out)?;
    let (tree_hash, entrypoints) = manifest_facts(embedded.as_deref())?;
    let (entry_name, entry_path) = entrypoints
        .first()
        .cloned()
        .unwrap_or_else(|| (derived_name.clone(), String::new()));
    Ok(SliceImport {
        kind: ImportSourceKind::Oci,
        source: source.to_string(),
        out: out.to_path_buf(),
        name: name.unwrap_or(&derived_name).to_string(),
        version: version.unwrap_or(&derived_version).to_string(),
        slice_sha256: sha,
        tree_hash,
        entrypoint_path: entry_path,
        entrypoint_name: entry_name,
        lane: "payload-artifact",
        notes: Vec::new(),
    })
}

// ---------------------------------------------------------------------
// The layout lane
// ---------------------------------------------------------------------

fn import_from_layout(
    root: &Path,
    shown: &Path,
    out: &Path,
    name: Option<&str>,
    version: Option<&str>,
    entry: Option<&str>,
    notes: &mut Vec<String>,
) -> Result<SliceImport, TebakoError> {
    let index = layout::read_index(root).map_err(crate::oci::map_layout)?;
    if index.is_empty() {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "OciImportUnsupportedImage: the layout {} carries no index entries",
                shown.display()
            ),
        ));
    }
    // Pick the image manifest: the first index entry whose blob is an
    // OCI image manifest. Nested indexes are skipped; an entry naming a
    // non-manifest media type is the named refusal only when NOTHING
    // else is a candidate.
    let mut chosen: Option<(layout::IndexDescriptor, Manifest, Vec<u8>)> = None;
    let mut foreign_media: Vec<String> = Vec::new();
    for descriptor in &index {
        if descriptor.media_type != tebako_oci::MANIFEST_MT {
            foreign_media.push(format!(
                "{} ({})",
                descriptor.ref_name, descriptor.media_type
            ));
            continue;
        }
        let bytes = layout::read_blob(
            root,
            &descriptor.digest,
            descriptor.size,
            &format!("index entry '{}'", descriptor.ref_name),
        )
        .map_err(crate::oci::map_layout)?;
        let manifest = Manifest::parse(&bytes).map_err(|reason| {
            err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "OciImportUnsupportedImage: index entry '{}': {reason} — only OCI image manifests ({OCI_IMAGE_MANIFEST_MT}) import",
                    descriptor.ref_name
                ),
            )
        })?;
        chosen = Some((descriptor.clone(), manifest, bytes));
        break;
    }
    let Some((descriptor, manifest, _bytes)) = chosen else {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "OciImportUnsupportedImage: the layout {} carries no OCI image manifest ({OCI_IMAGE_MANIFEST_MT}); entries: {}",
                shown.display(),
                foreign_media.join(", ")
            ),
        ));
    };
    let ref_name = descriptor.ref_name.as_str();
    // The tebako payload artifact lane (the `export` round trip): the
    // slice IS the one layer verbatim — no extraction, digest parity.
    if manifest.artifact_type.as_deref() == Some("application/vnd.tebako.tfs.v1") {
        let layer = manifest
            .validate_shape(ShapeExpectation::Class(
                tebako_resolve::ArtifactClass::Payload,
            ))
            .map_err(|reason| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!("OciArtifactMalformed: layout entry '{ref_name}': {reason}"),
                )
            })?;
        let layer_bytes = layout::read_blob(
            root,
            &layer.digest,
            layer.size,
            &format!("layout entry '{ref_name}'"),
        )
        .map_err(crate::oci::map_layout)?;
        let sha = layout::sha256_hex(&layer_bytes);
        write_slice(out, &layer_bytes)?;
        let embedded = crate::image_manifest::read_embedded_manifest(out)?;
        let (tree_hash, entrypoints) = manifest_facts(embedded.as_deref())?;
        let (entry_name, entry_path) = entrypoints
            .first()
            .cloned()
            .unwrap_or_else(|| (file_stem_or(out, "payload"), String::new()));
        let ann = &manifest.annotations;
        let derived_name = ann
            .name
            .clone()
            .unwrap_or_else(|| file_stem_or(out, "payload"));
        let derived_version = ann.version.clone().unwrap_or_else(|| "0.0.0".to_string());
        return Ok(SliceImport {
            kind: ImportSourceKind::Oci,
            source: shown.display().to_string(),
            out: out.to_path_buf(),
            name: name.unwrap_or(&derived_name).to_string(),
            version: version.unwrap_or(&derived_version).to_string(),
            slice_sha256: sha,
            tree_hash,
            entrypoint_path: entry_path,
            entrypoint_name: entry_name,
            lane: "payload-artifact",
            notes: Vec::new(),
        });
    }
    if manifest.artifact_type.is_some() {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "OciImportUnsupportedImage: index entry '{ref_name}' is a tebako artifact of type '{}', not a payload artifact or an OCI image manifest",
                manifest.artifact_type.as_deref().unwrap_or("")
            ),
        ));
    }
    import_oci_image(
        root,
        shown,
        &descriptor,
        &manifest,
        out,
        name,
        version,
        entry,
        notes,
    )
}

/// Author the slice from a generic OCI image manifest: apply its layers
/// into a staging tree, derive the entrypoint from the image config,
/// write the generated manifest and press the LimniFS image.
#[allow(clippy::too_many_arguments)]
fn import_oci_image(
    root: &Path,
    shown: &Path,
    descriptor: &layout::IndexDescriptor,
    manifest: &Manifest,
    out: &Path,
    name: Option<&str>,
    version: Option<&str>,
    entry: Option<&str>,
    notes: &mut Vec<String>,
) -> Result<SliceImport, TebakoError> {
    if manifest.config.media_type != OCI_IMAGE_CONFIG_MT {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "OciImportUnsupportedConfig: the image config media type is '{}', not {OCI_IMAGE_CONFIG_MT}",
                manifest.config.media_type
            ),
        ));
    }
    let config_bytes = layout::read_blob(
        root,
        &manifest.config.digest,
        manifest.config.size,
        "the image config",
    )
    .map_err(crate::oci::map_layout)?;
    let config_text = std::str::from_utf8(&config_bytes).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("OciImportUnsupportedConfig: {e}"),
        )
    })?;
    let config_doc = tebako_json::parse(config_text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("OciImportUnsupportedConfig: {e}"),
        )
    })?;
    let image_config = config_doc.find("config");

    if manifest.layers.is_empty() {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "OciImportUnsupportedImage: the image manifest in {} carries no layers",
                shown.display()
            ),
        ));
    }
    for (i, layer) in manifest.layers.iter().enumerate() {
        if !matches!(
            layer.media_type.as_str(),
            OCI_LAYER_TAR_MT | OCI_LAYER_TAR_GZIP_MT
        ) {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "OciImportUnsupportedLayer: layer {i} of {} is '{}' — this toolchain applies uncompressed tar ({OCI_LAYER_TAR_MT}) and gzip tar ({OCI_LAYER_TAR_GZIP_MT}) layers in-process; zstd, foreign and non-distributable layers are refused by name",
                    shown.display(),
                    layer.media_type
                ),
            ));
        }
    }

    let staging = tempfile::Builder::new()
        .prefix("tebako-oci-import-")
        .tempdir()
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot create a staging dir: {e}")))?;
    let tree = staging.path().join("tree");
    std::fs::create_dir_all(&tree)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot create the staging tree: {e}")))?;
    for (i, layer) in manifest.layers.iter().enumerate() {
        let bytes = layout::read_blob(
            root,
            &layer.digest,
            layer.size,
            &format!("layer {i} ({})", layer.digest),
        )
        .map_err(crate::oci::map_layout)?;
        let gzipped = layer.media_type == OCI_LAYER_TAR_GZIP_MT;
        apply_layer(&tree, &bytes, gzipped, i)?;
        notes.push(format!(
            "layer {i} applied: {} bytes, sha256:{}",
            layer.size,
            layer
                .digest
                .strip_prefix("sha256:")
                .unwrap_or(&layer.digest)
        ));
    }

    // The entrypoint: the image config's Entrypoint (+ Cmd), or Cmd
    // alone (the OCI/Docker default: with no ENTRYPOINT the first Cmd
    // element is the program).
    let argv = entry_argv(image_config, entry)?;
    let program = argv.first().cloned().unwrap_or_default();
    let resolved = resolve_entry(&tree, &program, deselect_entry(entry))?;
    let entry_name = shim_name(&resolved.1);
    let args_default: Vec<String> = if entry.is_some() {
        // `--entry` named the program: the config's Cmd are the args.
        config_strings(image_config, "Cmd")
    } else {
        argv.iter().skip(1).cloned().collect()
    };

    // Identity derived from the layout: --name / --version first, then
    // the index ref name (`name:version`), the image config's OCI
    // version label, and the output file stem.
    let (ref_name, ref_version) = match descriptor.ref_name.rsplit_once(':') {
        Some((n, v)) if !n.is_empty() && !v.is_empty() => (n.to_string(), Some(v.to_string())),
        _ => (descriptor.ref_name.clone(), None),
    };
    let label_version = image_config
        .and_then(|c| c.find("Labels"))
        .and_then(|labels| labels.find("org.opencontainers.image.version"))
        .and_then(|v| v.as_string());
    let derived_name = if ref_name.is_empty() {
        file_stem_or(out, "payload")
    } else {
        ref_name
    };
    let derived_version = ref_version
        .or(label_version)
        .unwrap_or_else(|| "0.0.0".to_string());
    let slice_name = name.unwrap_or(&derived_name).to_string();
    let slice_version = version.unwrap_or(&derived_version).to_string();

    // Env / WorkingDir: the manifest model has no environment field;
    // `identity.annotations` is its lossless k/v slot (spec 03 §2.1).
    let mut annotations: BTreeMap<String, serde_norway::Value> = BTreeMap::new();
    if let Some(items) = image_config
        .and_then(|c| c.find("Env"))
        .and_then(|v| match v {
            JsonValue::Array(items) => Some(items),
            _ => None,
        })
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_string())
                .map(serde_norway::Value::String)
                .collect::<Vec<_>>()
        })
    {
        if !items.is_empty() {
            annotations.insert("oci.env".to_string(), serde_norway::Value::Sequence(items));
        }
    }
    if let Some(dir) = image_config
        .and_then(|c| c.find("WorkingDir"))
        .and_then(|v| v.as_string())
        .filter(|d| !d.is_empty())
    {
        annotations.insert(
            "oci.working_dir".to_string(),
            serde_norway::Value::String(dir.to_string()),
        );
    }

    let manifest_text = author_manifest(
        &slice_name,
        &slice_version,
        &entry_name,
        &resolved.1,
        &args_default,
        annotations,
    )?;
    write_manifest_into_tree(&tree, &manifest_text)?;
    crate::image::build_image_silent_at(
        out,
        &tree,
        PressImageFormat::Limnifs,
        &Default::default(),
        None,
    )?;
    let (slice_sha256, tree_hash) = slice_facts(out)?;
    Ok(SliceImport {
        kind: ImportSourceKind::Oci,
        source: shown.display().to_string(),
        out: out.to_path_buf(),
        name: slice_name,
        version: slice_version,
        slice_sha256,
        tree_hash,
        entrypoint_path: resolved.1,
        entrypoint_name: entry_name,
        lane: "oci-image",
        notes: Vec::new(),
    })
}

/// The `argv` the image config names: `Entrypoint + Cmd` when an
/// entrypoint is declared, `Cmd` alone otherwise. An image carrying
/// neither is the named refusal — an image with no usable entrypoint.
fn entry_argv(
    image_config: Option<&JsonValue>,
    override_entry: Option<&str>,
) -> Result<Vec<String>, TebakoError> {
    let entrypoint = config_strings(image_config, "Entrypoint");
    let cmd = config_strings(image_config, "Cmd");
    let mut argv = Vec::new();
    if !entrypoint.is_empty() {
        argv.extend(entrypoint);
        argv.extend(cmd);
    } else {
        argv.extend(cmd);
    }
    if override_entry.is_some() {
        // The operator named the entrypoint: the config's argv only
        // contributes the default args.
        return Ok(argv);
    }
    if argv.is_empty() || argv[0].is_empty() {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            "OciImportNoEntrypoint: the image config declares neither Entrypoint nor Cmd — nothing to run; pass --entry <in-image path> to name the entrypoint explicitly",
        ));
    }
    Ok(argv)
}

/// One string-list field of the image config's `config` object
/// (`Entrypoint`, `Cmd`, `Env`).
fn config_strings(image_config: Option<&JsonValue>, key: &str) -> Vec<String> {
    image_config
        .and_then(|c| c.find(key))
        .and_then(|v| match v {
            JsonValue::Array(items) => Some(items),
            _ => None,
        })
        .map(|items| items.iter().filter_map(|v| v.as_string()).collect())
        .unwrap_or_default()
}

/// `deselect_entry`: the override is handled by [`resolve_entry`].
fn deselect_entry(entry: Option<&str>) -> Option<&str> {
    entry
}

/// Resolve the program to an in-tree path: `Ok((resolved_host_path,
/// in_image_path))`. An absolute in-image path resolves against the
/// tree root; a bare name is searched on the standard binary
/// directories; `--entry` overrides the config's argv[0].
fn resolve_entry(
    tree: &Path,
    program: &str,
    override_entry: Option<&str>,
) -> Result<(PathBuf, String), TebakoError> {
    let mut candidates: Vec<String> = Vec::new();
    let mut push = |p: &str| {
        let normalized = normalize_in_image(p);
        if !normalized.is_empty() && !candidates.contains(&normalized) {
            candidates.push(normalized);
        }
    };
    match override_entry {
        Some(path) => push(path),
        None => {
            if program.starts_with('/') {
                push(program);
            } else {
                push(&format!("/{program}"));
                for dir in ["bin", "usr/bin", "usr/local/bin", "sbin", "usr/sbin"] {
                    push(&format!("/{dir}/{program}"));
                }
            }
        }
    }
    for candidate in &candidates {
        let host = tree.join(candidate.trim_start_matches('/'));
        if host.is_file() {
            return Ok((host, candidate.clone()));
        }
    }
    Err(err(
        EX_TEBAKO_MANIFEST,
        format!(
            "OciImportNoEntrypoint: the entrypoint {program:?} resolves to no file in the image (tried: {}); pass --entry <in-image path> to name it explicitly",
            candidates.join(", ")
        ),
    ))
}

/// Normalize an in-image path: POSIX separators, one leading `/`, no
/// `.` or `..` segments (an in-image escape is the named refusal).
fn normalize_in_image(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("/{}", parts.join("/"))
    }
}

/// The shim-name grammar (spec 07 §1a): `[a-z0-9][a-z0-9_-]*`. A
/// foreign program name is normalized deterministically (lowercased,
/// every character outside the grammar folded to `-`, leading `-`
/// dropped); a name that folds to nothing is `app`.
fn shim_name(program_base: &str) -> String {
    let base = Path::new(program_base)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| program_base.to_string());
    let mut out = String::new();
    let mut last_dash = false;
    for ch in base.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-' {
            out.push(ch);
            last_dash = ch == '-';
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "app".to_string()
    } else {
        trimmed
    }
}

// ---------------------------------------------------------------------
// Layer application (in-process tar; whiteouts per the OCI layer spec)
// ---------------------------------------------------------------------

/// Apply one layer's bytes into `tree`: pass 1 removes the whiteout
/// paths (`.wh.<name>` deletes the name; `.wh..wh..opq` empties the
/// directory), pass 2 unpacks every remaining entry. Entries that
/// escape the tree, and anything but files, directories, symlinks and
/// hardlinks, are the named refusals.
fn apply_layer(
    tree: &Path,
    bytes: &[u8],
    gzipped: bool,
    layer_index: usize,
) -> Result<(), TebakoError> {
    let open = || -> Result<Box<dyn Read>, TebakoError> {
        let cursor = std::io::Cursor::new(bytes);
        if gzipped {
            // The gzip reader reads lazily; the tar reader drives it.
            Ok(Box::new(omnizip::archive_core::formats::gzip::gzip_reader(
                cursor,
            )))
        } else {
            Ok(Box::new(cursor))
        }
    };

    // Pass 1: whiteouts.
    {
        let mut archive = tar::Archive::new(open()?);
        let entries = archive.entries().map_err(|e| layer_err(layer_index, e))?;
        for entry in entries {
            let entry = entry.map_err(|e| layer_err(layer_index, e))?;
            let raw = entry
                .path()
                .map_err(|e| layer_err(layer_index, e))?
                .to_string_lossy()
                .into_owned();
            let normalized = normalize_relative(&raw, layer_index)?;
            let Some((parent, base)) = split_parent(&normalized) else {
                continue;
            };
            if base == WHITEOUT_OPAQUE {
                let dir = tree.join(&parent);
                if dir.is_dir() {
                    for child in std::fs::read_dir(&dir).map_err(|e| {
                        err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display()))
                    })? {
                        let child = child.map_err(|e| {
                            err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display()))
                        })?;
                        remove_path(&child.path())?;
                    }
                }
            } else if let Some(target) = base.strip_prefix(WHITEOUT_PREFIX) {
                let path = if parent.is_empty() {
                    tree.join(target)
                } else {
                    tree.join(&parent).join(target)
                };
                remove_path(&path)?;
            }
        }
    }

    // Pass 2: the entries themselves.
    let mut archive = tar::Archive::new(open()?);
    let entries = archive.entries().map_err(|e| layer_err(layer_index, e))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| layer_err(layer_index, e))?;
        let raw = entry
            .path()
            .map_err(|e| layer_err(layer_index, e))?
            .to_string_lossy()
            .into_owned();
        let normalized = normalize_relative(&raw, layer_index)?;
        if normalized.is_empty() {
            continue;
        }
        let base = normalized.rsplit('/').next().unwrap_or(&normalized);
        if base == WHITEOUT_OPAQUE || base.starts_with(WHITEOUT_PREFIX) {
            continue;
        }
        let kind = entry.header().entry_type();
        let is_allowed =
            kind.is_file() || kind.is_dir() || kind.is_symlink() || kind.is_hard_link();
        if !is_allowed {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "OciImportUnsupportedLayer: layer {layer_index} entry '{normalized}' is not a file, directory, symlink or hardlink — device nodes and FIFOs have no tebako slice representation"
                ),
            ));
        }
        entry.set_preserve_mtime(false);
        entry.set_preserve_permissions(true);
        let unpacked = entry
            .unpack_in(tree)
            .map_err(|e| layer_err(layer_index, e))?;
        if !unpacked {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "OciImportUnsafePath: layer {layer_index} entry '{raw}' escapes the staging tree"
                ),
            ));
        }
    }
    Ok(())
}

fn layer_err(layer_index: usize, e: std::io::Error) -> TebakoError {
    err(
        EX_TEBAKO_MANIFEST,
        format!("OciImportUnsupportedLayer: layer {layer_index} is not a readable tar stream: {e}"),
    )
}

/// Normalize a tar entry path: POSIX separators, no leading `/`, no
/// `.` segments, no `..` (the named escape refusal), empty = the root.
fn normalize_relative(raw: &str, layer_index: usize) -> Result<String, TebakoError> {
    let mut parts: Vec<&str> = Vec::new();
    for part in raw.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                    "OciImportUnsafePath: layer {layer_index} entry '{raw}' carries a '..' segment"
                ),
                ))
            }
            other => parts.push(other),
        }
    }
    Ok(parts.join("/"))
}

fn split_parent(path: &str) -> Option<(&str, &str)> {
    if path.is_empty() {
        return None;
    }
    match path.rsplit_once('/') {
        Some((parent, base)) => Some((parent, base)),
        None => Some(("", path)),
    }
}

fn remove_path(path: &Path) -> Result<(), TebakoError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot remove {}: {e}", path.display()),
            )
        }),
        Ok(_) => std::fs::remove_file(path).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot remove {}: {e}", path.display()),
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(err(
            EX_TEBAKO_IO,
            format!("cannot stat {}: {e}", path.display()),
        )),
    }
}

// ---------------------------------------------------------------------
// PyInstaller one-file archives
// ---------------------------------------------------------------------

/// Import a PyInstaller one-file executable: the bootloader executable
/// becomes the slice's entrypoint (`/bin/<name>`) — it reads its own
/// appended archive and runs the bundled app — and its CArchive members
/// are extracted into `/app` as the slice's data tree. The archive is
/// the MEI cookie (the last 88 bytes) + the TOC it points at (the
/// PyInstaller archive format: `!8sIIII64s` cookie, `!iIIIBB` TOC
/// headers, zlib-compressed members inflating in-process through
/// omnizip's RFC 1951 decoder).
fn import_pyinstaller(
    path: &Path,
    out: &Path,
    name: Option<&str>,
    version: Option<&str>,
    notes: &mut Vec<String>,
) -> Result<SliceImport, TebakoError> {
    let bytes = std::fs::read(path)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read {}: {e}", path.display())))?;
    let archive = PyiArchive::parse(&bytes, path)?;
    notes.push(format!(
        "PyInstaller archive: package length {}, TOC at {}, {} member(s), Python {}",
        archive.package_length,
        archive.toc_offset,
        archive.members.len(),
        archive.pyvers
    ));

    let staging = tempfile::Builder::new()
        .prefix("tebako-pyi-import-")
        .tempdir()
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot create a staging dir: {e}")))?;
    let tree = staging.path().join("tree");
    std::fs::create_dir_all(tree.join("bin"))
        .and_then(|()| std::fs::create_dir_all(tree.join("app")))
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot create the staging tree: {e}")))?;

    let slice_name = name
        .map(str::to_string)
        .unwrap_or_else(|| file_stem_or(path, "app"));
    let exe_name = if slice_name.is_empty() {
        "app".to_string()
    } else {
        slice_name.clone()
    };
    // The bootloader exe: the original bytes (it carries its own
    // archive; the slice entry runs it as-is).
    let exe_in_image = format!("/bin/{}", shim_name(&exe_name));
    let exe_host = tree.join(exe_in_image.trim_start_matches('/'));
    std::fs::write(&exe_host, &bytes).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot write {}: {e}", exe_host.display()),
        )
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&exe_host, std::fs::Permissions::from_mode(0o755));
    }

    // The members under /app: types 'n'/'o' (runtime options) and 'd'
    // (dependency lists) are interpreter metadata, not payload data —
    // skipped with a note rather than fabricated into files.
    let mut skipped = 0usize;
    for member in &archive.members {
        let typecode = member.typecode;
        if matches!(typecode, b'n' | b'o' | b'd') {
            skipped += 1;
            continue;
        }
        let body = archive.member_bytes(member)?;
        let rel = normalize_relative(&member.name, 0)?;
        if rel.is_empty() {
            continue;
        }
        let dest = tree.join("app").join(&rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot create {}: {e}", parent.display()),
                )
            })?;
        }
        std::fs::write(&dest, &body).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot write {}: {e}", dest.display()),
            )
        })?;
    }
    if skipped > 0 {
        notes.push(format!(
            "{skipped} PyInstaller interpreter-metadata member(s) (runtime options / dependency lists) carry no payload file and are not extracted"
        ));
    }

    let slice_version = version.unwrap_or("0.0.0").to_string();
    let manifest_text = author_manifest(
        &slice_name,
        &slice_version,
        &shim_name(&exe_name),
        &exe_in_image,
        &[],
        BTreeMap::new(),
    )?;
    write_manifest_into_tree(&tree, &manifest_text)?;
    crate::image::build_image_silent_at(
        out,
        &tree,
        PressImageFormat::Limnifs,
        &Default::default(),
        None,
    )?;
    let (slice_sha256, tree_hash) = slice_facts(out)?;
    Ok(SliceImport {
        kind: ImportSourceKind::PyInstaller,
        source: path.display().to_string(),
        out: out.to_path_buf(),
        name: slice_name,
        version: slice_version,
        slice_sha256,
        tree_hash,
        entrypoint_path: exe_in_image,
        entrypoint_name: shim_name(&exe_name),
        lane: "pyinstaller",
        notes: Vec::new(),
    })
}

/// One TOC member of a PyInstaller CArchive.
#[derive(Debug)]
struct PyiMember {
    name: String,
    offset: usize,
    compressed_length: usize,
    uncompressed_length: usize,
    compress_flag: u8,
    typecode: u8,
}

/// A parsed PyInstaller one-file archive.
#[derive(Debug)]
struct PyiArchive<'a> {
    bytes: &'a [u8],
    package_length: usize,
    toc_offset: usize,
    pyvers: u32,
    members: Vec<PyiMember>,
}

impl<'a> PyiArchive<'a> {
    fn parse(bytes: &'a [u8], path: &Path) -> Result<PyiArchive<'a>, TebakoError> {
        if bytes.len() < PYI_COOKIE_LEN {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "PyInstallerCookieMissing: {} is {} bytes — shorter than the {PYI_COOKIE_LEN}-byte PyInstaller archive cookie",
                    path.display(),
                    bytes.len()
                ),
            ));
        }
        let cookie = &bytes[bytes.len() - PYI_COOKIE_LEN..];
        if &cookie[..8] != PYI_MAGIC {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "PyInstallerCookieMissing: {} does not end with the PyInstaller MEI archive cookie — not a one-file archive (a one-dir bundle or another packager's executable is not this importer's shape)",
                    path.display()
                ),
            ));
        }
        let u32_at = |off: usize| -> u32 {
            u32::from_be_bytes([
                cookie[off],
                cookie[off + 1],
                cookie[off + 2],
                cookie[off + 3],
            ])
        };
        let package_length = u32_at(8) as usize;
        let toc_offset = u32_at(12) as usize;
        let toc_length = u32_at(16) as usize;
        let pyvers = u32_at(20);
        if package_length == 0 || package_length > bytes.len() {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "PyInstallerArchiveMalformed: {}: the cookie's package length {package_length} disagrees with the {} byte file",
                    path.display(),
                    bytes.len()
                ),
            ));
        }
        let archive_start = bytes.len() - package_length;
        let toc_start = archive_start
            .checked_add(toc_offset)
            .filter(|s| *s <= bytes.len())
            .ok_or_else(|| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "PyInstallerArchiveMalformed: {}: the TOC offset {toc_offset} lies outside the archive",
                        path.display()
                    ),
                )
            })?;
        let toc_end = toc_start.checked_add(toc_length).filter(|e| *e <= bytes.len()).ok_or_else(|| {
            err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "PyInstallerArchiveMalformed: {}: the TOC length {toc_length} runs past the archive end",
                    path.display()
                ),
            )
        })?;
        let mut members = Vec::new();
        let mut pos = toc_start;
        while pos + 18 <= toc_end {
            let u32_at_toc = |off: usize| -> u32 {
                u32::from_be_bytes([
                    bytes[pos + off],
                    bytes[pos + off + 1],
                    bytes[pos + off + 2],
                    bytes[pos + off + 3],
                ])
            };
            let entry_length = u32_at_toc(0) as usize;
            let offset = u32_at_toc(4) as usize;
            let compressed_length = u32_at_toc(8) as usize;
            let uncompressed_length = u32_at_toc(12) as usize;
            let compress_flag = bytes[pos + 16];
            let typecode = bytes[pos + 17];
            if entry_length < 18 || pos + entry_length > toc_end {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "PyInstallerArchiveMalformed: {}: a TOC entry at offset {} declares a length ({entry_length}) that runs past the TOC",
                        path.display(),
                        pos - toc_start
                    ),
                ));
            }
            let name_bytes = &bytes[pos + 18..pos + entry_length];
            let name_end = name_bytes
                .iter()
                .position(|b| *b == 0)
                .unwrap_or(name_bytes.len());
            let name = String::from_utf8_lossy(&name_bytes[..name_end]).into_owned();
            let member_start = archive_start.checked_add(offset).filter(|s| {
                s.checked_add(compressed_length)
                    .map(|e| e <= bytes.len())
                    .unwrap_or(false)
            });
            if member_start.is_none() {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "PyInstallerArchiveMalformed: {}: member '{name}' (offset {offset}, {compressed_length} bytes) lies outside the archive",
                        path.display()
                    ),
                ));
            }
            if compress_flag > 1 {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "PyInstallerArchiveMalformed: {}: member '{name}' declares an unknown compression flag {compress_flag}",
                        path.display()
                    ),
                ));
            }
            members.push(PyiMember {
                name,
                offset: archive_start + offset,
                compressed_length,
                uncompressed_length,
                compress_flag,
                typecode,
            });
            pos += entry_length;
        }
        if pos != toc_end {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "PyInstallerArchiveMalformed: {}: the TOC ends {} byte(s) past its declared length",
                    path.display(),
                    toc_end - pos
                ),
            ));
        }
        Ok(PyiArchive {
            bytes,
            package_length,
            toc_offset,
            pyvers,
            members,
        })
    }

    /// The member's bytes: stored verbatim when `compress_flag` is 0,
    /// else inflated from the member's zlib stream (2-byte zlib header +
    /// RFC 1951 DEFLATE; omnizip's decoder is the workspace's one).
    fn member_bytes(&self, member: &PyiMember) -> Result<Vec<u8>, TebakoError> {
        let raw = &self.bytes[member.offset..member.offset + member.compressed_length];
        if member.compress_flag == 0 {
            return Ok(raw.to_vec());
        }
        if raw.len() < 2 {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "PyInstallerArchiveMalformed: member '{}' is marked compressed but is {} byte(s)",
                    member.name,
                    raw.len()
                ),
            ));
        }
        let cmf = raw[0];
        let flg = raw[1];
        if cmf & 0x0f != 8 {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "PyInstallerArchiveMalformed: member '{}' is not a zlib stream (CMF 0x{cmf:02x})",
                    member.name
                ),
            ));
        }
        if flg & 0x20 != 0 {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "PyInstallerArchiveMalformed: member '{}' is a preset-dictionary zlib stream — unsupported",
                    member.name
                ),
            ));
        }
        let inflated = omnizip::libdeflate::inflate::inflate(&raw[2..], member.uncompressed_length)
            .map_err(|e| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "PyInstallerArchiveMalformed: member '{}' does not inflate: {e}",
                        member.name
                    ),
                )
            })?;
        if inflated.len() != member.uncompressed_length {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "PyInstallerArchiveMalformed: member '{}' inflated to {} bytes, the TOC declares {}",
                    member.name,
                    inflated.len(),
                    member.uncompressed_length
                ),
            ));
        }
        Ok(inflated)
    }
}

// ---------------------------------------------------------------------
// AppImage — refused by name
// ---------------------------------------------------------------------

/// The AppImage importer's verdict: every AppImage payload is either an
/// ISO 9660 image (type 1) or a SquashFS filesystem (type 2); no
/// in-process reader of this toolchain serves either as a slice source
/// (the tfs SquashFS backend is a mount backend, optional and POSIX
/// only — never the writer this importer needs), so the shape is
/// refused by name with the reason.
fn import_appimage(path: &Path) -> TebakoError {
    let mut head = [0u8; 12];
    let read = std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut head).map(|()| true))
        .unwrap_or(false);
    if !read || &head[..4] != b"\x7fELF" {
        return err(
            EX_TEBAKO_MANIFEST,
            format!(
                "AppImageNotElf: {} does not start with the ELF magic — not an AppImage type 1 or type 2 payload",
                path.display()
            ),
        );
    }
    let appimage_type = head[8];
    match appimage_type {
        1 => err(
            EX_TEBAKO_MANIFEST,
            format!(
                "AppImageType1Unsupported: {} is an AppImage type 1 (ISO 9660 payload) — this toolchain carries no ISO 9660 reader; convert the bundle to an OCI image layout and run `tebako oci import --image <layout>`",
                path.display()
            ),
        ),
        2 => err(
            EX_TEBAKO_MANIFEST,
            format!(
                "AppImageSquashfsUnsupported: {} is an AppImage type 2 (SquashFS payload) — tebako's SquashFS backend (sqfs-sys / squashfs-tools-ng) is an optional mount-only C library, not an in-process Rust reader the importer could extract through, and no second SquashFS reader is written (spec 00 invariant 3); repack the AppImage tree as an OCI image layout (tar+gzip layers) and run `tebako oci import --image <layout>`",
                path.display()
            ),
        ),
        other => err(
            EX_TEBAKO_MANIFEST,
            format!(
                "AppImageUnsupportedType: {} declares AppImage type {other} — only type 1 and type 2 are AppImage shapes",
                path.display()
            ),
        ),
    }
}

// ---------------------------------------------------------------------
// The generated manifest + slice facts
// ---------------------------------------------------------------------

/// Author the generated in-image manifest text (the `press` shape,
/// spec 03): IDENTITY with placeholder digests the imager stamps, the
/// APP PROVIDES block naming the one entrypoint, the locked capability
/// truth table (`exec` + `read`).
fn author_manifest(
    name: &str,
    version: &str,
    entry_name: &str,
    entry_path: &str,
    args_default: &[String],
    annotations: BTreeMap<String, serde_norway::Value>,
) -> Result<String, TebakoError> {
    let created = crate::reproducible_stamp();
    let zero = "0".repeat(64);
    let args_yaml = if args_default.is_empty() {
        String::new()
    } else {
        let items: Vec<String> = args_default
            .iter()
            .map(|a| format!("{}", yaml_scalar(a)))
            .collect();
        format!("      args_default: [{}]\n", items.join(", "))
    };
    let mut text = format!(
        "identity:\n  schema_version: 1\n  kind: app\n  name: {name}\n  version: {version}\n  \
         producer: {{tool: tebako-oci-import, tool_version: \"{tv}\"}}\n  \
         created: \"{created}\"\n  \
         digest: {{tree_hash: sha256:{zero}, blob_sha256: {zero}}}\n  \
         signing: {{state: unsigned}}\n  encryption: {{state: none}}\n",
        name = yaml_scalar(name),
        version = yaml_scalar(version),
        tv = env!("CARGO_PKG_VERSION"),
        created = created,
        zero = zero,
    );
    if !annotations.is_empty() {
        let rendered = serde_norway::to_string(&annotations)
            .map_err(|e| plain_error(format!("cannot render the manifest annotations: {e}")))?;
        text.push_str("  annotations:\n");
        for line in rendered.lines() {
            text.push_str("    ");
            text.push_str(line);
            text.push('\n');
        }
    }
    text.push_str(&format!(
        "provides:\n  entrypoints:\n    - name: {entry_name}\n      path: {entry_path}\n{args_yaml}  platforms: universal\n  capabilities: {{exec: true, read: true}}\n"
    ));
    // Round-trip through the model: the authoring validation is the
    // imager's own gate — a generated manifest that would not press is
    // refused here, by name.
    let parsed = tpkg::PayloadManifest::from_yaml_authoring(&text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("the generated payload manifest does not validate: {e}"),
        )
    })?;
    parsed
        .to_yaml()
        .map_err(|e| plain_error(format!("cannot render the generated payload manifest: {e}")))
}

/// A YAML scalar for the generated manifest: quoted when the value
/// carries anything a plain scalar could mis-read.
fn yaml_scalar(value: &str) -> String {
    let plain = !value.is_empty()
        && value.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b':' | b'+' | b'=')
        })
        && !value.starts_with('-')
        && value.parse::<f64>().is_err();
    if plain {
        value.to_string()
    } else {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

fn write_manifest_into_tree(tree: &Path, text: &str) -> Result<(), TebakoError> {
    let dir = tree.join(tpkg::merkle::MANIFEST_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", dir.display()),
        )
    })?;
    let path = dir.join("manifest.yaml");
    std::fs::write(&path, text.as_bytes()).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot write {}: {e}", path.display()),
        )
    })
}

fn write_slice(out: &Path, bytes: &[u8]) -> Result<(), TebakoError> {
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot create {}: {e}", parent.display()),
                )
            })?;
        }
    }
    let temp = out.with_extension("tfs.partial");
    std::fs::write(&temp, bytes).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot write {}: {e}", temp.display()),
        )
    })?;
    std::fs::rename(&temp, out)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot write {}: {e}", out.display())))
}

/// The finished slice's facts, read back from the image itself: its
/// sha256 (the transport identity), the embedded manifest's stamped
/// tree hash and its declared entrypoints. A slice the reader cannot
/// open — or one carrying no manifest — is the named refusal.
fn slice_facts(out: &Path) -> Result<(String, String), TebakoError> {
    let bytes = std::fs::read(out)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read {}: {e}", out.display())))?;
    let sha = layout::sha256_hex(&bytes);
    let embedded = crate::image_manifest::read_embedded_manifest(out)?.ok_or_else(|| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "the imported slice {} carries no embedded manifest (/__tpkg__/manifest.yaml)",
                out.display()
            ),
        )
    })?;
    let manifest = tpkg::PayloadManifest::from_yaml(&embedded).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!(
                "the embedded manifest of {} does not parse: {e}",
                out.display()
            ),
        )
    })?;
    Ok((sha, manifest.identity.digest.tree_hash.clone()))
}

/// The `(tree_hash, entrypoints)` of an embedded manifest text, when
/// the slice carries one (`(String::new(), vec![])` otherwise).
fn manifest_facts(embedded: Option<&str>) -> Result<(String, Vec<(String, String)>), TebakoError> {
    let Some(text) = embedded else {
        return Ok((String::new(), Vec::new()));
    };
    let manifest = tpkg::PayloadManifest::from_yaml(text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("the embedded manifest does not parse: {e}"),
        )
    })?;
    let entrypoints = match &manifest.provides {
        tpkg::Provides::App(app) => app
            .entrypoints
            .iter()
            .map(|e| (e.name.clone(), e.path.clone()))
            .collect(),
        _ => Vec::new(),
    };
    Ok((manifest.identity.digest.tree_hash.clone(), entrypoints))
}

fn file_stem_or(path: &Path, fallback: &str) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shim_name_folds_foreign_program_names() {
        assert_eq!(shim_name("/usr/bin/hello"), "hello");
        assert_eq!(shim_name("/opt/My App!"), "my-app");
        assert_eq!(shim_name("..."), "app");
    }

    #[test]
    fn in_image_paths_normalize_and_fold_dot_segments() {
        assert_eq!(normalize_in_image("/usr/bin/../lib/x"), "/usr/lib/x");
        assert_eq!(normalize_in_image("bin/x"), "/bin/x");
        assert_eq!(normalize_in_image("/"), "");
    }

    #[test]
    fn a_pyinstaller_cookie_absence_is_the_named_refusal() {
        let dir = std::env::temp_dir().join(format!("tebako-pyi-none-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("not-a-pyi");
        std::fs::write(&file, vec![0u8; 256]).unwrap();
        let e = PyiArchive::parse(&std::fs::read(&file).unwrap(), &file).unwrap_err();
        assert!(e.message.contains("PyInstallerCookieMissing"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
