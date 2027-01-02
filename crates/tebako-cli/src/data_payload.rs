//! Data payloads (`kind: data`, spec 03 §2.2; the mount grant spec 17
//! §2.1; tebako#1454): `tebako press --data <dir|file> --mount
//! <guest-path>` produces a bare `.tfs` carrying a kind-data manifest —
//! no interpreter, no entrypoint. The slice is read-only by kind
//! (`capabilities: {exec: false, read: true}`) and mounts into ANY
//! process through the preload shim's `TEBAKO_MOUNT` grant (spec 07 §8).
//!
//! The slice is an ordinary payload: the image build stamps its
//! `identity.digest.tree_hash` (spec 03 §7 fixed-point rule), the
//! transport digest lives in the outer `.sha256` sidecar, the manifest is
//! the ONE model (`tpkg::PayloadManifest`), and the image is the ONE
//! builder (`crate::image::build_image`). The author's source tree is
//! never mutated — the manifest rides a hardlink staging mirror.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{packaging_error, plain_error, TebakoError};
use crate::options::PressOptions;

/// The data slice's L1 manifest (spec 03 §2.2 kind data): IDENTITY with
/// the digest block (the tree_hash is stamped by the image build, the
/// blob_sha256 stays the authored advisory placeholder exactly as the
/// app press writes it — spec 03 §7) and the kind's one PROVIDES shape.
fn data_manifest(name: &str, version: &str, mount: &str) -> String {
    format!(
        "identity:\n  schema_version: 1\n  kind: data\n  name: {name}\n  version: \"{version}\"\n  \
         producer: {{tool: tebako-press, tool_version: \"{tv}\"}}\n  \
         created: \"{version}\"\n  \
         digest: {{tree_hash: \"sha256:{z}\", blob_sha256: \"{z}\"}}\n  \
         signing: {{state: unsigned}}\n  encryption: {{state: none}}\n\
         provides:\n  \
         mount_semantics: {{suggested: {mount}}}\n  \
         capabilities: {{exec: false, read: true}}\n",
        tv = env!("CARGO_PKG_VERSION"),
        z = "0".repeat(64),
    )
}

/// The payload name: the output file's stem when `-o` is given, else the
/// data source's stem (the press identity rule — the name is the
/// artifact's, never a hidden default).
fn payload_name(opts: &PressOptions, source: &Path) -> Result<String, TebakoError> {
    let stem_of = |p: &Path| {
        p.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
    };
    let name = match &opts.output {
        Some(o) => stem_of(Path::new(o)),
        None => stem_of(source),
    };
    name.ok_or_else(|| {
        packaging_error(
            130,
            Some("--data: cannot derive a payload name from the source or -o path — pass -o <name>.tfs"),
        )
    })
}

/// The output image path: `-o` (relative paths join the press's current
/// directory, the `PressOptions::package` rule), else `<name>.tfs` there.
fn output_path(opts: &PressOptions, name: &str) -> PathBuf {
    match &opts.output {
        Some(o) => {
            let p = PathBuf::from(o.replace('\\', "/"));
            if p.is_absolute() {
                p
            } else {
                Path::new(&opts.fs_current).join(p)
            }
        }
        None => Path::new(&opts.fs_current).join(format!("{name}.tfs")),
    }
}

/// `tebako press --data <dir|file> --mount <guest-path>` — build the data
/// slice and return its path. A directory's contents become the image
/// tree; a single file lands at the image root under its own basename.
/// The `--mount` value is recorded as `provides.mount_semantics.suggested`
/// (it is a suggestion: the launcher's `--mount`/`TEBAKO_MOUNT` grant is
/// what actually exposes the slice, spec 17 §2.1).
pub fn press_data(opts: &PressOptions) -> Result<PathBuf, TebakoError> {
    let source = opts
        .data
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| packaging_error(130, Some("--data needs a directory or file")))?;
    let mount = opts
        .data_mount
        .as_deref()
        .filter(|m| m.starts_with('/'))
        .ok_or_else(|| {
            packaging_error(
                130,
                Some("--data requires --mount <guest-path> with an absolute guest path (e.g. --mount /usr/share/fonts)"),
            )
        })?;
    let src = Path::new(source);
    let meta = fs::metadata(src)
        .map_err(|e| plain_error(format!("data source {source} is not accessible: {e}")))?;
    if !meta.is_dir() && !meta.is_file() {
        return Err(plain_error(format!(
            "data source {source} is neither a directory nor a regular file"
        )));
    }
    // The authored manifest is the verb's alone: a source tree carrying a
    // manifest would have it silently discarded by the mirror — refused by
    // name instead.
    if meta.is_dir()
        && src
            .join(tpkg::merkle::MANIFEST_DIR)
            .join("manifest.yaml")
            .exists()
    {
        return Err(packaging_error(
            130,
            Some("the data source already carries a payload manifest (__tpkg__/manifest.yaml) — press a data slice from the content it holds; press --data authors the slice's own manifest from --mount"),
        ));
    }
    let name = payload_name(opts, src)?;
    let version = crate::reproducible_stamp();
    let out = output_path(opts, &name);
    let excludes = tpkg::exclude::ExcludeSet::parse(&opts.exclude)
        .map_err(|e| plain_error(format!("invalid --exclude: {e}")))?;

    // Stage the mirror: the author's tree is never mutated (the manifest
    // is written to the staging copy, hardlink or not).
    let tmp = tempfile::tempdir()
        .map_err(|e| plain_error(format!("cannot create a staging dir: {e}")))?;
    let tree = tmp.path().join("tree");
    if meta.is_dir() {
        tpkg::merkle_host::stage_tree_excluding(src, &tree, None, &excludes)
            .map_err(|e| plain_error(format!("cannot stage the data source: {e}")))?;
    } else {
        fs::create_dir_all(&tree)
            .map_err(|e| plain_error(format!("cannot create {}: {e}", tree.display())))?;
        let file_name = src
            .file_name()
            .ok_or_else(|| plain_error(format!("data source {source} has no file name")))?;
        let dst = tree.join(file_name);
        fs::hard_link(src, &dst)
            .or_else(|_| fs::copy(src, &dst).map(|_| ()))
            .map_err(|e| plain_error(format!("cannot stage {}: {e}", src.display())))?;
    }
    let manifest = data_manifest(&name, &version, mount);
    // Same gate the app press runs: a manifest this verb writes must parse
    // (the tree hash stamping would otherwise refuse it later, from a
    // different verb).
    tpkg::PayloadManifest::from_yaml(&manifest)
        .map_err(|e| TebakoError::new(format!("invalid data slice manifest: {e}"), 65))?;
    let dir = tree.join(tpkg::merkle::MANIFEST_DIR);
    fs::create_dir_all(&dir)
        .map_err(|e| plain_error(format!("cannot create {}: {e}", dir.display())))?;
    let manifest_path = dir.join("manifest.yaml");
    if manifest_path.exists() {
        fs::remove_file(&manifest_path)
            .map_err(|e| plain_error(format!("cannot replace {}: {e}", manifest_path.display())))?;
    }
    fs::write(&manifest_path, &manifest)
        .map_err(|e| plain_error(format!("cannot write {}: {e}", manifest_path.display())))?;

    crate::image::build_image_for_runtime(
        &out,
        &tree,
        opts.format,
        &excludes,
        None,
        opts.align_extents,
        &opts.tebako_version,
    )?;
    println!("-- Data slice: kind data  name {name}  version {version}  mount {mount}");
    Ok(out)
}

/// What `tebako inspect --data` describes: the slice's manifest facts
/// plus the image census (files/directories/symlinks and the payload bytes
/// the image holds — read through the mounted backend, nothing extracted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SliceSummary {
    pub name: String,
    pub version: String,
    pub mount: String,
    pub signing: tpkg::SigningState,
    pub blob_sha256: String,
    pub tree_hash: String,
    pub files: u64,
    pub directories: u64,
    pub symlinks: u64,
    pub content_bytes: u64,
}

#[derive(Default)]
struct Census {
    files: u64,
    directories: u64,
    symlinks: u64,
    content_bytes: u64,
}

impl Census {
    fn walk(&mut self, backend: &dyn tfs::Backend, dir: &str) -> Result<(), i32> {
        for entry in backend.read_dir(dir)? {
            // The payload metadata block is not content: the census
            // excludes the top-level `__tpkg__/` exactly as the tree hash
            // does (spec 03 §7).
            if dir.is_empty() && entry.name == tpkg::merkle::MANIFEST_DIR {
                continue;
            }
            let child = if dir.is_empty() {
                entry.name.clone()
            } else {
                format!("{dir}/{}", entry.name)
            };
            let st = backend.stat(&child)?;
            match st.entry_type {
                tfs::EntryType::Directory => {
                    self.directories += 1;
                    self.walk(backend, &child)?;
                }
                tfs::EntryType::File => {
                    self.files += 1;
                    self.content_bytes += st.size.max(0) as u64;
                }
                tfs::EntryType::Symlink => self.symlinks += 1,
                tfs::EntryType::Other => {}
            }
        }
        Ok(())
    }
}

/// Describe a data slice (tebako#1454): mount the image in place, read its
/// manifest through the ONE model, and census the tree. An image whose
/// manifest is not kind data is a named refusal — the flag is the
/// data-slice view, never a silent relabel.
pub fn slice_summary(image: &Path) -> Result<SliceSummary, TebakoError> {
    let inspect = tebako_info::payload::inspect_image(image)
        .map_err(|e| TebakoError::new(e.to_string(), 65))?;
    if let Some(e) = &inspect.mount_error {
        return Err(TebakoError::new(format!("{}: {e}", image.display()), 65));
    }
    let Some(m) = &inspect.manifest else {
        return Err(TebakoError::new(
            format!(
                "{} carries no embedded manifest (/__tpkg__/manifest.yaml) — --data describes a data slice's manifest",
                image.display()
            ),
            65,
        ));
    };
    let mount = match &m.provides {
        tpkg::Provides::Data(d) => d.mount_semantics.suggested.clone(),
        _ => {
            return Err(TebakoError::new(
                format!(
                    "{} is a kind {} payload, not a data slice — --data describes kind data images (the default inspect view describes every kind)",
                    image.display(),
                    tebako_info::render::kind_name(m.identity.kind)
                ),
                65,
            ))
        }
    };
    let mounted = tfs::mount::build_from_file(&image.to_string_lossy(), "/mnt").map_err(|e| {
        TebakoError::new(
            format!("{}: cannot mount the image (errno {e})", image.display()),
            65,
        )
    })?;
    let mut census = Census::default();
    census.walk(&*mounted.backend, "").map_err(|e| {
        TebakoError::new(
            format!("{}: cannot list the slice (errno {e})", image.display()),
            65,
        )
    })?;
    Ok(SliceSummary {
        name: m.identity.name.clone(),
        version: m.identity.version.clone(),
        mount,
        signing: m.identity.signing.state,
        blob_sha256: m.identity.digest.blob_sha256.clone(),
        tree_hash: m.identity.digest.tree_hash.clone(),
        files: census.files,
        directories: census.directories,
        symlinks: census.symlinks,
        content_bytes: census.content_bytes,
    })
}

/// The human rendering of `tebako inspect --data` (the spec 15 §4 section
/// grammar: two-space indented `key: value` lines under the image line).
pub fn render_slice(summary: &SliceSummary, image: &Path) -> String {
    let signing = match summary.signing {
        tpkg::SigningState::Unsigned => "unsigned",
        tpkg::SigningState::Signed => "signed",
    };
    let short = |text: &str| {
        let (prefix, hash) = text.split_once(':').unwrap_or(("", text));
        let h = if hash.len() > 8 {
            format!("{}…", &hash[..8])
        } else {
            hash.to_string()
        };
        if prefix.is_empty() {
            h
        } else {
            format!("{prefix}:{h}")
        }
    };
    let size = std::fs::metadata(image).map(|m| m.len()).unwrap_or(0);
    format!(
        "image: {}\n  kind: data  name: {}  version: {}\n  mount: {}  (suggested)\n  capabilities: read-only (exec: false, read: true)\n  signing: {}\n  size: {} ({} bytes)\n  entries: {} files, {} directories, {} symlinks ({} bytes of content)\n  digests: blob_sha256 {}  tree_hash {}\n",
        image.display(),
        summary.name,
        summary.version,
        summary.mount,
        signing,
        tebako_info::format_size(size),
        size,
        summary.files,
        summary.directories,
        summary.symlinks,
        summary.content_bytes,
        short(&summary.blob_sha256),
        short(&summary.tree_hash),
    )
}
