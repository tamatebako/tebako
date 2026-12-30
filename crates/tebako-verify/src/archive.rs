//! Safe in-process archive extraction (no tar binary, no shell-outs):
//! one implementation of the path-traversal / absolute-entry / symlink-
//! escape refusals, shared by the bundle, compliance and certificate
//! verifiers.

use std::path::{Path, PathBuf};

use crate::error::{VerifyError, EX_IO as io_code, EX_MANIFEST as malformed_code};

/// A malformed archive (unsafe entry, unsupported type) is the manifest
/// class (65) — the same code the bundle/compliance verifiers used
/// before the extractor was shared.
fn usage_error(message: impl Into<String>) -> VerifyError {
    VerifyError::new(message, malformed_code)
}

fn io_error(message: impl Into<String>) -> VerifyError {
    VerifyError::new(message, io_code)
}

pub fn archive_entry_rel_path(raw: &Path) -> Result<PathBuf, VerifyError> {
    let mut rel = PathBuf::new();
    for comp in raw.components() {
        match comp {
            std::path::Component::Normal(part) => {
                if part.to_str().is_none() || part.to_string_lossy().contains('\\') {
                    return Err(usage_error(format!(
                        "bundle archive entry {} is not a safe relative path",
                        raw.display()
                    )));
                }
                rel.push(part);
            }
            std::path::Component::CurDir => {}
            _ => {
                return Err(usage_error(format!(
                    "bundle archive entry {} is not a safe relative path (absolute, parent, or prefixed)",
                    raw.display()
                )));
            }
        }
    }
    if rel.as_os_str().is_empty() {
        return Err(usage_error("bundle archive carries an empty entry path"));
    }
    Ok(rel)
}

pub fn validate_symlink_target(rel: &Path, target: &str) -> Result<(), VerifyError> {
    if target.is_empty() || target.starts_with('/') || target.contains('\\') {
        return Err(usage_error(format!(
            "bundle archive symlink {} has an unsafe target {target:?}",
            rel.display()
        )));
    }
    let mut stack: Vec<String> = Vec::new();
    if let Some(parent) = rel.parent() {
        for comp in parent.components() {
            if let std::path::Component::Normal(part) = comp {
                stack.push(part.to_string_lossy().into_owned());
            }
        }
    }
    for comp in Path::new(target).components() {
        match comp {
            std::path::Component::Normal(part) => {
                stack.push(part.to_string_lossy().into_owned());
            }
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if stack.pop().is_none() {
                    return Err(usage_error(format!(
                        "bundle archive symlink {} escapes the extraction root (target {target:?})",
                        rel.display()
                    )));
                }
            }
            _ => {
                return Err(usage_error(format!(
                    "bundle archive symlink {} has an absolute target {target:?}",
                    rel.display()
                )));
            }
        }
    }
    Ok(())
}

/// Ensure no existing ancestor of `dest.join(rel)` is a symlink or a
/// non-directory (the archive must never write through a link).
pub fn ensure_safe_parent(dest: &Path, rel: &Path) -> Result<(), VerifyError> {
    let mut accum = dest.to_path_buf();
    let total = rel.components().count();
    for (idx, comp) in rel.components().enumerate() {
        if idx + 1 == total {
            break;
        }
        accum.push(comp);
        match std::fs::symlink_metadata(&accum) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(usage_error(format!(
                        "bundle archive entry {} would traverse a symlink ({})",
                        rel.display(),
                        accum.display()
                    )));
                }
                if !meta.is_dir() {
                    return Err(usage_error(format!(
                        "bundle archive entry {} traverses a non-directory ({})",
                        rel.display(),
                        accum.display()
                    )));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(io_error(format!("cannot stat {}: {e}", accum.display()))),
        }
    }
    Ok(())
}

/// Whether archive extraction accepts symlink entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Symlinks {
    /// Bundle archives carry the relocatable shim symlinks.
    Allow,
    /// Compliance bundles and certificates carry regular files only.
    Refuse,
}

/// Extract a tar.gz into `dest`, rejecting path traversals, absolute
/// entries, symlink escapes, and (unless [`Symlinks::Allow`]) symlink
/// entries; anything but a regular file, directory or allowed symlink is
/// refused.
pub fn extract_tar_gz_safely(
    archive: &Path,
    dest: &Path,
    symlinks: Symlinks,
) -> Result<(), VerifyError> {
    let file = std::fs::File::open(archive).map_err(|e| {
        usage_error(format!(
            "cannot open bundle archive {}: {e}",
            archive.display()
        ))
    })?;
    let gz = omnizip::archive_core::formats::gzip::gzip_reader(file);
    let mut tar = tar::Archive::new(gz);
    let entries = tar.entries().map_err(|e| {
        usage_error(format!(
            "cannot read bundle archive {}: {e}",
            archive.display()
        ))
    })?;
    let mut count = 0usize;
    for entry in entries {
        let mut entry = entry.map_err(|e| {
            usage_error(format!(
                "cannot read bundle archive {}: {e}",
                archive.display()
            ))
        })?;
        count += 1;
        if count > 1_000_000 {
            return Err(usage_error(format!(
                "bundle archive {} carries an unreasonable entry count",
                archive.display()
            )));
        }
        let raw = entry.path().map_err(|e| {
            usage_error(format!(
                "bundle archive {} carries an unreadable entry path: {e}",
                archive.display()
            ))
        })?;
        let rel = archive_entry_rel_path(&raw)?;
        let out = dest.join(&rel);
        ensure_safe_parent(dest, &rel)?;
        match entry.header().entry_type() {
            tar::EntryType::Directory => {
                if let Ok(meta) = std::fs::symlink_metadata(&out) {
                    if meta.file_type().is_symlink() || !meta.is_dir() {
                        return Err(usage_error(format!(
                            "bundle archive entry {} conflicts with an existing non-directory",
                            rel.display()
                        )));
                    }
                }
                std::fs::create_dir_all(&out)
                    .map_err(|e| io_error(format!("cannot create {}: {e}", out.display())))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o755));
                }
            }
            tar::EntryType::Regular => {
                if let Ok(meta) = std::fs::symlink_metadata(&out) {
                    if meta.file_type().is_symlink() || !meta.is_file() {
                        return Err(usage_error(format!(
                            "bundle archive entry {} conflicts with an existing non-file",
                            rel.display()
                        )));
                    }
                }
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        io_error(format!("cannot create {}: {e}", parent.display()))
                    })?;
                }
                #[cfg(unix)]
                let mode = entry.header().mode().unwrap_or(0o644);
                let mut f = std::fs::File::create(&out)
                    .map_err(|e| io_error(format!("cannot create {}: {e}", out.display())))?;
                std::io::copy(&mut entry, &mut f)
                    .map_err(|e| io_error(format!("cannot extract {}: {e}", out.display())))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = if mode & 0o111 != 0 { 0o755 } else { 0o644 };
                    let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode));
                }
            }
            tar::EntryType::Symlink if symlinks == Symlinks::Refuse => {
                return Err(usage_error(format!(
                    "archive entry {} is a symlink — this archive carries regular files and directories only",
                    rel.display()
                )));
            }
            tar::EntryType::Symlink => {
                if std::fs::symlink_metadata(&out).is_ok() {
                    return Err(usage_error(format!(
                        "bundle archive entry {} conflicts with an existing entry",
                        rel.display()
                    )));
                }
                let link = entry.link_name().map_err(|e| {
                    usage_error(format!(
                        "bundle archive symlink {} has an unreadable target: {e}",
                        rel.display()
                    ))
                })?;
                let Some(link) = link else {
                    return Err(usage_error(format!(
                        "bundle archive symlink {} carries no target",
                        rel.display()
                    )));
                };
                let target = link.to_str().ok_or_else(|| {
                    usage_error(format!(
                        "bundle archive symlink {} target is not UTF-8",
                        rel.display()
                    ))
                })?;
                validate_symlink_target(&rel, target)?;
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        io_error(format!("cannot create {}: {e}", parent.display()))
                    })?;
                }
                #[cfg(unix)]
                {
                    std::os::unix::fs::symlink(target, &out).map_err(|e| {
                        io_error(format!("cannot create symlink {}: {e}", out.display()))
                    })?;
                }
                #[cfg(not(unix))]
                {
                    let _ = target;
                    return Err(usage_error(format!(
                        "bundle archive symlink {} cannot be extracted on this platform",
                        rel.display()
                    )));
                }
            }
            other => {
                return Err(usage_error(format!(
                    "bundle archive entry {} has unsupported type {other:?} — bundles carry regular files, directories, and symlinks only",
                    rel.display()
                )));
            }
        }
    }
    Ok(())
}
