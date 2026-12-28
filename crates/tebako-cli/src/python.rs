//! The python press backend's staging half: copy the project, vendor the
//! closure with the RESOLVED python pair, flatten the console script to
//! the payload root, and hand the staged tree to the engine-neutral
//! imaging path.
//!
//! The handoff this module encodes was proven against the shipped pair
//! before it was written (the arc-02 record, 2026-11-11): the runtime
//! mounts its own env image through `TEBAKO_RUNTIME_IMAGE`,
//! `--tebako-entry` names `pip3` INSIDE that mount (mount-relative), the
//! vendor step is two spawns with the staged tree as its cwd — the pinned
//! `requirements.txt` closure first, then the project itself `--no-deps`
//! (its PEP 621 ranges are trusted for the project's own code only) — and
//! the console script pip generates lands at `<stage>/bin/<name>` and
//! moves to the payload ROOT: python puts the script's directory on
//! `sys.path[0]`, so a script beside the packages imports them at any
//! mount point with no PYTHONPATH and no dispatcher script (the MOUNT
//! RULE makes a payload-authored PYTHONPATH wrong by construction — the
//! consumer owns the mount).

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{plain_error, TebakoError};

/// The pip entry inside the python runtime's env image (the mount-relative
/// spelling `--tebako-entry` takes). The factory stages pip's console
/// scripts at the runtime root's `bin/`.
pub const PIP_CLI: &str = "/bin/pip3";

/// Names never copied into the staged tree: the closure is installed by
/// the vendor step, the VCS metadata and virtualenvs are not payload
/// material, and `.env` is a secrets file that must never bake into an
/// image (node's `.npmrc` precedent).
const SKIP: &[&str] = &[
    "__pycache__",
    ".git",
    ".gitignore",
    ".venv",
    "venv",
    ".env",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    // The press recipe is build metadata, never payload material: a
    // committed Tebakofile must not bake into the image (or make a
    // recipe-driven press differ from the zero-ceremony one).
    "Tebakofile",
];

/// Names skipped by suffix: build metadata directories.
const SKIP_SUFFIX: &[&str] = &[".egg-info"];

/// The press's FIRST python gate: the closure is vendored lockfile-true,
/// so a project without `requirements.txt` is refused by name — before
/// any runtime is resolved or downloaded. (The node's
/// `package-lock.json` precedent; a pinned requirements file is pip's
/// lockfile-true spelling.) A present file must actually pin its closure:
/// a floating requirement (`isodate>=0.7`, a bare name) would resolve
/// differently on every press, which is the floating resolve the
/// lockfile-true rule forbids — refused by name with the pinned spelling.
pub fn require_lockfile(project: &Path) -> Result<(), TebakoError> {
    let path = project.join("requirements.txt");
    if !path.is_file() {
        if let Some(note) =
            crate::detect::alternative_lockfile_note(crate::detect::ProjectKind::Python, project)
        {
            return Err(plain_error(format!("{} {note}", project.display())));
        }
        return Err(plain_error(format!(
            "{} holds no requirements.txt — the press vendors the closure lockfile-true; commit the pinned requirements (pip-compile / uv pip compile) and press again",
            project.display()
        )));
    }
    validate_requirements_pins(&path, 0)
}

/// Every requirement line in `path` must pin its version (`name==version`
/// or `name===version`); comments, blank lines, environment markers and
/// line continuations are understood, `-r`/`--requirement` includes are
/// followed (depth-bounded), and an editable/local-path requirement is
/// refused by name (a source build is the author's compilation, not a
/// lockfile-true closure). `--hash` and index options are allowed — they
/// refine a pinned closure, never float it.
fn validate_requirements_pins(path: &Path, depth: usize) -> Result<(), TebakoError> {
    const MAX_INCLUDE_DEPTH: usize = 8;
    if depth > MAX_INCLUDE_DEPTH {
        return Err(plain_error(format!(
            "{}: requirements includes nest deeper than {MAX_INCLUDE_DEPTH} (a cycle?)",
            path.display()
        )));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| plain_error(format!("cannot read {}: {e}", path.display())))?;
    let mut logical = String::new();
    let mut start_line = 0usize;
    for (idx, raw) in text.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw.trim_end();
        let (piece, continued) = match trimmed.strip_suffix('\\') {
            Some(rest) => (rest, true),
            None => (trimmed, false),
        };
        if logical.is_empty() {
            start_line = line_no;
        } else if !piece.trim().is_empty() && !piece.trim_start().starts_with('#') {
            logical.push(' ');
        }
        logical.push_str(piece);
        if continued {
            continue;
        }
        let line = std::mem::take(&mut logical);
        validate_requirement_line(path, start_line, &line, depth)?;
    }
    if !logical.trim().is_empty() {
        validate_requirement_line(path, start_line, &logical, depth)?;
    }
    Ok(())
}

/// Strip a requirements-file comment (a `#` at line start or after
/// whitespace; a URL fragment's `#` stays part of the requirement).
fn strip_requirement_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
            return &line[..i];
        }
    }
    line
}

fn validate_requirement_line(
    path: &Path,
    line_no: usize,
    raw: &str,
    depth: usize,
) -> Result<(), TebakoError> {
    let line = strip_requirement_comment(raw).trim();
    if line.is_empty() || line.starts_with('#') {
        return Ok(());
    }
    // An include is followed so a floating requirement cannot hide behind
    // `-r other.txt`.
    for prefix in ["--requirement", "-r"] {
        if let Some(rest) = line.strip_prefix(prefix) {
            let rest = rest.trim_start();
            let value = rest.strip_prefix('=').unwrap_or(rest).trim();
            if value.is_empty() {
                return Err(plain_error(format!(
                    "{} line {line_no}: {prefix} names no requirements file",
                    path.display()
                )));
            }
            let included = path.parent().unwrap_or_else(|| Path::new(".")).join(value);
            if !included.is_file() {
                return Err(plain_error(format!(
                    "{} line {line_no}: included requirements file {} does not exist",
                    path.display(),
                    included.display()
                )));
            }
            return validate_requirements_pins(&included, depth + 1);
        }
    }
    if line == "-e" || line.starts_with("-e ") || line.starts_with("--editable") {
        return Err(plain_error(format!(
            "{} line {line_no}: '{line}' is an editable/local-path requirement — the press vendors a pinned wheel closure, never a source build (a source build is the author's own compilation); install the project's own code from its pyproject.toml instead",
            path.display()
        )));
    }
    if line.starts_with('-') {
        // Non-package options (--hash continuations, index/find-links
        // settings) refine a pinned closure; pip validates their grammar.
        return Ok(());
    }
    let requirement = line.split(';').next().unwrap_or(line).trim();
    let Some((_, after)) = requirement.split_once("==") else {
        return Err(plain_error(format!(
            "{} line {line_no} is not pinned ('{line}') — the press vendors the closure lockfile-true; pin each requirement as name==version (pip-compile / uv pip compile) and press again",
            path.display()
        )));
    };
    let version = after.split(',').next().unwrap_or(after).trim();
    if version.is_empty() || version.contains('*') {
        return Err(plain_error(format!(
            "{} line {line_no} is not pinned ('{line}') — the press vendors the closure lockfile-true; name an exact version (name==x.y.z, no wildcard) and press again",
            path.display()
        )));
    }
    Ok(())
}

/// Copy `project` into `stage`: `pyproject.toml` and the requirements
/// gate first (a press with no lockfile is a NAMED error naming the
/// missing file — never a floating resolve). The console script the plan
/// derived does not exist before the vendor step (pip generates it), so
/// the entry check is the post-vendor assertion in [`pip_install`],
/// not a file probe here. `output` is the press's own package path: when
/// it lands INSIDE the project (the zero-ceremony default names the
/// package after the entry — a console script carries no extension to
/// strip, so the collision is this arm's default spelling), the previous
/// press's stale package is not payload material — the copy skips it.
pub fn stage_project(project: &Path, stage: &Path, output: &Path) -> Result<(), TebakoError> {
    if !project.join("pyproject.toml").is_file() {
        return Err(plain_error(format!(
            "{} holds no pyproject.toml — a python press reads the manifest, the requirements, and the entry from it",
            project.display()
        )));
    }
    require_lockfile(project)?;
    // The staging tree must live OUTSIDE the project (the node arm's
    // ENAMETOOLONG lesson): inside it, the copy would walk the stage it
    // is writing.
    if let (Ok(project_abs), Some(stage_abs)) =
        (std::fs::canonicalize(project), canonical_prefix(stage))
    {
        if stage_abs.starts_with(&project_abs) {
            return Err(plain_error(format!(
                "the staging tree {} sits inside the project {} — stage outside the project so the payload cannot copy itself",
                stage.display(),
                project.display()
            )));
        }
    }
    if stage.exists() {
        std::fs::remove_dir_all(stage).map_err(|e| {
            plain_error(format!("{e} clearing the staging tree {}", stage.display()))
        })?;
    }
    std::fs::create_dir_all(stage)
        .map_err(|e| plain_error(format!("{e} creating {}", stage.display())))?;
    copy_tree(project, stage, own_output(project, output).as_deref())
}

/// The canonical spelling of `path` even when it does not exist yet (the
/// node arm's helper, duplicated so the two backends stay independent
/// reads): canonicalize the longest existing ancestor and append the
/// rest.
fn canonical_prefix(path: &Path) -> Option<PathBuf> {
    let mut existing = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(canonical) = std::fs::canonicalize(&existing) {
            let mut out = canonical;
            for part in tail.iter().rev() {
                out.push(part);
            }
            return Some(out);
        }
        tail.push(existing.file_name()?.to_os_string());
        existing = existing.parent()?.to_path_buf();
    }
}

/// The press's own output when it lands INSIDE the project, in the
/// project's own spelling (the node arm's helper, duplicated for the
/// same independence): the stale package from a previous press is not
/// payload material. No file, or a file outside the project, excludes
/// nothing.
fn own_output(project: &Path, output: &Path) -> Option<PathBuf> {
    if !output.is_file() {
        return None;
    }
    let project_abs = std::fs::canonicalize(project).ok()?;
    let output_abs = canonical_prefix(output)?;
    let rel = output_abs.strip_prefix(&project_abs).ok()?;
    if rel.as_os_str().is_empty() {
        return None;
    }
    Some(project.join(rel))
}

fn skipped(name: &str) -> bool {
    SKIP.contains(&name) || SKIP_SUFFIX.iter().any(|s| name.ends_with(s))
}

fn copy_tree(from: &Path, to: &Path, exclude: Option<&Path>) -> Result<(), TebakoError> {
    let rd = std::fs::read_dir(from)
        .map_err(|e| plain_error(format!("{e} reading {}", from.display())))?;
    for item in rd {
        let item = item.map_err(|e| plain_error(format!("{e} reading {}", from.display())))?;
        let name = item.file_name();
        let name_lossy = name.to_string_lossy();
        if skipped(&name_lossy) {
            continue;
        }
        let src = item.path();
        if exclude == Some(src.as_path()) {
            // The previous press's own package: the stitch rewrites it.
            continue;
        }
        let dst = to.join(&name);
        let file_type = item
            .file_type()
            .map_err(|e| plain_error(format!("{e} reading {}", src.display())))?;
        if file_type.is_dir() {
            std::fs::create_dir_all(&dst)
                .map_err(|e| plain_error(format!("{e} creating {}", dst.display())))?;
            copy_tree(&src, &dst, exclude)?;
        } else if file_type.is_symlink() {
            // A symlink resolves against the HOST at press time and
            // against the payload at run time — two different answers.
            // Materialize the target's bytes into the stage.
            let target = std::fs::read_link(&src)
                .map_err(|e| plain_error(format!("{e} reading {}", src.display())))?;
            let resolved = from.join(&target);
            if resolved.is_dir() {
                std::fs::create_dir_all(&dst)
                    .map_err(|e| plain_error(format!("{e} creating {}", dst.display())))?;
                copy_tree(&resolved, &dst, exclude)?;
            } else {
                std::fs::copy(&resolved, &dst).map_err(|e| {
                    plain_error(format!(
                        "{e} copying {} (symlink target) to {}",
                        resolved.display(),
                        dst.display()
                    ))
                })?;
            }
        } else {
            std::fs::copy(&src, &dst).map_err(|e| {
                plain_error(format!(
                    "{e} copying {} to {}",
                    src.display(),
                    dst.display()
                ))
            })?;
        }
    }
    Ok(())
}

/// One pip spawn through the resolved pair; the joined output on success.
fn pip(
    py_exe: &Path,
    runtime_image: &Path,
    stage: &Path,
    trailing: &[&str],
    verbose: bool,
) -> Result<String, TebakoError> {
    let mut args: Vec<String> = vec!["--tebako-entry".to_string(), PIP_CLI.to_string()];
    args.extend(trailing.iter().map(|s| s.to_string()));
    let output = Command::new(py_exe)
        .args(&args)
        .current_dir(stage)
        .env("TEBAKO_RUNTIME_IMAGE", runtime_image)
        .output()
        .map_err(|e| {
            plain_error(format!(
                "Failed to run {} (spawn failed: {e}):\n the python pair vendors its own closure",
                py_exe.display()
            ))
        })?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    if verbose {
        print!("{text}");
    }
    if !output.status.success() {
        return Err(plain_error(format!(
            "Failed to run pip in {} ({}):\n {text}\n the closure is vendored by the resolved python pair; a failing install usually means requirements.txt disagrees with pyproject.toml, or a dependency ships no wheel for this platform (the press vendors wheels only — a source build is the author's own compilation)",
            stage.display(),
            output
                .status
                .code()
                .map(|c| format!("exit status {c}"))
                .unwrap_or_else(|| "killed by a signal".to_string())
        )));
    }
    Ok(text)
}

/// Install the closure with the RESOLVED python pair — never the host's
/// python: the pair the package ships with is the one that vendors it.
/// Two spawns (the lockfile-true shape): the pinned `requirements.txt`
/// closure wheel-only, then the project itself `--no-deps`. Afterwards the
/// console script pip generated at `<stage>/bin/<entry>` moves to the
/// payload ROOT so the run resolves imports through `sys.path[0]` alone —
/// the flat layout the handoff proof verified mount-independent.
pub fn pip_install(
    py_exe: &Path,
    runtime_image: &Path,
    stage: &Path,
    entry: &str,
    verbose: bool,
) -> Result<String, TebakoError> {
    let mut text = pip(
        py_exe,
        runtime_image,
        stage,
        &[
            "install",
            "--target",
            ".",
            "-r",
            "requirements.txt",
            "--only-binary",
            ":all:",
            "--no-cache-dir",
            "--root-user-action=ignore",
        ],
        verbose,
    )?;
    text.push_str(&pip(
        py_exe,
        runtime_image,
        stage,
        &[
            "install",
            "--target",
            ".",
            "--no-deps",
            "--only-binary",
            ":all:",
            "--no-cache-dir",
            "--root-user-action=ignore",
            ".",
        ],
        verbose,
    )?);
    // The flatten: pip's --target scheme puts console scripts in `bin/`;
    // the payload carries them at its root instead (python adds the
    // script's directory to sys.path[0], and the packages sit beside it).
    let bin = stage.join("bin");
    let generated = bin.join(entry);
    if !generated.is_file() {
        return Err(plain_error(format!(
            "pip generated no bin/{entry} in {} — the [project.scripts] entry must name a console script the project build produces",
            stage.display()
        )));
    }
    let rd = std::fs::read_dir(&bin)
        .map_err(|e| plain_error(format!("{e} reading {}", bin.display())))?;
    for item in rd {
        let item = item.map_err(|e| plain_error(format!("{e} reading {}", bin.display())))?;
        let dst = stage.join(item.file_name());
        if dst.exists() {
            return Err(plain_error(format!(
                "the flatten cannot move {} to the payload root — {} already exists there (a package and a console script share a name)",
                item.path().display(),
                dst.display()
            )));
        }
        std::fs::rename(item.path(), &dst).map_err(|e| {
            plain_error(format!(
                "{e} moving {} to the payload root",
                item.path().display()
            ))
        })?;
    }
    std::fs::remove_dir(&bin)
        .map_err(|e| plain_error(format!("{e} removing {}", bin.display())))?;
    sanitize_stage(stage)?;
    Ok(text)
}

/// Strip what pip leaves that is host- or build-specific, never payload
/// material:
/// - `direct_url.json` in a `.dist-info` names the AUTHOR'S absolute
///   project path (`file:///Users/…`) — a host-path leak, and the one
///   byte that made the same recipe pressed in two directories differ;
/// - `__pycache__` / `*.pyc` are build-host bytecode (the payload runs
///   from source; the read-only image cannot write bytecode anyway);
/// - a stray build-time `*.egg-info` is metadata the press already
///   skipped in the source copy.
///
/// The RECORD line for the removed `direct_url.json` goes too, so the
/// installed-metadata manifest stays truthful.
fn sanitize_stage(stage: &Path) -> Result<(), TebakoError> {
    strip_host_specific(stage)?;
    let rd = std::fs::read_dir(stage)
        .map_err(|e| plain_error(format!("{e} reading {}", stage.display())))?;
    for item in rd {
        let item = item.map_err(|e| plain_error(format!("{e} reading {}", stage.display())))?;
        let name = item.file_name().to_string_lossy().into_owned();
        let path = item.path();
        if !item.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        if name.ends_with(".dist-info") {
            let direct = path.join("direct_url.json");
            if direct.is_file() {
                std::fs::remove_file(&direct)
                    .map_err(|e| plain_error(format!("{e} removing {}", direct.display())))?;
                let record = path.join("RECORD");
                if record.is_file() {
                    let text = std::fs::read_to_string(&record)
                        .map_err(|e| plain_error(format!("{e} reading {}", record.display())))?;
                    let kept: Vec<&str> = text
                        .lines()
                        .filter(|l| {
                            let path_field = l.split(',').next().unwrap_or_default();
                            path_field != "direct_url.json"
                                && !path_field.ends_with("/direct_url.json")
                        })
                        .collect();
                    let mut body = kept.join("\n");
                    if !body.is_empty() && text.ends_with('\n') {
                        body.push('\n');
                    }
                    std::fs::write(&record, body)
                        .map_err(|e| plain_error(format!("{e} writing {}", record.display())))?;
                }
            }
        }
    }
    Ok(())
}

/// Recursively drop `__pycache__` directories, `*.pyc` files and
/// `*.egg-info` directories from the staged tree.
fn strip_host_specific(dir: &Path) -> Result<(), TebakoError> {
    let rd = std::fs::read_dir(dir)
        .map_err(|e| plain_error(format!("{e} reading {}", dir.display())))?;
    for item in rd {
        let item = item.map_err(|e| plain_error(format!("{e} reading {}", dir.display())))?;
        let name = item.file_name().to_string_lossy().into_owned();
        let path = item.path();
        let is_dir = item.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir && (name == "__pycache__" || name.ends_with(".egg-info")) {
            std::fs::remove_dir_all(&path)
                .map_err(|e| plain_error(format!("{e} removing {}", path.display())))?;
            continue;
        }
        if is_dir {
            strip_host_specific(&path)?;
        } else if name.ends_with(".pyc") {
            std::fs::remove_file(&path)
                .map_err(|e| plain_error(format!("{e} removing {}", path.display())))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tebako-python-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Publish a just-written executable atomically: write to a sibling
    /// tmp name, chmod, then rename() onto the final path. On the
    /// containerized runners' overlayfs the exec of a file written and
    /// closed in place answered ETXTBSY (os error 26) twice (ci runs
    /// 43155362497 ubuntu-24.04-arm, 47457220937 ubuntu-24.04): rename
    /// guarantees the final path never exists while any write fd is
    /// open, so a later spawn can never race a writer.
    #[cfg(unix)]
    fn publish_exe(path: &Path, contents: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, contents).unwrap();
        let mut perms = std::fs::metadata(&tmp).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&tmp, perms).unwrap();
        std::fs::rename(&tmp, path).unwrap();
    }

    fn fixture(dir: &Path) {
        std::fs::write(
            dir.join("pyproject.toml"),
            "[project]\nname = \"hello-py\"\nversion = \"0.1.0\"\n\n[project.scripts]\nhello-py = \"hello_py.cli:main\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("requirements.txt"), "isodate==0.7.2\n").unwrap();
        std::fs::create_dir_all(dir.join("src").join("hello_py")).unwrap();
        std::fs::write(
            dir.join("src").join("hello_py").join("cli.py"),
            "def main():\n    print('hi')\n",
        )
        .unwrap();
    }

    #[test]
    fn staging_copies_the_project_and_skips_caches_vcs_and_secrets() {
        let project = temp("stage-src");
        fixture(&project);
        std::fs::create_dir_all(project.join("__pycache__")).unwrap();
        std::fs::write(project.join("__pycache__").join("c.pyc"), "\n").unwrap();
        std::fs::create_dir_all(project.join(".git")).unwrap();
        std::fs::write(project.join(".env"), "SECRET=1\n").unwrap();
        std::fs::create_dir_all(project.join("hello_py.egg-info")).unwrap();
        std::fs::write(project.join("hello_py.egg-info").join("PKG-INFO"), "\n").unwrap();
        std::fs::write(project.join("Tebakofile"), "build:\n  system: press\n").unwrap();

        let stage = temp("stage-dst").join("tree");
        stage_project(&project, &stage, &project.join("hello-py")).unwrap();
        assert!(stage.join("pyproject.toml").is_file());
        assert!(stage.join("requirements.txt").is_file());
        assert!(stage.join("src").join("hello_py").join("cli.py").is_file());
        assert!(!stage.join("__pycache__").exists());
        assert!(!stage.join(".git").exists());
        assert!(
            !stage.join(".env").exists(),
            "a secrets file never bakes into a payload"
        );
        assert!(!stage.join("hello_py.egg-info").exists());
        assert!(
            !stage.join("Tebakofile").exists(),
            "the press recipe is build metadata, never payload material"
        );
    }

    #[test]
    fn a_missing_requirements_is_a_named_error_naming_the_file() {
        let project = temp("stage-nolock");
        fixture(&project);
        std::fs::remove_file(project.join("requirements.txt")).unwrap();
        let err = stage_project(
            &project,
            &temp("stage-nolock-dst"),
            &project.join("hello-py"),
        )
        .unwrap_err();
        assert!(err.message.contains("requirements.txt"), "{}", err.message);
        assert!(err.message.contains("lockfile-true"), "{}", err.message);
    }

    #[test]
    fn a_floating_requirement_is_refused_by_name_with_its_line() {
        let project = temp("floating");
        fixture(&project);
        std::fs::write(
            project.join("requirements.txt"),
            "# a comment\nisodate>=0.7.2\n",
        )
        .unwrap();
        let err = require_lockfile(&project).unwrap_err();
        assert!(
            err.message.contains("requirements.txt line 2"),
            "{}",
            err.message
        );
        assert!(err.message.contains("isodate>=0.7.2"), "{}", err.message);
        assert!(err.message.contains("lockfile-true"), "{}", err.message);
        assert!(err.message.contains("name==version"), "{}", err.message);

        // A bare name floats just as much.
        std::fs::write(project.join("requirements.txt"), "isodate\n").unwrap();
        let err = require_lockfile(&project).unwrap_err();
        assert!(err.message.contains("line 1"), "{}", err.message);

        // A wildcard pin still floats within its range.
        std::fs::write(project.join("requirements.txt"), "isodate==0.7.*\n").unwrap();
        let err = require_lockfile(&project).unwrap_err();
        assert!(err.message.contains("wildcard"), "{}", err.message);
    }

    #[test]
    fn pinned_requirements_with_markers_extras_comments_and_continuations_pass() {
        let project = temp("pinned");
        fixture(&project);
        std::fs::write(
            project.join("requirements.txt"),
            "# generated by pip-compile\nisodate[extra]==0.7.2  # pinned\ncharset-normalizer==3.4.0 ; python_version >= \"3.9\"\n--hash=sha256:abc123 \\\n  --hash=sha256:def456\n\n",
        )
        .unwrap();
        require_lockfile(&project).unwrap();

        // An empty closure (comments only) is a valid lockfile.
        std::fs::write(project.join("requirements.txt"), "# empty closure\n").unwrap();
        require_lockfile(&project).unwrap();
    }

    #[test]
    fn an_editable_requirement_and_an_included_floating_file_are_refused() {
        let project = temp("editable");
        fixture(&project);
        std::fs::write(project.join("requirements.txt"), "-e ./local\n").unwrap();
        let err = require_lockfile(&project).unwrap_err();
        assert!(err.message.contains("editable"), "{}", err.message);

        std::fs::write(project.join("requirements.txt"), "-r base.txt\n").unwrap();
        std::fs::write(project.join("base.txt"), "isodate>=0.7.2\n").unwrap();
        let err = require_lockfile(&project).unwrap_err();
        assert!(err.message.contains("base.txt line 1"), "{}", err.message);
        assert!(err.message.contains("name==version"), "{}", err.message);
    }

    #[test]
    fn a_stage_inside_the_project_is_refused_by_name() {
        let project = temp("stage-inside");
        fixture(&project);
        let stage = project.join("out").join("stage");
        let err = stage_project(&project, &stage, &project.join("hello-py")).unwrap_err();
        assert!(
            err.message.contains("sits inside the project"),
            "{}",
            err.message
        );
        assert!(!stage.exists(), "nothing was created");
    }

    #[test]
    fn staging_skips_the_presss_own_output_inside_the_project() {
        // tebako#1162's re-press: the zero-ceremony default names the
        // package after the entry and drops it at the project root, and a
        // console-script entry carries no extension to strip — the
        // previous press's output sits at the ENTRY's own path inside the
        // tree being staged. It is not payload material (and its bytes at
        // the payload root would trip the flatten's "already exists").
        let project = temp("stage-ownout");
        fixture(&project);
        let output = project.join("hello-py");
        std::fs::write(&output, b"the previous package").unwrap();

        let stage = temp("stage-ownout-dst").join("tree");
        stage_project(&project, &stage, &output).unwrap();
        assert!(
            !stage.join("hello-py").exists(),
            "the press's own output is not payload material"
        );

        // An output OUTSIDE the project excludes nothing: the same file
        // is ordinary payload material.
        let stage2 = temp("stage-ownout-dst2").join("tree");
        let elsewhere = temp("stage-ownout-else").join("package");
        stage_project(&project, &stage2, &elsewhere).unwrap();
        assert!(stage2.join("hello-py").is_file());
    }

    #[test]
    fn the_python_stage_drops_host_path_metadata_and_bytecode() {
        let stage = temp("sanitize");
        std::fs::create_dir_all(stage.join("hello_py").join("__pycache__")).unwrap();
        std::fs::write(
            stage.join("hello_py").join("__pycache__").join("cli.pyc"),
            b"bytecode",
        )
        .unwrap();
        std::fs::write(stage.join("hello_py").join("stale.pyc"), b"bytecode").unwrap();
        std::fs::create_dir_all(stage.join("build").join("hello.egg-info")).unwrap();
        std::fs::write(
            stage.join("build").join("hello.egg-info").join("PKG-INFO"),
            b"x",
        )
        .unwrap();
        let dist = stage.join("hello_py-0.1.0.dist-info");
        std::fs::create_dir_all(&dist).unwrap();
        std::fs::write(
            dist.join("direct_url.json"),
            br#"{"dir_info":{},"url":"file:///Users/someone/project"}"#,
        )
        .unwrap();
        std::fs::write(
            dist.join("RECORD"),
            "hello_py-0.1.0.dist-info/METADATA,sha256=abc,10\nhello_py-0.1.0.dist-info/direct_url.json,sha256=def,57\n",
        )
        .unwrap();
        sanitize_stage(&stage).unwrap();
        assert!(!stage.join("hello_py").join("__pycache__").exists());
        assert!(!stage.join("hello_py").join("stale.pyc").exists());
        assert!(!stage.join("build").join("hello.egg-info").exists());
        assert!(!dist.join("direct_url.json").exists());
        let record = std::fs::read_to_string(dist.join("RECORD")).unwrap();
        assert!(record.contains("METADATA"), "{record}");
        assert!(!record.contains("direct_url.json"), "{record}");
    }

    #[cfg(unix)]
    #[test]
    fn pip_install_runs_the_resolved_pair_with_the_proven_argv() {
        let dir = temp("pip-argv");
        // A stand-in for the python pair: records each argv + the runtime
        // image it was handed, generates the console script on the second
        // (project) invocation, then exits 0.
        let fake = dir.join("fake-python");
        publish_exe(
            &fake,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"$PWD/argv.txt\"\nprintf '%s\\n' \"$TEBAKO_RUNTIME_IMAGE\" >> \"$PWD/image.txt\"\ncase \"$*\" in\n  *\" .\") mkdir -p bin && printf '#!python\\n' > bin/hello-py;;\nesac\n",
        );

        let stage = dir.join("stage");
        std::fs::create_dir_all(&stage).unwrap();
        let image = dir.join("runtime.tfs");
        std::fs::write(&image, b"image").unwrap();
        pip_install(&fake, &image, &stage, "hello-py", false).unwrap();

        let argv = std::fs::read_to_string(stage.join("argv.txt")).unwrap();
        assert_eq!(
            argv,
            "--tebako-entry\n/bin/pip3\ninstall\n--target\n.\n-r\nrequirements.txt\n--only-binary\n:all:\n--no-cache-dir\n--root-user-action=ignore\n--tebako-entry\n/bin/pip3\ninstall\n--target\n.\n--no-deps\n--only-binary\n:all:\n--no-cache-dir\n--root-user-action=ignore\n.\n",
            "{argv}"
        );
        let handed = std::fs::read_to_string(stage.join("image.txt")).unwrap();
        assert_eq!(
            handed.trim(),
            format!("{0}\n{0}", image.to_string_lossy()),
            "both spawns mount the resolved pair's env image"
        );
        // The flatten moved the console script to the payload root.
        assert!(stage.join("hello-py").is_file());
        assert!(!stage.join("bin").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_console_script_is_a_named_error() {
        let dir = temp("pip-noentry");
        let fake = dir.join("fake-python");
        publish_exe(&fake, "#!/bin/sh\nexit 0\n");
        let stage = dir.join("stage");
        std::fs::create_dir_all(&stage).unwrap();
        let image = dir.join("runtime.tfs");
        std::fs::write(&image, b"image").unwrap();
        let err = pip_install(&fake, &image, &stage, "hello-py", false).unwrap_err();
        assert!(
            err.message.contains("pip generated no bin/hello-py"),
            "{}",
            err.message
        );
        assert!(err.message.contains("[project.scripts]"), "{}", err.message);
    }

    #[cfg(unix)]
    #[test]
    fn a_failing_install_names_the_wheel_only_contract() {
        let dir = temp("pip-fail");
        let fake = dir.join("fake-python");
        publish_exe(
            &fake,
            "#!/bin/sh\necho 'ERROR: No matching distribution' >&2\nexit 1\n",
        );
        let stage = dir.join("stage");
        std::fs::create_dir_all(&stage).unwrap();
        let image = dir.join("runtime.tfs");
        std::fs::write(&image, b"image").unwrap();
        let err = pip_install(&fake, &image, &stage, "hello-py", false).unwrap_err();
        assert!(err.message.contains("wheels only"), "{}", err.message);
        assert!(
            err.message.contains("No matching distribution"),
            "{}",
            err.message
        );
    }

    /// The same contract against a REAL pair, opt-in: set
    /// `TEBAKO_PYTHON_PAIR` (the runtime exe) and `TEBAKO_PYTHON_IMAGE`
    /// (its env image) from an installed store entry, then
    /// `cargo test -p tebako-cli --lib python:: -- --ignored`.
    #[test]
    #[ignore = "needs TEBAKO_PYTHON_PAIR and TEBAKO_PYTHON_IMAGE (a real installed python pair)"]
    fn a_real_pair_vendors_a_one_dependency_closure() {
        let (Ok(pair), Ok(image)) = (
            std::env::var("TEBAKO_PYTHON_PAIR"),
            std::env::var("TEBAKO_PYTHON_IMAGE"),
        ) else {
            panic!(
                "set TEBAKO_PYTHON_PAIR and TEBAKO_PYTHON_IMAGE to a real installed python pair"
            );
        };
        let dir = temp("real-pair");
        fixture(&dir);
        let stage = temp("real-pair-stage");
        stage_project(&dir, &stage, &dir.join("hello-py")).unwrap();
        let out = pip_install(
            &PathBuf::from(pair),
            &PathBuf::from(image),
            &stage,
            "hello-py",
            false,
        )
        .unwrap();
        assert!(!out.is_empty(), "pip said nothing");
        assert!(stage.join("hello-py").is_file());
        assert!(
            stage.join("isodate").is_dir(),
            "the pinned dependency is vendored"
        );
    }
}
