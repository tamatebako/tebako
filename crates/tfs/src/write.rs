//! The creation-time image writers (spec 20 §6).
//!
//! LimniFS is the ecosystem's default image format and the only writer
//! the default `tfs` feature set carries: its writer lives in the
//! `limnifs-write` crate, which the toolchain drives directly. The DwarFS
//! writer is the dwarfs-t `Writer` — the SAME C ABI the reader uses, so
//! it lives here behind `backend-dwarfs-t` (the `legacy-backends`
//! opt-in) and never in a consumer crate: a build without the feature
//! answers the named [`ImageWriteError::Unsupported`] (spec 20 §5's
//! compiled-out rule) instead of linking a C++ toolchain.
//!
//! No writer ever shells out: no mkdwarfs, no limni, no PATH lookup.

use std::fmt;
use std::path::Path;

/// Why a writer call did not produce an image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageWriteError {
    /// The format's writer is not compiled into this build — the named
    /// ENOTSUP (spec 20 §5). The message names the format and the
    /// feature that would provide it.
    Unsupported(String),
    /// The writer itself failed; the message is the writer's own.
    Failed(String),
}

impl ImageWriteError {
    /// `true` when the failure is the compiled-out ENOTSUP rather than a
    /// writer error.
    pub fn is_unsupported(&self) -> bool {
        matches!(self, ImageWriteError::Unsupported(_))
    }
}

impl fmt::Display for ImageWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImageWriteError::Unsupported(m) => write!(f, "ENOTSUP: {m}"),
            ImageWriteError::Failed(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for ImageWriteError {}

/// Write a DwarFS image of `source` at `out` (spec 20 §6): the in-process
/// dwarfs-t `Writer` — no mkdwarfs binary, no PATH lookup. The Writer
/// never overwrites, so an existing `out` is removed first (the mkdwarfs
/// `--force` parity). DwarFS images carry dwarfs-t-native (FlatBuffers)
/// metadata, which upstream DwarFS cannot read — they are `.tfs`-named.
///
/// Without the `backend-dwarfs-t` feature this is the named ENOTSUP
/// (spec 20 §5): the default build is LimniFS-only (tamatebako/tebako#1451).
#[cfg(feature = "backend-dwarfs-t")]
pub fn write_dwarfs_image(source: &Path, out: &Path) -> Result<(), ImageWriteError> {
    if out.exists() {
        std::fs::remove_file(out).map_err(|e| {
            ImageWriteError::Failed(format!("cannot replace {}: {e}", out.display()))
        })?;
    }
    let mut writer = dwarfs_t::Writer::new(dwarfs_t::WriterOptions::default())
        .map_err(|e| ImageWriteError::Failed(format!("{e}")))?;
    writer
        .add_tree(source, "/")
        .map_err(|e| ImageWriteError::Failed(format!("scanning {}: {e}", source.display())))?;
    writer
        .write(out)
        .map_err(|e| ImageWriteError::Failed(format!("{}: {e}", out.display())))
}

/// The compiled-out twin (spec 20 §5): never a silent format swap.
#[cfg(not(feature = "backend-dwarfs-t"))]
pub fn write_dwarfs_image(_source: &Path, _out: &Path) -> Result<(), ImageWriteError> {
    Err(ImageWriteError::Unsupported(
        "the DwarFS writer is not compiled into this build (the `tfs` crate was built without \
         the `backend-dwarfs-t` / `legacy-backends` feature); write --format limnifs, or rebuild \
         with legacy backends"
            .to_string(),
    ))
}

#[cfg(test)]
mod tests {
    /// The compiled-out rule (spec 20 §5) as it applies to the writer:
    /// a default (LimniFS-only) build answers the named ENOTSUP for
    /// `--format dwarfs`, never a panic and never a silent LimniFS write.
    #[cfg(not(feature = "backend-dwarfs-t"))]
    #[test]
    fn dwarfs_writer_without_the_backend_is_a_named_enotsup() {
        use super::*;
        let err = write_dwarfs_image(Path::new("/nonexistent"), Path::new("/nonexistent.tfs"))
            .expect_err("a build without backend-dwarfs-t cannot write DwarFS");
        assert!(err.is_unsupported(), "{err}");
        assert!(err.to_string().starts_with("ENOTSUP: "), "{err}");
    }
}
