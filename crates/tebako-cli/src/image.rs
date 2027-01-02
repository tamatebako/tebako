//! In-process image creation (spec 20 §6): LimniFS via `limnifs-write`
//! (pure Rust — the default format and the only writer a default build
//! carries, tamatebako/tebako#1451), DwarFS via the tfs crate's
//! `write_dwarfs_image` (the dwarfs-t `Writer`, behind `backend-dwarfs-t`;
//! the named ENOTSUP without it). No mkdwarfs/limni binary, no PATH
//! lookup, no provisioning — in-process writers only.
//!
//! DwarFS images produced here carry dwarfs-t-native (FlatBuffers)
//! metadata — upstream DwarFS cannot read them — so they are named
//! `.tfs` (the `.dwarfs` extension stays for upstream-compatible
//! images). LimniFS images are the tebako single-file layout (spec 20
//! §4): the writer's manifest bytes verbatim plus every slab appended
//! in slab-ordinal order; they are `.tfs`-named too (the store's rule:
//! payload artifacts keep one extension regardless of format).

use std::path::Path;

use crate::error::{plain_error, TebakoError};
use crate::options::PressImageFormat;

/// Build the application image of `src_dir` at `out` in the chosen
/// format (spec 20 §6: the flag routes the packager's image build and
/// nothing else). An existing output is replaced (the mkdwarfs
/// `--force` parity).
///
/// When the assembled tree carries `__tpkg__/manifest.yaml`, its
/// `identity.digest.tree_hash` is filled with the payload tree hash
/// (spec 03 §7 fixed-point rule: the hash excludes `/__tpkg__/`, so the
/// stamp is a fixed point) via a hardlink staging mirror — the assembled
/// tree itself is never mutated. The stamp is format-neutral: it rides
/// ahead of writer selection.
///
/// `excludes` (the `--exclude` surface) drops matching paths from the
/// image build through the same staging mirror; with an empty set the
/// manifest-less fast path images the tree in place, byte-identical with
/// the pre-exclusion flow.
pub fn build_image(
    out: &Path,
    src_dir: &Path,
    format: PressImageFormat,
    excludes: &tpkg::exclude::ExcludeSet,
) -> Result<(), TebakoError> {
    build_image_at(out, src_dir, format, excludes, None, false)
}

/// As [`build_image`], with the spec 20 §10.3 `--align-extents` opt-in:
/// the pressed limnifs image carries the path-index side table and
/// page-aligned extents for the POSIX map tier. The side table is
/// emitted unconditionally here — the caller has opted in; `tebako
/// press` routes through [`build_image_for_runtime`], which applies the
/// spec 20 §10.1 runtime floor.
pub fn build_image_with_align(
    out: &Path,
    src_dir: &Path,
    format: PressImageFormat,
    excludes: &tpkg::exclude::ExcludeSet,
    align_extents: bool,
) -> Result<(), TebakoError> {
    build_image_with(
        out,
        src_dir,
        format,
        excludes,
        None,
        true,
        align_extents,
        true,
    )
}

/// The spec 20 §10.1 runtime-floor rule: press emits the trailing
/// path-index side table only for a runtime line that can read it. A
/// pre-floor reader sees trailing bytes after the last appended slab
/// and refuses the image at mount-open (EINVAL), so an image pressed
/// for a below-floor line carries no index and resolves by the
/// metadata walk — the bytes every reader ever published accepts.
pub fn path_index_for_runtime(runtime_line: &str) -> bool {
    !tpkg::versions::below_floor(runtime_line, crate::PATH_INDEX_RUNTIME_FLOOR)
}

/// The press-time image build for a target runtime line: as
/// [`build_image_at`], with the spec 20 §10.1 runtime floor applied to
/// the path-index side table. `--align-extents` needs the side table
/// (the extent records live in it), so a below-floor runtime line is a
/// NAMED refusal rather than a silently dropped flag.
pub fn build_image_for_runtime(
    out: &Path,
    src_dir: &Path,
    format: PressImageFormat,
    excludes: &tpkg::exclude::ExcludeSet,
    source_date_epoch: Option<u64>,
    align_extents: bool,
    runtime_line: &str,
) -> Result<(), TebakoError> {
    let path_index = path_index_for_runtime(runtime_line);
    if align_extents && !path_index {
        return Err(plain_error(format!(
            "the spec 20 §10.3 extents live in the path-index side table, and runtime line {runtime_line} predates its reader (the floor is {floor}) — press with --tebako-version {floor} or newer, or drop --align-extents",
            floor = crate::PATH_INDEX_RUNTIME_FLOOR
        )));
    }
    build_image_with(
        out,
        src_dir,
        format,
        excludes,
        source_date_epoch,
        true,
        align_extents,
        path_index,
    )
}

/// As [`build_image`], with an explicit `SOURCE_DATE_EPOCH` pin (spec 52
/// §3): the third-party reproducibility rebuild passes the verdict's
/// pinned epoch, so the image's recorded mtimes come from the pin and
/// never from the ambient environment. `None` keeps the operator's
/// `SOURCE_DATE_EPOCH`-or-zero rule.
pub fn build_image_at(
    out: &Path,
    src_dir: &Path,
    format: PressImageFormat,
    excludes: &tpkg::exclude::ExcludeSet,
    source_date_epoch: Option<u64>,
    align_extents: bool,
) -> Result<(), TebakoError> {
    build_image_with(
        out,
        src_dir,
        format,
        excludes,
        source_date_epoch,
        true,
        align_extents,
        false,
    )
}

/// [`build_image_at`] without the operational banner lines: the verbs
/// whose stdout is a `--json` document (`tebako oci import`) image
/// through the same recipe with no chatter on the document stream.
pub fn build_image_silent_at(
    out: &Path,
    src_dir: &Path,
    format: PressImageFormat,
    excludes: &tpkg::exclude::ExcludeSet,
    source_date_epoch: Option<u64>,
) -> Result<(), TebakoError> {
    build_image_with(
        out,
        src_dir,
        format,
        excludes,
        source_date_epoch,
        false,
        false,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_image_with(
    out: &Path,
    src_dir: &Path,
    format: PressImageFormat,
    excludes: &tpkg::exclude::ExcludeSet,
    source_date_epoch: Option<u64>,
    announce: bool,
    align_extents: bool,
    path_index: bool,
) -> Result<(), TebakoError> {
    if announce {
        println!("-- Building {} image {}", format.name(), out.display());
    }
    let staged = stage_source(src_dir, excludes, announce)?;
    let staged_tree;
    let source = match &staged {
        Some((tmp, tree_hash)) => {
            if let Some(hash) = tree_hash {
                if announce {
                    println!("-- Payload tree hash: {hash}");
                }
            }
            staged_tree = tmp.path().join("tree");
            staged_tree.as_path()
        }
        None => src_dir,
    };
    match format {
        PressImageFormat::Dwarfs => write_dwarfs_image(out, source),
        PressImageFormat::Limnifs => {
            write_limnifs_image(out, source, source_date_epoch, align_extents, path_index)
        }
    }
}

/// Stage the source tree for imaging when exclusion or the tree-hash
/// stamp requires it; `Ok(None)` images the tree in place (no excludes,
/// no manifest). The staged entry carries the stamped hash when a
/// manifest was filled.
fn stage_source(
    src_dir: &Path,
    excludes: &tpkg::exclude::ExcludeSet,
    _announce: bool,
) -> Result<Option<(tempfile::TempDir, Option<String>)>, TebakoError> {
    let manifest_path = src_dir
        .join(tpkg::merkle::MANIFEST_DIR)
        .join("manifest.yaml");
    if excludes.is_empty() {
        // The pre-exclusion flow, unchanged: stage only for the stamp.
        return stamp_tree_hash(src_dir).map(|o| o.map(|(t, h)| (t, Some(h))));
    }
    // Exclusion stages the filtered hardlink mirror; the tree hash then
    // covers the FILTERED tree — the image's actual contents.
    let tmp = tempfile::tempdir()
        .map_err(|e| plain_error(format!("cannot create a staging dir: {e}")))?;
    let staged_tree = tmp.path().join("tree");
    tpkg::merkle_host::stage_tree_excluding(src_dir, &staged_tree, None, excludes)
        .map_err(|e| plain_error(format!("cannot stage the payload tree: {e}")))?;
    let mut hash = None;
    let staged_manifest = staged_tree
        .join(tpkg::merkle::MANIFEST_DIR)
        .join("manifest.yaml");
    // The stamp reads the STAGED manifest — which the exclusion may have
    // dropped (the deploy driver image excludes the staging tree's
    // __tpkg__/ block, tebako#753's alias-ambiguity fix): no manifest
    // surviving the filter → an unstamped, manifest-less image, which the
    // mount side accepts ("no manifest declares nothing").
    if manifest_path.is_file() && staged_manifest.is_file() {
        let digest = tpkg::tree_digest(&tpkg::merkle_host::HostTree::new(&staged_tree))
            .map_err(|e| plain_error(format!("cannot hash the payload tree: {e}")))?;
        let authored = std::fs::read_to_string(&staged_manifest)
            .map_err(|e| plain_error(format!("cannot read {}: {e}", staged_manifest.display())))?;
        // The digest block must be present before the image is built: a
        // manifest that does not even PARSE is refused by name here rather
        // than embedded unread (tebako#916) — the author would otherwise
        // learn at install time, from a different verb. A document that
        // parses but violates the locked rules still goes in unstamped:
        // `tfs info --verify` grades it, and that grading must stay
        // exercisable.
        let filled = match tpkg::merkle_host::fill_tree_hash(&authored, &digest) {
            Ok(text) => text,
            Err(e @ tpkg::ManifestError::Yaml(_)) => {
                return Err(plain_error(format!(
                    "the payload manifest at {} does not parse: {e} — the imager stamps identity.digest.tree_hash over a manifest it can read, so the digest block must be present (its tree_hash value may be a placeholder: the imager computes it)",
                    staged_manifest.display()
                )))
            }
            Err(_) => return Ok(None),
        };
        {
            // The staged manifest is a hardlink to the author's source —
            // remove before writing so the source tree is never mutated.
            std::fs::remove_file(&staged_manifest)
                .and_then(|()| std::fs::write(&staged_manifest, &filled))
                .map_err(|e| {
                    plain_error(format!("cannot stamp {}: {e}", staged_manifest.display()))
                })?;
            hash = Some(tpkg::render_tree_hash(&digest));
        }
    }
    Ok(Some((tmp, hash)))
}

/// The DwarFS writer (the mkdwarfs `-o <out> -i <src_dir>` equivalent,
/// in-process). The Writer never overwrites; the packaging environment
/// is recreated per press, so `out` never exists at this point.
///
/// The writer lives in the tfs crate (`tfs::write_dwarfs_image`): a build
/// without the `backend-dwarfs-t` feature — the default, LimniFS-only
/// build, tamatebako/tebako#1451 — answers the named ENOTSUP there
/// (spec 20 §5's compiled-out rule), never a silent LimniFS write.
fn write_dwarfs_image(out: &Path, source: &Path) -> Result<(), TebakoError> {
    tfs::write_dwarfs_image(source, out).map_err(|e| plain_error(format!("dwarfs writer: {e}")))
}

/// The LimniFS writer (spec 20 §6): manifest bytes verbatim + every
/// slab appended in slab-ordinal order (the mount-open walk relies on
/// The press-side limnifs recipe (spec 20 §5 pins exactly this shape;
/// the floor rationale lives there). Dictionaries are disabled: a
/// dictionary section would sit between the history section and the
/// slab region (and tag drops with dictionary ids), neither of which
/// the backend resolves. Content drops ride lz4-or-store and the
/// metadata blob rides lz4-HC (codec 0x13 — every reader dispatches it
/// to the SAME fast-lz4 decoder, and the HC match finder keeps a
/// realistic tree's blob small: the native-extension e2e tree is
/// 830 KiB lz4-hc vs 1049 KiB fast lz4, and the metanorma payload tree
/// (≈38 700 entries) is ≈7.9 MiB). The shared-inline table stays off
/// (`defaults.shared_inline = false`) — one handle kind, nil wire cost
/// (spec 20 §5 constraint 1). Seekable drop containers are OFF
/// (`defaults.seekable_drops = false`): limnifs-write 0.3.67 switched
/// the container footer from LMSK v1 to v2 (per-frame BLAKE3
/// commitments), and every runtime line published before that carries
/// a reader that cannot decode LMSK v2 — a drop over 1 MiB built by a
/// current CLI failed to materialize on those runtimes. Tebako images
/// therefore emit monolithic drops on every write site; the reader
/// still serves foreign LMSK containers frame-bounded, and tebako#464's
/// bounded cost comes from the reader's SIEVE drop cache instead. The
/// metadata is inlined ALWAYS — a self-contained tebako image cannot
/// carry a sidecar — up to the product ceiling
/// `tfs::LIMNIFS_INLINE_METADATA_MAX_BYTES` (64 MiB on the wire; the
/// writer's externalize threshold is set to the same value, so the
/// sidecar branch below is the named guard, never the recipe).
fn write_limnifs_image(
    out: &Path,
    source: &Path,
    source_date_epoch: Option<u64>,
    align_extents: bool,
    path_index: bool,
) -> Result<(), TebakoError> {
    let mut config = limnifs_write::WriteConfig::default_v0_1();
    config.dictionaries.enabled = false;
    config.defaults.metadata_externalize_threshold =
        tfs::LIMNIFS_INLINE_METADATA_MAX_BYTES as usize;
    config.defaults.metadata_codec = "lz4-hc".to_string();
    config.defaults.text_codec = "lz4".to_string();
    config.defaults.binary_codec = "lz4".to_string();
    config.defaults.shared_inline = false;
    // Runtime-floor compatibility: LMSK v2 seekable containers
    // (limnifs-write 0.3.67+) are unreadable by older runtime readers;
    // tebako-written images emit monolithic drops (spec 20 §5).
    config.defaults.seekable_drops = false;
    config.tournament.codecs = vec!["store".to_string(), "lz4".to_string()];
    // Deterministic imaging (#718): a rebuilt tree must emit
    // byte-identical bytes or a publish rerun dies on the write-once
    // asset name. Ownership/permission bits always canonicalize;
    // recorded mtimes pin to the epoch unless the operator set
    // SOURCE_DATE_EPOCH, which the writer then resolves and validates
    // (malformed = its named error).
    config.source_date_epoch = match source_date_epoch {
        Some(secs) => Some(secs),
        None => match std::env::var_os("SOURCE_DATE_EPOCH") {
            Some(_) => None,
            None => Some(0),
        },
    };
    config.normalize_metadata = true;
    let artifact = limnifs_write::write_directory_with_config(source, &config).map_err(|e| {
        plain_error(format!(
            "limnifs writer: scanning {}: {e}",
            source.display()
        ))
    })?;
    if let Some(sidecar) = &artifact.metadata_sidecar {
        return Err(plain_error(format!(
            "limnifs writer: the tree's metadata externalized ({} bytes to '{}') past tebako's {} MiB inline ceiling — a self-contained tebako image inlines the metadata; the tree is too large for one image (split the payload, or press with --format dwarfs)",
            sidecar.bytes.len(),
            sidecar.locator,
            tfs::LIMNIFS_INLINE_METADATA_MAX_BYTES / (1024 * 1024)
        )));
    }
    let mut image = artifact.bytes;
    for slab in &artifact.slabs {
        image.extend_from_slice(&slab.bytes);
    }
    // The path-index side table (spec 20 §10): baked at press time so
    // mount-open is one hash probe per lookup instead of a tree walk —
    // for a runtime line whose reader accepts it (spec 20 §10.1's
    // floor). A below-floor target keeps the writer's own bytes: a
    // pre-floor reader refuses an indexed image at mount-open (EINVAL).
    let image = if path_index {
        tfs::backends_limnifs::attach_path_index(
            image,
            tfs::backends_limnifs::PathIndexOptions { align_extents },
        )
        .map_err(|errno| plain_error(format!("limnifs path index: errno {errno}")))?
    } else {
        image
    };
    std::fs::write(out, &image)
        .map_err(|e| plain_error(format!("limnifs writer: {}: {e}", out.display())))
}

/// Fill the payload manifest's tree hash and stage the stamped tree
/// (see [`build_image`]); `Ok(None)` for a manifest-less tree.
fn stamp_tree_hash(src_dir: &Path) -> Result<Option<(tempfile::TempDir, String)>, TebakoError> {
    let manifest_path = src_dir
        .join(tpkg::merkle::MANIFEST_DIR)
        .join("manifest.yaml");
    if !manifest_path.is_file() {
        return Ok(None);
    }
    let digest = tpkg::tree_digest(&tpkg::merkle_host::HostTree::new(src_dir))
        .map_err(|e| plain_error(format!("cannot hash the payload tree: {e}")))?;
    let authored = std::fs::read_to_string(&manifest_path)
        .map_err(|e| plain_error(format!("cannot read {}: {e}", manifest_path.display())))?;
    let filled = match tpkg::merkle_host::fill_tree_hash(&authored, &digest) {
        Ok(text) => text,
        // A manifest that does not parse is refused by name, not embedded
        // unread (tebako#916); a schema-invalid one still goes in
        // unstamped for `tfs info --verify` to grade.
        Err(e @ tpkg::ManifestError::Yaml(_)) => {
            return Err(plain_error(format!(
                "the payload manifest at {} does not parse: {e} — the imager stamps identity.digest.tree_hash over a manifest it can read, so the digest block must be present (its tree_hash value may be a placeholder: the imager computes it)",
                manifest_path.display()
            )))
        }
        Err(_) => return Ok(None),
    };
    let tmp = tempfile::tempdir()
        .map_err(|e| plain_error(format!("cannot create a staging dir: {e}")))?;
    tpkg::merkle_host::stage_tree(src_dir, &tmp.path().join("tree"), &filled)
        .map_err(|e| plain_error(format!("cannot stage the payload tree: {e}")))?;
    Ok(Some((tmp, tpkg::render_tree_hash(&digest))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_tree(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        // Unique per test: the tests run concurrently in one process.
        let dir =
            std::env::temp_dir().join(format!("tebako-cli-image-{tag}-{}", std::process::id()));
        let src = dir.join("src");
        std::fs::create_dir_all(src.join("local")).unwrap();
        std::fs::write(src.join("local").join("hello.txt"), b"hi").unwrap();
        (dir, src)
    }

    #[test]
    fn dwarfs_image_roundtrip_through_the_reader() {
        let (dir, src) = fixture_tree("dwarfs");
        let out = dir.join("fs.tfs");
        build_image(&out, &src, PressImageFormat::Dwarfs, &Default::default()).unwrap();
        let fs = dwarfs_t::Filesystem::open(&out).unwrap();
        let meta = fs.stat("local/hello.txt").unwrap();
        let mut buf = vec![0u8; meta.size as usize];
        let n = fs.pread("local/hello.txt", &mut buf, 0).unwrap();
        assert_eq!(&buf[..n], b"hi");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The limnifs press path (spec 20 §6): the image detects as
    /// limnifs and mounts through the tfs backend — windows included
    /// (the windows tfs ships dwarfs+limnifs).
    #[test]
    fn limnifs_image_roundtrip_through_the_backend() {
        let (dir, src) = fixture_tree("limnifs");
        let out = dir.join("fs.tfs");
        build_image(&out, &src, PressImageFormat::Limnifs, &Default::default()).unwrap();
        let mount = tfs::mount::build_from_file(&out.to_string_lossy(), "/mnt")
            .expect("the pressed image mounts");
        assert_eq!(mount.backend.name().to_str().unwrap(), "LimniFS");
        let st = mount.backend.stat("local/hello.txt").unwrap();
        assert_eq!(st.size, 2);
        let mut buf = [0u8; 2];
        let n = mount.backend.pread("local/hello.txt", &mut buf, 0).unwrap();
        assert_eq!(&buf[..n], b"hi");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Spec 20 §5 constraint 4 (runtime-floor compatibility): the
    /// press path also emits NO seekable drop containers — a >1 MiB
    /// compressible file must not produce an LMSK footer (readers in
    /// older runtime lines cannot decode LMSK v2; limnifs#457).
    #[test]
    fn limnifs_press_emits_no_seekable_containers() {
        let (dir, src) = fixture_tree("limnifs-nolmsk");
        let line = b"the quick brown fox jumps over the lazy dog; pack my box with five dozen liquor jugs\n";
        let text: Vec<u8> = line.iter().cycle().take(3 * 1024 * 1024).copied().collect();
        std::fs::write(src.join("local").join("large.txt"), &text).unwrap();
        let out = dir.join("fs.tfs");
        build_image(&out, &src, PressImageFormat::Limnifs, &Default::default()).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        assert!(
            !bytes.windows(4).any(|w| w == b"LMSK"),
            "a pressed image must carry no seekable (LMSK) drop container"
        );
        let mount = tfs::mount::build_from_file(&out.to_string_lossy(), "/mnt")
            .expect("the pressed image mounts");
        let st = mount.backend.stat("local/large.txt").unwrap();
        assert_eq!(st.size as usize, text.len());
        let mut buf = vec![0u8; text.len()];
        let n = mount.backend.pread("local/large.txt", &mut buf, 0).unwrap();
        assert_eq!(
            &buf[..n],
            text.as_slice(),
            "the 3 MiB file reads back byte-exact"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The spec 20 §10.1 runtime floor: the side table attaches only
    /// for a runtime line that reads it.
    #[test]
    fn path_index_follows_the_runtime_floor() {
        assert!(!path_index_for_runtime("0.18.0"));
        assert!(!path_index_for_runtime(crate::DEFAULT_TEBAKO_VERSION));
        assert!(path_index_for_runtime(crate::PATH_INDEX_RUNTIME_FLOOR));
        assert!(path_index_for_runtime("0.19.1"));
        assert!(path_index_for_runtime("1.0.0"));
    }

    /// The path-index side table (spec 20 §10): a press for a runtime
    /// line at or above the floor bakes it into the limnifs image, a
    /// below-floor press keeps the writer's plain bytes (a pre-floor
    /// reader refuses a trailing section at mount-open), and
    /// `--align-extents` adds the page-aligned extents the POSIX map
    /// tier maps directly.
    #[test]
    fn limnifs_press_bakes_the_path_index_and_optional_aligned_extents() {
        let (dir, src) = fixture_tree("limnifs-index");
        let payload: Vec<u8> = (0..8_192u32)
            .map(|i| ((i.wrapping_mul(2654435761) >> 13) & 0xFF) as u8)
            .collect();
        std::fs::write(src.join("local").join("blob.bin"), &payload).unwrap();

        // At-floor press: the index is present, no extents (no copies).
        let plain = dir.join("plain.tfs");
        build_image_for_runtime(
            &plain,
            &src,
            PressImageFormat::Limnifs,
            &Default::default(),
            None,
            false,
            crate::PATH_INDEX_RUNTIME_FLOOR,
        )
        .unwrap();
        let mount = tfs::mount::build_from_file(&plain.to_string_lossy(), "/mnt").unwrap();
        let info = mount
            .backend
            .path_index_info()
            .expect("an at-floor pressed limnifs image carries the path index");
        assert_eq!(info.entries, 4, "{info:?}"); // root, local, hello.txt, blob.bin
        assert_eq!(info.extents, 0, "{info:?}");
        assert!(mount.backend.map_extent("local/blob.bin").is_none());
        drop(mount);

        // Below-floor press: no side table — the image is the writer's
        // own bytes, which every published runtime reader opens.
        let plain_old = dir.join("plain-old.tfs");
        build_image_for_runtime(
            &plain_old,
            &src,
            PressImageFormat::Limnifs,
            &Default::default(),
            None,
            false,
            "0.18.0",
        )
        .unwrap();
        let mount = tfs::mount::build_from_file(&plain_old.to_string_lossy(), "/mnt").unwrap();
        assert!(mount.backend.path_index_info().is_none());
        let st = mount.backend.stat("local/blob.bin").unwrap();
        assert_eq!(st.size as usize, payload.len());
        drop(mount);
        let bytes = std::fs::read(&plain_old).unwrap();
        assert!(
            !bytes
                .windows(tfs::path_index::PATH_INDEX_MAGIC.len())
                .any(|w| w == tfs::path_index::PATH_INDEX_MAGIC),
            "a below-floor image carries no TPIDX01 section"
        );

        // --align-extents below the floor is a named refusal: the
        // extents live in the side table a pre-floor reader refuses.
        let err = build_image_for_runtime(
            &dir.join("refused.tfs"),
            &src,
            PressImageFormat::Limnifs,
            &Default::default(),
            None,
            true,
            "0.18.0",
        )
        .unwrap_err();
        assert!(
            err.message.contains(crate::PATH_INDEX_RUNTIME_FLOOR),
            "{:?}",
            err.message
        );

        // --align-extents: the page-long file carries a page-aligned
        // extent and the map tier serves the same bytes as pread.
        let aligned = dir.join("aligned.tfs");
        build_image_with_align(
            &aligned,
            &src,
            PressImageFormat::Limnifs,
            &Default::default(),
            true,
        )
        .unwrap();
        let mount = tfs::mount::build_from_file(&aligned.to_string_lossy(), "/mnt").unwrap();
        let info = mount.backend.path_index_info().expect("indexed");
        assert_eq!(info.extents, 1, "{info:?}");
        let extent = mount
            .backend
            .map_extent("local/blob.bin")
            .expect("an aligned extent for the 8 KiB file");
        assert_eq!(extent.offset % 4096, 0);
        assert_eq!(extent.len, 8_192);
        assert!(mount.backend.map_extent("local/hello.txt").is_none());
        #[cfg(unix)]
        {
            let mapped =
                tfs::map_tier::map_region(&aligned.to_string_lossy(), extent.offset, extent.len)
                    .expect("the extent maps");
            let mut buf = vec![0u8; payload.len()];
            let n = mount.backend.pread("local/blob.bin", &mut buf, 0).unwrap();
            assert_eq!(n, payload.len());
            assert_eq!(mapped.bytes(), buf.as_slice());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Deterministic imaging (#718) on the press path: two presses of
    /// an unchanged tree emit byte-identical images even when host
    /// mtimes move between the runs.
    #[test]
    fn limnifs_press_is_byte_reproducible() {
        let (dir, src) = fixture_tree("limnifs-repro");
        let out_a = dir.join("a.tfs");
        let out_b = dir.join("b.tfs");
        let file = src.join("local").join("hello.txt");

        let perturb = |epoch_secs: u64| {
            let t = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(epoch_secs);
            std::fs::File::options()
                .write(true)
                .open(&file)
                .unwrap()
                .set_modified(t)
                .unwrap();
        };

        perturb(1_700_000_000);
        build_image(&out_a, &src, PressImageFormat::Limnifs, &Default::default()).unwrap();
        // Without the epoch pin this press would record the new host
        // mtime and diverge byte-wise.
        perturb(1_700_100_000);
        build_image(&out_b, &src, PressImageFormat::Limnifs, &Default::default()).unwrap();
        assert_eq!(
            std::fs::read(&out_a).unwrap(),
            std::fs::read(&out_b).unwrap(),
            "an unchanged tree must press byte-identically regardless of host mtimes (#718)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The `--exclude` surface (the feedstock case): a staged source
    /// tree keeps its development-time directories on disk while the
    /// built image lacks them — proven by enumerating the mounted image.
    /// The manifest in the image carries no record of the exclusion, and
    /// its stamped tree hash covers the FILTERED tree.
    #[test]
    fn excluded_paths_are_absent_from_the_built_image() {
        let dir =
            std::env::temp_dir().join(format!("tebako-cli-image-exclude-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // The feedstock shape: built artifacts + a payload manifest +
        // development-time trees (tmp/, test/, scratch logs).
        let src = dir.join("src");
        std::fs::create_dir_all(src.join("__tpkg__")).unwrap();
        std::fs::create_dir_all(src.join("bin")).unwrap();
        std::fs::create_dir_all(src.join("lib")).unwrap();
        std::fs::create_dir_all(src.join("tmp/work")).unwrap();
        std::fs::create_dir_all(src.join("test")).unwrap();
        std::fs::write(src.join("bin/hello"), b"#!/bin/sh\n").unwrap();
        std::fs::write(src.join("lib/libhello.a"), b"archive").unwrap();
        std::fs::write(src.join("tmp/work/scratch.o"), b"object").unwrap();
        std::fs::write(src.join("test/hello_test.sh"), b"test").unwrap();
        std::fs::write(src.join("build.log"), b"log").unwrap();
        let manifest = "identity:\n  schema_version: 1\n  kind: toolkit\n  name: hello\n  version: \"2.12\"\n  producer: {tool: tebako, tool_version: 2.5.0}\n  created: \"2026-10-09T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:0000000000000000000000000000000000000000000000000000000000000000\"\n    blob_sha256: \"1111111111111111111111111111111111111111111111111111111111111111\"\n  signing: {state: unsigned}\n  encryption: {state: none}\nprovides:\n  executables:\n    - {name: hello, path: /bin/hello, version: \"2.12\"}\n  platforms: universal\n  capabilities: {exec: true, read: true}\n";
        std::fs::write(src.join("__tpkg__/manifest.yaml"), manifest).unwrap();

        let excludes = tpkg::exclude::ExcludeSet::parse(&[
            "tmp".to_string(),
            "test/".to_string(),
            "*.log".to_string(),
        ])
        .unwrap();
        let out = dir.join("hello.tfs");
        build_image(&out, &src, PressImageFormat::Limnifs, &excludes).unwrap();

        // Enumerate the built image through the tfs backend.
        let mount = tfs::mount::build_from_file(&out.to_string_lossy(), "/mnt")
            .expect("the pressed image mounts");
        let mut entries: Vec<String> = Vec::new();
        let mut stack = vec!["".to_string()];
        while let Some(dir_path) = stack.pop() {
            for entry in mount.backend.read_dir(&dir_path).unwrap() {
                let rel = if dir_path.is_empty() {
                    entry.name.clone()
                } else {
                    format!("{dir_path}/{}", entry.name)
                };
                entries.push(rel.clone());
                if entry.is_dir {
                    stack.push(rel);
                }
            }
        }
        entries.sort();
        assert_eq!(
            entries,
            vec![
                "__tpkg__".to_string(),
                "__tpkg__/manifest.yaml".to_string(),
                "bin".to_string(),
                "bin/hello".to_string(),
                "lib".to_string(),
                "lib/libhello.a".to_string(),
            ],
            "excluded paths are absent, the rest present: {entries:?}"
        );

        // The source tree keeps everything (staging never mutates it).
        assert!(src.join("tmp/work/scratch.o").is_file());
        assert!(src.join("test/hello_test.sh").is_file());
        assert!(src.join("build.log").is_file());

        // The image's manifest: no exclusion record, and the stamped
        // tree hash covers the filtered tree (equals hashing a reference
        // tree of exactly the kept files).
        let mut text = vec![];
        let meta = mount.backend.stat("__tpkg__/manifest.yaml").unwrap();
        text.resize(meta.size as usize, 0u8);
        let n = mount
            .backend
            .pread("__tpkg__/manifest.yaml", &mut text, 0)
            .unwrap();
        let text = String::from_utf8(text[..n].to_vec()).unwrap();
        assert!(
            !text.contains("exclude"),
            "the manifest never records the list"
        );
        let ref_dir = dir.join("reference");
        std::fs::create_dir_all(ref_dir.join("bin")).unwrap();
        std::fs::create_dir_all(ref_dir.join("lib")).unwrap();
        std::fs::write(ref_dir.join("bin/hello"), b"#!/bin/sh\n").unwrap();
        std::fs::write(ref_dir.join("lib/libhello.a"), b"archive").unwrap();
        let want = tpkg::render_tree_hash(
            &tpkg::tree_digest(&tpkg::merkle_host::HostTree::new(&ref_dir)).unwrap(),
        );
        let stamped = tpkg::PayloadManifest::from_yaml(&text).unwrap();
        assert_eq!(
            stamped.identity.digest.tree_hash, want,
            "the stamp covers the filtered tree"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn press_image_format_ids_match_the_trailer_vocabulary() {
        assert_eq!(
            PressImageFormat::Dwarfs.tpkg_format_id(),
            tpkg::TPKG_FORMAT_DWARFS
        );
        assert_eq!(
            PressImageFormat::Limnifs.tpkg_format_id(),
            tpkg::TPKG_FORMAT_LIMNIFS
        );
        assert!(PressImageFormat::parse("zip").is_err());
    }
}
